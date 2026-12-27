use super::rules::{Baseline, Change};
use crate::core::secret;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::ErrorKind, path::PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(in crate::app) struct Data {
    pub(super) accounts: BTreeMap<String, Baseline>,
    pub(super) history: Vec<(u64, String, Change)>,
}
fn path() -> Result<PathBuf, ()> {
    Ok(secret::state_dir()
        .map_err(|_| ())?
        .join("codex-reset-v1.json"))
}
impl Data {
    pub fn load() -> Result<(Self, bool), ()> {
        match std::fs::read(path()?) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)
                .map(|d| (d, false))
                .unwrap_or_else(|_| (Self::default(), true))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok((Self::default(), false)),
            Err(_) => Err(()),
        }
    }
    pub fn save(&self) -> bool {
        let (Ok(path), Ok(bytes)) = (path(), serde_json::to_vec(self)) else {
            return false;
        };
        secret::write_with_backup(&path, &bytes, 1).is_ok()
    }
}
