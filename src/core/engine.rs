use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::core::contracts::{
    AppInfo, ApplicationAdapter, ConfigDrift, ConfigPlan, ConnectionRecord, InferenceStatus,
    JournalRecord, LoadState, ModelConnection, ModelInfo, ModelPresence, ObservationRecord,
    OperationPhase, OperationType, OwnershipStatus, PairError, PairResult, ProviderAdapter,
    ProviderInfo, ProviderReachability, RestoreOutcome, ValidationResult,
};
use crate::infra::fs_atomic::{atomic_apply, hash_optional, read_optional_file, verify_path_safety};
use crate::infra::storage::PairStorage;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub apps: Vec<AppInfo>,
    pub providers: Vec<ProviderInfo>,
    pub models: Vec<ModelInfo>,
    pub connections: Vec<ConnectionRecord>,
    pub observations: Vec<ObservationRecord>,
    pub recent_journal: Vec<JournalRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationSummary {
    pub op_id: String,
    pub op_type: OperationType,
    pub app_id: String,
    pub resource_id: String,
    pub status: OwnershipStatus,
    pub message: String,
    pub validation: Option<ValidationResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    KeepCurrentAndRelease,
    RestoreBaseline,
}

pub struct PairEngine {
    storage: PairStorage,
    providers: Vec<Arc<dyn ProviderAdapter>>,
    apps: Vec<Arc<dyn ApplicationAdapter>>,
    allowed_roots: Vec<PathBuf>,
    resource_locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl PairEngine {
    pub fn new(
        storage: PairStorage,
        providers: Vec<Arc<dyn ProviderAdapter>>,
        apps: Vec<Arc<dyn ApplicationAdapter>>,
        allowed_roots: Vec<PathBuf>,
    ) -> Self {
        Self {
            storage,
            providers,
            apps,
            allowed_roots,
            resource_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn storage(&self) -> &PairStorage {
        &self.storage
    }

    fn lock_for_resource(&self, resource_id: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self.resource_locks.lock().unwrap();
        map.entry(resource_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Resolves and canonicalizes a resource path, rejecting symlinks/junctions
    /// and paths outside `allowed_roots` (when configured).
    fn resolve_safe_path(&self, config_path: &str) -> PairResult<PathBuf> {
        verify_path_safety(Path::new(config_path), &self.allowed_roots)
    }

    /// Recovers any pending journal operations left by an interrupted run.
    pub async fn recover_on_startup(&self) -> PairResult<Vec<String>> {
        let pending = self.storage.list_pending_journal()?;
        let mut notes = Vec::new();

        for job in pending {
            let lock = self.lock_for_resource(&job.resource_id);
            let _guard = lock.lock().await;

            let path = Path::new(&job.resource_id);
            let actual_bytes = read_optional_file(path)?;
            let actual_existed = actual_bytes.is_some();
            let actual_hash = hash_optional(actual_bytes.as_deref());

            let matches_before =
                actual_existed == job.before_existed && actual_hash == job.before_hash;
            let matches_after =
                actual_existed == job.after_exists && actual_hash == job.after_hash;
            let now = now_iso();

            match job.phase {
                OperationPhase::Prepared => {
                    if matches_before {
                        self.storage.update_journal_phase(
                            &job.op_id,
                            OperationPhase::Aborted,
                            Some("aborted unapplied prepared operation on startup"),
                            &now,
                        )?;
                        if let Some(ref bid) = job.before_backup_id {
                            self.retire_if_not_baseline(&job.resource_id, bid)?;
                        }
                        notes.push(format!("Aborted prepared operation {}", job.op_id));
                    } else {
                        self.storage.update_journal_phase(
                            &job.op_id,
                            OperationPhase::Conflict,
                            Some("prepared operation found unexpected disk state on startup"),
                            &now,
                        )?;
                        notes.push(format!(
                            "Marked prepared operation {} as conflict",
                            job.op_id
                        ));
                    }
                }
                OperationPhase::Applied | OperationPhase::Checking | OperationPhase::RollingBack => {
                    if matches_before && matches_after {
                        // No-op write: resolve cleanly to RolledBack if we never committed.
                        self.storage.update_journal_phase(
                            &job.op_id,
                            OperationPhase::RolledBack,
                            Some("recovered matching before/after no-op state"),
                            &now,
                        )?;
                        notes.push(format!("Resolved no-op operation {}", job.op_id));
                    } else if matches_before {
                        self.storage.update_journal_phase(
                            &job.op_id,
                            OperationPhase::RolledBack,
                            Some("before-state already intact on startup"),
                            &now,
                        )?;
                        if let Some(ref bid) = job.before_backup_id {
                            self.retire_if_not_baseline(&job.resource_id, bid)?;
                        }
                        notes.push(format!(
                            "Verified rollback complete for operation {}",
                            job.op_id
                        ));
                    } else if matches_after {
                        self.storage.update_journal_phase(
                            &job.op_id,
                            OperationPhase::RollingBack,
                            Some("rolling back unverified applied operation on startup"),
                            &now,
                        )?;
                        if let Some(ref bid) = job.before_backup_id {
                            let before_bytes = self.storage.load_backup(bid)?;
                            let apply_res = atomic_apply(
                                path,
                                before_bytes.as_deref(),
                                job.after_hash.as_deref(),
                                !job.before_existed,
                            );
                            match apply_res {
                                Ok(()) => {
                                    self.storage.update_journal_phase(
                                        &job.op_id,
                                        OperationPhase::RolledBack,
                                        Some("rolled back interrupted operation on startup"),
                                        &now_iso(),
                                    )?;
                                    self.retire_if_not_baseline(&job.resource_id, bid)?;
                                    notes.push(format!("Rolled back operation {}", job.op_id));
                                }
                                Err(e) => {
                                    self.storage.update_journal_phase(
                                        &job.op_id,
                                        OperationPhase::Conflict,
                                        Some(&format!("startup rollback failed: {e}")),
                                        &now_iso(),
                                    )?;
                                    notes.push(format!(
                                        "Conflict during startup rollback of {}",
                                        job.op_id
                                    ));
                                }
                            }
                        } else {
                            self.storage.update_journal_phase(
                                &job.op_id,
                                OperationPhase::Conflict,
                                Some("missing before-backup for interrupted operation"),
                                &now,
                            )?;
                            notes.push(format!(
                                "Conflict: missing backup for operation {}",
                                job.op_id
                            ));
                        }
                    } else {
                        self.storage.update_journal_phase(
                            &job.op_id,
                            OperationPhase::Conflict,
                            Some("disk state matches neither before nor after snapshot"),
                            &now,
                        )?;
                        notes.push(format!(
                            "Conflict: ambiguous disk state for operation {}",
                            job.op_id
                        ));
                    }
                }
                _ => {}
            }
        }

        Ok(notes)
    }

    fn retire_if_not_baseline(&self, resource_id: &str, backup_id: &str) -> PairResult<()> {
        if let Some(conn) = self.storage.get_connection(resource_id)? {
            if conn.baseline_backup_id.as_deref() == Some(backup_id) {
                return Ok(());
            }
        }
        self.storage.delete_backup(backup_id)
    }

    /// Discovers providers, models, and applications without modifying any config files.
    pub async fn refresh(&self) -> PairResult<EngineSnapshot> {
        let mut providers = Vec::new();
        let mut models = Vec::new();

        for p_adapter in &self.providers {
            match p_adapter.discover().await {
                Ok(found) => {
                    for prov in found {
                        if prov.reachability == ProviderReachability::Reachable {
                            if let Ok(prov_models) = p_adapter.list_models(&prov).await {
                                models.extend(prov_models);
                            }
                        }
                        providers.push(prov);
                    }
                }
                Err(e) => {
                    tracing::warn!(adapter = p_adapter.id(), error = %e, "provider discovery failed");
                }
            }
        }

        let mut apps = Vec::new();
        for a_adapter in &self.apps {
            match a_adapter.discover().await {
                Ok(found) => apps.extend(found),
                Err(e) => {
                    tracing::warn!(adapter = a_adapter.id(), error = %e, "app discovery failed");
                }
            }
        }

        let connections = self.storage.list_connections()?;
        let existing_obs: HashMap<String, ObservationRecord> = self
            .storage
            .list_observations()?
            .into_iter()
            .map(|o| (o.resource_id.clone(), o))
            .collect();

        let now = now_iso();
        for conn in &connections {
            if conn.status != OwnershipStatus::Configured {
                continue;
            }
            let prev = existing_obs.get(&conn.resource_id);
            let prov_reach = conn
                .provider_id
                .as_deref()
                .and_then(|pid| providers.iter().find(|p| p.id == pid))
                .map(|p| p.reachability)
                .unwrap_or(ProviderReachability::Unknown);

            let (model_presence, load_state) = match (&conn.provider_id, &conn.model_id) {
                (Some(pid), Some(mid)) => {
                    if prov_reach != ProviderReachability::Reachable {
                        (ModelPresence::Unknown, LoadState::Unknown)
                    } else if let Some(m) = models
                        .iter()
                        .find(|m| &m.provider_id == pid && &m.id == mid)
                    {
                        (ModelPresence::Installed, m.loaded)
                    } else {
                        (ModelPresence::Unavailable, LoadState::Unknown)
                    }
                }
                _ => (ModelPresence::Unknown, LoadState::Unknown),
            };

            let disk_hash = read_optional_file(Path::new(&conn.resource_id))
                .ok()
                .and_then(|b| hash_optional(b.as_deref()));

            let config_drift = match (&conn.last_after_hash, &disk_hash) {
                (Some(expected), Some(actual)) if expected == actual => ConfigDrift::Matches,
                (Some(_), _) => ConfigDrift::Drifted,
                (None, None) => ConfigDrift::Matches,
                (None, Some(_)) => ConfigDrift::Drifted,
            };

            let inference_status = if config_drift == ConfigDrift::Drifted {
                InferenceStatus::Unverified
            } else {
                prev.map(|p| p.inference_status)
                    .unwrap_or(InferenceStatus::Unverified)
            };

            let obs = ObservationRecord {
                resource_id: conn.resource_id.clone(),
                provider_reachability: prov_reach,
                model_presence,
                load_state,
                config_drift,
                inference_status,
                last_error: if config_drift == ConfigDrift::Drifted {
                    Some("config modified externally since last PAIR write".into())
                } else {
                    prev.and_then(|p| p.last_error.clone())
                },
                last_verified_at: prev.and_then(|p| p.last_verified_at.clone()),
                observed_at: now.clone(),
            };
            self.storage.upsert_observation(&obs)?;
        }

        let observations = self.storage.list_observations()?;
        let recent_journal = self.storage.list_recent_journal(20)?;

        Ok(EngineSnapshot {
            apps,
            providers,
            models,
            connections,
            observations,
            recent_journal,
        })
    }

    /// Connects or switches an application to the given provider and model.
    pub async fn connect(
        &self,
        app_id: &str,
        provider_id: &str,
        model_id: &str,
    ) -> PairResult<OperationSummary> {
        let (app_adapter, app) = self.find_app(app_id).await?;
        if !app.supported {
            return Err(PairError::PreconditionFailed {
                resource_id: app.resource_id.clone(),
                reason: app
                    .support_reason
                    .unwrap_or_else(|| "application version or launcher is unsupported".into()),
            });
        }

        let safe_path = self.resolve_safe_path(&app.config_path)?;
        let resource_id = safe_path.to_string_lossy().to_string();
        let mut app = app;
        app.resource_id = resource_id.clone();

        let (provider, model) = self.find_provider_and_model(provider_id, model_id).await?;
        let target = ModelConnection {
            app: app.clone(),
            provider: provider.clone(),
            model: model.clone(),
        };

        if !app_adapter.supports(&target) {
            return Err(PairError::UnsupportedTarget {
                app_id: app.id,
                provider_id: provider.id,
                model_id: model.id,
            });
        }

        let lock = self.lock_for_resource(&resource_id);
        let _guard = lock.lock().await;

        if self.storage.has_conflict_for_resource(&resource_id)? {
            return Err(PairError::Conflict {
                resource_id,
                reason: "unresolved conflict exists; resolve it before new edits".into(),
            });
        }

        let existing_conn = self.storage.get_connection(&resource_id)?;
        let current_bytes = read_optional_file(&safe_path)?;
        let current_hash = hash_optional(current_bytes.as_deref());

        // Same committed target: recheck drift and re-run validation without a second backup.
        if let Some(ref conn) = existing_conn {
            if conn.status == OwnershipStatus::Configured
                && conn.provider_id.as_deref() == Some(provider_id)
                && conn.model_id.as_deref() == Some(model_id)
            {
                if conn.last_after_hash != current_hash {
                    return Err(PairError::Conflict {
                        resource_id,
                        reason: "config drifted externally from committed target".into(),
                    });
                }
                let validation = app_adapter.validate(&target).await?;
                let now = now_iso();
                let obs = self.build_observation(&resource_id, &provider, &model, ConfigDrift::Matches, &validation, &now);
                self.storage.upsert_observation(&obs)?;

                return match validation {
                    ValidationResult::Verified { .. } => Ok(OperationSummary {
                        op_id: "recheck".into(),
                        op_type: OperationType::Connect,
                        app_id: app.id,
                        resource_id,
                        status: OwnershipStatus::Configured,
                        message: "Target already configured; drift and validation re-verified."
                            .into(),
                        validation: Some(validation),
                    }),
                    ValidationResult::Unverified { ref reason }
                    | ValidationResult::Failed { ref reason } => {
                        Err(PairError::ValidationFailed(reason.clone()))
                    }
                };
            }
        }

        let op_type = match existing_conn.as_ref().map(|c| c.status) {
            Some(OwnershipStatus::Configured) => OperationType::Switch,
            _ => OperationType::Connect,
        };

        // Plan config edit before saving backup/journal so syntax errors fail cleanly with zero writes.
        let plan = app_adapter.plan(&target, current_bytes.as_deref())?;
        if plan.expected_hash != current_hash {
            return Err(PairError::Conflict {
                resource_id,
                reason: "plan hash mismatch against disk state".into(),
            });
        }

        let (before_backup_id, before_hash, before_existed) =
            self.storage.save_backup(current_bytes.as_deref())?;

        // Preserve original pre-PAIR baseline across switches!
        let (baseline_backup_id, baseline_hash, baseline_existed) = match &existing_conn {
            Some(c) if c.status == OwnershipStatus::Configured && c.baseline_backup_id.is_some() => (
                c.baseline_backup_id.clone().unwrap(),
                c.baseline_hash.clone(),
                c.baseline_existed.unwrap_or(false),
            ),
            _ => (
                before_backup_id.clone(),
                before_hash.clone(),
                before_existed,
            ),
        };

        let after_exists = plan.replacement.is_some();
        let after_hash = hash_optional(plan.replacement.as_deref());
        let op_id = Uuid::new_v4().to_string();
        let now = now_iso();

        let journal = JournalRecord {
            op_id: op_id.clone(),
            op_type,
            app_id: app.id.clone(),
            scope: app.scope.clone(),
            resource_id: resource_id.clone(),
            phase: OperationPhase::Prepared,
            target_provider_id: Some(provider.id.clone()),
            target_model_id: Some(model.id.clone()),
            before_backup_id: Some(before_backup_id.clone()),
            before_hash: before_hash.clone(),
            before_existed,
            after_hash: after_hash.clone(),
            after_exists,
            owned_fields: plan.owned_fields.clone(),
            error_message: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        self.storage.insert_journal(&journal)?;

        // Apply disk write atomically.
        if let Err(e) = atomic_apply(
            &safe_path,
            plan.replacement.as_deref(),
            before_hash.as_deref(),
            !before_existed,
        ) {
            let _ = self.storage.update_journal_phase(
                &op_id,
                OperationPhase::Aborted,
                Some(&e.to_string()),
                &now_iso(),
            );
            let _ = self.retire_if_not_baseline(&resource_id, &before_backup_id);
            return Err(e);
        }

        self.storage.update_journal_phase(
            &op_id,
            OperationPhase::Checking,
            None,
            &now_iso(),
        )?;

        // Validate isolated inference.
        let validation_res = app_adapter.validate(&target).await;
        let validation_ok = match &validation_res {
            Ok(ValidationResult::Verified {
                provider_id: vp,
                model_id: vm,
                scope: vs,
                ..
            }) => vp == &provider.id && vm == &model.id && vs == &app.scope,
            _ => false,
        };

        if validation_ok {
            let validation = validation_res.unwrap();
            let done_at = now_iso();
            let conn_rec = ConnectionRecord {
                app_id: app.id.clone(),
                scope: app.scope.clone(),
                resource_id: resource_id.clone(),
                status: OwnershipStatus::Configured,
                provider_id: Some(provider.id.clone()),
                model_id: Some(model.id.clone()),
                baseline_backup_id: Some(baseline_backup_id),
                baseline_hash,
                baseline_existed: Some(baseline_existed),
                last_after_hash: after_hash,
                owned_fields: plan.owned_fields,
                updated_at: done_at.clone(),
            };
            self.storage.commit_connection_and_journal(
                &op_id,
                OperationPhase::Committed,
                None,
                &conn_rec,
            )?;

            // Retire intermediate switch backup (keep original baseline).
            let _ = self.retire_if_not_baseline(&resource_id, &before_backup_id);

            let obs = self.build_observation(
                &resource_id,
                &provider,
                &model,
                ConfigDrift::Matches,
                &validation,
                &done_at,
            );
            self.storage.upsert_observation(&obs)?;

            return Ok(OperationSummary {
                op_id,
                op_type,
                app_id: app.id,
                resource_id,
                status: OwnershipStatus::Configured,
                message: format!("Connected {} to {}/{}", app.name, provider.id, model.id),
                validation: Some(validation),
            });
        }

        // Validation failed or returned unverified: roll back to immediate before-image!
        let reason = match &validation_res {
            Ok(ValidationResult::Unverified { reason }) => reason.clone(),
            Ok(ValidationResult::Failed { reason }) => reason.clone(),
            Ok(ValidationResult::Verified { .. }) => {
                "verification evidence did not match target provider/model/scope".into()
            }
            Err(e) => e.to_string(),
        };

        self.storage.update_journal_phase(
            &op_id,
            OperationPhase::RollingBack,
            Some(&reason),
            &now_iso(),
        )?;

        match atomic_apply(
            &safe_path,
            current_bytes.as_deref(),
            after_hash.as_deref(),
            !before_existed,
        ) {
            Ok(()) => {
                self.storage.update_journal_phase(
                    &op_id,
                    OperationPhase::RolledBack,
                    Some(&reason),
                    &now_iso(),
                )?;
                let _ = self.retire_if_not_baseline(&resource_id, &before_backup_id);
                if let Ok(val) = validation_res {
                    let obs = self.build_observation(
                        &resource_id,
                        &provider,
                        &model,
                        ConfigDrift::Matches,
                        &val,
                        &now_iso(),
                    );
                    let _ = self.storage.upsert_observation(&obs);
                }
                Err(PairError::ValidationFailed(reason))
            }
            Err(rb_err) => {
                self.storage.update_journal_phase(
                    &op_id,
                    OperationPhase::Conflict,
                    Some(&format!("validation failed ({reason}); rollback failed ({rb_err})")),
                    &now_iso(),
                )?;
                Err(PairError::Conflict {
                    resource_id,
                    reason: format!("rollback failed after validation error: {rb_err}"),
                })
            }
        }
    }

    /// Disconnects an application and restores its original pre-PAIR baseline safely.
    pub async fn disconnect(&self, app_id: &str) -> PairResult<OperationSummary> {
        let (app_adapter, app) = self.find_app(app_id).await?;
        let safe_path = self.resolve_safe_path(&app.config_path)?;
        let resource_id = safe_path.to_string_lossy().to_string();

        let lock = self.lock_for_resource(&resource_id);
        let _guard = lock.lock().await;

        if self.storage.has_conflict_for_resource(&resource_id)? {
            return Err(PairError::Conflict {
                resource_id,
                reason: "unresolved conflict exists; resolve it before disconnecting".into(),
            });
        }

        let Some(existing) = self.storage.get_connection(&resource_id)? else {
            return Ok(OperationSummary {
                op_id: "noop".into(),
                op_type: OperationType::Disconnect,
                app_id: app.id,
                resource_id,
                status: OwnershipStatus::Disconnected,
                message: "Already disconnected.".into(),
                validation: None,
            });
        };

        if existing.status == OwnershipStatus::Disconnected {
            return Ok(OperationSummary {
                op_id: "noop".into(),
                op_type: OperationType::Disconnect,
                app_id: app.id,
                resource_id,
                status: OwnershipStatus::Disconnected,
                message: "Already disconnected.".into(),
                validation: None,
            });
        }

        let baseline_bytes = match &existing.baseline_backup_id {
            Some(bid) => self.storage.load_backup(bid)?,
            None => None,
        };
        let current_bytes = read_optional_file(&safe_path)?;
        let current_hash = hash_optional(current_bytes.as_deref());

        let last_write = ConfigPlan {
            resource_id: resource_id.clone(),
            expected_hash: existing.last_after_hash.clone(),
            replacement: None,
            owned_fields: existing.owned_fields.clone(),
        };

        let restore_plan = match app_adapter.restore(
            &last_write,
            baseline_bytes.as_deref(),
            current_bytes.as_deref(),
        )? {
            RestoreOutcome::Plan(plan) => plan,
            RestoreOutcome::Conflict { reason } => {
                let op_id = Uuid::new_v4().to_string();
                let now = now_iso();
                let j = JournalRecord {
                    op_id,
                    op_type: OperationType::Disconnect,
                    app_id: app.id,
                    scope: app.scope,
                    resource_id: resource_id.clone(),
                    phase: OperationPhase::Conflict,
                    target_provider_id: existing.provider_id,
                    target_model_id: existing.model_id,
                    before_backup_id: existing.baseline_backup_id,
                    before_hash: current_hash,
                    before_existed: current_bytes.is_some(),
                    after_hash: existing.baseline_hash,
                    after_exists: existing.baseline_existed.unwrap_or(false),
                    owned_fields: existing.owned_fields,
                    error_message: Some(reason.clone()),
                    created_at: now.clone(),
                    updated_at: now,
                };
                self.storage.insert_journal(&j)?;
                return Err(PairError::Conflict {
                    resource_id,
                    reason,
                });
            }
        };

        let (before_backup_id, before_hash, before_existed) =
            self.storage.save_backup(current_bytes.as_deref())?;
        let after_exists = restore_plan.replacement.is_some();
        let after_hash = hash_optional(restore_plan.replacement.as_deref());
        let op_id = Uuid::new_v4().to_string();
        let now = now_iso();

        let journal = JournalRecord {
            op_id: op_id.clone(),
            op_type: OperationType::Disconnect,
            app_id: app.id.clone(),
            scope: app.scope.clone(),
            resource_id: resource_id.clone(),
            phase: OperationPhase::Prepared,
            target_provider_id: None,
            target_model_id: None,
            before_backup_id: Some(before_backup_id.clone()),
            before_hash: before_hash.clone(),
            before_existed,
            after_hash: after_hash.clone(),
            after_exists,
            owned_fields: restore_plan.owned_fields.clone(),
            error_message: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.storage.insert_journal(&journal)?;

        atomic_apply(
            &safe_path,
            restore_plan.replacement.as_deref(),
            before_hash.as_deref(),
            !before_existed,
        )?;

        let done_at = now_iso();
        let disconnected_rec = ConnectionRecord {
            app_id: app.id.clone(),
            scope: app.scope.clone(),
            resource_id: resource_id.clone(),
            status: OwnershipStatus::Disconnected,
            provider_id: None,
            model_id: None,
            baseline_backup_id: None,
            baseline_hash: None,
            baseline_existed: None,
            last_after_hash: None,
            owned_fields: Vec::new(),
            updated_at: done_at,
        };
        self.storage.commit_connection_and_journal(
            &op_id,
            OperationPhase::Committed,
            None,
            &disconnected_rec,
        )?;

        // Retire backups only after successful restoration + commit.
        let _ = self.storage.delete_backup(&before_backup_id);
        if let Some(ref baseline_id) = existing.baseline_backup_id {
            let _ = self.storage.delete_backup(baseline_id);
        }

        Ok(OperationSummary {
            op_id,
            op_type: OperationType::Disconnect,
            app_id: app.id,
            resource_id,
            status: OwnershipStatus::Disconnected,
            message: format!("Disconnected {} and restored configuration.", app.name),
            validation: None,
        })
    }

    pub async fn resolve_conflict(
        &self,
        resource_id: &str,
        resolution: ConflictResolution,
    ) -> PairResult<()> {
        let lock = self.lock_for_resource(resource_id);
        let _guard = lock.lock().await;

        let now = now_iso();
        let existing = self.storage.get_connection(resource_id)?;

        match resolution {
            ConflictResolution::KeepCurrentAndRelease => {
                if let Some(conn) = existing {
                    let released = ConnectionRecord {
                        status: OwnershipStatus::Disconnected,
                        provider_id: None,
                        model_id: None,
                        baseline_backup_id: None,
                        baseline_hash: None,
                        baseline_existed: None,
                        last_after_hash: None,
                        owned_fields: Vec::new(),
                        updated_at: now.clone(),
                        ..conn
                    };
                    self.storage.clear_conflicts_for_resource(
                        resource_id,
                        OperationPhase::Committed,
                        "conflict resolved: kept user configuration and released ownership",
                        &now,
                    )?;
                    // Update connection record cleanly.
                    self.storage.commit_connection_and_journal(
                        "resolved",
                        OperationPhase::Committed,
                        None,
                        &released,
                    )?;
                    if let Some(bid) = conn.baseline_backup_id {
                        let _ = self.storage.delete_backup(&bid);
                    }
                } else {
                    self.storage.clear_conflicts_for_resource(
                        resource_id,
                        OperationPhase::Committed,
                        "conflict resolved: kept user configuration",
                        &now,
                    )?;
                }
            }
            ConflictResolution::RestoreBaseline => {
                if let Some(conn) = existing {
                    let baseline_bytes = match &conn.baseline_backup_id {
                        Some(bid) => self.storage.load_backup(bid)?,
                        None => None,
                    };
                    let current_bytes = read_optional_file(Path::new(resource_id))?;
                    let current_hash = hash_optional(current_bytes.as_deref());
                    atomic_apply(
                        Path::new(resource_id),
                        baseline_bytes.as_deref(),
                        current_hash.as_deref(),
                        current_bytes.is_none(),
                    )?;
                    let released = ConnectionRecord {
                        status: OwnershipStatus::Disconnected,
                        provider_id: None,
                        model_id: None,
                        baseline_backup_id: None,
                        baseline_hash: None,
                        baseline_existed: None,
                        last_after_hash: None,
                        owned_fields: Vec::new(),
                        updated_at: now.clone(),
                        ..conn
                    };
                    self.storage.clear_conflicts_for_resource(
                        resource_id,
                        OperationPhase::Committed,
                        "conflict resolved: restored original baseline",
                        &now,
                    )?;
                    self.storage.commit_connection_and_journal(
                        "resolved",
                        OperationPhase::Committed,
                        None,
                        &released,
                    )?;
                    if let Some(bid) = conn.baseline_backup_id {
                        let _ = self.storage.delete_backup(&bid);
                    }
                }
            }
        }

        Ok(())
    }

    async fn find_app(&self, app_id: &str) -> PairResult<(Arc<dyn ApplicationAdapter>, AppInfo)> {
        for adapter in &self.apps {
            let discovered = adapter.discover().await?;
            if let Some(app) = discovered.into_iter().find(|a| a.id == app_id) {
                return Ok((adapter.clone(), app));
            }
        }
        Err(PairError::AppNotFound(app_id.to_string()))
    }

    async fn find_provider_and_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> PairResult<(ProviderInfo, ModelInfo)> {
        for adapter in &self.providers {
            let providers = adapter.discover().await?;
            if let Some(prov) = providers.into_iter().find(|p| p.id == provider_id) {
                if prov.reachability != ProviderReachability::Reachable {
                    return Err(PairError::PreconditionFailed {
                        resource_id: provider_id.to_string(),
                        reason: format!("provider '{}' is offline", prov.name),
                    });
                }
                let models = adapter.list_models(&prov).await?;
                if let Some(model) = models.into_iter().find(|m| m.id == model_id) {
                    return Ok((prov, model));
                }
                return Err(PairError::ModelNotFound {
                    provider_id: provider_id.to_string(),
                    model_id: model_id.to_string(),
                });
            }
        }
        Err(PairError::ProviderNotFound(provider_id.to_string()))
    }

    fn build_observation(
        &self,
        resource_id: &str,
        provider: &ProviderInfo,
        model: &ModelInfo,
        drift: ConfigDrift,
        validation: &ValidationResult,
        now: &str,
    ) -> ObservationRecord {
        let (inference_status, last_error, last_verified_at) = match validation {
            ValidationResult::Verified { checked_at, .. } => {
                (InferenceStatus::Verified, None, Some(checked_at.clone()))
            }
            ValidationResult::Unverified { reason } => {
                (InferenceStatus::Unverified, Some(reason.clone()), None)
            }
            ValidationResult::Failed { reason } => {
                (InferenceStatus::Failed, Some(reason.clone()), None)
            }
        };
        ObservationRecord {
            resource_id: resource_id.to_string(),
            provider_reachability: provider.reachability,
            model_presence: ModelPresence::Installed,
            load_state: model.loaded,
            config_drift: drift,
            inference_status,
            last_error,
            last_verified_at,
            observed_at: now.to_string(),
        }
    }
}

fn now_iso() -> String {
    Utc::now().to_rfc3339()
}
