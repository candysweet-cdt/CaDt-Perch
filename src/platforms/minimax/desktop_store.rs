//! 桌面账号库：每账号一份 DPAPI 加密的登录快照（auth.json + auth-state.json）与非敏感清单。
//! 快照平时只保存在本机用户目录；整库导出与导入（含令牌明文）是用户的显式操作，
//! 见 `transfer` 子模块，不随其他功能自动进行。

use super::{
    Edition, PlatformError,
    auth::{self, Grant, Live, Profile},
    paths::{local_entry, local_file, read_small},
    secret,
};
use crate::core::model::{Account, AccountSource, mask_account_id, mask_email};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

mod transfer;

const MANIFEST_LIMIT: u64 = 512 * 1024;
const SNAPSHOT_LIMIT: u64 = 256 * 1024;
const LABEL_MAX: usize = 80;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub id: String,
    pub alias: String,
    pub detail: String,
    pub login_epoch: String,
    pub last_ms: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotDisk {
    version: u8,
    edition: String,
    login_epoch: String,
    auth: String,
    state: String,
}

fn invalid() -> PlatformError {
    PlatformError::Message("桌面账号库格式异常，未覆盖原文件。请核对备份。".into())
}

fn invalid_label() -> PlatformError {
    PlatformError::Message("账号别名应为 1–80 个可见字符。".into())
}

pub(super) fn valid_id(id: &str) -> bool {
    id.strip_prefix("desk").is_some_and(|rest| {
        rest.len() == 16
            && rest
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

fn valid_label(label: &str) -> bool {
    let label = label.trim();
    !label.is_empty() && label.chars().count() <= LABEL_MAX && !label.chars().any(char::is_control)
}

/// 已解密的账号快照。不含 Debug，避免误打印令牌。
pub(super) struct Snapshot {
    pub id: String,
    pub login_epoch: String,
    pub auth_bytes: Vec<u8>,
    pub state_bytes: Vec<u8>,
}

pub(super) struct DesktopStore {
    root: PathBuf,
    pub home: PathBuf,
    pub edition: Edition,
}

impl DesktopStore {
    pub fn new(home: &Path, edition: Edition) -> Self {
        let key = match edition {
            Edition::China => "minimax-cn",
            Edition::International => "minimax-intl",
        };
        Self {
            root: home.join(".cadt-perch").join(key).join("desktop"),
            home: home.to_owned(),
            edition,
        }
    }

    fn manifest_path(&self) -> PathBuf {
        self.root.join("accounts.json")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn accounts_dir(&self) -> PathBuf {
        self.root.join("accounts")
    }

    fn snapshot_path(&self, id: &str) -> PathBuf {
        self.accounts_dir().join(format!("{id}.dpapi"))
    }

    fn validate_manifest(&self, manifest: &Manifest) -> Result<(), PlatformError> {
        if manifest.version != 1 {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        for entry in &manifest.entries {
            if !valid_id(&entry.id)
                || !seen.insert(entry.id.as_str())
                || !valid_label(&entry.alias)
                || entry.detail.chars().count() > 120
                || entry.login_epoch.is_empty()
                || entry.login_epoch.chars().count() > 128
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn manifest(&self) -> Result<Vec<Entry>, PlatformError> {
        let path = self.manifest_path();
        if !local_file(&path)? {
            return Ok(Vec::new());
        }
        let bytes = read_small(&path, MANIFEST_LIMIT).map_err(|_| invalid())?;
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        self.validate_manifest(&manifest)?;
        Ok(manifest.entries)
    }

    fn save_manifest(&self, entries: &[Entry]) -> Result<(), PlatformError> {
        let manifest = Manifest {
            version: 1,
            entries: entries.to_vec(),
        };
        self.validate_manifest(&manifest)?;
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(|_| PlatformError::System)?;
        if bytes.len() as u64 > MANIFEST_LIMIT {
            return Err(PlatformError::Message(
                "桌面账号库过大，未写入。请先解绑闲置账号。".into(),
            ));
        }
        if !self.root.exists() {
            fs::create_dir_all(self.root.join("accounts")).map_err(|_| PlatformError::System)?;
        }
        for dir in [&self.root, &self.accounts_dir()] {
            if !local_entry(dir, true)? {
                return Err(PlatformError::Message(
                    "桌面账号库目录不是本机普通目录，已停止写入。".into(),
                ));
            }
        }
        let path = self.manifest_path();
        let _ = local_file(&path)?;
        for slot in 1..=2 {
            let _ = local_file(&path.with_file_name(format!("accounts.json.{slot}.bak")))?;
        }
        secret::write_with_backup(&path, &bytes, 2)?;
        Ok(())
    }

    pub fn contains(&self, id: &str) -> Result<bool, PlatformError> {
        Ok(self.manifest()?.iter().any(|entry| entry.id == id))
    }

    fn write_snapshot_file(
        &self,
        id: &str,
        login_epoch: &str,
        auth_bytes: &[u8],
        state_bytes: &[u8],
    ) -> Result<(), PlatformError> {
        if !valid_id(id) {
            return Err(PlatformError::AccountNotFound);
        }
        if auth_bytes.len() as u64 > auth::AUTH_MAX || state_bytes.len() as u64 > auth::STATE_MAX {
            return Err(PlatformError::Message("登录快照过大，未写入。".into()));
        }
        let dir = self.accounts_dir();
        if !dir.exists() {
            fs::create_dir_all(&dir).map_err(|_| PlatformError::System)?;
        }
        if !local_entry(&dir, true)? {
            return Err(PlatformError::Message(
                "桌面账号库目录不是本机普通目录，已停止写入。".into(),
            ));
        }
        let disk = SnapshotDisk {
            version: 1,
            edition: auth::region(self.edition).to_owned(),
            login_epoch: login_epoch.to_owned(),
            auth: crate::core::crypto::base64_encode(auth_bytes),
            state: crate::core::crypto::base64_encode(state_bytes),
        };
        let plain = serde_json::to_vec(&disk).map_err(|_| PlatformError::System)?;
        if plain.len() as u64 > SNAPSHOT_LIMIT {
            return Err(PlatformError::Message("登录快照过大，未写入。".into()));
        }
        let cipher = secret::protect(&plain)?;
        let path = self.snapshot_path(id);
        let _ = local_file(&path)?;
        for slot in 1..=2 {
            let _ = local_file(&path.with_file_name(format!("{id}.dpapi.{slot}.bak")))?;
        }
        secret::write_with_backup(&path, &cipher, 2)?;
        Ok(())
    }

    pub fn read_snapshot(&self, id: &str) -> Result<Snapshot, PlatformError> {
        if !valid_id(id) {
            return Err(PlatformError::AccountNotFound);
        }
        let path = self.snapshot_path(id);
        if !local_file(&path)? {
            return Err(PlatformError::AccountNotFound);
        }
        let cipher = read_small(&path, SNAPSHOT_LIMIT).map_err(|_| invalid())?;
        let plain = secret::unprotect(&cipher).map_err(|_| {
            PlatformError::Message("无法读取账号快照；它只能由保存它的 Windows 账户解开。".into())
        })?;
        let disk: SnapshotDisk = serde_json::from_slice(&plain).map_err(|_| invalid())?;
        if disk.version != 1 || disk.edition != auth::region(self.edition) {
            return Err(invalid());
        }
        let auth_bytes = crate::core::crypto::base64_decode(&disk.auth).ok_or_else(invalid)?;
        let state_bytes = crate::core::crypto::base64_decode(&disk.state).ok_or_else(invalid)?;
        let parsed = auth::parse_snapshot_files(
            &self.home,
            self.edition,
            auth_bytes.clone(),
            state_bytes.clone(),
        )?
        .ok_or_else(invalid)?;
        if parsed.login_epoch != disk.login_epoch {
            return Err(invalid());
        }
        Ok(Snapshot {
            id: id.to_owned(),
            login_epoch: parsed.login_epoch,
            auth_bytes,
            state_bytes,
        })
    }

    pub fn view_accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let live_epoch = auth::read_live(&self.home, self.edition)
            .ok()
            .flatten()
            .map(|live| live.login_epoch);
        Ok(self
            .manifest()?
            .into_iter()
            .map(|entry| Account {
                current: live_epoch.as_deref() == Some(entry.login_epoch.as_str()),
                id: entry.id,
                label: entry.alias,
                detail: Self::display_detail(&entry.detail),
                last_started_at: entry
                    .last_ms
                    .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))),
                source: AccountSource::Desktop,
                auth_platform: None,
            })
            .collect())
    }

    fn next_id(&self, entries: &[Entry]) -> Result<String, PlatformError> {
        for _ in 0..8 {
            let id = format!("desk{}", secret::random_hex(8)?);
            if !entries.iter().any(|entry| entry.id == id) && !local_file(&self.snapshot_path(&id))?
            {
                return Ok(id);
            }
        }
        Err(PlatformError::System)
    }

    fn alias_from(profile: Option<&Profile>, id: &str) -> String {
        let name = profile
            .map(|p| p.name.trim().to_owned())
            .filter(|name| valid_label(name))
            .unwrap_or_default();
        if !name.is_empty() {
            return name;
        }
        format!("桌面账号 {}", &id[id.len().saturating_sub(4)..])
    }

    /// 账号副标题原文：优先邮箱；手机号登录的账号没有邮箱，退回账号 ID。
    /// 清单里保存原文，展示时由 [`Self::display_detail`] 按脱敏设置处理。
    fn detail_from(profile: Option<&Profile>) -> String {
        let Some(profile) = profile else {
            return String::new();
        };
        let email = profile.email.trim();
        if !email.is_empty() {
            return email.to_string();
        }
        let id = profile.user_id.trim();
        if id.is_empty() {
            String::new()
        } else {
            format!("ID {id}")
        }
    }

    /// 把清单里的原始副标题转成界面展示值：`ID <账号 ID>` 或邮箱按当前脱敏开关处理。
    pub(super) fn display_detail(raw: &str) -> String {
        let raw = raw.trim();
        if let Some(id) = raw.strip_prefix("ID ") {
            format!("ID {}", mask_account_id(id))
        } else if raw.contains('@') {
            mask_email(raw)
        } else {
            raw.to_string()
        }
    }

    /// 把当前桌面登录保存进账号库（已有同一登录纪元则更新快照并保留别名）。
    pub fn save_live(
        &self,
        live: &Live,
        profile: Option<&Profile>,
    ) -> Result<Entry, PlatformError> {
        let mut entries = self.manifest()?;
        let existing = entries
            .iter()
            .position(|entry| entry.login_epoch == live.login_epoch);
        let detail = Self::detail_from(profile);
        if let Some(index) = existing {
            let entry = &mut entries[index];
            self.write_snapshot_file(
                &entry.id,
                &entry.login_epoch,
                &live.auth_bytes,
                &live.state_bytes,
            )?;
            if entry.detail.is_empty() && !detail.is_empty() {
                entry.detail = detail;
            }
            let saved = entry.clone();
            self.save_manifest(&entries)?;
            return Ok(saved);
        }
        let id = self.next_id(&entries)?;
        let entry = Entry {
            alias: Self::alias_from(profile, &id),
            detail,
            login_epoch: live.login_epoch.clone(),
            last_ms: None,
            id,
        };
        self.write_snapshot_file(
            &entry.id,
            &entry.login_epoch,
            &live.auth_bytes,
            &live.state_bytes,
        )?;
        entries.push(entry.clone());
        self.save_manifest(&entries)?;
        Ok(entry)
    }

    /// 设备码登录得到的新账号直接写入账号库，不改动当前登录文件。
    pub fn add_from_grant(
        &self,
        grant: &Grant,
        profile: Option<&Profile>,
    ) -> Result<Account, PlatformError> {
        let mut entries = self.manifest()?;
        let id = self.next_id(&entries)?;
        let login_epoch = auth::new_login_epoch()?;
        let (auth_bytes, state_bytes) =
            auth::build_device_files(&self.home, self.edition, grant, &login_epoch)?;
        let entry = Entry {
            alias: Self::alias_from(profile, &id),
            detail: Self::detail_from(profile),
            login_epoch,
            last_ms: None,
            id: id.clone(),
        };
        let account = Account {
            id: id.clone(),
            label: entry.alias.clone(),
            detail: Self::display_detail(&entry.detail),
            current: false,
            last_started_at: None,
            source: AccountSource::Desktop,
            auth_platform: None,
        };
        self.write_snapshot_file(&entry.id, &entry.login_epoch, &auth_bytes, &state_bytes)?;
        entries.push(entry);
        if let Err(error) = self.save_manifest(&entries) {
            let _ = fs::remove_file(self.snapshot_path(&id));
            return Err(error);
        }
        Ok(account)
    }

    /// 刷新后只更新快照文件，保留别名、详情与登录纪元。
    pub fn replace_files(
        &self,
        id: &str,
        auth_bytes: &[u8],
        state_bytes: &[u8],
    ) -> Result<(), PlatformError> {
        let entries = self.manifest()?;
        let entry = entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        self.write_snapshot_file(id, &entry.login_epoch, auth_bytes, state_bytes)
    }

    pub fn rename(&self, id: &str, label: &str) -> Result<(), PlatformError> {
        let label = label.trim();
        if !valid_label(label) {
            return Err(invalid_label());
        }
        let mut entries = self.manifest()?;
        let entry = entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        if entry.alias == label {
            return Ok(());
        }
        entry.alias = label.to_owned();
        self.save_manifest(&entries)
    }

    pub fn mark_started(&self, id: &str) -> Result<(), PlatformError> {
        let mut entries = self.manifest()?;
        let entry = entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        entry.last_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| PlatformError::System)?
                .as_millis(),
        )
        .ok();
        self.save_manifest(&entries)
    }

    /// 当前登录对应的清单条目详情为空或是旧版脱敏值时补上原文（其他字段不动），已有原文不覆盖。
    pub fn backfill_detail(
        &self,
        login_epoch: &str,
        profile: Option<&Profile>,
    ) -> Result<(), PlatformError> {
        let detail = Self::detail_from(profile);
        if detail.is_empty() {
            return Ok(());
        }
        let mut entries = self.manifest()?;
        let Some(entry) = entries.iter_mut().find(|entry| {
            entry.login_epoch == login_epoch && Self::detail_needs_refresh(&entry.detail)
        }) else {
            return Ok(());
        };
        entry.detail = detail;
        self.save_manifest(&entries)
    }

    /// 副标题为空，或仍是旧版写入的脱敏文本（含 `*`）时需要重新读取原文。
    pub(super) fn detail_needs_refresh(detail: &str) -> bool {
        detail.is_empty() || detail.contains('*')
    }

    pub fn remove(&self, id: &str) -> Result<(), PlatformError> {
        let mut entries = self.manifest()?;
        let Some(index) = entries.iter().position(|entry| entry.id == id) else {
            return Err(PlatformError::AccountNotFound);
        };
        entries.remove(index);
        self.save_manifest(&entries)?;
        let path = self.snapshot_path(id);
        for candidate in [
            path.clone(),
            path.with_file_name(format!("{id}.dpapi.1.bak")),
            path.with_file_name(format!("{id}.dpapi.2.bak")),
        ] {
            if local_file(&candidate)? {
                let _ = fs::remove_file(candidate);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(user_id: &str, email: &str) -> Profile {
        Profile {
            user_id: user_id.into(),
            name: String::new(),
            email: email.into(),
        }
    }

    #[test]
    fn detail_prefers_email_then_account_id_and_masks_on_view() {
        let id = "123456789012345678";
        let raw = DesktopStore::detail_from(Some(&profile(id, "alice@example.com")));
        assert_eq!(raw, "alice@example.com");
        assert_eq!(DesktopStore::display_detail(&raw), "a***e@example.com");
        let raw = DesktopStore::detail_from(Some(&profile(id, "")));
        assert_eq!(raw, "ID 123456789012345678");
        assert_eq!(DesktopStore::display_detail(&raw), "ID 123****5678");
        // 旧清单里已脱敏的值再次展示保持原样，且会被标记为需要回填原文。
        assert_eq!(
            DesktopStore::display_detail("ID 123****5678"),
            "ID 123****5678"
        );
        assert!(DesktopStore::detail_needs_refresh("ID 123****5678"));
        assert!(!DesktopStore::detail_needs_refresh(&raw));
        assert_eq!(DesktopStore::detail_from(Some(&profile("", ""))), "");
        assert_eq!(DesktopStore::detail_from(None), "");
        assert_eq!(DesktopStore::display_detail(""), "");
    }
}
