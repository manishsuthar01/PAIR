import { invoke } from "@tauri-apps/api/core";
import type { ConflictResolution, EngineSnapshot, OperationSummary } from "./types";

export async function refreshState(): Promise<EngineSnapshot> {
  return invoke<EngineSnapshot>("refresh_state");
}

export async function connectModel(
  appId: string,
  providerId: string,
  modelId: string
): Promise<OperationSummary> {
  return invoke<OperationSummary>("connect_model", {
    appId,
    providerId,
    modelId,
  });
}

export async function disconnectApp(appId: string): Promise<OperationSummary> {
  return invoke<OperationSummary>("disconnect_app", { appId });
}

export async function resolveConflict(
  resourceId: string,
  resolution: ConflictResolution
): Promise<void> {
  return invoke<void>("resolve_conflict", { resourceId, resolution });
}
