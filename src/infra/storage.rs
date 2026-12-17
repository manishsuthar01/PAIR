use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::core::contracts::{
    ConfigDrift, ConnectionRecord, InferenceStatus, JournalRecord, LoadState, ModelPresence,
    ObservationRecord, OperationPhase, OperationType, OwnershipStatus, PairError, PairResult,
    ProviderReachability,
};
use crate::infra::fs_atomic::hash_optional;

pub struct PairStorage {
    data_dir: PathBuf,
    backups_dir: PathBuf,
    conn: Mutex<Connection>,
}

impl PairStorage {
    pub fn default_data_dir() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("PAIR")
    }

    pub fn open(data_dir: PathBuf) -> PairResult<Self> {
        let backups_dir = data_dir.join("backups");
        fs::create_dir_all(&backups_dir)?;

        let db_path = data_dir.join("pair.db");
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;

        Self::init_schema(&conn)?;

        Ok(Self {
            data_dir,
            backups_dir,
            conn: Mutex::new(conn),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn init_schema(conn: &Connection) -> PairResult<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS connections (
                resource_id TEXT PRIMARY KEY,
                app_id TEXT NOT NULL,
                scope TEXT NOT NULL,
                status TEXT NOT NULL,
                provider_id TEXT,
                model_id TEXT,
                baseline_backup_id TEXT,
                baseline_hash TEXT,
                baseline_existed INTEGER,
                last_after_hash TEXT,
                owned_fields_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS journal (
                op_id TEXT PRIMARY KEY,
                op_type TEXT NOT NULL,
                app_id TEXT NOT NULL,
                scope TEXT NOT NULL,
                resource_id TEXT NOT NULL,
                phase TEXT NOT NULL,
                target_provider_id TEXT,
                target_model_id TEXT,
                before_backup_id TEXT,
                before_hash TEXT,
                before_existed INTEGER NOT NULL,
                after_hash TEXT,
                after_exists INTEGER NOT NULL,
                owned_fields_json TEXT NOT NULL,
                error_message TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS observations (
                resource_id TEXT PRIMARY KEY,
                provider_reachability TEXT NOT NULL,
                model_presence TEXT NOT NULL,
                load_state TEXT NOT NULL,
                config_drift TEXT NOT NULL,
                inference_status TEXT NOT NULL,
                last_error TEXT,
                last_verified_at TEXT,
                observed_at TEXT NOT NULL
            );",
        )?;
        Ok(())
    }

    /// Durably writes a snapshot (or absence marker) to the private backups directory.
    pub fn save_backup(&self, bytes: Option<&[u8]>) -> PairResult<(String, Option<String>, bool)> {
        let backup_id = Uuid::new_v4().to_string();
        let hash = hash_optional(bytes);
        let existed = bytes.is_some();

        let path = self.backup_path(&backup_id);
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        if let Some(content) = bytes {
            file.write_all(content)?;
        }
        file.flush()?;
        file.sync_all()?;

        // Store an explicit absence marker alongside empty-file distinction.
        let meta_path = self.backup_meta_path(&backup_id);
        let mut meta = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&meta_path)?;
        meta.write_all(if existed { b"1" } else { b"0" })?;
        meta.flush()?;
        meta.sync_all()?;

        Ok((backup_id, hash, existed))
    }

    pub fn load_backup(&self, backup_id: &str) -> PairResult<Option<Vec<u8>>> {
        let meta = fs::read(self.backup_meta_path(backup_id))?;
        if meta.as_slice() == b"0" {
            return Ok(None);
        }
        let bytes = fs::read(self.backup_path(backup_id))?;
        Ok(Some(bytes))
    }

    pub fn delete_backup(&self, backup_id: &str) -> PairResult<()> {
        for p in [self.backup_path(backup_id), self.backup_meta_path(backup_id)] {
            match fs::remove_file(p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(PairError::Io(e)),
            }
        }
        Ok(())
    }

    fn backup_path(&self, backup_id: &str) -> PathBuf {
        self.backups_dir.join(format!("{backup_id}.bin"))
    }

    fn backup_meta_path(&self, backup_id: &str) -> PathBuf {
        self.backups_dir.join(format!("{backup_id}.exists"))
    }

    pub fn insert_journal(&self, record: &JournalRecord) -> PairResult<()> {
        let conn = self.conn.lock().unwrap();
        let owned_json = serde_json::to_string(&record.owned_fields)?;
        conn.execute(
            "INSERT INTO journal (
                op_id, op_type, app_id, scope, resource_id, phase,
                target_provider_id, target_model_id,
                before_backup_id, before_hash, before_existed,
                after_hash, after_exists, owned_fields_json, error_message,
                created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                record.op_id,
                enum_str(&record.op_type)?,
                record.app_id,
                record.scope,
                record.resource_id,
                enum_str(&record.phase)?,
                record.target_provider_id,
                record.target_model_id,
                record.before_backup_id,
                record.before_hash,
                i32::from(record.before_existed),
                record.after_hash,
                i32::from(record.after_exists),
                owned_json,
                record.error_message,
                record.created_at,
                record.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_journal_phase(
        &self,
        op_id: &str,
        phase: OperationPhase,
        error_message: Option<&str>,
        updated_at: &str,
    ) -> PairResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE journal SET phase = ?1, error_message = ?2, updated_at = ?3 WHERE op_id = ?4",
            params![enum_str(&phase)?, error_message, updated_at, op_id],
        )?;
        Ok(())
    }

    /// Commits both the connection state and terminal journal phase in a single SQLite transaction.
    pub fn commit_connection_and_journal(
        &self,
        op_id: &str,
        phase: OperationPhase,
        error_message: Option<&str>,
        record: &ConnectionRecord,
    ) -> PairResult<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;

        let owned_json = serde_json::to_string(&record.owned_fields)?;
        tx.execute(
            "INSERT INTO connections (
                resource_id, app_id, scope, status, provider_id, model_id,
                baseline_backup_id, baseline_hash, baseline_existed,
                last_after_hash, owned_fields_json, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(resource_id) DO UPDATE SET
                app_id = excluded.app_id,
                scope = excluded.scope,
                status = excluded.status,
                provider_id = excluded.provider_id,
                model_id = excluded.model_id,
                baseline_backup_id = excluded.baseline_backup_id,
                baseline_hash = excluded.baseline_hash,
                baseline_existed = excluded.baseline_existed,
                last_after_hash = excluded.last_after_hash,
                owned_fields_json = excluded.owned_fields_json,
                updated_at = excluded.updated_at",
            params![
                record.resource_id,
                record.app_id,
                record.scope,
                enum_str(&record.status)?,
                record.provider_id,
                record.model_id,
                record.baseline_backup_id,
                record.baseline_hash,
                record.baseline_existed.map(i32::from),
                record.last_after_hash,
                owned_json,
                record.updated_at,
            ],
        )?;

        tx.execute(
            "UPDATE journal SET phase = ?1, error_message = ?2, updated_at = ?3 WHERE op_id = ?4",
            params![
                enum_str(&phase)?,
                error_message,
                record.updated_at,
                op_id
            ],
        )?;

        tx.commit()?;
        Ok(())
    }

    pub fn get_connection(&self, resource_id: &str) -> PairResult<Option<ConnectionRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT resource_id, app_id, scope, status, provider_id, model_id,
                    baseline_backup_id, baseline_hash, baseline_existed,
                    last_after_hash, owned_fields_json, updated_at
             FROM connections WHERE resource_id = ?1",
        )?;
        stmt.query_row(params![resource_id], row_to_connection)
            .optional()
            .map_err(PairError::from)
    }

    pub fn list_connections(&self) -> PairResult<Vec<ConnectionRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT resource_id, app_id, scope, status, provider_id, model_id,
                    baseline_backup_id, baseline_hash, baseline_existed,
                    last_after_hash, owned_fields_json, updated_at
             FROM connections ORDER BY app_id, scope",
        )?;
        let rows = stmt.query_map([], row_to_connection)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_pending_journal(&self) -> PairResult<Vec<JournalRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT op_id, op_type, app_id, scope, resource_id, phase,
                    target_provider_id, target_model_id,
                    before_backup_id, before_hash, before_existed,
                    after_hash, after_exists, owned_fields_json, error_message,
                    created_at, updated_at
             FROM journal
             WHERE phase IN ('prepared', 'applied', 'checking', 'rolling_back')
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], row_to_journal)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn has_conflict_for_resource(&self, resource_id: &str) -> PairResult<bool> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM journal WHERE resource_id = ?1 AND phase = 'conflict'",
            params![resource_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn clear_conflicts_for_resource(
        &self,
        resource_id: &str,
        new_phase: OperationPhase,
        note: &str,
        updated_at: &str,
    ) -> PairResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE journal SET phase = ?1, error_message = ?2, updated_at = ?3
             WHERE resource_id = ?4 AND phase = 'conflict'",
            params![enum_str(&new_phase)?, note, updated_at, resource_id],
        )?;
        Ok(())
    }

    pub fn list_recent_journal(&self, limit: usize) -> PairResult<Vec<JournalRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT op_id, op_type, app_id, scope, resource_id, phase,
                    target_provider_id, target_model_id,
                    before_backup_id, before_hash, before_existed,
                    after_hash, after_exists, owned_fields_json, error_message,
                    created_at, updated_at
             FROM journal
             ORDER BY created_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], row_to_journal)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_observation(&self, obs: &ObservationRecord) -> PairResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO observations (
                resource_id, provider_reachability, model_presence, load_state,
                config_drift, inference_status, last_error, last_verified_at, observed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(resource_id) DO UPDATE SET
                provider_reachability = excluded.provider_reachability,
                model_presence = excluded.model_presence,
                load_state = excluded.load_state,
                config_drift = excluded.config_drift,
                inference_status = excluded.inference_status,
                last_error = excluded.last_error,
                last_verified_at = COALESCE(excluded.last_verified_at, observations.last_verified_at),
                observed_at = excluded.observed_at",
            params![
                obs.resource_id,
                enum_str(&obs.provider_reachability)?,
                enum_str(&obs.model_presence)?,
                enum_str(&obs.load_state)?,
                enum_str(&obs.config_drift)?,
                enum_str(&obs.inference_status)?,
                obs.last_error,
                obs.last_verified_at,
                obs.observed_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_observations(&self) -> PairResult<Vec<ObservationRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT resource_id, provider_reachability, model_presence, load_state,
                    config_drift, inference_status, last_error, last_verified_at, observed_at
             FROM observations",
        )?;
        let rows = stmt.query_map([], row_to_observation)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

fn enum_str<T: serde::Serialize>(val: &T) -> PairResult<String> {
    let v = serde_json::to_value(val)?;
    Ok(v.as_str().unwrap_or_default().to_string())
}

fn parse_enum<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(s.to_string())).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn row_to_connection(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionRecord> {
    let status_s: String = row.get(3)?;
    let owned_json: String = row.get(10)?;
    let baseline_existed: Option<i32> = row.get(8)?;
    Ok(ConnectionRecord {
        resource_id: row.get(0)?,
        app_id: row.get(1)?,
        scope: row.get(2)?,
        status: parse_enum::<OwnershipStatus>(&status_s)?,
        provider_id: row.get(4)?,
        model_id: row.get(5)?,
        baseline_backup_id: row.get(6)?,
        baseline_hash: row.get(7)?,
        baseline_existed: baseline_existed.map(|v| v != 0),
        last_after_hash: row.get(9)?,
        owned_fields: serde_json::from_str(&owned_json).unwrap_or_default(),
        updated_at: row.get(11)?,
    })
}

fn row_to_journal(row: &rusqlite::Row<'_>) -> rusqlite::Result<JournalRecord> {
    let op_type_s: String = row.get(1)?;
    let phase_s: String = row.get(5)?;
    let owned_json: String = row.get(13)?;
    Ok(JournalRecord {
        op_id: row.get(0)?,
        op_type: parse_enum::<OperationType>(&op_type_s)?,
        app_id: row.get(2)?,
        scope: row.get(3)?,
        resource_id: row.get(4)?,
        phase: parse_enum::<OperationPhase>(&phase_s)?,
        target_provider_id: row.get(6)?,
        target_model_id: row.get(7)?,
        before_backup_id: row.get(8)?,
        before_hash: row.get(9)?,
        before_existed: row.get::<_, i32>(10)? != 0,
        after_hash: row.get(11)?,
        after_exists: row.get::<_, i32>(12)? != 0,
        owned_fields: serde_json::from_str(&owned_json).unwrap_or_default(),
        error_message: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
    })
}

fn row_to_observation(row: &rusqlite::Row<'_>) -> rusqlite::Result<ObservationRecord> {
    Ok(ObservationRecord {
        resource_id: row.get(0)?,
        provider_reachability: parse_enum::<ProviderReachability>(&row.get::<_, String>(1)?)?,
        model_presence: parse_enum::<ModelPresence>(&row.get::<_, String>(2)?)?,
        load_state: parse_enum::<LoadState>(&row.get::<_, String>(3)?)?,
        config_drift: parse_enum::<ConfigDrift>(&row.get::<_, String>(4)?)?,
        inference_status: parse_enum::<InferenceStatus>(&row.get::<_, String>(5)?)?,
        last_error: row.get(6)?,
        last_verified_at: row.get(7)?,
        observed_at: row.get(8)?,
    })
}
