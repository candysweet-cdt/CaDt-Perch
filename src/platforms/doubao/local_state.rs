//! 只读探测豆包客户端 `Local State` 与 Cookie 数据库是否存在。
//! 只判断设备字段与文件存在性，不读取 Cookie 值、不解密客户端存储、不保存设备号。

use super::paths::Locations;
use serde_json::Value;
use std::{fs, path::Path};

const LOCAL_STATE_MAX: u64 = 1024 * 1024;
const MAX_PROFILE_DIRS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Probe {
    pub(crate) local_state_present: bool,
    pub(crate) device_field_present: bool,
    pub(crate) cookie_database_present: bool,
}

impl Probe {
    pub(crate) const fn has_client_data(self) -> bool {
        self.local_state_present || self.cookie_database_present || self.device_field_present
    }
}

/// 只读检查候选 `User Data` 目录；读取失败按未发现降级，不返回错误。
pub(crate) fn probe(locations: &Locations) -> Probe {
    let mut out = Probe::default();
    for root in locations.user_data_roots() {
        let state_path = root.join("Local State");
        if let Some(bytes) = read_small(&state_path, LOCAL_STATE_MAX) {
            out.local_state_present = true;
            if parse_device_present(&bytes).unwrap_or(false) {
                out.device_field_present = true;
            }
        } else if state_path.is_file() {
            // 文件存在但不可读或过大时只记为存在，不猜测其中内容。
            out.local_state_present = true;
        }
        if has_cookie_database(&root) {
            out.cookie_database_present = true;
        }
    }
    out
}

/// 仅判断 `aha.device.device_id` 是否为合法非空字段，不返回也不保留原值。
pub(crate) fn parse_device_present(raw: &[u8]) -> Result<bool, ()> {
    let value: Value = serde_json::from_slice(raw).map_err(|_| ())?;
    Ok(match value.pointer("/aha/device/device_id") {
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
        }
        Some(Value::Number(number)) => number.as_u64().is_some(),
        _ => false,
    })
}

fn read_small(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    fs::read(path).ok()
}

fn has_cookie_database(root: &Path) -> bool {
    let direct = [
        root.join("Network").join("Cookies"),
        root.join("Default").join("Network").join("Cookies"),
    ];
    if direct.iter().any(|path| nonempty_file(path)) {
        return true;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    entries
        .flatten()
        .take(MAX_PROFILE_DIRS)
        .map(|entry| entry.path())
        .any(|profile| profile.is_dir() && nonempty_file(&profile.join("Network").join("Cookies")))
}

fn nonempty_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platforms::doubao::paths::Locations;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-doubao-local-{name}-{}",
                crate::core::secret::random_hex(6).expect("random")
            ));
            fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, bytes).expect("write fixture");
    }

    #[test]
    fn device_field_parser_accepts_synthetic_string_and_number_only() {
        let text = br#"{"aha":{"device":{"device_id":"synthetic-fixture-device"}}}"#;
        assert_eq!(parse_device_present(text), Ok(true));
        assert_eq!(
            parse_device_present(br#"{"aha":{"device":{"device_id":123456}}}"#),
            Ok(true)
        );
        for raw in [
            br#"{}"#.as_slice(),
            br#"{"aha":{"device":{"device_id":""}}}"#.as_slice(),
            br#"{"aha":{"device":{"device_id":null}}}"#.as_slice(),
            br#"{"aha":{"device":{"device_id":"line\nbreak"}}}"#.as_slice(),
        ] {
            assert_eq!(parse_device_present(raw), Ok(false));
        }
        assert_eq!(parse_device_present(b"not-json"), Err(()));
    }

    #[test]
    fn probe_reads_only_existence_and_does_not_expose_device_value() {
        let temp = TempDir::new("probe");
        let local = temp.0.join("local");
        let roaming = temp.0.join("roaming");
        let state = temp.0.join("state");
        let user_data = local.join("DoubaoWork").join("User Data");
        let marker = "synthetic-device-value-must-not-appear";
        write(
            &user_data.join("Local State"),
            format!(r#"{{"aha":{{"device":{{"device_id":"{marker}"}}}}}}"#).as_bytes(),
        );
        write(
            &user_data.join("Default").join("Network").join("Cookies"),
            b"fixture",
        );
        let locations = Locations::for_test(local, roaming, state);
        let probe = probe(&locations);
        assert!(probe.local_state_present);
        assert!(probe.device_field_present);
        assert!(probe.cookie_database_present);
        assert!(probe.has_client_data());
        assert!(!format!("{probe:?}").contains(marker));
    }

    #[test]
    fn probe_degrades_when_files_are_missing_or_invalid() {
        let temp = TempDir::new("missing");
        let locations = Locations::for_test(
            temp.0.join("local"),
            temp.0.join("roaming"),
            temp.0.join("state"),
        );
        assert_eq!(probe(&locations), Probe::default());

        let user_data = temp.0.join("local").join("Doubao").join("User Data");
        write(&user_data.join("Local State"), b"invalid-json");
        let probe = probe(&locations);
        assert!(probe.local_state_present);
        assert!(!probe.device_field_present);
        assert!(!probe.cookie_database_present);
        assert!(probe.has_client_data());
    }
}
