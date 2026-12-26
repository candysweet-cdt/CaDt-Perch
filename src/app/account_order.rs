//! 本机账号排列。只处理内部 ID，不碰登录文件、昵称、邮箱、余额或区服适配器。
use crate::core::{
    model::{Account, PlatformId},
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub moved: String,
    pub anchor: String,
    pub after: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OrderError {
    Read,
    Write,
}
impl OrderError {
    pub(super) fn notice(self) -> &'static str {
        match self {
            Self::Read => "读取账号顺序失败；原有文件未修改。",
            Self::Write => "未能保存账号顺序，已保留原排列。",
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Order(Vec<String>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Disk {
    version: u8,
    ids: Order,
}

/// 所有已注册平台的本机账号列表都支持自定义排序。
pub(super) fn local_support(id: PlatformId) -> bool {
    super::PLATFORMS.contains(&id)
}

impl Order {
    fn valid(&self) -> bool {
        self.0.len() <= LIMIT && {
            let mut seen = BTreeSet::new();
            self.0.iter().all(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                    && seen.insert(id)
            })
        }
    }

    pub(super) fn arrange(&self, rows: &mut [Account]) {
        let rank: BTreeMap<&str, _> = self
            .0
            .iter()
            .enumerate()
            .map(|(i, key)| (key.as_str(), i))
            .collect();
        // Stable sort retains adapter order for brand-new entries.
        rows.sort_by_key(|a| rank.get(a.id.as_str()).copied().unwrap_or(usize::MAX));
    }

    fn place(&self, visible: &[String], step: &Place) -> Option<Self> {
        if step.moved == step.anchor
            || !visible.contains(&step.moved)
            || !visible.contains(&step.anchor)
        {
            return None;
        }
        let mut next = self.clone();
        let mut seen: BTreeSet<String> = next.0.iter().cloned().collect();
        next.0.extend(
            visible
                .iter()
                .filter(|id| seen.insert((*id).clone()))
                .cloned(),
        );
        let old = next.0.iter().position(|id| *id == step.moved)?;
        let item = next.0.remove(old);
        let index = next.0.iter().position(|id| *id == step.anchor)?;
        next.0.insert(index + usize::from(step.after), item);
        if next.0.len() > LIMIT {
            let live: BTreeSet<_> = visible.iter().collect();
            next.0.retain(|id| live.contains(id));
        }
        next.valid().then_some(next)
    }

    pub(super) fn changes(rows: &[Account], step: &Place) -> bool {
        let refs: Vec<&Account> = rows.iter().collect();
        Self::changes_refs(&refs, step)
    }

    pub(super) fn changes_refs(rows: &[&Account], step: &Place) -> bool {
        let Some(a) = rows.iter().position(|x| x.id == step.moved) else {
            return false;
        };
        let Some(b) = rows.iter().position(|x| x.id == step.anchor) else {
            return false;
        };
        a != b && if step.after { a != b + 1 } else { a + 1 != b }
    }
}

#[derive(Clone)]
pub(crate) struct Store {
    root: Option<PathBuf>,
}
impl Store {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        Self {
            root: path.map(|p| p.join("account-order")),
        }
    }
    fn root(&self, create: bool) -> Result<&Path, OrderError> {
        let root = self.root.as_deref().ok_or(OrderError::Write)?;
        let parent = root.parent().ok_or(OrderError::Write)?;
        // App owns these two directories, not e.g. a client profile mapped by a junction.
        check(parent, true)?;
        check(root, true)?;
        if create {
            fs::create_dir_all(root).map_err(|_| OrderError::Write)?;
            check(parent, true)?;
            check(root, true)?;
        }
        Ok(root)
    }
    fn read(path: &Path) -> Result<(Order, Option<Vec<u8>>), OrderError> {
        if !check(path, false)? {
            return Ok((Order::default(), None));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_ATTRIBUTE_REPARSE_POINT_OPEN)
            .open(path)
            .map_err(|_| OrderError::Read)?;
        let meta = file.metadata().map_err(|_| OrderError::Read)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(OrderError::Read);
        }
        let mut raw = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|_| OrderError::Read)?;
        if raw.len() as u64 > MAX_BYTES {
            return Err(OrderError::Read);
        }
        let plain = secret::unprotect(&raw).map_err(|_| OrderError::Read)?;
        let doc: Disk = serde_json::from_slice(&plain).map_err(|_| OrderError::Read)?;
        if doc.version != 1 || !doc.ids.valid() {
            return Err(OrderError::Read);
        }
        Ok((doc.ids, Some(raw)))
    }
    pub(super) fn load(&self, id: PlatformId) -> Result<Order, OrderError> {
        let root = self.root(false)?;
        Self::read(&root.join(format!("{}.bin", id.key()))).map(|(doc, _)| doc)
    }
    /// 读取已保存的自定义顺序供反代等只读消费方使用；没有保存过或读不了都按空处理。
    pub(crate) fn saved_order(&self, id: PlatformId) -> Vec<String> {
        self.load(id).map(|order| order.0).unwrap_or_default()
    }
    pub(super) fn save(
        &self,
        id: PlatformId,
        rows: &[String],
        step: &Place,
    ) -> Result<Order, OrderError> {
        if !local_support(id) {
            return Err(OrderError::Write);
        }
        let root = self.root(true)?;
        let lock = root.join(format!("{}.lock", id.key()));
        let _guard = take_lock(&lock)?;
        let path = root.join(format!("{}.bin", id.key()));
        let (previous, raw) = Self::read(&path)?;
        let next = previous.place(rows, step).ok_or(OrderError::Write)?;
        if next == previous {
            return Ok(next);
        }
        let json = serde_json::to_vec(&Disk {
            version: 1,
            ids: next.clone(),
        })
        .map_err(|_| OrderError::Write)?;
        let encrypted = secret::protect(&json).map_err(|_| OrderError::Write)?;
        if encrypted.len() as u64 > MAX_BYTES {
            return Err(OrderError::Write);
        }
        if let Some(raw) = raw {
            let backup = root.join(format!("{}.backup", id.key()));
            check(&backup, false)?;
            secret::write_atomic(&backup, &raw).map_err(|_| OrderError::Write)?;
        }
        secret::write_atomic(&path, &encrypted).map_err(|_| OrderError::Write)?;
        Ok(next)
    }
    /// 整库备份用：读出某平台已保存的排列；没保存过或读不了都按“无”处理，不阻塞导出。
    pub(super) fn dump(&self, id: PlatformId) -> Option<Vec<String>> {
        self.load(id)
            .ok()
            .map(|order| order.0)
            .filter(|ids| !ids.is_empty())
    }
    /// 整库恢复用：用备份里的排列整体覆盖本机排列（覆盖前保留上一份）。
    /// 只接受合法 ID；其余平台数据不受影响。
    pub(super) fn restore(&self, id: PlatformId, ids: Vec<String>) -> Result<(), OrderError> {
        let ids = Order(ids);
        if !local_support(id) || !ids.valid() {
            return Err(OrderError::Write);
        }
        let root = self.root(true)?;
        let lock = root.join(format!("{}.lock", id.key()));
        let _guard = take_lock(&lock)?;
        let path = root.join(format!("{}.bin", id.key()));
        let (_, raw) = Self::read(&path)?;
        let json = serde_json::to_vec(&Disk { version: 1, ids }).map_err(|_| OrderError::Write)?;
        let encrypted = secret::protect(&json).map_err(|_| OrderError::Write)?;
        if let Some(raw) = raw {
            let backup = root.join(format!("{}.backup", id.key()));
            check(&backup, false)?;
            secret::write_atomic(&backup, &raw).map_err(|_| OrderError::Write)?;
        }
        secret::write_atomic(&path, &encrypted).map_err(|_| OrderError::Write)?;
        Ok(())
    }
}

// FILE_FLAG_OPEN_REPARSE_POINT: never follow a file-level symbolic link.
const FILE_ATTRIBUTE_REPARSE_POINT_OPEN: u32 = 0x0020_0000;
pub(super) fn check(path: &Path, dir: bool) -> Result<bool, OrderError> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && if dir { meta.is_dir() } else { meta.is_file() } =>
        {
            Ok(true)
        }
        Ok(_) => Err(OrderError::Read),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(OrderError::Read),
    }
}
pub(super) fn take_lock(path: &Path) -> Result<File, OrderError> {
    check(path, false)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_ATTRIBUTE_REPARSE_POINT_OPEN)
        .open(path)
        .map_err(|_| OrderError::Write)?;
    if file
        .metadata()
        .map_err(|_| OrderError::Write)?
        .file_attributes()
        & FILE_ATTRIBUTE_REPARSE_POINT
        != 0
    {
        return Err(OrderError::Write);
    }
    Ok(file)
}

#[derive(Clone, Debug)]
pub(super) enum State {
    Loading,
    Ready {
        items: Order,
        notice: Option<&'static str>,
    },
    Saving(Order),
    Failed(OrderError),
}
impl State {
    pub(super) fn order(&self) -> Option<&Order> {
        match self {
            Self::Ready { items, .. } | Self::Saving(items) => Some(items),
            _ => None,
        }
    }
    pub(super) fn notice(&self) -> Option<&'static str> {
        match self {
            Self::Loading => None,
            Self::Ready { notice, .. } => *notice,
            Self::Saving(_) => Some("正在保存顺序…"),
            Self::Failed(e) => Some(e.notice()),
        }
    }
    pub(super) fn ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Edition, PlatformKind};
    pub(super) struct Temp(pub PathBuf);
    impl Temp {
        pub fn new() -> Self {
            Self(
                std::env::temp_dir()
                    .join(format!("perch-order-{}", secret::random_hex(8).unwrap())),
            )
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn s(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|v| v.to_string()).collect()
    }
    #[test]
    fn sorting_is_available_for_every_registered_platform() {
        for id in crate::app::PLATFORMS {
            assert!(local_support(id), "{id:?}");
        }
        // 未注册区服（没有适配器）不参与排序。
        assert!(!local_support(PlatformId::new(
            PlatformKind::Codex,
            Edition::China,
        )));
    }

    #[test]
    fn preserves_old_and_new_relative_order_across_processes() {
        let tmp = Temp::new();
        let cn = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
        let intl = PlatformId::new(PlatformKind::WorkBuddy, Edition::International);
        let t = Store::new(Some(tmp.0.clone()));
        assert_eq!(t.load(cn).unwrap(), Order::default());
        let a = t
            .save(
                cn,
                &s(&["A", "B", "C"]),
                &Place {
                    moved: "C".into(),
                    anchor: "A".into(),
                    after: false,
                },
            )
            .unwrap();
        assert_eq!(a.0, s(&["C", "A", "B"]));
        let t = Store::new(Some(tmp.0.clone()));
        assert_eq!(t.load(cn).unwrap(), a);
        assert_eq!(t.load(intl).unwrap(), Order::default());
        let first = t
            .save(
                cn,
                &s(&["C", "B", "D"]),
                &Place {
                    moved: "D".into(),
                    anchor: "C".into(),
                    after: false,
                },
            )
            .unwrap();
        assert_eq!(first.0, s(&["D", "C", "A", "B"]));

        // A subsequent refresh can arrive with a different adapter order. Missing A
        // stays absent, new E appears after the known accounts.
        let mut rows = s(&["B", "D", "E", "C"])
            .into_iter()
            .map(|id| Account {
                id,
                label: String::new(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: crate::core::model::AccountSource::Desktop,
                auth_platform: None,
            })
            .collect::<Vec<_>>();
        first.arrange(&mut rows);
        assert_eq!(
            rows.into_iter().map(|a| a.id).collect::<Vec<_>>(),
            s(&["D", "C", "B", "E"])
        );
        let blocked = take_lock(&tmp.0.join("account-order/workbuddy-cn.lock")).unwrap();
        assert_eq!(
            t.save(
                cn,
                &s(&["C", "D"]),
                &Place {
                    moved: "D".into(),
                    anchor: "C".into(),
                    after: true
                }
            ),
            Err(OrderError::Write)
        );
        drop(blocked);
        assert_eq!(t.load(cn).unwrap(), first);
        let file = tmp.0.join("account-order/workbuddy-cn.bin");
        fs::write(&file, b"invalid").unwrap();
        assert!(t.load(cn).is_err());
        assert!(
            t.save(
                cn,
                &s(&["C", "D"]),
                &Place {
                    moved: "D".into(),
                    anchor: "C".into(),
                    after: true
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), b"invalid");
    }
}
