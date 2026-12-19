//! 只保留栖木自己生成的配置名、显示别名和上次打开时间。
use super::paths::{local_file, read_small};
use super::{Account, Edition, PlatformError, PlatformId, secret};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

const LIMIT: u64 = 512 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Saved {
    pub id: String,
    pub label: String,
    pub last_ms: Option<u64>,
}

impl Saved {
    pub fn view(self) -> Account {
        Account {
            id: self.id,
            label: self.label,
            detail: String::new(),
            current: false,
            last_started_at: self
                .last_ms
                .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))),
            source: super::AccountSource::CliProfile,
            auth_platform: None,
        }
    }
}

pub(super) fn prefix(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "perchcn",
        Edition::International => "perchglobal",
    }
}

pub(super) fn valid_id(id: &str, edition: Edition) -> bool {
    id.strip_prefix(prefix(edition)).is_some_and(|random| {
        random.len() == 24
            && random
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    version: u8,
    pub entries: Vec<Saved>,
}

fn invalid() -> PlatformError {
    PlatformError::Message("本地配置清单格式异常，未覆盖原文件。请核对备份。".into())
}

impl State {
    pub fn get(&mut self, id: &str) -> Result<&mut Saved, PlatformError> {
        self.entries
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(PlatformError::AccountNotFound)
    }

    fn validate(&self, edition: Edition) -> Result<(), PlatformError> {
        if self.version != 1 {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        for entry in &self.entries {
            if !valid_id(&entry.id, edition) || !ids.insert(&entry.id) {
                return Err(invalid());
            }
            if entry.label.trim().is_empty()
                || entry.label.chars().count() > 80
                || entry.label.chars().any(char::is_control)
            {
                return Err(PlatformError::Message(
                    "配置别名需为 1–80 个可见字符。".into(),
                ));
            }
        }
        Ok(())
    }
}

pub(super) struct Profiles {
    path: PathBuf,
    edition: Edition,
}

impl Profiles {
    pub fn new(home: &Path, id: PlatformId) -> Self {
        Self {
            edition: id.edition,
            path: home
                .join(".cadt-perch")
                .join(id.key())
                .join("profiles.json"),
        }
    }

    pub fn load(&self) -> Result<State, PlatformError> {
        if !local_file(&self.path)? {
            return Ok(State {
                version: 1,
                entries: Vec::new(),
            });
        }
        let bytes = read_small(&self.path, LIMIT).map_err(|_| invalid())?;
        let state: State = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        state.validate(self.edition)?;
        Ok(state)
    }

    pub fn save(&self, state: &State) -> Result<(), PlatformError> {
        state.validate(self.edition)?;
        let bytes = serde_json::to_vec_pretty(state).map_err(|_| PlatformError::System)?;
        if bytes.len() as u64 > LIMIT {
            return Err(PlatformError::Message(
                "配置清单过大，未写入。请先解绑闲置配置。".into(),
            ));
        }
        local_file(&self.path)?;
        for slot in 1..=2 {
            local_file(
                &self
                    .path
                    .with_file_name(format!("profiles.json.{slot}.bak")),
            )?;
        }
        secret::write_with_backup(&self.path, &bytes, 2)?;
        Ok(())
    }
}
