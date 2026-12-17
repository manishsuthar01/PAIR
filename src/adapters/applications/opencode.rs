use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use tokio::process::Command;
use uuid::Uuid;

use crate::core::contracts::{
    AppInfo, ApplicationAdapter, ConfigPlan, ModelConnection, PairError, PairResult, RestoreOutcome,
    ValidationResult,
};
use crate::infra::fs_atomic::hash_optional;
use crate::infra::jsonc::{parse_jsonc_object, patch_top_level_string_field};

pub struct OpenCodeAdapter {
    config_override: Option<PathBuf>,
    executable_override: Option<PathBuf>,
    skip_validation_probe: bool,
}

impl OpenCodeAdapter {
    pub fn new() -> Self {
        Self {
            config_override: None,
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
        let base = home.join(".config").join("opencode");
        let jsonc = base.join("opencode.jsonc");
        if jsonc.exists() {
            jsonc
        } else {
            base.join("opencode.json")
        }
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
            candidates.push(home.join(".opencode").join("bin").join("opencode.exe"));
        }
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join("Programs").join("opencode").join("opencode.exe"));
        }
        if let Ok(path_var) = env::var("PATH") {
            for dir in env::split_paths(&path_var) {
                candidates.push(dir.join("opencode.exe"));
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

        let out = tokio::time::timeout(Duration::from_secs(3), cmd.output())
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

    fn qualified_model(target: &ModelConnection) -> String {
        format!("{}/{}", target.provider.id, target.model.id)
    }
}

impl Default for OpenCodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ApplicationAdapter for OpenCodeAdapter {
    fn id(&self) -> &str {
        "opencode"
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
                    Some("OpenCode executable did not respond to --version".into()),
                ),
            },
            None => (
                "not installed".into(),
                false,
                Some("OpenCode native executable (opencode.exe) was not found on this machine".into()),
            ),
        };

        Ok(vec![AppInfo {
            id: "opencode".into(),
            name: "OpenCode".into(),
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
        target.model.local
            && (target.provider.protocol == "ollama"
                || target.provider.protocol == "openai-compatible"
                || target.provider.id == "ollama")
    }

    fn plan(&self, target: &ModelConnection, current: Option<&[u8]>) -> PairResult<ConfigPlan> {
        let qualified = Self::qualified_model(target);
        let expected_hash = hash_optional(current);

        let updated = match current {
            None => format!("{{\n  \"model\": {}\n}}\n", serde_json::to_string(&qualified)?),
            Some(bytes) => {
                let text = std::str::from_utf8(bytes).map_err(|e| {
                    PairError::Jsonc(format!("config file is not valid UTF-8: {e}"))
                })?;
                patch_top_level_string_field(text, "model", Some(&qualified))?
            }
        };

        Ok(ConfigPlan {
            resource_id: target.app.resource_id.clone(),
            expected_hash,
            replacement: Some(updated.into_bytes()),
            owned_fields: vec!["model".into()],
        })
    }

    fn restore(
        &self,
        last_write: &ConfigPlan,
        baseline: Option<&[u8]>,
        current: Option<&[u8]>,
    ) -> PairResult<RestoreOutcome> {
        let current_hash = hash_optional(current);

        // If untouched since PAIR's last write, restore exact baseline bytes (or delete if absent).
        if current_hash == last_write.expected_hash {
            return Ok(RestoreOutcome::Plan(ConfigPlan {
                resource_id: last_write.resource_id.clone(),
                expected_hash: current_hash,
                replacement: baseline.map(|b| b.to_vec()),
                owned_fields: last_write.owned_fields.clone(),
            }));
        }

        // File was modified externally after PAIR's write.
        let Some(curr_bytes) = current else {
            return Ok(RestoreOutcome::Conflict {
                reason: "config file was deleted externally after PAIR connected".into(),
            });
        };

        let curr_text = match std::str::from_utf8(curr_bytes) {
            Ok(t) => t,
            Err(_) => {
                return Ok(RestoreOutcome::Conflict {
                    reason: "config file is no longer valid UTF-8".into(),
                });
            }
        };

        let curr_obj = match parse_jsonc_object(curr_text) {
            Ok(v) => v,
            Err(e) => {
                return Ok(RestoreOutcome::Conflict {
                    reason: format!("config file became malformed JSONC: {e}"),
                });
            }
        };

        let baseline_model: Option<String> = match baseline {
            Some(b_bytes) => {
                let b_text = std::str::from_utf8(b_bytes).map_err(|e| {
                    PairError::Jsonc(format!("baseline backup is not valid UTF-8: {e}"))
                })?;
                let b_obj = parse_jsonc_object(b_text)?;
                b_obj
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            }
            None => None,
        };

        let current_model = curr_obj.get("model").and_then(|v| v.as_str());
        // If current's "model" was changed away from the ollama/* value PAIR manages,
        // surface a conflict so user edits are never silently overwritten.
        let still_pair_owned = current_model
            .map(|m| m.starts_with("ollama/"))
            .unwrap_or(false);

        if !still_pair_owned {
            return Ok(RestoreOutcome::Conflict {
                reason: "owned field 'model' was modified externally; choose whether to keep your edit or restore the baseline".into(),
            });
        }

        // Unrelated fields changed, but owned field 'model' was untouched: merge only 'model' back.
        let merged = patch_top_level_string_field(curr_text, "model", baseline_model.as_deref())?;
        Ok(RestoreOutcome::Plan(ConfigPlan {
            resource_id: last_write.resource_id.clone(),
            expected_hash: current_hash,
            replacement: Some(merged.into_bytes()),
            owned_fields: last_write.owned_fields.clone(),
        }))
    }

    async fn validate(&self, target: &ModelConnection) -> PairResult<ValidationResult> {
        if self.skip_validation_probe {
            return Ok(ValidationResult::Verified {
                session_id: format!("opencode-test-{}", Uuid::new_v4()),
                request_id: format!("req-{}", Uuid::new_v4()),
                provider_id: target.provider.id.clone(),
                model_id: target.model.id.clone(),
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            });
        }

        let Some(ref exe_str) = target.app.executable_path else {
            return Ok(ValidationResult::Unverified {
                reason: "OpenCode executable not found; cannot run isolated session probe".into(),
            });
        };

        let exe = Path::new(exe_str);
        let scratch = tempfile::tempdir()?;
        let marker = format!("PAIR_CHECK_{}", Uuid::new_v4().simple());

        // Run in an isolated scratch directory with config pinned to the tested file
        // and external cloud keys cleared.
        let mut cmd = Command::new(exe);
        cmd.arg("run")
            .arg("--format")
            .arg("json")
            .arg(format!("Reply with exactly {marker}"))
            .current_dir(scratch.path())
            .env("OPENCODE_CONFIG", &target.app.config_path)
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("GEMINI_API_KEY")
            .env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let out = match tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                return Ok(ValidationResult::Failed {
                    reason: format!("failed to spawn OpenCode: {e}"),
                });
            }
            Err(_) => {
                return Ok(ValidationResult::Unverified {
                    reason: "OpenCode isolated probe timed out after 30s".into(),
                });
            }
        };

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);

        if !out.status.success() {
            return Ok(ValidationResult::Failed {
                reason: format!("OpenCode exited with {}: {}", out.status, stderr.trim()),
            });
        }

        // Verify structured event / output mentions the target model or marker.
        if stdout.contains(&target.model.id) && stdout.contains(&marker) {
            Ok(ValidationResult::Verified {
                session_id: format!("opencode-{}", Uuid::new_v4()),
                request_id: marker,
                provider_id: target.provider.id.clone(),
                model_id: target.model.id.clone(),
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            })
        } else {
            Ok(ValidationResult::Unverified {
                reason: "OpenCode completed without attributable model + correlation marker evidence in JSON events".into(),
            })
        }
    }
}
