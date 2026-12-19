//! 会话保留结果记录：只写计数与简短原因，不含会话内容或账号标识。

use super::super::paths::Locations;
use crate::core::{model::Edition, secret};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

const STATUS_FILE: &str = "session-preserve-status.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Status {
    pub at: u64,
    pub ok: bool,
    pub detail: String,
}

pub(crate) fn status_path(locations: &Locations) -> PathBuf {
    locations.state.join(STATUS_FILE)
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn write_status(locations: &Locations, _edition: Edition, ok: bool, detail: &str) {
    let status = Status {
        at: unix_secs(),
        ok,
        detail: detail.to_owned(),
    };
    let Ok(bytes) = serde_json::to_vec_pretty(&status) else {
        return;
    };
    let _ = secret::write_atomic(&status_path(locations), &bytes);
}

/// 设置页用：读取两区服里最近一次会话保留结果（只含计数与简短原因）。
pub(crate) fn status_summary() -> Option<String> {
    let root = secret::state_dir().ok()?.join("workbuddy");
    summarize(&root)
}

fn summarize(root: &std::path::Path) -> Option<String> {
    let mut best: Option<(u64, &'static str, String)> = None;
    for tag in ["cn", "intl"] {
        let path = root.join(tag).join(STATUS_FILE);
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let Ok(status) = serde_json::from_slice::<Status>(&bytes) else {
            continue;
        };
        if best.as_ref().is_none_or(|(at, _, _)| status.at >= *at) {
            let label = if tag == "cn" {
                "国内版"
            } else {
                "国际版"
            };
            best = Some((status.at, label, status.detail));
        }
    }
    let (_, label, detail) = best?;
    Some(format!("最近一次（{label}）：{detail}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn write(root: &std::path::Path, tag: &str, bytes: &[u8]) {
        let dir = root.join(tag);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(STATUS_FILE), bytes).unwrap();
    }

    #[test]
    fn summary_picks_latest_edition_and_skips_corrupt_files() {
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "cadt-perch-preserve-status-{}-{}",
            std::process::id(),
            secret::random_hex(3).unwrap_or_default()
        ));
        let root = dir.join("workbuddy");
        assert_eq!(summarize(&root), None);

        write(
            &root,
            "cn",
            br#"{"at":100,"ok":true,"detail":"\u56fd\u5185\u65e7\u7ed3\u679c"}"#,
        );
        write(&root, "intl", b"{not json");
        assert_eq!(
            summarize(&root).as_deref(),
            Some("最近一次（国内版）：国内旧结果")
        );

        write(
            &root,
            "intl",
            br#"{"at":200,"ok":false,"detail":"\u56fd\u9645\u65b0\u7ed3\u679c"}"#,
        );
        assert_eq!(
            summarize(&root).as_deref(),
            Some("最近一次（国际版）：国际新结果")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
