use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::core::contracts::{PairError, PairResult};

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn hash_optional(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(sha256_hex)
}

pub fn read_optional_file(path: &Path) -> PairResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PairError::Io(e)),
    }
}

fn canonicalize_including_missing(path: &Path) -> PairResult<PathBuf> {
    let mut probe = path.to_path_buf();
    let mut suffix_parts = Vec::new();
    while !probe.exists() {
        if let Some(name) = probe.file_name() {
            suffix_parts.push(name.to_os_string());
        }
        if !probe.pop() {
            return Err(PairError::PreconditionFailed {
                resource_id: path.display().to_string(),
                reason: "no existing ancestor directory found".into(),
            });
        }
    }

    if let Ok(meta) = fs::symlink_metadata(&probe) {
        if meta.file_type().is_symlink() {
            return Err(PairError::PreconditionFailed {
                resource_id: path.display().to_string(),
                reason: "ancestor directory is a symlink or junction".into(),
            });
        }
    }

    let mut canonical = fs::canonicalize(&probe)?;
    for part in suffix_parts.into_iter().rev() {
        canonical.push(part);
    }
    Ok(canonical)
}

/// Ensures `path` (or its nearest existing ancestor) is not a symlink/junction
/// and stays inside `allowed_roots` when roots are specified.
pub fn verify_path_safety(path: &Path, allowed_roots: &[PathBuf]) -> PairResult<PathBuf> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(PairError::PreconditionFailed {
                resource_id: path.display().to_string(),
                reason: "target path is a symlink or junction".into(),
            });
        }
    }

    let canonical = canonicalize_including_missing(path)?;

    if !allowed_roots.is_empty() {
        let mut allowed = false;
        for root in allowed_roots {
            if let Ok(canon_root) = canonicalize_including_missing(root) {
                if canonical.starts_with(&canon_root) {
                    allowed = true;
                    break;
                }
            }
        }
        if !allowed {
            return Err(PairError::PreconditionFailed {
                resource_id: path.display().to_string(),
                reason: "target path is outside allowed configuration roots".into(),
            });
        }
    }

    Ok(canonical)
}

/// Atomically replaces or removes `path` using a sibling temporary file + `sync_all`.
/// If `expect_absent` is `Some(true)`, uses exclusive creation (`hard_link` / `create_new`)
/// so a concurrently created file is never silently overwritten.
pub fn atomic_apply(
    path: &Path,
    replacement: Option<&[u8]>,
    expected_before_hash: Option<&str>,
    expect_absent: bool,
) -> PairResult<()> {
    let current = read_optional_file(path)?;
    let current_hash = hash_optional(current.as_deref());
    if current_hash.as_deref() != expected_before_hash {
        return Err(PairError::Conflict {
            resource_id: path.display().to_string(),
            reason: "config file changed on disk before replacement".into(),
        });
    }

    match replacement {
        Some(bytes) => {
            let parent = path.parent().ok_or_else(|| PairError::PreconditionFailed {
                resource_id: path.display().to_string(),
                reason: "target path has no parent directory".into(),
            })?;
            fs::create_dir_all(parent)?;

            let tmp_name = format!(".pair-tmp-{}", Uuid::new_v4());
            let tmp_path = parent.join(tmp_name);

            {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp_path)?;
                file.write_all(bytes)?;
                file.flush()?;
                file.sync_all()?;
            }

            let replace_res = if expect_absent {
                // Exclusive link fails if target appeared concurrently.
                let res = fs::hard_link(&tmp_path, path);
                let _ = fs::remove_file(&tmp_path);
                res
            } else {
                fs::rename(&tmp_path, path)
            };

            if let Err(e) = replace_res {
                let _ = fs::remove_file(&tmp_path);
                return Err(PairError::Io(e));
            }

            // Verify final bytes match what we wrote.
            let verify_bytes = read_optional_file(path)?;
            if verify_bytes.as_deref() != Some(bytes) {
                return Err(PairError::Conflict {
                    resource_id: path.display().to_string(),
                    reason: "post-write verification detected concurrent modification".into(),
                });
            }
        }
        None => match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(PairError::Io(e)),
        },
    }

    Ok(())
}
