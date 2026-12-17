use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use uuid::Uuid;

use crate::core::contracts::{
    AppInfo, ApplicationAdapter, ConfigPlan, LoadState, ModelConnection, ModelInfo, PairError,
    PairResult, ProviderAdapter, ProviderInfo, ProviderReachability, RestoreOutcome,
    ValidationResult,
};
use crate::infra::fs_atomic::hash_optional;
use crate::infra::jsonc::{parse_jsonc_object, patch_top_level_string_field};

/// Configurable fake provider adapter for Milestone 2 & 3 headless contract tests.
pub struct FakeProviderAdapter {
    pub id: String,
    pub state: Mutex<FakeProviderState>,
}

#[derive(Clone)]
pub struct FakeProviderState {
    pub reachability: ProviderReachability,
    pub models: Vec<ModelInfo>,
}

impl FakeProviderAdapter {
    pub fn new(id: &str, reachability: ProviderReachability, models: Vec<ModelInfo>) -> Self {
        Self {
            id: id.into(),
            state: Mutex::new(FakeProviderState {
                reachability,
                models,
            }),
        }
    }

    pub fn default_demo() -> Self {
        Self::new(
            "fake-ollama",
            ProviderReachability::Reachable,
            vec![
                ModelInfo {
                    id: "qwen2.5-coder:7b".into(),
                    provider_id: "fake-ollama".into(),
                    capabilities: vec!["completion".into(), "tools".into()],
                    loaded: LoadState::Loaded,
                    local: true,
                },
                ModelInfo {
                    id: "llama3.1:8b".into(),
                    provider_id: "fake-ollama".into(),
                    capabilities: vec!["completion".into()],
                    loaded: LoadState::Unloaded,
                    local: true,
                },
            ],
        )
    }

    pub fn set_reachability(&self, reachability: ProviderReachability) {
        self.state.lock().unwrap().reachability = reachability;
    }

    pub fn set_models(&self, models: Vec<ModelInfo>) {
        self.state.lock().unwrap().models = models;
    }
}

#[async_trait]
impl ProviderAdapter for FakeProviderAdapter {
    fn id(&self) -> &str {
        &self.id
    }

    async fn discover(&self) -> PairResult<Vec<ProviderInfo>> {
        let st = self.state.lock().unwrap();
        Ok(vec![ProviderInfo {
            id: self.id.clone(),
            name: format!("Fake ({})", self.id),
            endpoint: "http://127.0.0.1:11434".into(),
            protocol: "ollama".into(),
            reachability: st.reachability,
        }])
    }

    async fn list_models(&self, _provider: &ProviderInfo) -> PairResult<Vec<ModelInfo>> {
        let st = self.state.lock().unwrap();
        if st.reachability != ProviderReachability::Reachable {
            return Err(PairError::Other("fake provider is offline".into()));
        }
        Ok(st.models.clone())
    }
}

/// Configurable fake application adapter for headless engine, rollback, and conflict tests.
pub struct FakeAppAdapter {
    pub id: String,
    pub name: String,
    pub config_path: PathBuf,
    pub validation_mode: Arc<Mutex<FakeValidationMode>>,
}

#[derive(Clone, Debug)]
pub enum FakeValidationMode {
    AlwaysVerify,
    Fail(String),
    Unverified(String),
    WrongModel(String),
}

impl FakeAppAdapter {
    pub fn new(id: &str, name: &str, config_path: PathBuf) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            config_path,
            validation_mode: Arc::new(Mutex::new(FakeValidationMode::AlwaysVerify)),
        }
    }

    pub fn set_validation_mode(&self, mode: FakeValidationMode) {
        *self.validation_mode.lock().unwrap() = mode;
    }
}

#[async_trait]
impl ApplicationAdapter for FakeAppAdapter {
    fn id(&self) -> &str {
        &self.id
    }

    async fn discover(&self) -> PairResult<Vec<AppInfo>> {
        let path_str = self.config_path.to_string_lossy().to_string();
        Ok(vec![AppInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            version: "1.0.0-fake".into(),
            scope: "user".into(),
            resource_id: path_str.clone(),
            config_path: path_str,
            executable_path: Some("fake-app.exe".into()),
            supported: true,
            support_reason: None,
        }])
    }

    fn supports(&self, target: &ModelConnection) -> bool {
        target.model.local && target.provider.protocol == "ollama"
    }

    fn plan(&self, target: &ModelConnection, current: Option<&[u8]>) -> PairResult<ConfigPlan> {
        let qualified = format!("{}/{}", target.provider.id, target.model.id);
        let expected_hash = hash_optional(current);
        let updated = match current {
            None => format!("{{\n  \"model\": {}\n}}\n", serde_json::to_string(&qualified)?),
            Some(bytes) => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|e| PairError::Jsonc(format!("invalid UTF-8: {e}")))?;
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
                reason: "config file was deleted externally".into(),
            });
        };
        let curr_text = std::str::from_utf8(curr_bytes)
            .map_err(|e| PairError::Jsonc(format!("invalid UTF-8: {e}")))?;
        let curr_obj = parse_jsonc_object(curr_text)?;

        let baseline_model: Option<String> = match baseline {
            Some(b) => {
                let b_text = std::str::from_utf8(b)
                    .map_err(|e| PairError::Jsonc(format!("invalid UTF-8: {e}")))?;
                parse_jsonc_object(b_text)?
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            }
            None => None,
        };

        let current_model = curr_obj.get("model").and_then(|v| v.as_str());
        if !current_model.map(|m| m.contains('/')).unwrap_or(false) {
            return Ok(RestoreOutcome::Conflict {
                reason: "owned field 'model' was edited externally".into(),
            });
        }

        let merged = patch_top_level_string_field(curr_text, "model", baseline_model.as_deref())?;
        Ok(RestoreOutcome::Plan(ConfigPlan {
            resource_id: last_write.resource_id.clone(),
            expected_hash: current_hash,
            replacement: Some(merged.into_bytes()),
            owned_fields: last_write.owned_fields.clone(),
        }))
    }

    async fn validate(&self, target: &ModelConnection) -> PairResult<ValidationResult> {
        let mode = self.validation_mode.lock().unwrap().clone();
        Ok(match mode {
            FakeValidationMode::AlwaysVerify => ValidationResult::Verified {
                session_id: format!("fake-sess-{}", Uuid::new_v4()),
                request_id: format!("fake-req-{}", Uuid::new_v4()),
                provider_id: target.provider.id.clone(),
                model_id: target.model.id.clone(),
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            },
            FakeValidationMode::Fail(reason) => ValidationResult::Failed { reason },
            FakeValidationMode::Unverified(reason) => ValidationResult::Unverified { reason },
            FakeValidationMode::WrongModel(wrong) => ValidationResult::Verified {
                session_id: "fake-sess".into(),
                request_id: "fake-req".into(),
                provider_id: target.provider.id.clone(),
                model_id: wrong,
                scope: target.app.scope.clone(),
                checked_at: Utc::now().to_rfc3339(),
            },
        })
    }
}
