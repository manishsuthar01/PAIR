export type ProviderReachability = "reachable" | "offline" | "unknown";
export type ModelPresence = "installed" | "unavailable" | "unknown";
export type LoadState = "loaded" | "unloaded" | "unknown";
export type ConfigDrift = "matches" | "drifted" | "unknown";
export type InferenceStatus = "verified" | "unverified" | "failed";
export type OwnershipStatus = "disconnected" | "configured";
export type ConflictResolution = "keep_current_and_release" | "restore_baseline";

export interface AppInfo {
  id: string;
  name: string;
  version: string;
  scope: string;
  resource_id: string;
  config_path: string;
  executable_path: string | null;
  supported: boolean;
  support_reason: string | null;
}

export interface ProviderInfo {
  id: string;
  name: string;
  endpoint: string;
  protocol: string;
  reachability: ProviderReachability;
}

export interface ModelInfo {
  id: string;
  provider_id: string;
  capabilities: string[];
  loaded: LoadState;
  local: boolean;
}

export interface ConnectionRecord {
  app_id: string;
  scope: string;
  resource_id: string;
  status: OwnershipStatus;
  provider_id: string | null;
  model_id: string | null;
  baseline_backup_id: string | null;
  baseline_hash: string | null;
  baseline_existed: boolean | null;
  last_after_hash: string | null;
  owned_fields: string[];
  updated_at: string;
}

export interface ObservationRecord {
  resource_id: string;
  provider_reachability: ProviderReachability;
  model_presence: ModelPresence;
  load_state: LoadState;
  config_drift: ConfigDrift;
  inference_status: InferenceStatus;
  last_error: string | null;
  last_verified_at: string | null;
  observed_at: string;
}

export interface JournalRecord {
  op_id: string;
  op_type: "connect" | "switch" | "disconnect";
  app_id: string;
  scope: string;
  resource_id: string;
  phase: string;
  target_provider_id: string | null;
  target_model_id: string | null;
  error_message: string | null;
  created_at: string;
  updated_at: string;
}

export interface EngineSnapshot {
  apps: AppInfo[];
  providers: ProviderInfo[];
  models: ModelInfo[];
  connections: ConnectionRecord[];
  observations: ObservationRecord[];
  recent_journal: JournalRecord[];
}

export interface OperationSummary {
  op_id: string;
  op_type: "connect" | "switch" | "disconnect";
  app_id: string;
  resource_id: string;
  status: OwnershipStatus;
  message: string;
}
