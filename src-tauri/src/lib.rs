use std::sync::Arc;

use pair::adapters::applications::claude_code::ClaudeCodeAdapter;
use pair::adapters::applications::cline::ClineAdapter;
use pair::adapters::applications::opencode::OpenCodeAdapter;
use pair::adapters::fakes::{FakeAppAdapter, FakeProviderAdapter};
use pair::adapters::providers::lm_studio::LmStudioAdapter;
use pair::adapters::providers::ollama::OllamaAdapter;
use pair::core::contracts::{ApplicationAdapter, ProviderAdapter};
use pair::core::engine::{ConflictResolution, EngineSnapshot, OperationSummary, PairEngine};
use pair::infra::storage::PairStorage;
use tauri::{Manager, State};

struct AppState {
    engine: Arc<PairEngine>,
}

fn build_engine() -> Result<PairEngine, String> {
    let data_dir = PairStorage::default_data_dir();
    let storage = PairStorage::open(data_dir.clone()).map_err(|e| e.to_string())?;

    let mut providers: Vec<Arc<dyn ProviderAdapter>> = vec![
        Arc::new(OllamaAdapter::new(None)),
        Arc::new(LmStudioAdapter::new(None)),
    ];
    let mut apps: Vec<Arc<dyn ApplicationAdapter>> = vec![
        Arc::new(OpenCodeAdapter::new()),
        Arc::new(ClaudeCodeAdapter::new()),
        Arc::new(ClineAdapter::new()),
    ];

    let mut allowed_roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        allowed_roots.push(home.join(".config"));
        allowed_roots.push(home.join(".claude"));
    }
    if let Some(cfg) = dirs::config_dir() {
        allowed_roots.push(cfg.join("Code"));
    }
    for env_key in ["PAIR_CLAUDE_CONFIG", "PAIR_CLINE_CONFIG"] {
        if let Ok(custom) = std::env::var(env_key) {
            if let Some(parent) = std::path::Path::new(&custom).parent() {
                allowed_roots.push(parent.to_path_buf());
            }
        }
    }

    // Optional sandbox/demo adapters when launched with PAIR_DEMO=1
    if std::env::var("PAIR_DEMO").as_deref() == Ok("1") {
        let demo_dir = data_dir.join("demo");
        let _ = std::fs::create_dir_all(&demo_dir);
        providers.push(Arc::new(FakeProviderAdapter::default_demo()));
        apps.push(Arc::new(FakeAppAdapter::new(
            "demo-opencode",
            "OpenCode (Demo)",
            demo_dir.join("opencode.jsonc"),
        )));
        allowed_roots.push(demo_dir);
    }

    Ok(PairEngine::new(storage, providers, apps, allowed_roots))
}

#[tauri::command]
async fn refresh_state(state: State<'_, AppState>) -> Result<EngineSnapshot, String> {
    state.engine.refresh().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn connect_model(
    state: State<'_, AppState>,
    app_id: String,
    provider_id: String,
    model_id: String,
) -> Result<OperationSummary, String> {
    state
        .engine
        .connect(&app_id, &provider_id, &model_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn disconnect_app(
    state: State<'_, AppState>,
    app_id: String,
) -> Result<OperationSummary, String> {
    state
        .engine
        .disconnect(&app_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn resolve_conflict(
    state: State<'_, AppState>,
    resource_id: String,
    resolution: ConflictResolution,
) -> Result<(), String> {
    state
        .engine
        .resolve_conflict(&resource_id, resolution)
        .await
        .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let engine = Arc::new(build_engine().expect("failed to initialize PAIR engine"));
    let recovery_engine = engine.clone();
    tauri::async_runtime::block_on(async move {
        let _ = recovery_engine.recover_on_startup().await;
    });

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .manage(AppState { engine })
        .invoke_handler(tauri::generate_handler![
            refresh_state,
            connect_model,
            disconnect_app,
            resolve_conflict
        ])
        .run(tauri::generate_context!())
        .expect("error while running PAIR desktop");
}
