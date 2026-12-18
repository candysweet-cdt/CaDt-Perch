//! ZCode 活动套餐领取台账：只存账号稳定键、套餐标识与领取时间，不含 JWT/验证码。
//! 用于幂等防重复提交与界面“已领取”状态；损坏时降级为空台账，不阻断切号。

use crate::core::{clock, secret};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FILE_NAME: &str = "claim-ledger.json";
const KEEP_DAYS: u64 = 90;
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_BACKUPS: usize = 3;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct LedgerEntry {
    pub account_id: String,
    pub plan_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub campaign_id: Option<String>,
    pub claimed_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<u64>,
    #[serde(default)]
    pub already: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct LedgerFile {
    #[serde(default)]
    entries: Vec<LedgerEntry>,
}

pub(super) struct ClaimLedger {
    path: PathBuf,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn cleanup(entries: &mut Vec<LedgerEntry>, now: u64) {
    let cutoff = now.saturating_sub(KEEP_DAYS * 86_400);
    entries.retain(|entry| {
        entry.claimed_at >= cutoff
            && entry
                .ends_at
                .is_none_or(|ends| ends >= now.saturating_sub(86_400))
    });
}

fn local_day(at: SystemTime) -> Option<(u16, u16, u16)> {
    clock::local_date(at)
}

impl ClaimLedger {
    pub fn new(state: &std::path::Path) -> Self {
        Self {
            path: state.join(FILE_NAME),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn load(&self) -> LedgerFile {
        let Ok(meta) = fs::metadata(&self.path) else {
            return LedgerFile::default();
        };
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return LedgerFile::default();
        }
        fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<LedgerFile>(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn entries_for(&self, account_id: &str) -> Vec<LedgerEntry> {
        self.load()
            .entries
            .into_iter()
            .filter(|entry| entry.account_id == account_id)
            .collect()
    }

    pub fn already_claimed(&self, account_id: &str, plan_id: &str) -> bool {
        self.load()
            .entries
            .iter()
            .any(|entry| entry.account_id == account_id && entry.plan_id == plan_id)
    }

    /// 今日已确认领取过任一活动套餐（用于界面签到状态）。
    pub fn claimed_today(&self, account_id: &str, at: SystemTime) -> bool {
        let Some(today) = local_day(at) else {
            return false;
        };
        self.entries_for(account_id).into_iter().any(|entry| {
            UNIX_EPOCH
                .checked_add(Duration::from_secs(entry.claimed_at))
                .and_then(local_day)
                == Some(today)
        })
    }

    pub fn record(
        &self,
        mut entry: LedgerEntry,
    ) -> Result<(), crate::core::platform::PlatformError> {
        if entry.account_id.is_empty() || entry.plan_id.is_empty() {
            return Ok(());
        }
        let now = now_secs();
        if entry.claimed_at == 0 {
            entry.claimed_at = now;
        }
        let mut file = self.load();
        file.entries.retain(|existing| {
            !(existing.account_id == entry.account_id && existing.plan_id == entry.plan_id)
        });
        file.entries.push(entry);
        cleanup(&mut file.entries, now);
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|_| crate::core::platform::PlatformError::System)?;
        }
        let mut bytes = serde_json::to_vec_pretty(&file).map_err(|_| {
            crate::core::platform::PlatformError::Message("无法保存领取台账。".into())
        })?;
        bytes.push(b'\n');
        secret::write_with_backup(&self.path, &bytes, KEEP_BACKUPS)?;
        Ok(())
    }

    pub fn clear_account(
        &self,
        account_id: &str,
    ) -> Result<(), crate::core::platform::PlatformError> {
        let mut file = self.load();
        let before = file.entries.len();
        file.entries.retain(|entry| entry.account_id != account_id);
        if file.entries.len() == before {
            return Ok(());
        }
        let mut bytes = serde_json::to_vec_pretty(&file).map_err(|_| {
            crate::core::platform::PlatformError::Message("无法保存领取台账。".into())
        })?;
        bytes.push(b'\n');
        secret::write_with_backup(&self.path, &bytes, KEEP_BACKUPS)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::crypto;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-zcode-ledger-{}",
            crypto::hex_lower(&crypto::random_bytes(4).unwrap())
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_dedupes_and_scopes_by_account() {
        let dir = temp_dir();
        let ledger = ClaimLedger::new(&dir);
        ledger
            .record(LedgerEntry {
                account_id: "a".into(),
                plan_id: "p1".into(),
                campaign_id: Some("c1".into()),
                claimed_at: 1_800_000_000,
                ends_at: None,
                already: false,
            })
            .unwrap();
        assert!(ledger.already_claimed("a", "p1"));
        assert!(!ledger.already_claimed("b", "p1"));
        assert_eq!(ledger.entries_for("a").len(), 1);
        ledger
            .record(LedgerEntry {
                account_id: "a".into(),
                plan_id: "p1".into(),
                campaign_id: None,
                claimed_at: 1_800_000_100,
                ends_at: None,
                already: true,
            })
            .unwrap();
        assert_eq!(ledger.entries_for("a").len(), 1);
        assert!(ledger.entries_for("a")[0].already);
        ledger.clear_account("a").unwrap();
        assert!(ledger.entries_for("a").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_ledger_degrades_without_blocking() {
        let dir = temp_dir();
        let path = dir.join(FILE_NAME);
        fs::write(&path, b"{broken").unwrap();
        let ledger = ClaimLedger::new(&dir);
        assert!(!ledger.already_claimed("a", "p1"));
        ledger
            .record(LedgerEntry {
                account_id: "a".into(),
                plan_id: "p1".into(),
                campaign_id: None,
                claimed_at: now_secs(),
                ends_at: None,
                already: false,
            })
            .unwrap();
        assert!(ledger.already_claimed("a", "p1"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn claimed_today_uses_local_calendar_day() {
        let dir = temp_dir();
        let ledger = ClaimLedger::new(&dir);
        let now = SystemTime::now();
        let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        ledger
            .record(LedgerEntry {
                account_id: "a".into(),
                plan_id: "p1".into(),
                campaign_id: None,
                claimed_at: now_secs,
                ends_at: None,
                already: false,
            })
            .unwrap();
        assert!(ledger.claimed_today("a", now));
        let _ = fs::remove_dir_all(&dir);
    }
}
