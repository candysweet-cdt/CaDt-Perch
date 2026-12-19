//! 只管理栖木的非敏感配置索引。CLI 根目录与索引分离，从不遍历、复制或删除其中内容。
use super::{
    Account, ID, PlatformError,
    install::{self, Dirs},
};
use crate::core::secret;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const LIMIT: u64 = 256 * 1024;

fn invalid() -> PlatformError {
    PlatformError::Message("Codex 配置清单异常，未覆盖。请核对本机备份。".into())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("cdx-").is_some_and(|hex| {
        hex.len() == 24
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: String,
    label: String,
    last_ms: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u8,
    entries: Vec<Row>,
}

impl Index {
    fn check(&self) -> Result<(), PlatformError> {
        if self.version != 1 {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        for row in &self.entries {
            if !valid_id(&row.id) || !ids.insert(&row.id) {
                return Err(invalid());
            }
            if row.label.trim().is_empty()
                || row.label.chars().count() > 80
                || row.label.chars().any(char::is_control)
            {
                return Err(PlatformError::Message(
                    "请使用 1–80 个可见字符作为配置别名。".into(),
                ));
            }
        }
        Ok(())
    }

    fn load(path: &Path) -> Result<Self, PlatformError> {
        let file = match install::file(path) {
            Err(PlatformError::NotInstalled) => {
                return Ok(Self {
                    version: 1,
                    entries: Vec::new(),
                });
            }
            other => other?,
        };
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid());
        }
        let index: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        index.check()?;
        Ok(index)
    }
}

fn root(user: &Path) -> PathBuf {
    user.join(".cadt-perch").join(ID.key())
}

/// 独立配置的 CODEX_HOME 目录：只算路径、不持有目录句柄（绑定反代时读写其中的 config.toml）。
pub(super) fn cli_home(user: &Path, id: &str) -> Result<PathBuf, PlatformError> {
    if !valid_id(id) {
        return Err(PlatformError::AccountNotFound);
    }
    Ok(user.join(".codex-perch").join(id).join("home"))
}

pub(super) fn list(user: &Path) -> Result<Vec<Account>, PlatformError> {
    let base = root(user);
    let _dirs = match Dirs::open(&base, false) {
        Err(PlatformError::NotInstalled) => return Ok(Vec::new()),
        other => other?,
    };
    Ok(Index::load(&base.join("profiles.json"))?
        .entries
        .into_iter()
        .map(|row| Account {
            id: row.id,
            label: row.label,
            detail: "独立 CLI 配置".into(),
            current: false,
            last_started_at: row
                .last_ms
                .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))),
            source: crate::core::model::AccountSource::CliProfile,
            auth_platform: None,
        })
        .collect())
}

pub(super) struct Store {
    _dirs: Dirs,
    _lock: File,
    path: PathBuf,
    index: Index,
}

impl Store {
    pub(super) fn edit(user: &Path) -> Result<Self, PlatformError> {
        let base = root(user);
        let dirs = Dirs::open(&base, true)?;
        // 同一用户可能开了多个栖木窗口；拒绝并发修改，不覆盖另一实例的新记录。
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(base.join("profiles.lock"))
            .map_err(|_| {
                PlatformError::Message(
                    "无法锁定 Codex 配置清单，请确认没有其他窗口正在修改。".into(),
                )
            })?;
        install::ordinary(&lock)?;
        let path = base.join("profiles.json");
        let index = Index::load(&path)?;
        Ok(Self {
            _dirs: dirs,
            _lock: lock,
            path,
            index,
        })
    }

    fn save(&self) -> Result<(), PlatformError> {
        self.index.check()?;
        let bytes = serde_json::to_vec_pretty(&self.index).map_err(|_| invalid())?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid());
        }
        for path in [
            self.path.clone(),
            self.path.with_file_name("profiles.json.1.bak"),
            self.path.with_file_name("profiles.json.2.bak"),
        ] {
            match install::file(&path) {
                Ok(_) | Err(PlatformError::NotInstalled) => {}
                Err(e) => return Err(e),
            }
        }
        secret::write_with_backup(&self.path, &bytes, 2)?;
        Ok(())
    }

    pub(super) fn find(&self, id: &str) -> Result<usize, PlatformError> {
        self.index
            .entries
            .iter()
            .position(|row| row.id == id)
            .ok_or(PlatformError::AccountNotFound)
    }

    pub(super) fn rename(&mut self, id: &str, label: &str) -> Result<(), PlatformError> {
        let slot = self.find(id)?;
        self.index.entries[slot].label = label.trim().to_owned();
        self.save()
    }

    pub(super) fn remove(&mut self, id: &str) -> Result<(), PlatformError> {
        let slot = self.find(id)?;
        self.index.entries.remove(slot);
        self.save()
    }

    pub(super) fn add(&mut self, id: &str) -> Result<(), PlatformError> {
        if !valid_id(id) {
            return Err(invalid());
        }
        self.index.entries.push(Row {
            id: id.into(),
            label: format!("Codex CLI {}", &id[4..10]),
            last_ms: None,
        });
        self.save()
    }

    pub(super) fn mark_started(&mut self, id: &str) {
        // CLI 已交付；不能因展示时间保存失败提示用户再次启动。
        if let Ok(slot) = self.find(id) {
            self.index.entries[slot].last_ms = now();
            let _ = self.save();
        }
    }
}

pub(super) struct Session {
    pub home: PathBuf,
    pub work: PathBuf,
    _home: Dirs,
    _work: Dirs,
}

impl Session {
    pub(super) fn open(user: &Path, id: &str, new: bool) -> Result<Self, PlatformError> {
        if !valid_id(id) {
            return Err(PlatformError::AccountNotFound);
        }
        let root = user.join(".codex-perch");
        let base = root.join(id);
        if new {
            let _root = Dirs::open(&root, true)?;
            // 必须是全新目录，不复用残留的同名目录。
            fs::create_dir(&base).map_err(|_| {
                PlatformError::Message("无法创建独立配置，未使用已有目录。请检查目录权限。".into())
            })?;
        }
        let home = base.join("home");
        let work = base.join("work");
        let hold = |path: &Path| {
            Dirs::open(path, new).map_err(|e| match e {
                PlatformError::NotInstalled => PlatformError::Message(
                    "所选配置目录缺失，未启动默认终端。请检查目录或重新添加。".into(),
                ),
                other => other,
            })
        };
        Ok(Self {
            _home: hold(&home)?,
            _work: hold(&work)?,
            home,
            work,
        })
    }
}
