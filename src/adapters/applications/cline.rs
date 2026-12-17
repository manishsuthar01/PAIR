use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::core::contracts::{
    AppInfo, ApplicationAdapter, ConfigPlan, ModelConnection, PairError, PairResult, RestoreOutcome,
    ValidationResult,
};
use crate::infra::fs_atomic::hash_optional;

/// Adapter for the Cline VS Code extension (`saoudrizwan.claude-dev`).
/// Manages provider/model settings in Cline's JSON configuration file.
pub struct ClineAdapter {
    config_override: Option<PathBuf>,
    skip_validation_probe: bool,
}

impl ClineAdapter {
    pub fn new() -> Self {
        let config_override = env::var("PAIR_CLINE_CONFIG").ok().map(PathBuf::from);
        Self {
            config_override,
            skip_validation_probe: false,
        }
    }

    pub fn with_overrides(config_path: PathBuf, skip_validation_probe: bool) -> Self {
        Self {
            config_override: Some(config_path),
            skip_validation_probe,
        }
    }

    pub fn default_config_path() -> PathBuf {
        let appdata = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        appdata
            .join("Code")
            .join("User")
            .join("globalStorage")
            .join("saoudrizwan.claude-dev")
            .join("settings")
            .join("cline_pair_config.json")
    }

    fn resolve_config_path(&self) -> PathBuf {
        self.config_override
            .clone()
            .unwrap_or_else(Self::default_config_path)
    }

    fn detect_extension_version(&self) -> Option<String> {
        let home = dirs::home_dir()?;
        let ext_dir = home.join(".vscode").join("extensions");
        let entries = fs::read_dir(ext_dir).ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(ver) = name.strip_prefix("saoudrizwan.claude-dev-") {
                return Some(ver.to_string());
            }
        }
        None
    }

    fn owned_fields() -> Vec<String> {
        vec![
            "apiProvider".into(),
            "ollamaBaseUrl".into(),
            "ollamaModelId".into(),
            "openAiBaseUrl".into(),
            "openAiModelId".into(),
        ]
    }
}

impl Default for ClineAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_json_obj(bytes: &[u8]) -> PairResult<Map<String, Value>> {
    let val: Value = serde_json::from_slice(bytes)
        .map_err(|e| PairError::Jsonc(format!("invalid Cline settings JSON: {e}")))?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(PairError::Jsonc("Cline config root must be a JSON object".into())),
    }
}

#[async_trait]
impl ApplicationAdapter for ClineAdapter {
    fn id(&self) -> &str {
        "cline"
    }

    async fn discover(&self) -> PairResult<Vec<AppInfo>> {
        let config_path = self.resolve_config_path();
        let config_str = config_path.to_string_lossy().to_string();

        let (version, supported, support_reason) = if self.config_override.is_some() {
            ("override".into(), true, None)
        } else if let Some(ver) = self.detect_extension_version() {
            (ver, true, None)
        } else {
            (
                "not installed".into(),
                false,
                Some("Cline VS Code extension (saoudrizwan.claude-dev) was not found".into()),
            )
        };

        Ok(vec![AppInfo {
            id: "cline".into(),
            name: "Cline (VS Code)".into(),
            version,
            scope: "user".into(),
            resource_id: config_str.clone(),
            config_path: config_str,
            executable_path: None,
            supported,
            support_reason,
        }])
    }

    fn supports(&self, target: &ModelConnection) -> bool {
        target.model.local
            && (target.provider.protocol == "ollama"
                || target.provider.protocol == "openai-compatible")
    }

    fn plan(&self, target: &ModelConnection, current: Option<&[u8]>) -> PairResult<ConfigPlan> {
        let expected_hash = hash_optional(current);
        let mut root = match current {
            None => Map::new(),
            Some(bytes) => parse_json_obj(bytes)?,
        };

        if target.provider.protocol == "ollama" {
            root.insert("apiProvider".into(), Value::String("ollama".into()));
            root.insert(
                "ollamaBaseUrl".into(),
                Value::String(target.provider.endpoint.clone()),
            );
            root.insert("ollamaModelId".into(), Value::String(target.model.id.clone()));
            root.remove("openAiBaseUrl");
            root.remove("openAiModelId");
        } else {
            root.insert("apiProvider".into(), Value::String("openai".into()));
            root.insert(
                "openAiBaseUrl".into(),
                Value::String(format!("{}/v1", target.provider.endpoint.trim_end_matches('/'))),
            );
            root.insert("openAiModelId".into(), Value::String(target.model.id.clone()));
            root.remove("ollamaBaseUrl");
            root.remove("ollamaModelId");
        }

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
                reason: "Cline config file was deleted externally".into(),
            });
        };

        let mut curr_root = match parse_json_obj(curr_bytes) {
            Ok(m) => m,
            Err(e) => {
                return Ok(RestoreOutcome::Conflict {
                    reason: format!("Cline config became malformed: {e}"),
                });
            }
        };

        let api_provider = curr_root.get("apiProvider").and_then(|v| v.as_str());
        if !matches!(api_provider, Some("ollama") | Some("openai")) {
            return Ok(RestoreOutcome::Conflict {
                reason: "owned field 'apiProvider' was modified externally".into(),
            });
        }

        let base_root = match baseline {
            Some(b) => parse_json_obj(b)?,
            None => Map::new(),
        };

        for field in Self::owned_fields() {
            match base_root.get(&field) {
                Some(v) => {
                    curr_root.insert(field, v.clone());
                }
                None => {
                    curr_root.remove(&field);
                }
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
                session_id: format!("cline-test-{}", Uuid::new_v4()),
                request_id: format!("req-{}", Uuid::new_v4()),
                provider_id: target.provider.id.clone(),
                model_id: target.model.id.clone(),
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            });
        }

        // Probe the provider endpoint directly to verify model reachability;
        // Cline runs inside VS Code UI and cannot be driven headless cleanly without an extension host.
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()?;
        let probe_url = if target.provider.protocol == "ollama" {
            format!("{}/api/tags", target.provider.endpoint)
        } else {
            format!("{}/v1/models", target.provider.endpoint)
        };
        match client.get(&probe_url).send().await {
            Ok(resp) if resp.status().is_success() => Ok(ValidationResult::Unverified {
                reason: "Provider endpoint is reachable and Cline config was written, but Cline requires an interactive VS Code session to verify inference end-to-end.".into(),
            }),
            Ok(resp) => Ok(ValidationResult::Failed {
                reason: format!("Provider endpoint returned HTTP {}", resp.status()),
            }),
            Err(e) => Ok(ValidationResult::Failed {
                reason: format!("Provider endpoint unreachable: {e}"),
            }),
        }
    }
}
