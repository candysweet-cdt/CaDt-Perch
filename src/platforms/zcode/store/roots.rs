//! ZCode 数据根目录换址后的快照转换。
//! 快照里的 `enc:v2:os` 信封与保存时的凭据文件路径绑定（系统密钥按路径哈希存放在
//! Windows 凭据管理器）。客户端把数据目录迁走再迁回、或改到第三处之后，旧快照在当前
//! 目录的密钥下解不开；栖木记下自己见过的数据根目录，读快照时按这些线索找回原密钥。

use super::*;
use std::path::{Component, Prefix};

/// 栖木见过的数据根目录（最近的在最后）。只存本机目录路径，不含凭据。
const ROOTS_FILE: &str = "data-roots.json";
const ROOTS_MAX: usize = 8;
const ROOTS_FILE_MAX: u64 = 16 * 1024;
/// 单条线索的长度上限；正常的数据目录远短于此，超长的不当作线索。
const ROOT_TEXT_MAX: usize = 1024;
/// 重定向目录下，没有任何已知目录能解开这份快照时的提示。
const UNREADABLE: &str =
    "此账号的登录凭据无法在当前的 ZCode 数据目录解开。请在 ZCode 中重新登录该账号后导入。";

/// 读出已知的数据根目录。这只是线索文件：损坏或被改写时只保留本机盘符路径。
fn read_roots(path: &Path) -> Vec<String> {
    read_limited(path, ROOTS_FILE_MAX)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|root| root.len() <= ROOT_TEXT_MAX && is_local_root(root))
        .take(ROOTS_MAX)
        .collect()
}

/// 只认「盘符 + 根目录」开头的路径：线索可能被改写，不能据此去读网络位置上的文件。
fn is_local_root(text: &str) -> bool {
    let mut parts = Path::new(text).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Prefix(prefix)), Some(Component::RootDir))
            if matches!(prefix.kind(), Prefix::Disk(_))
    )
}

/// 逐个候选取密钥解封并核对账号身份，命中一个就用目标密钥重新封装。
/// 没有候选能完整解开且身份相符时返回 `None`。
fn rebind_among(
    key: &str,
    credentials: &Value,
    candidates: Vec<CredCipher>,
    target: Option<[u8; 32]>,
) -> Option<Value> {
    candidates
        .into_iter()
        .find_map(|previous| transfer::rebind_snapshot(key, credentials, &previous, target).ok())
}

impl AccountStore {
    /// 持锁期间调用：把当前数据根目录记入已知列表，供日后换目录时找回旧快照的密钥。
    /// 只是线索，写不进去也不影响当前操作。
    pub(super) fn note_data_root(&self) {
        let current = self.locations.data_root.to_string_lossy().into_owned();
        if !is_local_root(&current) {
            return;
        }
        let path = self.locations.state.join(ROOTS_FILE);
        let mut roots = read_roots(&path);
        if roots.last().is_some_and(|seen| seen == &current) {
            return;
        }
        roots.retain(|seen| seen != &current);
        roots.push(current);
        if roots.len() > ROOTS_MAX {
            roots.drain(..roots.len() - ROOTS_MAX);
        }
        if let Ok(bytes) = serde_json::to_vec(&roots) {
            let _ = write_managed(&path, &bytes);
        }
    }

    /// 旧快照可能保存过的凭据文件位置，按可能性排列：默认目录在前（旧版只认它），
    /// 其后是栖木见过的其他数据根目录，最近的在前。当前目录的密钥已经试过，不再列入。
    fn previous_ciphers(&self) -> Vec<CredCipher> {
        let active = self.locations.credentials().to_string_lossy().into_owned();
        let mut paths = vec![
            Locations::credentials_under(&self.locations.home)
                .to_string_lossy()
                .into_owned(),
        ];
        paths.extend(
            read_roots(&self.locations.state.join(ROOTS_FILE))
                .into_iter()
                .rev()
                .map(|root| {
                    Locations::credentials_under(Path::new(&root))
                        .to_string_lossy()
                        .into_owned()
                }),
        );
        let mut seen = vec![active];
        let mut ciphers = Vec::new();
        for path in paths {
            if seen.contains(&path) {
                continue;
            }
            seen.push(path.clone());
            ciphers.push(self.cred_cipher(PathBuf::from(path)));
        }
        ciphers
    }

    /// 快照在当前目录的密钥下解不开时，找回原目录的密钥解封，核对账号身份后在内存里
    /// 用当前目录的系统密钥重新封装，不改原快照。默认目录下没有线索可循时沿用原样返回；
    /// 重定向目录下则明确拒绝，不把解不开的凭据写给客户端。
    pub(super) fn rebind_from_previous_root(
        &self,
        key: &str,
        snapshot: &mut Snapshot,
    ) -> Result<(), PlatformError> {
        let active = self.cipher();
        if !transfer::has_foreign_envelope(&snapshot.credentials, &active) {
            return Ok(());
        }
        snapshot.credentials = match rebind_among(
            key,
            &snapshot.credentials,
            self.previous_ciphers(),
            self.os_key(active.credentials_path()),
        ) {
            Some(credentials) => credentials,
            None if self.locations.data_root == self.locations.home => return Ok(()),
            None => return Err(PlatformError::Message(UNREADABLE.into())),
        };
        Ok(())
    }

    /// 测试夹具：按凭据文件路径注入系统密钥（`None` 表示该路径没有密钥），
    /// 不读写真实的 Windows 凭据管理器。
    #[cfg(test)]
    pub(super) fn with_os_keys(
        locations: Locations,
        os_keys: &[(PathBuf, Option<[u8; 32]>)],
    ) -> Self {
        Self {
            locations,
            os_keys: Some(
                os_keys
                    .iter()
                    .map(|(path, key)| (path.to_string_lossy().into_owned(), *key))
                    .collect(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::Edition;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-zcode-roots-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 夹具：把字符串字段封成给定系统密钥的 `enc:v2:os` 信封，等同客户端在该目录下写出的样子。
    fn sealed(key: [u8; 32], value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(cipher::encrypt_v2(&key, "os", text).unwrap()),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(name, value)| (name.clone(), sealed(key, value)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn login(uid: &str) -> Value {
        json!({
            "oauth:active_provider": "zai_cn",
            "zcodejwttoken": format!("token-{uid}"),
            "oauth:zai_cn:access_token": format!("access-{uid}"),
            "oauth:zai_cn:user_info": json!({
                "user_id": uid,
                "name": uid,
                "email": format!("{uid}@example.com"),
            })
            .to_string(),
            "oauth:session_revision": "1",
        })
    }

    fn setting(home: &Path, data_base_dir: Option<&Path>) {
        let path = home.join(".zcode").join("v2").join("setting.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let value = match data_base_dir {
            Some(dir) => json!({"dataBaseDir": dir}),
            None => json!({}),
        };
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    fn candidates(store: &AccountStore) -> Vec<PathBuf> {
        store
            .previous_ciphers()
            .iter()
            .map(|cipher| cipher.credentials_path().to_path_buf())
            .collect()
    }

    #[test]
    fn only_local_drive_roots_are_hints() {
        assert!(is_local_root(r"D:\zcode-data"));
        assert!(is_local_root(r"C:\"));
        // 相对路径、不带根目录的盘符、网络路径都不当作线索。
        for text in [
            r"..\moved",
            r"C:moved",
            r"\\server\share\moved",
            r"\\?\C:\moved",
            "",
        ] {
            assert!(!is_local_root(text), "{text}");
        }

        // 线索文件被改写时只留下可用的条目；过长的条目同样丢弃。
        let dir = TempDir::new("hints");
        let file = dir.0.join(ROOTS_FILE);
        let good = r"D:\zcode-data";
        let entries = json!([
            r"\\server\share\x",
            r"..\rel",
            good,
            r"C:rel",
            format!(r"C:\{}", "a".repeat(ROOT_TEXT_MAX)),
        ]);
        fs::write(&file, serde_json::to_vec(&entries).unwrap()).unwrap();
        assert_eq!(read_roots(&file), [good]);
    }

    #[test]
    fn rebind_tries_each_previous_root_until_the_identity_matches() {
        let key = cipher::key_for("zai_cn", "uid-a").unwrap();
        let saved = sealed([7; 32], &login("uid-a"));
        let with =
            |key: [u8; 32]| CredCipher::for_test(PathBuf::new(), PathBuf::new(), Some(key), None);

        // 无关的目录解不开，命中之前保存这份快照的目录（密钥 7）后换成当前目录的密钥（3）。
        let rebound = rebind_among(
            &key,
            &saved,
            vec![with([9; 32]), with([7; 32])],
            Some([3; 32]),
        )
        .unwrap();
        assert_eq!(
            with([3; 32]).jwt_token(&rebound).as_deref(),
            Some("token-uid-a")
        );
        assert_eq!(cipher::identify(&rebound, &with([3; 32])).unwrap().key, key);

        // 身份对不上、当前目录没有系统密钥、没有候选能解开：都不转换。
        assert!(rebind_among("other", &saved, vec![with([7; 32])], Some([3; 32])).is_none());
        assert!(rebind_among(&key, &saved, vec![with([7; 32])], None).is_none());
        assert!(rebind_among(&key, &saved, vec![with([9; 32])], Some([3; 32])).is_none());
        assert!(rebind_among(&key, &saved, Vec::new(), Some([3; 32])).is_none());
    }

    #[test]
    fn seen_roots_default_first_then_newest_first_and_never_the_active_one() {
        let dir = TempDir::new("order");
        let home = dir.0.join("home");
        let state = dir.0.join("state");
        fs::create_dir_all(&home).unwrap();
        let moved = dir.0.join("moved");
        let other = dir.0.join("other");
        let open = |data_base_dir: Option<&Path>| {
            setting(&home, data_base_dir);
            AccountStore::new(Locations::test_locations(
                home.clone(),
                state.clone(),
                Edition::China,
            ))
        };
        let roots_file = state.join(ROOTS_FILE);
        let texts = |store: &AccountStore| {
            candidates(store)
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        // 没持过锁就没有线索文件：只剩默认目录。
        let on_moved = open(Some(&moved));
        assert_eq!(
            texts(&on_moved),
            [Locations::credentials_under(&home)
                .to_string_lossy()
                .into_owned()]
        );
        assert!(!roots_file.exists());

        // 每次持锁都记下当前目录；目录没变时不改写（不会产生备份）。
        drop(on_moved.acquire_lock().unwrap());
        assert_eq!(
            read_roots(&roots_file),
            [moved.to_string_lossy().into_owned()]
        );
        drop(on_moved.acquire_lock().unwrap());
        assert!(!state.join("data-roots.json.1.bak").exists());

        let on_other = open(Some(&other));
        drop(on_other.acquire_lock().unwrap());
        assert_eq!(
            texts(&on_other),
            [
                Locations::credentials_under(&home)
                    .to_string_lossy()
                    .into_owned(),
                Locations::credentials_under(&moved)
                    .to_string_lossy()
                    .into_owned(),
            ]
        );

        // 迁回默认目录：默认目录就是当前目录，不再列为候选，其余最近的在前。
        let back = open(None);
        drop(back.acquire_lock().unwrap());
        assert_eq!(
            texts(&back),
            [
                Locations::credentials_under(&other)
                    .to_string_lossy()
                    .into_owned(),
                Locations::credentials_under(&moved)
                    .to_string_lossy()
                    .into_owned(),
            ]
        );

        // 线索条数有上限，超出时淘汰最旧的。
        let mut latest = String::new();
        for index in 0..ROOTS_MAX + 2 {
            latest = dir
                .0
                .join(format!("root-{index}"))
                .to_string_lossy()
                .into_owned();
            open(Some(Path::new(&latest))).note_data_root();
        }
        let roots = read_roots(&roots_file);
        assert_eq!(roots.len(), ROOTS_MAX);
        assert_eq!(roots.last(), Some(&latest));
    }

    #[test]
    fn snapshots_follow_the_client_between_data_roots_both_ways() {
        let dir = TempDir::new("rebind");
        let home = dir.0.join("home");
        let state = dir.0.join("state");
        let moved = dir.0.join("moved");
        let default_key = [3u8; 32];
        let moved_key = [7u8; 32];
        let keys = [
            (Locations::credentials_under(&home), Some(default_key)),
            (Locations::credentials_under(&moved), Some(moved_key)),
        ];
        let open = |data_base_dir: Option<&Path>| {
            setting(&home, data_base_dir);
            AccountStore::with_os_keys(
                Locations::test_locations(home.clone(), state.clone(), Edition::China),
                &keys,
            )
        };
        // 客户端在某个目录下登录后写出的凭据文件。
        let client_logs_in = |store: &AccountStore, key: [u8; 32], uid: &str| {
            let path = store.locations().credentials();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                serde_json::to_vec(&sealed(key, &login(uid))).unwrap(),
            )
            .unwrap();
        };
        let live_token = |store: &AccountStore| {
            let live: Value =
                serde_json::from_slice(&fs::read(store.locations().credentials()).unwrap())
                    .unwrap();
            store.cipher().jwt_token(&live)
        };

        // 默认目录下登录 A 并保存。
        let on_default = open(None);
        client_logs_in(&on_default, default_key, "a");
        let first = on_default.sync_current(true).unwrap().unwrap();

        // 迁到别的目录后切回 A：快照仍由默认目录的密钥保护，写入前换成新目录的密钥。
        let on_moved = open(Some(&moved));
        client_logs_in(&on_moved, moved_key, "b");
        let second = on_moved.sync_current(true).unwrap().unwrap();
        on_moved.write_for_switch(&first).unwrap();
        assert_eq!(live_token(&on_moved).as_deref(), Some("token-a"));

        // 再迁回默认目录后切回 B：B 的快照是在另一个目录下保存的，反向也要换回来。
        let back = open(None);
        back.write_for_switch(&second).unwrap();
        assert_eq!(live_token(&back).as_deref(), Some("token-b"));

        // 没有线索可循时沿用原行为：默认目录下原样返回，重定向目录下明确拒绝。
        fs::remove_file(state.join(ROOTS_FILE)).unwrap();
        let orphan = back.saved_snapshot(&second).unwrap();
        assert!(transfer::has_foreign_envelope(
            &orphan.credentials,
            &back.cipher()
        ));
        let on_other = open(Some(&dir.0.join("other")));
        let error = on_other.saved_snapshot(&second).unwrap_err();
        assert!(error.to_string().contains("重新登录"));
    }
}
