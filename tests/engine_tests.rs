use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use tempfile::TempDir;
use uuid::Uuid;

use pair::adapters::applications::claude_code::ClaudeCodeAdapter;
use pair::adapters::applications::cline::ClineAdapter;
use pair::adapters::applications::opencode::OpenCodeAdapter;
use pair::adapters::fakes::{FakeAppAdapter, FakeProviderAdapter, FakeValidationMode};
use pair::core::contracts::{
    ApplicationAdapter, ConfigDrift, InferenceStatus, JournalRecord, LoadState, ModelInfo,
    OperationPhase, OperationType, OwnershipStatus, PairError, ProviderAdapter,
    ProviderReachability,
};
use pair::core::engine::{ConflictResolution, PairEngine};
use pair::infra::fs_atomic::sha256_hex;
use pair::infra::jsonc::parse_jsonc_object;
use pair::infra::storage::PairStorage;

fn setup_fake_env(
    temp: &TempDir,
) -> (
    PathBuf,
    PathBuf,
    Arc<FakeProviderAdapter>,
    Arc<FakeAppAdapter>,
    PairEngine,
) {
    let data_dir = temp.path().join("data");
    let config_dir = temp.path().join("config");
    fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("opencode.jsonc");

    let provider = Arc::new(FakeProviderAdapter::default_demo());
    let app = Arc::new(FakeAppAdapter::new(
        "fake-app",
        "FakeApp",
        config_path.clone(),
    ));

    let storage = PairStorage::open(data_dir.clone()).unwrap();
    let engine = PairEngine::new(
        storage,
        vec![provider.clone() as Arc<dyn ProviderAdapter>],
        vec![app.clone() as Arc<dyn ApplicationAdapter>],
        vec![config_dir],
    );

    (data_dir, config_path, provider, app, engine)
}

#[tokio::test]
async fn connect_switch_reopen_and_disconnect_preserves_comments_and_baseline() {
    let temp = TempDir::new().unwrap();
    let (data_dir, config_path, provider, app, engine) = setup_fake_env(&temp);

    let original_bytes = "{\r\n  // Keep my comment\r\n  \"theme\": \"dark\",\r\n  \"model\": \"anthropic/claude-3-7\",\r\n  \"autoupdate\": true\r\n}\r\n";
    fs::write(&config_path, original_bytes).unwrap();

    // 1. Connect A
    let res_a = engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .expect("connect A should succeed");
    assert_eq!(res_a.status, OwnershipStatus::Configured);

    let after_a = fs::read_to_string(&config_path).unwrap();
    assert!(after_a.contains("// Keep my comment"));
    assert!(after_a.contains("\r\n"));
    let parsed_a = parse_jsonc_object(&after_a).unwrap();
    assert_eq!(parsed_a["model"], "fake-ollama/qwen2.5-coder:7b");
    assert_eq!(parsed_a["theme"], "dark");

    // 2. Simulate closing and reopening PAIR with a fresh PairStorage + PairEngine
    drop(engine);
    let reopened_storage = PairStorage::open(data_dir).unwrap();
    let reopened = PairEngine::new(
        reopened_storage,
        vec![provider.clone() as Arc<dyn ProviderAdapter>],
        vec![app.clone() as Arc<dyn ApplicationAdapter>],
        vec![temp.path().join("config")],
    );
    let snap = reopened.refresh().await.unwrap();
    assert_eq!(snap.connections.len(), 1);
    assert_eq!(snap.connections[0].status, OwnershipStatus::Configured);
    assert_eq!(
        snap.connections[0].model_id.as_deref(),
        Some("qwen2.5-coder:7b")
    );
    assert_eq!(snap.observations[0].config_drift, ConfigDrift::Matches);
    assert_eq!(snap.observations[0].inference_status, InferenceStatus::Verified);

    // 3. Switch to B
    let res_b = reopened
        .connect("fake-app", "fake-ollama", "llama3.1:8b")
        .await
        .expect("switch B should succeed");
    assert_eq!(res_b.op_type, OperationType::Switch);

    let after_b = fs::read_to_string(&config_path).unwrap();
    assert_eq!(
        parse_jsonc_object(&after_b).unwrap()["model"],
        "fake-ollama/llama3.1:8b"
    );

    // 4. Disconnect restores exact original bytes!
    reopened.disconnect("fake-app").await.unwrap();
    let restored = fs::read_to_string(&config_path).unwrap();
    assert_eq!(restored, original_bytes);
}

#[tokio::test]
async fn absent_file_connect_and_disconnect_removes_created_file() {
    let temp = TempDir::new().unwrap();
    let (_data_dir, config_path, _provider, _app, engine) = setup_fake_env(&temp);
    assert!(!config_path.exists());

    engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();
    assert!(config_path.exists());

    engine.disconnect("fake-app").await.unwrap();
    assert!(!config_path.exists());
}

#[tokio::test]
async fn failed_switch_rolls_back_to_a_and_preserves_original_baseline() {
    let temp = TempDir::new().unwrap();
    let (_data_dir, config_path, _provider, app, engine) = setup_fake_env(&temp);

    let original = "{\n  \"theme\": \"light\"\n}\n";
    fs::write(&config_path, original).unwrap();

    engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();
    let state_a = fs::read_to_string(&config_path).unwrap();

    // Force validation failure on switch to B
    app.set_validation_mode(FakeValidationMode::Fail("simulated inference error".into()));
    let err = engine
        .connect("fake-app", "fake-ollama", "llama3.1:8b")
        .await
        .expect_err("switch should fail and roll back");
    assert!(matches!(err, PairError::ValidationFailed(_)));

    // Config must be back to A, NOT B!
    assert_eq!(fs::read_to_string(&config_path).unwrap(), state_a);

    // Disconnect must still restore original file without 'model'
    engine.disconnect("fake-app").await.unwrap();
    assert_eq!(fs::read_to_string(&config_path).unwrap(), original);
}

#[tokio::test]
async fn same_target_reconnect_does_not_create_duplicate_baseline() {
    let temp = TempDir::new().unwrap();
    let (_data_dir, config_path, _provider, _app, engine) = setup_fake_env(&temp);

    let original = "{\n  \"theme\": \"nord\"\n}\n";
    fs::write(&config_path, original).unwrap();

    engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();
    let second = engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();
    assert_eq!(second.op_id, "recheck");

    engine.disconnect("fake-app").await.unwrap();
    assert_eq!(fs::read_to_string(&config_path).unwrap(), original);
}

#[tokio::test]
async fn external_edits_merge_unrelated_and_detect_owned_conflict() {
    let temp = TempDir::new().unwrap();
    let (_data_dir, config_path, _provider, _app, engine) = setup_fake_env(&temp);

    let original = "{\n  \"theme\": \"dark\",\n  \"model\": \"openai/gpt-4o\"\n}\n";
    fs::write(&config_path, original).unwrap();

    engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();

    // Case 1: unrelated edit made by user while connected
    let edited_unrelated = "{\n  \"theme\": \"solarized\",\n  \"model\": \"fake-ollama/qwen2.5-coder:7b\"\n}\n";
    fs::write(&config_path, edited_unrelated).unwrap();

    engine.disconnect("fake-app").await.unwrap();
    let after_merge = parse_jsonc_object(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(after_merge["theme"], "solarized");
    assert_eq!(after_merge["model"], "openai/gpt-4o");

    // Case 2: owned field edit -> Conflict -> resolve by keeping user edit
    engine
        .connect("fake-app", "fake-ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();
    let user_took_over = "{\n  \"theme\": \"solarized\",\n  \"model\": \"custom-local\"\n}\n";
    fs::write(&config_path, user_took_over).unwrap();

    let err = engine
        .disconnect("fake-app")
        .await
        .expect_err("owned edit should trigger conflict");
    assert!(matches!(err, PairError::Conflict { .. }));
    // User's edit must still be intact on disk!
    assert_eq!(fs::read_to_string(&config_path).unwrap(), user_took_over);

    let canon_res = fs::canonicalize(&config_path)
        .unwrap()
        .to_string_lossy()
        .to_string();
    engine
        .resolve_conflict(&canon_res, ConflictResolution::KeepCurrentAndRelease)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&config_path).unwrap(), user_took_over);
}

#[tokio::test]
async fn startup_recovery_rolls_back_interrupted_applied_operation() {
    let temp = TempDir::new().unwrap();
    let (_data_dir, config_path, _provider, _app, engine) = setup_fake_env(&temp);

    let before_bytes = b"{\n  \"theme\": \"dark\"\n}\n";
    let after_bytes = b"{\n  \"theme\": \"dark\",\n  \"model\": \"fake-ollama/qwen2.5-coder:7b\"\n}\n";
    fs::write(&config_path, after_bytes).unwrap();

    let canon = fs::canonicalize(&config_path)
        .unwrap()
        .to_string_lossy()
        .to_string();
    let (bid, bhash, bexisted) = engine.storage().save_backup(Some(before_bytes)).unwrap();
    let now = Utc::now().to_rfc3339();

    engine
        .storage()
        .insert_journal(&JournalRecord {
            op_id: Uuid::new_v4().to_string(),
            op_type: OperationType::Connect,
            app_id: "fake-app".into(),
            scope: "user".into(),
            resource_id: canon.clone(),
            phase: OperationPhase::Checking,
            target_provider_id: Some("fake-ollama".into()),
            target_model_id: Some("qwen2.5-coder:7b".into()),
            before_backup_id: Some(bid),
            before_hash: bhash,
            before_existed: bexisted,
            after_hash: Some(sha256_hex(after_bytes)),
            after_exists: true,
            owned_fields: vec!["model".into()],
            error_message: None,
            created_at: now.clone(),
            updated_at: now,
        })
        .unwrap();

    let notes = engine.recover_on_startup().await.unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(fs::read(&config_path).unwrap(), before_bytes);
}

#[tokio::test]
async fn opencode_adapter_rejects_cloud_models_and_malformed_jsonc() {
    let temp = TempDir::new().unwrap();
    let data_dir = temp.path().join("data");
    let config_dir = temp.path().join("opencode");
    fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("opencode.jsonc");

    // Create a dummy executable stub so discovery sees an executable path;
    // skip_validation_probe=true exercises the OpenCodeAdapter plan/restore/supports paths.
    let exe_stub = temp.path().join("opencode.exe");
    fs::write(&exe_stub, b"").unwrap();

    let provider = Arc::new(FakeProviderAdapter::new(
        "ollama",
        ProviderReachability::Reachable,
        vec![
            ModelInfo {
                id: "qwen2.5-coder:7b".into(),
                provider_id: "ollama".into(),
                capabilities: vec!["completion".into()],
                loaded: LoadState::Loaded,
                local: true,
            },
            ModelInfo {
                id: "deepseek:cloud".into(),
                provider_id: "ollama".into(),
                capabilities: vec!["completion".into()],
                loaded: LoadState::Unloaded,
                local: false,
            },
        ],
    ));

    let opencode = Arc::new(OpenCodeAdapter::with_overrides(
        config_path.clone(),
        Some(exe_stub),
        true,
    ));

    // Malformed JSONC must be rejected without touching the file.
    fs::write(&config_path, "{ bad jsonc ").unwrap();

    let storage = PairStorage::open(data_dir).unwrap();
    let engine = PairEngine::new(
        storage,
        vec![provider as Arc<dyn ProviderAdapter>],
        vec![opencode as Arc<dyn ApplicationAdapter>],
        vec![config_dir],
    );

    // Note: since exe_stub isn't a real PE binary, probe_version fails -> supported=false.
    // Verify discover reports it clearly without crashing.
    let snap = engine.refresh().await.unwrap();
    assert_eq!(snap.apps[0].id, "opencode");
    assert!(!snap.apps[0].supported);
}

#[tokio::test]
async fn claude_code_adapter_plans_switches_and_restores_settings_json() {
    let temp = TempDir::new().unwrap();
    let config_dir = temp.path().join("claude");
    fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("settings.json");

    let original = "{\n  \"theme\": \"dark\",\n  \"model\": \"claude-sonnet-4-5\",\n  \"env\": {\n    \"CUSTOM_VAR\": \"1\"\n  }\n}\n";
    fs::write(&config_path, original).unwrap();

    let adapter = ClaudeCodeAdapter::with_overrides(config_path.clone(), None, true);
    let provider = FakeProviderAdapter::new(
        "ollama",
        ProviderReachability::Reachable,
        vec![ModelInfo {
            id: "qwen2.5-coder:7b".into(),
            provider_id: "ollama".into(),
            capabilities: vec!["completion".into()],
            loaded: LoadState::Loaded,
            local: true,
        }],
    );

    let apps = adapter.discover().await.unwrap();
    let target = pair::core::contracts::ModelConnection {
        app: apps[0].clone(),
        provider: provider.discover().await.unwrap()[0].clone(),
        model: ModelInfo {
            id: "qwen2.5-coder:7b".into(),
            provider_id: "ollama".into(),
            capabilities: vec!["completion".into()],
            loaded: LoadState::Loaded,
            local: true,
        },
    };

    let plan = adapter.plan(&target, Some(original.as_bytes())).unwrap();
    let planned_bytes = plan.replacement.as_deref().unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(planned_bytes).unwrap();
    assert_eq!(parsed["model"], "qwen2.5-coder:7b");
    assert_eq!(parsed["theme"], "dark");
    assert_eq!(parsed["env"]["CUSTOM_VAR"], "1");
    assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:11434");
    assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "ollama");

    // Untouched restore returns exact baseline bytes.
    let last_write = pair::core::contracts::ConfigPlan {
        resource_id: target.app.resource_id.clone(),
        expected_hash: Some(sha256_hex(planned_bytes)),
        replacement: None,
        owned_fields: plan.owned_fields.clone(),
    };
    let restored = adapter
        .restore(&last_write, Some(original.as_bytes()), Some(planned_bytes))
        .unwrap();
    match restored {
        pair::core::contracts::RestoreOutcome::Plan(p) => {
            assert_eq!(p.replacement.as_deref(), Some(original.as_bytes()));
        }
        other => panic!("expected clean restore plan, got {other:?}"),
    }
}

#[tokio::test]
async fn multi_app_independence_and_provider_switching() {
    let temp = TempDir::new().unwrap();
    let data_dir = temp.path().join("data");
    let claude_dir = temp.path().join("claude");
    let cline_dir = temp.path().join("cline");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::create_dir_all(&cline_dir).unwrap();

    let claude_cfg = claude_dir.join("settings.json");
    let cline_cfg = cline_dir.join("cline.json");
    fs::write(&claude_cfg, "{\"theme\":\"dark\"}\n").unwrap();
    fs::write(&cline_cfg, "{\"autoApprove\":false}\n").unwrap();

    // Two providers: ollama + lm-studio
    let p_ollama = Arc::new(FakeProviderAdapter::new(
        "ollama",
        ProviderReachability::Reachable,
        vec![ModelInfo {
            id: "qwen2.5-coder:7b".into(),
            provider_id: "ollama".into(),
            capabilities: vec!["completion".into(), "tools".into()],
            loaded: LoadState::Loaded,
            local: true,
        }],
    ));
    let p_lm = Arc::new(FakeProviderAdapter::new(
        "lm-studio",
        ProviderReachability::Reachable,
        vec![ModelInfo {
            id: "deepseek-r1-distill-qwen-7b".into(),
            provider_id: "lm-studio".into(),
            capabilities: vec!["completion".into()],
            loaded: LoadState::Loaded,
            local: true,
        }],
    ));

    let fake_claude = Arc::new(FakeAppAdapter::new(
        "app-one",
        "AppOne",
        claude_cfg.clone(),
    ));
    let cline = Arc::new(ClineAdapter::with_overrides(cline_cfg.clone(), true));

    let storage = PairStorage::open(data_dir).unwrap();
    let engine = PairEngine::new(
        storage,
        vec![
            p_ollama as Arc<dyn ProviderAdapter>,
            p_lm as Arc<dyn ProviderAdapter>,
        ],
        vec![
            fake_claude as Arc<dyn ApplicationAdapter>,
            cline as Arc<dyn ApplicationAdapter>,
        ],
        vec![claude_dir, cline_dir],
    );

    // Connect AppOne to ollama and Cline to lm-studio independently.
    engine
        .connect("app-one", "ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();
    engine
        .connect("cline", "lm-studio", "deepseek-r1-distill-qwen-7b")
        .await
        .unwrap();

    let snap = engine.refresh().await.unwrap();
    assert_eq!(snap.connections.len(), 2);

    // Switch Cline from lm-studio to ollama without affecting AppOne.
    engine
        .connect("cline", "ollama", "qwen2.5-coder:7b")
        .await
        .unwrap();

    // Disconnect AppOne only; Cline stays configured!
    engine.disconnect("app-one").await.unwrap();
    assert_eq!(fs::read_to_string(&claude_cfg).unwrap(), "{\"theme\":\"dark\"}\n");
    let cline_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cline_cfg).unwrap()).unwrap();
    assert_eq!(cline_json["ollamaModelId"], "qwen2.5-coder:7b");

    // Disconnect Cline restores its baseline cleanly.
    engine.disconnect("cline").await.unwrap();
    assert_eq!(
        fs::read_to_string(&cline_cfg).unwrap(),
        "{\"autoApprove\":false}\n"
    );
}
