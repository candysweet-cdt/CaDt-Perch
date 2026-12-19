//! 整库备份 / 换机迁移的应用层。
//! 导出：逐平台取 `export_accounts` 的原文装进加密容器；恢复：逐平台独立
//! `import_accounts`，只增不删。口令只以脱敏的 `Passphrase` 存在并直接带进后台线程，
//! 不进入 `Command`、状态机、日志或错误信息；文件读写与平台访问都在后台线程。

use super::{
    App, AppEvent, JobSender, PLATFORMS, PlatformSlot, account_order::Store, exclusive, file_dialog,
};
use crate::core::{
    backup::{self, Passphrase},
    clock,
    model::PlatformId,
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const UNSUPPORTED: &str = "备份里的这个平台当前版本的栖木不支持，已跳过。";
const NOT_BACKUP: &str = "备份内容无法识别，可能不是栖木的整库备份。";

/// 备份文件的正文（加密之前）。含明文凭据：不实现 `Debug`，字段不对外公开。
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Document {
    version: u32,
    created_at: String,
    app_version: String,
    /// 平台键 → 该平台 `export_accounts` 给出的原文；不重新序列化，各家格式原样保留。
    platforms: BTreeMap<String, String>,
    /// 平台键 → 账号排列（内部 ID）。
    #[serde(default)]
    orders: BTreeMap<String, Vec<String>>,
}

#[cfg(test)]
impl Document {
    /// 界面测试用：没有任何平台数据的空文档。
    pub(crate) fn empty() -> Self {
        Self {
            version: 1,
            created_at: String::new(),
            app_version: String::new(),
            platforms: BTreeMap::new(),
            orders: BTreeMap::new(),
        }
    }
}

/// 一个平台在这次导出或恢复里的情况。
#[derive(Clone)]
pub(crate) struct Row {
    /// 备份里的平台键本程序不认识时为 None。
    pub platform: Option<PlatformId>,
    pub key: String,
    pub outcome: Outcome,
}

#[derive(Clone)]
pub(crate) enum Outcome {
    /// 备份里识别到的账号数（识别不出为 None），尚未导入。
    Pending(Option<usize>),
    /// 导出：写进备份的账号数；恢复：本次导入（新增或合并）的账号数。
    Done(usize),
    /// 这一步在该平台上没做成；不影响其他平台。
    Failed(String),
}

/// 导出或恢复结束后的结果，留在弹窗里直到用户关闭。
pub(crate) struct Report {
    /// 导出时是保存位置；恢复时是来源文件。
    pub path: PathBuf,
    /// true：导出的结果；false：恢复的结果。
    pub exported: bool,
    pub rows: Vec<Row>,
    /// 恢复了多少个平台的账号排列。
    pub orders: usize,
    /// 整份文件本身没做成的原因；此时 `rows` 为空。
    pub failure: Option<String>,
}

impl Report {
    fn failed(path: PathBuf, message: String, exported: bool) -> Self {
        Self {
            path,
            exported,
            rows: Vec::new(),
            orders: 0,
            failure: Some(message),
        }
    }
}

pub(crate) enum Step {
    /// 已选好保存位置，等待输入口令。
    Export {
        path: PathBuf,
    },
    /// 已选好备份文件，等待输入口令解密。
    Unlock {
        path: PathBuf,
    },
    /// 已解密：展示各平台账号数，等待确认。
    Preview {
        path: PathBuf,
        created_at: String,
        app_version: String,
        doc: Box<Document>,
        rows: Vec<Row>,
    },
    Report(Report),
}

impl Step {
    fn path(&self) -> PathBuf {
        match self {
            Self::Export { path } | Self::Unlock { path } | Self::Preview { path, .. } => {
                path.clone()
            }
            Self::Report(report) => report.path.clone(),
        }
    }
}

pub(crate) struct Session {
    pub step: Step,
    /// 后台正在导出、解密或恢复。
    pub busy: bool,
    /// 最近一次输入或解密的问题（口令太短、口令不对等）；开始下一步时清掉。
    pub error: Option<String>,
}

/// 解密成功、尚未导入的备份。
pub(crate) struct Inspected {
    pub created_at: String,
    pub app_version: String,
    pub doc: Box<Document>,
    pub rows: Vec<Row>,
}

fn session(step: Step) -> Session {
    Session {
        step,
        busy: false,
        error: None,
    }
}

/// 数一数导出文本里的 `accounts` 数组；各家导出格式都用它装账号，识别不出返回 None。
fn count_accounts(text: &str) -> Option<usize> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    value.get("accounts")?.as_array().map(Vec::len)
}

fn known(key: &str) -> Option<PlatformId> {
    PLATFORMS.iter().copied().find(|id| id.key() == key)
}

/// 预览用的逐平台行：只数账号，不导入。
fn preview_rows(doc: &Document) -> Vec<Row> {
    doc.platforms
        .iter()
        .map(|(key, text)| Row {
            platform: known(key),
            key: key.clone(),
            outcome: Outcome::Pending(count_accounts(text)),
        })
        .collect()
}

fn read_document(path: &Path, pass: &Passphrase) -> Result<Document, String> {
    let meta = std::fs::metadata(path).map_err(|_| "无法读取所选的备份文件。".to_owned())?;
    if meta.len() as usize > backup::MAX_FILE {
        return Err("备份文件大得异常，已拒绝读取。".to_owned());
    }
    let blob = std::fs::read(path).map_err(|_| "无法读取所选的备份文件。".to_owned())?;
    let plain = backup::open(pass, &blob).map_err(|error| error.to_string())?;
    let doc: Document = serde_json::from_slice(&plain).map_err(|_| NOT_BACKUP.to_owned())?;
    if doc.version != 1 {
        return Err(format!(
            "这份备份来自其他版本的栖木（格式 {}），当前程序无法读取。",
            doc.version
        ));
    }
    Ok(doc)
}

/// 逐平台导出的收获：两个映射进备份正文，`rows` 进结果。
struct Exported {
    platforms: BTreeMap<String, String>,
    orders: BTreeMap<String, Vec<String>>,
    rows: Vec<Row>,
}

/// 逐平台导出：一个平台失败不影响其他平台，失败原因进结果而不是中断整份备份。
fn export_in(slots: &[(PlatformId, PlatformSlot)], orders: &Store) -> Exported {
    let mut platforms = BTreeMap::new();
    let mut saved_orders = BTreeMap::new();
    let mut rows = Vec::new();
    for (id, slot) in slots {
        let outcome = match exclusive(slot, |platform| platform.export_accounts()) {
            Ok(text) => {
                let count = count_accounts(&text).unwrap_or(0);
                platforms.insert(id.key().to_owned(), text);
                Outcome::Done(count)
            }
            Err(error) => Outcome::Failed(error.to_string()),
        };
        if let Some(ids) = orders.dump(*id) {
            saved_orders.insert(id.key().to_owned(), ids);
        }
        rows.push(Row {
            platform: Some(*id),
            key: id.key().to_owned(),
            outcome,
        });
    }
    Exported {
        platforms,
        orders: saved_orders,
        rows,
    }
}

fn export_job(
    slots: Vec<(PlatformId, PlatformSlot)>,
    orders: Store,
    path: PathBuf,
    pass: Passphrase,
) -> Result<Report, String> {
    let Exported {
        platforms,
        orders,
        rows,
    } = export_in(&slots, &orders);
    let plain = serde_json::to_vec(&Document {
        version: 1,
        created_at: clock::local_datetime(std::time::SystemTime::now()).unwrap_or_default(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        platforms,
        orders,
    })
    .map_err(|_| "无法生成备份内容。".to_owned())?;
    let blob = backup::seal(&pass, &plain).map_err(|error| error.to_string())?;
    secret::write_atomic(&path, &blob)
        .map_err(|_| "备份文件没有写入成功，请检查保存位置是否可用。".to_owned())?;
    Ok(Report {
        path,
        exported: true,
        rows,
        orders: 0,
        failure: None,
    })
}

struct Restored {
    report: Report,
    /// 排列被覆盖的平台，需要重新读取排列文件。
    reordered: Vec<PlatformId>,
}

/// 逐平台导入：各自独立，一个平台失败不回滚也不影响其他平台；排列最后处理。
fn restore_in(
    slots: &[(PlatformId, PlatformSlot)],
    orders: &Store,
    path: PathBuf,
    doc: &Document,
) -> Restored {
    let mut rows = Vec::new();
    for (key, payload) in &doc.platforms {
        let outcome = match slots.iter().find(|(id, _)| id.key() == key) {
            Some((_, slot)) => {
                match exclusive(slot, |platform| platform.import_accounts(payload)) {
                    Ok(count) => Outcome::Done(count),
                    Err(error) => Outcome::Failed(error.to_string()),
                }
            }
            None => Outcome::Failed(UNSUPPORTED.to_owned()),
        };
        rows.push(Row {
            platform: known(key),
            key: key.clone(),
            outcome,
        });
    }
    let mut count = 0;
    let mut reordered = Vec::new();
    for (key, ids) in &doc.orders {
        let Some(id) = known(key) else { continue };
        if orders.restore(id, ids.clone()).is_ok() {
            count += 1;
            reordered.push(id);
        }
    }
    Restored {
        report: Report {
            path,
            exported: false,
            rows,
            orders: count,
            failure: None,
        },
        reordered,
    }
}

impl App {
    /// 设置页「导出整库备份…」：先选保存位置，再弹出口令框。
    pub(crate) fn backup_export_begin(&mut self) {
        if self.backup.is_some() {
            return;
        }
        let stamp = clock::local_date(std::time::SystemTime::now())
            .map(|(y, m, d)| format!("{y}-{m:02}-{d:02}"))
            .unwrap_or_default();
        match file_dialog::save_backup(&format!("cadt-perch-{stamp}")) {
            Ok(Some(path)) => self.backup = Some(session(Step::Export { path })),
            Ok(None) => {}
            Err(error) => self.settings_error = Some(error.to_string()),
        }
    }

    /// 设置页「从备份恢复…」：先选文件，再输入口令解密预览。
    pub(crate) fn backup_import_begin(&mut self) {
        if self.backup.is_some() {
            return;
        }
        match file_dialog::open_backup() {
            Ok(Some(path)) => self.backup = Some(session(Step::Unlock { path })),
            Ok(None) => {}
            Err(error) => self.settings_error = Some(error.to_string()),
        }
    }

    pub(crate) fn backup_view(&self) -> Option<&Session> {
        self.backup.as_ref()
    }

    /// 取口令并清掉上一条错误；口令不合格时留在当前步骤并给出原因。
    fn backup_pass(&mut self, text: String) -> Option<(Passphrase, PathBuf)> {
        let session = self.backup.as_mut()?;
        if session.busy {
            return None;
        }
        let path = session.step.path();
        session.error = None;
        match Passphrase::new(text) {
            Ok(pass) => {
                session.busy = true;
                Some((pass, path))
            }
            Err(error) => {
                session.error = Some(error.to_string());
                None
            }
        }
    }

    /// 备份弹窗用到的全部平台槽位；导出与恢复在后台线程独占访问它们。
    fn backup_slots(&self) -> Vec<(PlatformId, PlatformSlot)> {
        PLATFORMS
            .iter()
            .filter_map(|id| self.platforms.get(id).map(|slot| (*id, slot.clone())))
            .collect()
    }

    /// 导出口令已确认：各平台导出与写文件在后台进行。
    pub(crate) fn backup_export(&mut self, text: String) {
        let Some((pass, path)) = self.backup_pass(text) else {
            return;
        };
        let slots = self.backup_slots();
        let orders = self.orders.clone();
        if self
            .queue
            .spawn(move |sink: JobSender<AppEvent>| {
                sink.send(AppEvent::BackupExported(export_job(
                    slots, orders, path, pass,
                )));
            })
            .is_err()
        {
            // 队列已关闭（界面正在销毁）：直接收起，不留“处理中”。
            self.backup = None;
        }
    }

    /// 恢复第一步的口令：解密并统计各平台账号数，不写入任何东西。
    pub(crate) fn backup_unlock(&mut self, text: String) {
        let Some((pass, path)) = self.backup_pass(text) else {
            return;
        };
        if self
            .queue
            .spawn(move |sink: JobSender<AppEvent>| {
                let inspected = read_document(&path, &pass).map(|doc| Inspected {
                    created_at: doc.created_at.clone(),
                    app_version: doc.app_version.clone(),
                    rows: preview_rows(&doc),
                    doc: Box::new(doc),
                });
                sink.send(AppEvent::BackupInspected(inspected));
            })
            .is_err()
        {
            self.backup = None;
        }
    }

    /// 预览确认后执行恢复；逐平台结果到达后刷新对应账号列表。
    pub(crate) fn backup_restore(&mut self) {
        let Some(session) = self.backup.as_mut() else {
            return;
        };
        if session.busy {
            return;
        }
        let Step::Preview { path, doc, .. } = &session.step else {
            return;
        };
        let (path, doc) = (path.clone(), doc.clone());
        session.busy = true;
        session.error = None;
        let slots = self.backup_slots();
        let orders = self.orders.clone();
        if self
            .queue
            .spawn(move |sink: JobSender<AppEvent>| {
                let restored = restore_in(&slots, &orders, path, &doc);
                for id in restored.reordered {
                    sink.send(AppEvent::OrderLoaded(id, orders.load(id)));
                }
                sink.send(AppEvent::BackupRestored(restored.report));
            })
            .is_err()
        {
            self.backup = None;
        }
    }

    /// 关闭备份弹窗；进行中的后台任务照常结束，结果到达时因会话已清空而被丢弃。
    pub(crate) fn backup_close(&mut self) {
        self.backup = None;
    }

    pub(super) fn backup_exported(&mut self, result: Result<Report, String>) {
        let Some(session) = &mut self.backup else {
            return;
        };
        session.busy = false;
        session.error = None;
        let path = session.step.path();
        session.step =
            Step::Report(result.unwrap_or_else(|message| Report::failed(path, message, true)));
    }

    pub(super) fn backup_inspected(&mut self, result: Result<Inspected, String>) {
        let Some(session) = &mut self.backup else {
            return;
        };
        session.busy = false;
        match result {
            Ok(inspected) => {
                session.error = None;
                let path = session.step.path();
                session.step = Step::Preview {
                    path,
                    created_at: inspected.created_at,
                    app_version: inspected.app_version,
                    doc: inspected.doc,
                    rows: inspected.rows,
                };
            }
            // 留在输入口令这一步，让用户重试。
            Err(message) => session.error = Some(message),
        }
    }

    pub(super) fn backup_restored(&mut self, report: Report) {
        let touched = done_platforms(&report);
        if let Some(session) = &mut self.backup {
            session.busy = false;
            session.error = None;
            session.step = Step::Report(report);
        }
        self.relist(&touched);
    }

    /// 恢复过的平台重读账号列表，新账号才会出现；正忙的平台留到下次刷新。
    fn relist(&mut self, ids: &[PlatformId]) {
        for id in ids {
            let commands = self.workbench.relist(*id);
            self.dispatch(commands);
        }
    }
}

/// 本次实际导入成功的平台。
fn done_platforms(report: &Report) -> Vec<PlatformId> {
    report
        .rows
        .iter()
        .filter_map(|row| match (row.platform, &row.outcome) {
            (Some(id), Outcome::Done(_)) => Some(id),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed(text: &str, version: u32) -> Vec<u8> {
        let json = serde_json::to_vec(&serde_json::json!({
            "version": version,
            "created_at": "2026-12-19 10:00",
            "app_version": "0.0.0",
            "platforms": { "codex-intl": text },
            "orders": { "codex-intl": ["b", "a"], "ghost": ["x"] },
        }))
        .unwrap();
        backup::seal(&Passphrase::new("fixture-pass".to_owned()).unwrap(), &json).unwrap()
    }

    #[test]
    fn counts_accounts_in_platform_payloads() {
        let text = r#"{"version":1,"platform":"codex-intl","accounts":[{"id":"a"},{"id":"b"}]}"#;
        assert_eq!(count_accounts(text), Some(2));
        assert_eq!(count_accounts(r#"{"accounts":[]}"#), Some(0));
        assert_eq!(count_accounts(r#"{"accounts":{}}"#), None);
        assert_eq!(count_accounts("not json"), None);
    }

    #[test]
    fn document_round_trips_and_rejects_wrong_passphrase_or_version() {
        let dir = std::env::temp_dir().join(format!("cadt-backup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fixture.cadt-backup");
        let pass = Passphrase::new("fixture-pass".to_owned()).unwrap();
        let text = r#"{"version":1,"platform":"codex-intl","accounts":[{"id":"a"},{"id":"b"}]}"#;

        std::fs::write(&path, sealed(text, 1)).unwrap();
        let doc = read_document(&path, &pass).unwrap();
        assert_eq!(doc.platforms["codex-intl"], text);
        assert_eq!(doc.orders["codex-intl"], ["b", "a"]);
        let rows = preview_rows(&doc);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].platform,
            Some(PlatformId::new(
                crate::core::model::PlatformKind::Codex,
                crate::core::model::Edition::International,
            ))
        );
        assert!(matches!(rows[0].outcome, Outcome::Pending(Some(2))));

        let wrong = Passphrase::new("another-pass".to_owned()).unwrap();
        assert!(read_document(&path, &wrong).err().unwrap().contains("口令"));
        let mut truncated = sealed(text, 1);
        truncated.truncate(20);
        std::fs::write(&path, truncated).unwrap();
        assert!(read_document(&path, &pass).err().unwrap().contains("损坏"));

        std::fs::write(&path, sealed(text, 2)).unwrap();
        assert!(
            read_document(&path, &pass)
                .err()
                .unwrap()
                .contains("格式 2")
        );

        // 能解密但不是栖木的文档结构。
        let blob = backup::seal(&pass, b"[1,2,3]").unwrap();
        std::fs::write(&path, blob).unwrap();
        assert!(
            read_document(&path, &pass)
                .err()
                .unwrap()
                .contains("无法识别")
        );
        assert!(read_document(&dir.join("missing.cadt-backup"), &pass).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_platform_keys_are_flagged_not_imported() {
        let doc = Document {
            version: 1,
            created_at: String::new(),
            app_version: String::new(),
            platforms: BTreeMap::from([
                ("ghost-cn".to_owned(), r#"{"accounts":[{},{}]}"#.to_owned()),
                ("zcode-cn".to_owned(), r#"{"accounts":[]}"#.to_owned()),
            ]),
            orders: BTreeMap::new(),
        };
        let rows = preview_rows(&doc);
        let ghost = rows.iter().find(|row| row.key == "ghost-cn").unwrap();
        assert_eq!(ghost.platform, None);
        assert!(matches!(ghost.outcome, Outcome::Pending(Some(2))));
        assert!(rows.iter().any(|row| row.platform.is_some()));
    }
}
