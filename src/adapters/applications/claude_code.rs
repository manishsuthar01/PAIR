use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use serde_json::{Map, Value};
use tokio::process::Command;
use uuid::Uuid;

use crate::core::contracts::{
    AppInfo, ApplicationAdapter, ConfigPlan, ModelConnection, PairError, PairResult, RestoreOutcome,
    ValidationResult,
};
use crate::infra::fs_atomic::hash_optional;

pub struct ClaudeCodeAdapter {
    config_override: Option<PathBuf>,
    executable_override: Option<PathBuf>,
    skip_validation_probe: bool,
}

impl ClaudeCodeAdapter {
    pub fn new() -> Self {
        let config_override = env::var("PAIR_CLAUDE_CONFIG").ok().map(PathBuf::from);
        Self {
            config_override,
            executable_override: None,
            skip_validation_probe: false,
        }
    }

    pub fn with_overrides(
        config_path: PathBuf,
        executable_path: Option<PathBuf>,
        skip_validation_probe: bool,
    ) -> Self {
        Self {
            config_override: Some(config_path),
            executable_override: executable_path,
            skip_validation_probe,
        }
    }

    pub fn default_config_path() -> PathBuf {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        home.join(".claude").join("settings.json")
    }

    fn resolve_config_path(&self) -> PathBuf {
        self.config_override
            .clone()
            .unwrap_or_else(Self::default_config_path)
    }

    fn find_executable(&self) -> Option<PathBuf> {
        if let Some(ref p) = self.executable_override {
            return p.exists().then(|| p.clone());
        }

        let mut candidates = Vec::new();
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local").join("bin").join("claude.exe"));
        }
        if let Ok(path_var) = env::var("PATH") {
            for dir in env::split_paths(&path_var) {
                candidates.push(dir.join("claude.exe"));
            }
        }
        candidates.into_iter().find(|p| p.is_file())
    }

    async fn probe_version(exe: &Path) -> Option<String> {
        let mut cmd = Command::new(exe);
        cmd.arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let out = tokio::time::timeout(Duration::from_secs(4), cmd.output())
            .await
            .ok()?
            .ok()?;

        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
        None
    }

    fn owned_fields() -> Vec<String> {
        vec![
            "model".into(),
            "env.ANTHROPIC_BASE_URL".into(),
            "env.ANTHROPIC_AUTH_TOKEN".into(),
        ]
    }
}

impl Default for ClaudeCodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_json_obj(bytes: &[u8]) -> PairResult<Map<String, Value>> {
    let val: Value = serde_json::from_slice(bytes)
        .map_err(|e| PairError::Jsonc(format!("invalid Claude settings.json: {e}")))?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(PairError::Jsonc(
            "Claude settings.json root must be a JSON object".into(),
        )),
    }
}

fn set_or_remove_env_key(env_obj: &mut Map<String, Value>, key: &str, val: Option<&str>) {
    match val {
        Some(v) => {
            env_obj.insert(key.into(), Value::String(v.into()));
        }
        None => {
            env_obj.remove(key);
        }
    }
}

#[async_trait]
impl ApplicationAdapter for ClaudeCodeAdapter {
    fn id(&self) -> &str {
        "claude-code"
    }

    async fn discover(&self) -> PairResult<Vec<AppInfo>> {
        let config_path = self.resolve_config_path();
        let config_str = config_path.to_string_lossy().to_string();
        let exe = self.find_executable();

        let (version, supported, support_reason) = match &exe {
            Some(path) => match Self::probe_version(path).await {
                Some(ver) => (ver, true, None),
                None => (
                    "unknown".into(),
                    false,
                    Some("Claude Code executable did not respond to --version".into()),
                ),
            },
            None => (
                "not installed".into(),
                false,
                Some("Claude Code executable (claude.exe) was not found".into()),
            ),
        };

        Ok(vec![AppInfo {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            version,
            scope: "user".into(),
            resource_id: config_str.clone(),
            config_path: config_str,
            executable_path: exe.map(|p| p.to_string_lossy().to_string()),
            supported,
            support_reason,
        }])
    }

    fn supports(&self, target: &ModelConnection) -> bool {
        target.model.local && target.provider.protocol == "ollama"
    }

    fn plan(&self, target: &ModelConnection, current: Option<&[u8]>) -> PairResult<ConfigPlan> {
        let expected_hash = hash_optional(current);
        let mut root = match current {
            None => Map::new(),
            Some(bytes) => parse_json_obj(bytes)?,
        };

        root.insert("model".into(), Value::String(target.model.id.clone()));

        let env_entry = root
            .entry("env")
            .or_insert_with(|| Value::Object(Map::new()));
        let env_map = env_entry.as_object_mut().ok_or_else(|| {
            PairError::Jsonc("Claude settings.json 'env' field must be an object".into())
        })?;
        env_map.insert(
            "ANTHROPIC_BASE_URL".into(),
            Value::String(target.provider.endpoint.clone()),
        );
        env_map.insert("ANTHROPIC_AUTH_TOKEN".into(), Value::String("ollama".into()));

        let mut pretty = serde_json::to_string_pretty(&Value::Object(root))?;
        pretty.push('\n');

        Ok(ConfigPlan {
            resource_id: target.app.resource_id.clone(),
            expected_hash,
            replacement: Some(pretty.into_bytes()),
            owned_fields: Self::owned_fields(),
        })
    }

    fn restore(
        &self,
        last_write: &ConfigPlan,
        baseline: Option<&[u8]>,
        current: Option<&[u8]>,
    ) -> PairResult<RestoreOutcome> {
        let current_hash = hash_optional(current);
        if current_hash == last_write.expected_hash {
            return Ok(RestoreOutcome::Plan(ConfigPlan {
                resource_id: last_write.resource_id.clone(),
                expected_hash: current_hash,
                replacement: baseline.map(|b| b.to_vec()),
                owned_fields: last_write.owned_fields.clone(),
            }));
        }

        let Some(curr_bytes) = current else {
            return Ok(RestoreOutcome::Conflict {
                reason: "Claude settings.json was deleted externally after PAIR connected".into(),
            });
        };

        let mut curr_root = match parse_json_obj(curr_bytes) {
            Ok(m) => m,
            Err(e) => {
                return Ok(RestoreOutcome::Conflict {
                    reason: format!("Claude settings.json is malformed: {e}"),
                });
            }
        };

        // Check if owned auth token / base URL still point to PAIR's Ollama setup.
        let curr_token = curr_root
            .get("env")
            .and_then(|e| e.as_object())
            .and_then(|e| e.get("ANTHROPIC_AUTH_TOKEN"))
            .and_then(|v| v.as_str());
        if curr_token != Some("ollama") {
            return Ok(RestoreOutcome::Conflict {
                reason: "owned Claude Code env settings were modified externally".into(),
            });
        }

        // Unrelated fields changed: merge only owned fields back from baseline.
        let base_root = match baseline {
            Some(b) => parse_json_obj(b)?,
            None => Map::new(),
        };

        match base_root.get("model") {
            Some(v) => {
                curr_root.insert("model".into(), v.clone());
            }
            None => {
                curr_root.remove("model");
            }
        }

        let base_env = base_root.get("env").and_then(|v| v.as_object());
        let base_url = base_env
            .and_then(|e| e.get("ANTHROPIC_BASE_URL"))
            .and_then(|v| v.as_str());
        let base_tok = base_env
            .and_then(|e| e.get("ANTHROPIC_AUTH_TOKEN"))
            .and_then(|v| v.as_str());

        if let Some(curr_env) = curr_root.get_mut("env").and_then(|v| v.as_object_mut()) {
            set_or_remove_env_key(curr_env, "ANTHROPIC_BASE_URL", base_url);
            set_or_remove_env_key(curr_env, "ANTHROPIC_AUTH_TOKEN", base_tok);
            if curr_env.is_empty() && base_root.get("env").is_none() {
                curr_root.remove("env");
            }
        }

        let mut pretty = serde_json::to_string_pretty(&Value::Object(curr_root))?;
        pretty.push('\n');

        Ok(RestoreOutcome::Plan(ConfigPlan {
            resource_id: last_write.resource_id.clone(),
            expected_hash: current_hash,
            replacement: Some(pretty.into_bytes()),
            owned_fields: last_write.owned_fields.clone(),
        }))
    }

    async fn validate(&self, target: &ModelConnection) -> PairResult<ValidationResult> {
        if self.skip_validation_probe {
            return Ok(ValidationResult::Verified {
                session_id: format!("claude-test-{}", Uuid::new_v4()),
                request_id: format!("req-{}", Uuid::new_v4()),
                provider_id: target.provider.id.clone(),
                model_id: target.model.id.clone(),
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            });
        }

        let Some(ref exe_str) = target.app.executable_path else {
            return Ok(ValidationResult::Unverified {
                reason: "Claude Code executable not found; cannot run isolated probe".into(),
            });
        };

        let scratch = tempfile::tempdir()?;
        let marker = format!("PAIR_OK_{}", Uuid::new_v4().simple());

        let mut cmd = Command::new(exe_str);
        cmd.arg("-p")
            .arg("--output-format")
            .arg("json")
            .arg("--no-session-persistence")
            .arg("--strict-mcp-config")
            .arg("--tools")
            .arg("")
            .arg("--setting-sources")
            .arg("user")
            .arg("--settings")
            .arg(&target.app.config_path)
            .arg(format!("Reply with exactly {marker}"))
            .current_dir(scratch.path())
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let out = match tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                return Ok(ValidationResult::Failed {
                    reason: format!("failed to spawn Claude Code: {e}"),
                });
            }
            Err(_) => {
                return Ok(ValidationResult::Unverified {
                    reason: "Claude Code isolated probe timed out after 30s".into(),
                });
            }
        };

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);

        if !out.status.success() {
            return Ok(ValidationResult::Failed {
                reason: format!(
                    "Claude Code exited with {}: {} {}",
                    out.status,
                    stderr.trim(),
                    stdout.trim()
                ),
            });
        }

        if stdout.contains(&marker) {
            Ok(ValidationResult::Verified {
                session_id: format!("claude-{}", Uuid::new_v4()),
                request_id: marker,
                provider_id: target.provider.id.clone(),
                model_id: target.model.id.clone(),
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            })
        } else {
            Ok(ValidationResult::Unverified {
                reason: "Claude Code did not return the expected correlation marker".into(),
            })
        }
    }
}
