use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors returned by the PAIR core engine, adapters, and infrastructure.
#[derive(Debug, Error)]
pub enum PairError {
    #[error("application '{0}' not found")]
    AppNotFound(String),

    #[error("provider '{0}' not found")]
    ProviderNotFound(String),

    #[error("model '{model_id}' not found on provider '{provider_id}'")]
    ModelNotFound {
        provider_id: String,
        model_id: String,
    },

    #[error("application '{app_id}' does not support {provider_id}/{model_id}")]
    UnsupportedTarget {
        app_id: String,
        provider_id: String,
        model_id: String,
    },

    #[error("resource '{resource_id}' is in conflict: {reason}")]
    Conflict {
        resource_id: String,
        reason: String,
    },

    #[error("resource '{resource_id}' failed precondition: {reason}")]
    PreconditionFailed {
        resource_id: String,
        reason: String,
    },

    #[error("validation failed: {0}")]
    ValidationFailed(String),

    #[error("JSONC config error: {0}")]
    Jsonc(String),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("provider HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("{0}")]
    Other(String),
}

pub type PairResult<T> = Result<T, PairError>;

/// Independent health and observation enums tracked per resource/provider/model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderReachability {
    Reachable,
    Offline,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPresence {
    Installed,
    Unavailable,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadState {
    Loaded,
    Unloaded,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigDrift {
    Matches,
    Drifted,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceStatus {
    Verified,
    Unverified,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub scope: String,
    pub resource_id: String,
    pub config_path: String,
    pub executable_path: Option<String>,
    pub supported: bool,
    pub support_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub protocol: String,
    pub reachability: ProviderReachability,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub provider_id: String,
    pub capabilities: Vec<String>,
    pub loaded: LoadState,
    pub local: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConnection {
    pub app: AppInfo,
    pub provider: ProviderInfo,
    pub model: ModelInfo,
}

/// A planned configuration change for a single resource.
/// `replacement == None` means the target file should be deleted (absent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigPlan {
    pub resource_id: String,
    pub expected_hash: Option<String>,
    pub replacement: Option<Vec<u8>>,
    pub owned_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    Plan(ConfigPlan),
    Conflict { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ValidationResult {
    Verified {
        session_id: String,
        request_id: String,
        provider_id: String,
        model_id: String,
        scope: String,
        checked_at: String,
    },
    Unverified {
        reason: String,
    },
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipStatus {
    Disconnected,
    Configured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationType {
    Connect,
    Switch,
    Disconnect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationPhase {
    Prepared,
    Applied,
    Checking,
    Committed,
    Aborted,
    RollingBack,
    RolledBack,
    Conflict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionRecord {
    pub app_id: String,
    pub scope: String,
    pub resource_id: String,
    pub status: OwnershipStatus,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub baseline_backup_id: Option<String>,
    pub baseline_hash: Option<String>,
    pub baseline_existed: Option<bool>,
    pub last_after_hash: Option<String>,
    pub owned_fields: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalRecord {
    pub op_id: String,
    pub op_type: OperationType,
    pub app_id: String,
    pub scope: String,
    pub resource_id: String,
    pub phase: OperationPhase,
    pub target_provider_id: Option<String>,
    pub target_model_id: Option<String>,
    pub before_backup_id: Option<String>,
    pub before_hash: Option<String>,
    pub before_existed: bool,
    pub after_hash: Option<String>,
    pub after_exists: bool,
    pub owned_fields: Vec<String>,
    pub error_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationRecord {
    pub resource_id: String,
    pub provider_reachability: ProviderReachability,
    pub model_presence: ModelPresence,
    pub load_state: LoadState,
    pub config_drift: ConfigDrift,
    pub inference_status: InferenceStatus,
    pub last_error: Option<String>,
    pub last_verified_at: Option<String>,
    pub observed_at: String,
}

#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    fn id(&self) -> &str;
    async fn discover(&self) -> PairResult<Vec<ProviderInfo>>;
    async fn list_models(&self, provider: &ProviderInfo) -> PairResult<Vec<ModelInfo>>;
}

#[async_trait]
pub trait ApplicationAdapter: Send + Sync {
    fn id(&self) -> &str;
    async fn discover(&self) -> PairResult<Vec<AppInfo>>;
    fn supports(&self, target: &ModelConnection) -> bool;
    fn plan(&self, target: &ModelConnection, current: Option<&[u8]>) -> PairResult<ConfigPlan>;
    fn restore(
        &self,
        last_write: &ConfigPlan,
        baseline: Option<&[u8]>,
        current: Option<&[u8]>,
    ) -> PairResult<RestoreOutcome>;
    async fn validate(&self, target: &ModelConnection) -> PairResult<ValidationResult>;
}
