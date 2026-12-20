//! MiniMax 桌面账号库的整库导出与导入。
//! 导出文本含令牌明文，只在用户确认后写出；导入先逐行校验，全部通过后才持锁写入，
//! 任何一行无效都不会留下半成品。只迁移桌面账号：CLI 独立配置只是外部目录的引用，不在此列。
//! auth.json 的记录键由本机 home 路径派生，导入时按本机 home 重新计算，令牌字段原样保留。

use super::*;
use crate::platforms::minimax::switch;
use serde_json::{Value, json};

const DOC_VERSION: u64 = 1;
const PLATFORM: &str = "minimax";
const DETAIL_MAX: usize = 120;
const EPOCH_MAX: usize = 128;
const ALIAS_REASON: &str = "的别名应为 1–80 个可见字符";
const DETAIL_REASON: &str = "的副标题应为不超过 120 个可见字符";
const EPOCH_REASON: &str = "的登录纪元与登录文件不一致";
const FILES_REASON: &str = "的登录文件不完整";

/// 已通过校验、等待写入的一行。不含 Debug：两个字节缓冲里是登录令牌。
struct Planned {
    login_epoch: String,
    auth_bytes: Vec<u8>,
    state_bytes: Vec<u8>,
    alias: Option<String>,
    detail: String,
}

fn message(text: &str) -> PlatformError {
    PlatformError::Message(text.into())
}

fn row_error(number: usize, reason: &str) -> PlatformError {
    message(&format!("第 {number} 项{reason}，未导入任何账号。"))
}

fn unreadable() -> PlatformError {
    message("有桌面账号的登录快照无法读取，未导出。请先在客户端重新登录该账号，或解绑后再试。")
}

/// 导入文件 → 账号行：接受整库文档、行数组或单个账号对象。
/// 声明了版本、平台或区服但与本库不符的文件直接拒绝，不去猜它的含义。
fn payload_rows(payload: &str, edition: Edition) -> Result<Vec<Value>, PlatformError> {
    let value: Value = serde_json::from_str(payload.trim_start_matches('\u{feff}'))
        .map_err(|_| message("导入文件不是有效的 JSON。"))?;
    if let Some(map) = value.as_object() {
        let version = map.get("version").filter(|value| !value.is_null());
        if version.is_some_and(|value| value.as_u64() != Some(DOC_VERSION)) {
            return Err(message("导入文件的版本无法识别，请更新栖木后再试。"));
        }
        if map
            .get("platform")
            .and_then(Value::as_str)
            .is_some_and(|platform| platform != PLATFORM)
        {
            return Err(message("导入文件不是 MiniMax 桌面账号文件。"));
        }
        // 区服标记与快照文件里的 `edition` 字段同口径（`cn` / `en`）。
        if map
            .get("edition")
            .and_then(Value::as_str)
            .is_some_and(|tag| tag != auth::region(edition))
        {
            return Err(message(
                "导入文件来自另一区服的 MiniMax Code，请切换到对应区服后再导入。",
            ));
        }
    }
    Ok(match &value {
        Value::Array(list) => list.clone(),
        Value::Object(map) if map.contains_key("accounts") => map
            .get("accounts")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| message("导入文件的 accounts 格式不正确。"))?,
        Value::Object(_) => vec![value.clone()],
        _ => return Err(message("导入文件不是 MiniMax 桌面账号文件。")),
    })
}

/// 导出文件里的 auth.json 来自另一台机器：记录键由那台机器的 home 路径派生，
/// 客户端在本机只认按本机 home 计算的键。这里按 `build_device_files` 的结构重建 auth.json——
/// 只保留这一条登录记录并换成键；记录内的令牌、代次与登录纪元原样不动，不伪造任何字段。
/// `epoch` 存在时用它挑记录；挑不出唯一一条带访问令牌的记录就返回 None。
fn rekey(auth: &Value, epoch: Option<&str>, home: &Path, edition: Edition) -> Option<Vec<u8>> {
    let records = auth.get("records")?.as_object()?;
    let mut candidates: Vec<(&String, &Value)> = records
        .iter()
        .filter(|(_, record)| {
            record.as_object().is_some_and(|record| {
                record
                    .get("accessToken")
                    .and_then(Value::as_str)
                    .is_some_and(|token| !token.is_empty())
            })
        })
        .collect();
    if let Some(epoch) = epoch {
        candidates
            .retain(|(_, record)| record.get("loginEpoch").and_then(Value::as_str) == Some(epoch));
    }
    let [(_, record)] = candidates[..] else {
        return None;
    };
    let key = auth::record_key(home, edition).ok()?;
    let mut out = auth.clone();
    out["records"] = json!({ key: record });
    serde_json::to_vec_pretty(&out).ok()
}

/// 解析一个账号的快照文件；不完整时给出整行拒绝的理由，不带出令牌内容。
fn parse_files(
    home: &Path,
    edition: Edition,
    auth_bytes: Vec<u8>,
    state_bytes: Vec<u8>,
) -> Result<auth::Live, PlatformError> {
    auth::parse_snapshot_files(home, edition, auth_bytes, state_bytes)
        .ok()
        .flatten()
        .ok_or_else(|| message("登录文件不完整。"))
}

impl DesktopStore {
    fn plan_row(&self, item: &Value, number: usize) -> Result<Planned, PlatformError> {
        let invalid = || row_error(number, "不是有效的 MiniMax 桌面登录");
        let auth = item
            .get("auth")
            .filter(|value| value.is_object())
            .ok_or_else(invalid)?;
        let state = item
            .get("state")
            .filter(|value| value.is_object())
            .ok_or_else(invalid)?;
        let alias = match item.get("alias").filter(|value| !value.is_null()) {
            None => None,
            Some(Value::String(text)) => match text.trim() {
                "" => None,
                text if valid_label(text) => Some(text.to_owned()),
                _ => return Err(row_error(number, ALIAS_REASON)),
            },
            Some(_) => return Err(row_error(number, ALIAS_REASON)),
        };
        let detail = match item.get("detail").filter(|value| !value.is_null()) {
            None => "",
            Some(Value::String(text)) => match text.trim() {
                text if text.chars().count() <= DETAIL_MAX
                    && !text.chars().any(char::is_control) =>
                {
                    text
                }
                _ => return Err(row_error(number, DETAIL_REASON)),
            },
            Some(_) => return Err(row_error(number, DETAIL_REASON)),
        };
        let epoch = match item.get("login_epoch").filter(|value| !value.is_null()) {
            None => None,
            Some(Value::String(text)) => match text.trim() {
                "" => None,
                text if text.chars().count() <= EPOCH_MAX
                    && !text.chars().any(char::is_control) =>
                {
                    Some(text)
                }
                _ => return Err(row_error(number, EPOCH_REASON)),
            },
            Some(_) => return Err(row_error(number, EPOCH_REASON)),
        };
        let auth_bytes = rekey(auth, epoch, &self.home, self.edition)
            .ok_or_else(|| row_error(number, FILES_REASON))?;
        let state_bytes = serde_json::to_vec_pretty(state).map_err(|_| invalid())?;
        // 与读取、切换同一口径校验：记录在本机键下找得到，令牌、代次与到期时间和状态文件一致。
        let live = parse_files(
            &self.home,
            self.edition,
            auth_bytes.clone(),
            state_bytes.clone(),
        )
        .map_err(|_| row_error(number, FILES_REASON))?;
        if live.login_epoch.is_empty()
            || live.login_epoch.chars().count() > EPOCH_MAX
            || live.login_epoch.chars().any(char::is_control)
        {
            return Err(row_error(number, EPOCH_REASON));
        }
        if epoch.is_some_and(|epoch| epoch != live.login_epoch) {
            return Err(row_error(number, EPOCH_REASON));
        }
        Ok(Planned {
            login_epoch: live.login_epoch,
            auth_bytes,
            state_bytes,
            alias,
            detail: detail.to_owned(),
        })
    }

    /// 逐行校验并按登录纪元去重；这里不写任何文件。同一账号重复出现时保留最后一行，
    /// 与逐行导入时后者覆盖前者一致。
    fn plan_import(&self, payload: &str) -> Result<Vec<Planned>, PlatformError> {
        let mut plan = Vec::new();
        for (index, item) in payload_rows(payload, self.edition)?.into_iter().enumerate() {
            let incoming = self.plan_row(&item, index + 1)?;
            match plan
                .iter()
                .position(|kept: &Planned| kept.login_epoch == incoming.login_epoch)
            {
                Some(at) => plan[at] = incoming,
                None => plan.push(incoming),
            }
        }
        if plan.is_empty() {
            return Err(message("导入文件里没有账号。"));
        }
        Ok(plan)
    }

    /// 本地快照的令牌代次；读不出或解析不了时为 None。
    fn local_generation(&self, id: &str) -> Option<u64> {
        let snapshot = self.read_snapshot(id).ok()?;
        parse_files(
            &self.home,
            self.edition,
            snapshot.auth_bytes,
            snapshot.state_bytes,
        )
        .ok()
        .map(|live| live.generation)
    }

    /// 导出全部桌面账号。读不出的快照会让整次导出失败：静默跳过会让用户以为备份完整，
    /// 其实少了一个账号。
    pub fn export_accounts(&self) -> Result<String, PlatformError> {
        let mut rows = Vec::new();
        for entry in self.manifest()? {
            let snapshot = self.read_snapshot(&entry.id).map_err(|_| unreadable())?;
            let live = parse_files(
                &self.home,
                self.edition,
                snapshot.auth_bytes.clone(),
                snapshot.state_bytes.clone(),
            )
            .map_err(|_| unreadable())?;
            let auth: Value =
                serde_json::from_slice(&snapshot.auth_bytes).map_err(|_| unreadable())?;
            let state: Value =
                serde_json::from_slice(&snapshot.state_bytes).map_err(|_| unreadable())?;
            // 只导出这个账号自己的那一条登录记录：auth.json 里可能还有同一台机器上
            // 其他客户端的记录，它们与这个账号无关。
            let record = auth
                .get("records")
                .and_then(|records| records.get(&live.key))
                .filter(|record| record.is_object())
                .ok_or_else(unreadable)?;
            let key = live.key;
            rows.push(json!({
                "alias": entry.alias,
                "detail": entry.detail,
                "login_epoch": entry.login_epoch,
                "auth": {
                    "schemaVersion": auth.get("schemaVersion").cloned().unwrap_or(json!(1)),
                    "records": { key: record },
                },
                "state": state,
            }));
        }
        let doc = json!({
            "version": DOC_VERSION,
            "platform": PLATFORM,
            "edition": auth::region(self.edition),
            "exported_at": auth::now_ms() / 1000,
            "accounts": rows,
        });
        serde_json::to_string_pretty(&doc).map_err(|_| message("导出内容无法序列化。"))
    }

    /// 导入账号文件，返回新增或更新的账号数。全部行校验通过后才开始写入，
    /// 并与切换账号互斥（同一把每区服文件锁）。
    pub fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        let plan = self.plan_import(payload)?;
        let _lock = switch::acquire(self)?;
        for row in &plan {
            self.add_from_files(
                &row.auth_bytes,
                &row.state_bytes,
                row.alias.as_deref(),
                &row.detail,
            )?;
        }
        Ok(plan.len())
    }

    /// 从导出文件里的一对登录文件写入账号库（与 `add_from_grant` 同一落盘流程）。
    /// `auth_bytes` 必须已按本机 home 重新计算记录键。同一 `loginEpoch` 已存在时更新那条条目并
    /// 返回它的 id；调用方持有 `switch::acquire` 的锁。
    ///
    /// 刷新令牌一次性轮换：本地快照的代次不低于导入值，说明导入的是旧令牌（早已被轮换作废），
    /// 这时不覆盖令牌，只按需更新别名与副标题。
    fn add_from_files(
        &self,
        auth_bytes: &[u8],
        state_bytes: &[u8],
        alias: Option<&str>,
        detail: &str,
    ) -> Result<String, PlatformError> {
        let live = parse_files(
            &self.home,
            self.edition,
            auth_bytes.to_vec(),
            state_bytes.to_vec(),
        )?;
        let mut entries = self.manifest()?;
        if let Some(entry) = entries
            .iter_mut()
            .find(|entry| entry.login_epoch == live.login_epoch)
        {
            let id = entry.id.clone();
            if self
                .local_generation(&id)
                .is_none_or(|local| local < live.generation)
            {
                self.write_snapshot_file(&id, &entry.login_epoch, auth_bytes, state_bytes)?;
            }
            if let Some(alias) = alias.filter(|alias| *alias != entry.alias) {
                entry.alias = alias.to_owned();
            }
            if Self::detail_needs_refresh(&entry.detail) && !detail.is_empty() {
                entry.detail = detail.to_owned();
            }
            self.save_manifest(&entries)?;
            return Ok(id);
        }
        let id = self.next_id(&entries)?;
        let entry = Entry {
            alias: alias
                .map(str::to_owned)
                .unwrap_or_else(|| Self::alias_from(None, &id)),
            detail: detail.to_owned(),
            login_epoch: live.login_epoch,
            last_ms: None,
            id: id.clone(),
        };
        self.write_snapshot_file(&entry.id, &entry.login_epoch, auth_bytes, state_bytes)?;
        entries.push(entry);
        if let Err(error) = self.save_manifest(&entries) {
            // 清单没写成就不让快照成为无主文件。
            let _ = fs::remove_file(self.snapshot_path(&id));
            return Err(error);
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-minimax-transfer-{name}-{}-{}",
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

    fn store(dir: &TempDir, edition: Edition) -> DesktopStore {
        DesktopStore::new(&dir.0.join("home"), edition)
    }

    fn grant(access: &str, refresh: &str) -> auth::Grant {
        auth::Grant {
            access: access.into(),
            refresh: refresh.into(),
            expires_in: 3600,
        }
    }

    /// 相当于设备码登录后写入账号库。返回条目 id。
    fn add(store: &DesktopStore, access: &str) -> String {
        store
            .add_from_grant(&grant(access, &format!("fixture-refresh-{access}")), None)
            .unwrap()
            .id
    }

    fn parsed(store: &DesktopStore, id: &str) -> auth::Live {
        let snapshot = store.read_snapshot(id).unwrap();
        auth::parse_snapshot_files(
            &store.home,
            store.edition,
            snapshot.auth_bytes,
            snapshot.state_bytes,
        )
        .unwrap()
        .unwrap()
    }

    fn aliases(store: &DesktopStore) -> Vec<String> {
        store
            .manifest()
            .unwrap()
            .into_iter()
            .map(|entry| entry.alias)
            .collect()
    }

    #[test]
    fn exports_and_imports_desktop_accounts_strictly_without_partial_writes() {
        let source_dir = TempDir::new("src");
        let source = store(&source_dir, Edition::China);
        let a = add(&source, "fixture-access-a");
        let b = add(&source, "fixture-access-b");
        source.rename(&a, "甲").unwrap();
        let epoch = |id: &str| {
            source
                .manifest()
                .unwrap()
                .into_iter()
                .find(|entry| entry.id == id)
                .unwrap()
                .login_epoch
        };
        let (epoch_a, epoch_b) = (epoch(&a), epoch(&b));

        let exported = source.export_accounts().unwrap();
        assert!(exported.contains("\"platform\": \"minimax\""));
        assert!(exported.contains("\"edition\": \"cn\""));
        assert!(exported.contains("fixture-access-a") && exported.contains("fixture-access-b"));
        let doc: Value = serde_json::from_str(&exported).unwrap();
        let rows = doc["accounts"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let row = |access: &str| {
            rows.iter()
                .find(|row| {
                    row["auth"]["records"].as_object().is_some_and(|records| {
                        records
                            .values()
                            .any(|record| record["accessToken"] == json!(access))
                    })
                })
                .unwrap()
                .clone()
        };
        let (row_a, row_b) = (row("fixture-access-a"), row("fixture-access-b"));
        assert_eq!(row_a["alias"], json!("甲"));
        assert_eq!(row_a["login_epoch"], json!(epoch_a));
        // 每行只带这个账号自己的一条登录记录，键是来源机器 home 的派生值。
        let source_key = auth::record_key(&source.home, Edition::China).unwrap();
        let records = row_a["auth"]["records"].as_object().unwrap();
        assert_eq!(records.len(), 1);
        assert!(records.contains_key(&source_key));
        assert_eq!(row_b["state"]["status"], json!("authenticated"));

        // 目标机：home 不同，记录键也不同；库里已有一个本地账号。
        let target_dir = TempDir::new("dst");
        let target = store(&target_dir, Edition::China);
        add(&target, "fixture-access-local");
        let local_aliases = aliases(&target);

        // 一行有效、一行状态文件与记录不一致：整份拒绝，不多出任何条目或快照。
        let bad = json!({"accounts": [
            row_a,
            {"alias": "坏行", "auth": row_b["auth"], "state": {"generation": 99}}
        ]})
        .to_string();
        let error = target.import_accounts(&bad).unwrap_err().to_string();
        assert!(
            error.contains("第 2 项") && error.contains("未导入任何账号"),
            "{error}"
        );
        assert_eq!(aliases(&target), local_aliases);
        assert_eq!(
            fs::read_dir(target.root().join("accounts"))
                .unwrap()
                .count(),
            1
        );

        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        let entries = target.manifest().unwrap();
        assert_eq!(entries.len(), 3);
        let id_of = |epoch: &str| {
            target
                .manifest()
                .unwrap()
                .into_iter()
                .find(|entry| entry.login_epoch == epoch)
                .unwrap()
                .id
        };
        let id_a = id_of(&epoch_a);
        let id_b = id_of(&epoch_b);
        assert_ne!(id_a, id_b);
        // 记录已挂到本机 home 的键下，按本机口径能完整解出；别名随行。
        let live = parsed(&target, &id_a);
        assert_eq!(live.access, "fixture-access-a");
        assert_eq!(live.login_epoch, epoch_a);
        assert_eq!(
            live.key,
            auth::record_key(&target.home, Edition::China).unwrap()
        );
        assert_ne!(live.key, source_key);
        assert_eq!(target.view_accounts().unwrap().len(), 3);

        // 同一份文件再导入：按登录纪元更新同一条目，不重复；文件里的别名覆盖本地别名。
        target.rename(&id_b, "本地乙").unwrap();
        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        let entries = target.manifest().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries.iter().find(|entry| entry.id == id_a).unwrap().alias,
            "甲"
        );
        assert_eq!(
            entries.iter().find(|entry| entry.id == id_b).unwrap().alias,
            row_b["alias"].as_str().unwrap()
        );

        // 文件里的别名为空时不覆盖本地别名。
        target.rename(&id_b, "本地乙").unwrap();
        let mut unlabelled = row_b.clone();
        unlabelled["alias"] = json!("");
        let unlabelled = json!({"accounts": [unlabelled]}).to_string();
        assert_eq!(target.import_accounts(&unlabelled).unwrap(), 1);
        assert_eq!(
            target
                .manifest()
                .unwrap()
                .iter()
                .find(|entry| entry.id == id_b)
                .unwrap()
                .alias,
            "本地乙"
        );

        // 本地快照已刷新到更高代次：旧导出里的令牌早被轮换作废，不拿它覆盖。
        {
            let snapshot = target.read_snapshot(&id_a).unwrap();
            let mut auth_json: Value = serde_json::from_slice(&snapshot.auth_bytes).unwrap();
            let mut state_json: Value = serde_json::from_slice(&snapshot.state_bytes).unwrap();
            auth::apply_grant(
                &mut auth_json,
                &mut state_json,
                &live.key,
                &grant("fixture-access-a-gen2", "fixture-refresh-a-gen2"),
            )
            .unwrap();
            target
                .replace_files(
                    &id_a,
                    &serde_json::to_vec_pretty(&auth_json).unwrap(),
                    &serde_json::to_vec_pretty(&state_json).unwrap(),
                )
                .unwrap();
        }
        assert_eq!(parsed(&target, &id_a).generation, 2);
        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        let newer = parsed(&target, &id_a);
        assert_eq!(newer.generation, 2);
        assert_eq!(newer.access, "fixture-access-a-gen2");

        // 另一区服、其他平台或空的文件一律拒绝；另一操作持锁时导入直接失败。
        let intl_dir = TempDir::new("intl");
        let intl = store(&intl_dir, Edition::International);
        let error = intl.import_accounts(&exported).unwrap_err().to_string();
        assert!(error.contains("区服"), "{error}");
        assert!(intl.manifest().unwrap().is_empty());
        let other_platform = exported.replace("\"minimax\"", "\"qoder\"");
        assert!(
            target
                .import_accounts(&other_platform)
                .unwrap_err()
                .to_string()
                .contains("MiniMax")
        );
        assert!(target.import_accounts("{\"accounts\": []}").is_err());
        assert!(target.import_accounts("not json").is_err());
        let held = switch::acquire(&target).unwrap();
        assert!(target.import_accounts(&exported).is_err());
        drop(held);
        assert_eq!(target.manifest().unwrap().len(), 3);
    }
}
