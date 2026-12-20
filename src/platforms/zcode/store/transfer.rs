//! ZCode 账号库的整库导出与导入。
//! 快照里的敏感字段是 `enc:v1` / `enc:v2` 信封，密钥在 Windows 凭据管理器（`os`）或环境提供的
//! 密钥（`env`）里、与本机绑定。导出前逐字段解成明文，账号才能在另一台机器上使用；
//! 导入时按本机可用的密钥重新封装（见 [`Wrap`]）。导出文本含令牌明文，只在用户确认后写出；
//! 导入先逐行校验，全部通过后才持锁写入，任何一行无效都不会留下半成品。

use super::*;
use crate::core::model::Edition;
use serde_json::json;

const DOC_VERSION: u64 = 1;
const PLATFORM: &str = "zcode";
const DEFAULT_LABEL: &str = "ZCode 账号";
const DEVICE_ID_MAX: usize = 128;
const LABEL_REASON: &str = "的别名应为 1–80 个可见字符";
const DEVICE_REASON: &str = "的设备标识格式无效";
const TOKEN_REASON: &str = "缺少登录令牌";
const FOREIGN_REASON: &str = "含本机无法解开的加密字段";

/// 导入的明文字段以什么形态落盘。
///
/// 客户端把 credentials.json 的敏感字段写成 `enc:v2:os` 信封，密钥存在 Windows 凭据管理器、
/// 与凭据文件路径绑定，换机器后原信封解不开，所以导出文件里只有明文。导入时：
/// - 本机读得到自己的 `os` 密钥：按客户端同样的格式重新封装，落盘形态与本机登录完全一致；
/// - 读不到（尚未安装客户端，或凭据条目缺失）：只能原样写明文。依据对客户端读取逻辑的逆向，
///   不以 `enc:` 开头的值按明文使用（与本模块 `decrypt` 的透传一致）。这一点未在真实客户端上
///   验证：若切换后客户端要求重新登录，在客户端登录一次即可。
#[derive(Clone, Copy)]
enum Wrap {
    Os([u8; 32]),
    Plain,
}

/// 已通过校验、等待写入的一行。不含 Debug：快照里是登录凭据。
struct Planned {
    key: String,
    uid: String,
    identity_label: String,
    snapshot: Snapshot,
    label: Option<String>,
    device_mid: Option<String>,
    arms_uid: Option<String>,
}

fn edition_tag(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "cn",
        Edition::International => "intl",
    }
}

fn message(text: &str) -> PlatformError {
    PlatformError::Message(text.into())
}

fn row_error(number: usize, reason: &str) -> PlatformError {
    message(&format!("第 {number} 项{reason}，未导入任何账号。"))
}

/// 递归解出对象里每个字符串字段；遇到本机解不开的 `enc:` 信封直接报错，
/// 避免静默把密文写进导出文件导致在另一台电脑上无法导入。
fn reveal_strict(value: &Value, cipher: &CredCipher) -> Result<Value, PlatformError> {
    match value {
        Value::String(text) => {
            if text.starts_with("enc:") {
                cipher
                    .decrypt(text)
                    .map(Value::String)
                    .ok_or_else(|| {
                        message(
                            "有账号的登录凭据无法在本机解密，未导出。请先在客户端重新登录该账号后再试。",
                        )
                    })
            } else {
                Ok(Value::String(text.clone()))
            }
        }
        Value::Array(items) => Ok(Value::Array(
            items
                .iter()
                .map(|item| reveal_strict(item, cipher))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, value) in map {
                out.insert(key.clone(), reveal_strict(value, cipher)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

/// 递归把明文字符串封装为本机信封；已是 `enc:` 信封的值原样保留
/// （`plan_row` 已确认本机解得开，本机解不开的信封根本不会进到这里）。
fn conceal(value: &Value, wrap: &Wrap) -> Result<Value, PlatformError> {
    let failed = || message("无法封装 ZCode 登录状态。");
    Ok(match (value, wrap) {
        (Value::String(text), Wrap::Os(key)) if !text.starts_with("enc:") => {
            Value::String(cipher::encrypt_v2(key, "os", text).map_err(|_| failed())?)
        }
        (Value::String(_), _) => value.clone(),
        (Value::Array(items), _) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(conceal(item, wrap)?);
            }
            Value::Array(out)
        }
        (Value::Object(map), _) => {
            let mut out = serde_json::Map::new();
            for (key, value) in map {
                out.insert(key.clone(), conceal(value, wrap)?);
            }
            Value::Object(out)
        }
        (other, _) => other.clone(),
    })
}

/// 是否有本机解不开的信封字段。
pub(super) fn has_foreign_envelope(value: &Value, cipher: &CredCipher) -> bool {
    match value {
        Value::String(text) => text.starts_with("enc:") && cipher.decrypt(text).is_none(),
        Value::Array(items) => items.iter().any(|item| has_foreign_envelope(item, cipher)),
        Value::Object(map) => map
            .values()
            .any(|value| has_foreign_envelope(value, cipher)),
        _ => false,
    }
}

pub(super) fn rebind_snapshot(
    key: &str,
    credentials: &Value,
    previous: &CredCipher,
    target: Option<[u8; 32]>,
) -> Result<Value, PlatformError> {
    let unavailable = || message("此账号的旧登录凭据无法迁移，请在 ZCode 中重新登录后导入。");
    let target = target.ok_or_else(unavailable)?;
    if has_foreign_envelope(credentials, previous)
        || cipher::identify(credentials, previous).is_none_or(|id| id.key != key)
    {
        return Err(unavailable());
    }
    conceal(&reveal_strict(credentials, previous)?, &Wrap::Os(target))
}

/// 解不出身份的账号沿用 `cred-` 前缀的键。哈希取导入文件里的内容，而不是重新封装后的信封：
/// 信封每次封装的 nonce 都不同，按信封哈希会让同一份文件重复导入时不断生成新账号。
fn anonymous_key(credentials: &Value) -> Result<String, PlatformError> {
    let hash = canonical_hash(credentials)?;
    Ok(format!("cred-{}", &hash[..32]))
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
            return Err(message("导入文件不是 ZCode 的账号文件。"));
        }
        if map
            .get("edition")
            .and_then(Value::as_str)
            .is_some_and(|tag| tag != edition_tag(edition))
        {
            return Err(message(
                "导入文件来自另一区服的 ZCode，请切换到对应区服后再导入。",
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
        _ => return Err(message("导入文件不是 ZCode 的账号文件。")),
    })
}

/// 可选的短文本字段：缺省、`null` 或空白都视为没有；超长或含控制字符时整份拒绝。
fn optional_text(
    item: &Value,
    field: &str,
    number: usize,
    max: usize,
    reason: &str,
) -> Result<Option<String>, PlatformError> {
    match item.get(field).filter(|value| !value.is_null()) {
        None => Ok(None),
        Some(Value::String(text)) => match text.trim() {
            "" => Ok(None),
            text if text.chars().count() <= max && !text.chars().any(char::is_control) => {
                Ok(Some(text.to_owned()))
            }
            _ => Err(row_error(number, reason)),
        },
        Some(_) => Err(row_error(number, reason)),
    }
}

fn plan_row(
    item: &Value,
    number: usize,
    wrap: &Wrap,
    cipher: &CredCipher,
) -> Result<Planned, PlatformError> {
    let invalid = || row_error(number, "不是有效的 ZCode 登录快照");
    let credentials = item
        .get("credentials")
        .filter(|value| value.is_object())
        .ok_or_else(invalid)?;
    let config = match item.get("config").filter(|value| !value.is_null()) {
        None => None,
        Some(value) if value.is_object() => Some(value),
        Some(_) => return Err(invalid()),
    };
    // 与本机捕获同一口径：没有可用令牌的快照切换时也会被拒绝，不让它进库。
    if !is_logged_in(credentials) {
        return Err(row_error(number, TOKEN_REASON));
    }
    let identity = cipher::identify(credentials, cipher);
    // 文件里残留的信封必须本机解得开才有用：多半来自别的机器，导入后客户端同样读不出。
    if has_foreign_envelope(credentials, cipher) {
        return Err(row_error(number, FOREIGN_REASON));
    }
    let key = match &identity {
        Some(identity) => identity.key.clone(),
        None => anonymous_key(credentials)?,
    };
    let uid = identity
        .as_ref()
        .map(|identity| identity.uid.as_str())
        .unwrap_or_default();
    let declared = match item.get("uid").filter(|value| !value.is_null()) {
        None => None,
        Some(Value::String(text)) => Some(text.trim().to_owned()),
        Some(_) => return Err(row_error(number, "的账号标识与登录凭据不一致")),
    };
    if declared
        .as_deref()
        .is_some_and(|declared| !declared.is_empty() && declared != uid)
    {
        return Err(row_error(number, "的账号标识与登录凭据不一致"));
    }
    let label = optional_text(item, "label", number, MAX_LABEL_CHARS, LABEL_REASON)?;
    let device_mid = optional_text(item, "device_mid", number, DEVICE_ID_MAX, DEVICE_REASON)?;
    let arms_uid = optional_text(
        item,
        "virtual_arms_uid",
        number,
        DEVICE_ID_MAX,
        DEVICE_REASON,
    )?;
    let snapshot = Snapshot {
        credentials: conceal(credentials, wrap)?,
        config: config.map(|config| conceal(config, wrap)).transpose()?,
    };
    // 切换时凭据要能被 `read_limited` 原样读回并通过校验，过大会在那时失败，这里提前拒绝。
    if serde_json::to_vec(&snapshot.credentials)
        .map_err(|_| invalid())?
        .len() as u64
        > CRED_MAX
    {
        return Err(row_error(number, "过大"));
    }
    Ok(Planned {
        key,
        uid: uid.to_owned(),
        identity_label: identity.map(|identity| identity.label).unwrap_or_default(),
        snapshot,
        label,
        device_mid,
        arms_uid,
    })
}

/// 逐行校验并按账号键去重；这里不写任何文件。同一账号重复出现时保留最后一行，
/// 与逐行导入时后者覆盖前者一致。
fn plan_import(
    payload: &str,
    edition: Edition,
    wrap: &Wrap,
    cipher: &CredCipher,
) -> Result<Vec<Planned>, PlatformError> {
    let mut plan = Vec::new();
    for (index, item) in payload_rows(payload, edition)?.into_iter().enumerate() {
        let incoming = plan_row(&item, index + 1, wrap, cipher)?;
        match plan
            .iter()
            .position(|kept: &Planned| kept.key == incoming.key)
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

impl AccountStore {
    /// 导出全部已绑定账号（已解绑的墓碑不在其中），每个字符串字段都解成明文。
    /// 读不出或本机解不开的快照会让整次导出失败：静默跳过会让用户以为备份完整，
    /// 其实少了一个账号；带着解不开的信封导出，换机器也用不了。
    pub fn export_accounts(&self) -> Result<String, PlatformError> {
        let cipher = self.cipher();
        let mut rows = Vec::new();
        for meta in self.list_metas()? {
            let snapshot = self.saved_snapshot(&meta.key).map_err(|_| unreadable())?;
            if has_foreign_envelope(&snapshot.credentials, &cipher)
                || snapshot
                    .config
                    .as_ref()
                    .is_some_and(|cfg| has_foreign_envelope(cfg, &cipher))
            {
                return Err(message(
                    "有账号的登录凭据无法在本机解密，未导出。请先在客户端重新登录该账号后再试。",
                ));
            }
            let uid = cipher::identify(&snapshot.credentials, &cipher)
                .map(|identity| identity.uid)
                .filter(|uid| !uid.is_empty())
                .or_else(|| (!meta.uid.is_empty()).then(|| meta.uid.clone()))
                .unwrap_or_default();
            let mut row = json!({
                "label": meta.label,
                "uid": uid,
                "device_mid": meta.device_mid,
                "virtual_arms_uid": meta.virtual_arms_uid,
                "credentials": reveal_strict(&snapshot.credentials, &cipher)?,
            });
            if let Some(config) = &snapshot.config {
                row["config"] = reveal_strict(config, &cipher)?;
            }
            rows.push(row);
        }
        let doc = json!({
            "version": DOC_VERSION,
            "platform": PLATFORM,
            "edition": edition_tag(self.locations.edition()),
            "exported_at": now_secs(),
            "accounts": rows,
        });
        serde_json::to_string_pretty(&doc).map_err(|_| message("导出内容无法序列化。"))
    }

    /// 导入账号文件，返回新增或更新的账号数。全部行校验通过后才开始写入；
    /// 导入是用户的显式操作，之前解绑的账号会重新绑定。
    pub fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        let os_key = cipher::read_os_key(&self.locations.credentials());
        self.import_wrapped(payload, os_key.as_ref())
    }

    fn import_wrapped(
        &self,
        payload: &str,
        os_key: Option<&[u8; 32]>,
    ) -> Result<usize, PlatformError> {
        // 有本机 `os` 密钥就按客户端格式重新封装，没有就只能写明文；取舍见 `Wrap`。
        let wrap = os_key.map_or(Wrap::Plain, |key| Wrap::Os(*key));
        let cipher = self.cipher();
        let plan = plan_import(payload, self.locations.edition(), &wrap, &cipher)?;
        let _guard = self.acquire_lock()?;
        for row in &plan {
            self.store_imported(row)?;
        }
        Ok(plan.len())
    }

    /// 把一行已校验、已按本机形态封装的快照写成账号；调用方持有锁。
    /// 与 `sync_current_locked` 的收尾一致：保留已有别名、保存时间与上次启动时间，
    /// `source_hash` 取落盘内容（“当前登录”判定与切换后的读回校验都按它比对）。
    /// 设备号与 ARMS 身份必须每账号独有：导入值已被本机另一个账号占用时重新生成，不共用。
    fn store_imported(&self, row: &Planned) -> Result<(), PlatformError> {
        let key = &row.key;
        let meta_path = self.meta_path(key);
        let existing = if meta_path.is_file() {
            self.read_meta(&meta_path).ok()
        } else {
            None
        };
        if let Some(meta) = &existing
            && meta.key != *key
        {
            return Err(message("本机账号索引与目标账号不一致，未覆盖。"));
        }
        let label = row
            .label
            .clone()
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|meta| meta.label.clone())
                    .filter(|label| !label.is_empty())
            })
            .or_else(|| (!row.identity_label.is_empty()).then(|| row.identity_label.clone()))
            .unwrap_or_else(|| DEFAULT_LABEL.to_string());
        if label.chars().count() > MAX_LABEL_CHARS {
            return Err(message(LABEL_ERROR));
        }
        let device_mid = match row.device_mid.as_deref() {
            Some(mid) if !self.device_mid_taken(mid, key) => mid.to_string(),
            _ => self.choose_device_mid(
                key,
                existing
                    .as_ref()
                    .and_then(|meta| meta.device_mid.as_deref()),
            )?,
        };
        let virtual_arms_uid = match row.arms_uid.as_deref() {
            Some(uid) if !self.arms_uid_taken(uid, key) => uid.to_string(),
            _ => self.choose_arms_uid(
                key,
                existing
                    .as_ref()
                    .and_then(|meta| meta.virtual_arms_uid.as_deref()),
            )?,
        };
        let meta = AccountMeta {
            key: key.clone(),
            uid: match existing.as_ref() {
                Some(meta) if row.uid.is_empty() => meta.uid.clone(),
                _ => row.uid.clone(),
            },
            label,
            saved_at: existing
                .as_ref()
                .map(|meta| meta.saved_at)
                .filter(|saved| *saved != 0)
                .unwrap_or_else(now_secs),
            last_started_at: existing.as_ref().and_then(|meta| meta.last_started_at),
            unbound: false,
            device_mid: Some(device_mid),
            virtual_arms_uid: Some(virtual_arms_uid),
            source_hash: canonical_hash(&row.snapshot.credentials)?,
        };
        let sealed_bytes =
            serde_json::to_vec(&row.snapshot).map_err(|_| message("无法保存账号快照。"))?;
        let sealed = secret::protect(&sealed_bytes)?;
        write_managed(&self.secret_path(key), &sealed)?;
        write_managed(&meta_path, &pretty_json_compact(&meta)?)?;
        Ok(())
    }
}

fn unreadable() -> PlatformError {
    message("有账号的登录快照无法读取，未导出。请先在客户端重新登录该账号，或解绑后再试。")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const SECRET: &str = "cadt-perch-fixture-zcode-transfer-secret";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-zcode-transfer-{name}-{}-{}",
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

    /// 与客户端一致：用 `env` 密钥把敏感字段封成 `enc:v2:env` 信封。
    fn seal(plain: &str) -> String {
        cipher::encrypt_v2(&crypto::sha256(SECRET.as_bytes()).unwrap(), "env", plain).unwrap()
    }

    fn user_info(uid: &str, name: &str) -> String {
        json!({"user_id": uid, "name": name, "email": format!("{uid}@example.com")}).to_string()
    }

    fn credentials(uid: &str, token: &str, name: &str) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("oauth:active_provider".into(), json!(seal("zai_cn")));
        object.insert("zcodejwttoken".into(), json!(seal(token)));
        object.insert(
            "oauth:zai_cn:access_token".into(),
            json!(seal(&format!("fixture-access-{token}"))),
        );
        object.insert(
            "oauth:zai_cn:user_info".into(),
            json!(seal(&user_info(uid, name))),
        );
        object.insert("oauth:session_revision".into(), json!("1"));
        Value::Object(object)
    }

    #[test]
    fn moving_between_data_roots_requires_matching_identity_and_both_keys() {
        let old = CredCipher::for_test(PathBuf::new(), PathBuf::new(), Some([1; 32]), None);
        let new = CredCipher::for_test(PathBuf::new(), PathBuf::new(), Some([2; 32]), None);
        let plain = json!({"oauth:active_provider":"zai_cn",
            "oauth:zai_cn:user_info": user_info("fixture", "A"), "zcodejwttoken":"fixture"});
        let original = conceal(&plain, &Wrap::Os([1; 32])).unwrap();
        let key = cipher::identify(&original, &old).unwrap().key;
        let moved = rebind_snapshot(&key, &original, &old, Some([2; 32])).unwrap();
        assert_eq!(reveal_strict(&moved, &new).unwrap(), plain);
        assert!(has_foreign_envelope(&moved, &old));
        assert!(rebind_snapshot("other", &original, &old, Some([2; 32])).is_err());
        assert!(rebind_snapshot(&key, &original, &new, Some([2; 32])).is_err());
        assert!(rebind_snapshot(&key, &original, &old, None).is_err());
    }

    fn store(dir: &TempDir, edition: Edition) -> AccountStore {
        let home = dir.0.join("home");
        let data = home.join(".zcode").join("v2");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("credential-secret"), SECRET).unwrap();
        // 新代际布局：切换时不写旧版 config.json。
        fs::write(data.join("provider_config.json"), b"{}").unwrap();
        AccountStore::new(Locations::test_locations(
            home,
            dir.0.join("state"),
            edition,
        ))
    }

    /// 相当于在客户端登录后由栖木捕获：写入凭据、telemetry 设备号与 ARMS 身份。返回账号键。
    fn capture(store: &AccountStore, credentials: &Value, mid: &str, arms: &str) -> String {
        let path = store.locations().credentials();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, serde_json::to_vec_pretty(credentials).unwrap()).unwrap();
        let telemetry = store.locations().telemetry();
        fs::write(
            &telemetry,
            serde_json::to_vec(&json!({"deviceMid": mid})).unwrap(),
        )
        .unwrap();
        let arms_file = store.locations().arms_store_dirs()[0].join("ZGVmYXVsdA.json");
        fs::create_dir_all(arms_file.parent().unwrap()).unwrap();
        fs::write(
            &arms_file,
            serde_json::to_vec(&json!({"_arms_uid": arms})).unwrap(),
        )
        .unwrap();
        let _guard = store.acquire_lock().unwrap();
        store.sync_current_locked(false).unwrap().unwrap()
    }

    fn labels(store: &AccountStore) -> Vec<(String, String)> {
        let mut metas: Vec<(String, String)> = store
            .list_metas()
            .unwrap()
            .into_iter()
            .map(|meta| (meta.key, meta.label))
            .collect();
        metas.sort();
        metas
    }

    #[test]
    fn exports_and_imports_bundles_strictly_without_partial_writes() {
        let arms_a = "uid_armsaaaaaaaaaaaa1";
        let arms_b = "uid_armsbbbbbbbbbbbb2";
        let source_dir = TempDir::new("src");
        let source = store(&source_dir, Edition::China);
        let a = capture(
            &source,
            &credentials("uid-a", "fixture-token-a", "合成甲"),
            "mid-a",
            arms_a,
        );
        let b = capture(
            &source,
            &credentials("uid-b", "fixture-token-b", "合成乙"),
            "mid-b",
            arms_b,
        );
        assert!(a.starts_with("z-") && b.starts_with("z-") && a != b);
        source.rename(&a, "甲").unwrap();

        let exported = source.export_accounts().unwrap();
        assert!(exported.contains("\"platform\": \"zcode\""));
        assert!(exported.contains("\"edition\": \"cn\""));
        // 每个字符串字段都解成了明文：不再有任何信封，密钥材料也不在文件里。
        assert!(exported.contains("fixture-token-a") && exported.contains("uid-a@example.com"));
        assert!(!exported.contains("enc:v2:") && !exported.contains(SECRET));
        let doc: Value = serde_json::from_str(&exported).unwrap();
        let rows = doc["accounts"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let row = |uid: &str| {
            rows.iter()
                .find(|row| row["uid"] == json!(uid))
                .unwrap()
                .clone()
        };
        let row_a = row("uid-a");
        assert_eq!(row_a["label"], json!("甲"));
        assert_eq!(row_a["device_mid"], json!("mid-a"));
        assert_eq!(row_a["virtual_arms_uid"], json!(arms_a));
        assert_eq!(
            row_a["credentials"]["zcodejwttoken"],
            json!("fixture-token-a")
        );
        assert_eq!(
            row_a["credentials"]["oauth:zai_cn:user_info"],
            json!(user_info("uid-a", "合成甲"))
        );
        assert!(row_a.get("config").is_none());

        // 目标机（明文回退：本机没有 `os` 密钥）。
        let plain_dir = TempDir::new("dst-plain");
        let plain = store(&plain_dir, Edition::China);

        // 一行有效、一行缺令牌：整份拒绝，不留下任何账号文件。
        let bad = json!({"accounts": [
            row_a,
            {"label": "坏行", "credentials": {"oauth:session_revision": "1"}}
        ]})
        .to_string();
        let error = plain.import_wrapped(&bad, None).unwrap_err().to_string();
        assert!(
            error.contains("第 2 项") && error.contains("未导入任何账号"),
            "{error}"
        );
        assert!(plain.list_metas().unwrap().is_empty());
        assert!(!plain.locations().accounts_dir().exists());

        assert_eq!(plain.import_wrapped(&exported, None).unwrap(), 2);
        let both = |b_label: &str| {
            [
                (a.clone(), "甲".to_string()),
                (b.clone(), b_label.to_string()),
            ]
        };
        assert_eq!(labels(&plain), both("合成乙"));
        let meta_a = plain.test_meta(&a).unwrap();
        assert_eq!(meta_a.uid, "uid-a");
        assert_eq!(meta_a.device_mid.as_deref(), Some("mid-a"));
        assert_eq!(meta_a.virtual_arms_uid.as_deref(), Some(arms_a));
        // 明文回退：凭据原样落库，身份、令牌与“当前登录”判定用的内容哈希都还能读出。
        let snapshot = plain.saved_snapshot(&a).unwrap();
        assert_eq!(
            snapshot.credentials["zcodejwttoken"],
            json!("fixture-token-a")
        );
        assert_eq!(
            plain.cipher().jwt_token(&snapshot.credentials).as_deref(),
            Some("fixture-token-a")
        );
        assert_eq!(
            plain.saved_identity(&a).map(|identity| identity.key),
            Some(a.clone())
        );
        assert_eq!(
            meta_a.source_hash,
            canonical_hash(&snapshot.credentials).unwrap()
        );
        assert_eq!(plain.entries().unwrap().len(), 2);

        // 同一份文件再导入：更新而不是重复；文件里的别名覆盖本地别名，空别名不覆盖。
        plain.rename(&b, "本地乙").unwrap();
        assert_eq!(plain.import_wrapped(&exported, None).unwrap(), 2);
        assert_eq!(labels(&plain), both("合成乙"));
        plain.rename(&b, "本地乙").unwrap();
        let mut unlabelled = row("uid-b");
        unlabelled["label"] = json!("");
        let unlabelled = json!({"accounts": [unlabelled]}).to_string();
        assert_eq!(plain.import_wrapped(&unlabelled, None).unwrap(), 1);
        assert_eq!(labels(&plain), both("本地乙"));

        // 设备号与 ARMS 身份每账号独有：导入值已被本机另一个账号占用时换新的，不共用。
        let conflict = json!({"accounts": [{
            "label": "丙",
            "credentials": credentials("uid-p", "fixture-token-p", "合成丙"),
            "device_mid": "mid-a",
            "virtual_arms_uid": arms_a,
        }]})
        .to_string();
        assert_eq!(plain.import_wrapped(&conflict, None).unwrap(), 1);
        let metas = plain.list_metas().unwrap();
        assert_eq!(metas.len(), 3);
        let imported = metas.iter().find(|meta| meta.uid == "uid-p").unwrap();
        assert_ne!(imported.device_mid.as_deref(), Some("mid-a"));
        assert_ne!(imported.virtual_arms_uid.as_deref(), Some(arms_a));
        assert!(
            imported
                .device_mid
                .as_ref()
                .is_some_and(|mid| !mid.is_empty())
        );
        assert!(
            imported
                .virtual_arms_uid
                .as_ref()
                .is_some_and(|uid| !uid.is_empty())
        );

        // 本机有 `os` 密钥：按客户端格式重新封装成 `enc:v2:os`，只有这把密钥能解开。
        let os_dir = TempDir::new("dst-os");
        let os_store = store(&os_dir, Edition::China);
        let key = [9u8; 32];
        assert_eq!(os_store.import_wrapped(&exported, Some(&key)).unwrap(), 2);
        assert_eq!(labels(&os_store), both("合成乙"));
        let sealed = os_store.saved_snapshot(&a).unwrap().credentials;
        let token = sealed["zcodejwttoken"].as_str().unwrap();
        assert!(token.starts_with("enc:v2:os:") && !token.contains("fixture-token-a"));
        let own = cipher::CredCipher::for_test(
            os_store.locations().credentials(),
            os_store.locations().home.clone(),
            Some(key),
            Some(SECRET.to_string()),
        );
        assert_eq!(own.decrypt(token).as_deref(), Some("fixture-token-a"));
        assert_eq!(own.jwt_token(&sealed).as_deref(), Some("fixture-token-a"));
        assert_eq!(
            cipher::identify(&sealed, &own).map(|identity| identity.key),
            Some(a.clone())
        );
        // 正式入口按本机凭据管理器决定形态；测试机上读不到 `os` 密钥，走明文回退并更新同一批账号。
        assert_eq!(os_store.import_accounts(&exported).unwrap(), 2);
        assert_eq!(labels(&os_store).len(), 2);
        assert_eq!(
            os_store.saved_snapshot(&a).unwrap().credentials["zcodejwttoken"],
            json!("fixture-token-a")
        );

        // 别的机器封的信封本机解不开：拒绝，且不写入任何账号。
        let foreign_dir = TempDir::new("dst-foreign");
        let foreign = store(&foreign_dir, Edition::China);
        let mut alien = row_a.clone();
        alien["credentials"]["zcodejwttoken"] =
            json!(cipher::encrypt_v2(&[7u8; 32], "os", "fixture-token-x").unwrap());
        let alien = json!({"accounts": [row("uid-b"), alien]}).to_string();
        let error = foreign
            .import_wrapped(&alien, None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("第 2 项") && error.contains("无法解开"),
            "{error}"
        );
        assert!(foreign.list_metas().unwrap().is_empty());

        // 解不出身份的快照按内容派生 `cred-` 键：同一份文件重复导入不产生重复账号。
        let anonymous = json!({"accounts": [
            {"label": "匿名", "credentials": {"zcodejwttoken": "fixture-opaque-token"}}
        ]})
        .to_string();
        assert_eq!(foreign.import_wrapped(&anonymous, None).unwrap(), 1);
        let anon = foreign.list_metas().unwrap().remove(0);
        assert!(anon.key.starts_with("cred-") && anon.uid.is_empty());
        assert_eq!(anon.label, "匿名");
        assert_eq!(foreign.import_wrapped(&anonymous, None).unwrap(), 1);
        assert_eq!(labels(&foreign).len(), 1);

        // 另一区服、其他平台或空的文件一律拒绝；另一实例持锁时直接失败。
        let intl_dir = TempDir::new("intl");
        let intl = store(&intl_dir, Edition::International);
        let error = intl
            .import_wrapped(&exported, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("区服"), "{error}");
        assert!(intl.list_metas().unwrap().is_empty());
        let other_platform = exported.replace("\"zcode\"", "\"qoder\"");
        assert!(
            plain
                .import_wrapped(&other_platform, None)
                .unwrap_err()
                .to_string()
                .contains("ZCode")
        );
        assert!(plain.import_wrapped("{\"accounts\": []}", None).is_err());
        assert!(plain.import_wrapped("not json", None).is_err());
        let held = plain.acquire_lock().unwrap();
        assert!(plain.import_wrapped(&exported, None).is_err());
        drop(held);
        assert_eq!(labels(&plain).len(), 3);

        // 本机解不开的凭据不导出（换机器也用不了），并明确告知而不带出凭据内容。
        let broken_dir = TempDir::new("broken");
        let broken = store(&broken_dir, Edition::China);
        capture(
            &broken,
            &credentials("uid-x", "fixture-token-x", "合成丁"),
            "mid-x",
            "uid_armsxxxxxxxxxxxx9",
        );
        fs::remove_file(
            broken
                .locations()
                .credentials()
                .with_file_name("credential-secret"),
        )
        .unwrap();
        let error = broken.export_accounts().unwrap_err().to_string();
        assert!(
            error.contains("解密") && !error.contains("fixture"),
            "{error}"
        );

        // 记事本保存的 UTF-8 BOM 导出文件应可正常导入。
        let bom_payload = format!("\u{feff}{exported}");
        let bom_dir = TempDir::new("dst-bom");
        let bom_store = store(&bom_dir, Edition::China);
        assert_eq!(bom_store.import_wrapped(&bom_payload, None).unwrap(), 2);
        assert_eq!(labels(&bom_store).len(), 2);
    }
}
