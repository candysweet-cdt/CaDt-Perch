//! 展示策略由同一份平台状态推导。未接管登录的区服只展示指引，不给它们账号命令。
use super::tokens::{Ink, Palette};
use crate::app::types::{BusyKind, GlobalBusy, InstallView, NoticeKind, PlatformState, StatusView};
use crate::core::model::{Account, CheckinState, CreditsState, Edition, PlatformId, PlatformKind};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::FileTimeToLocalFileTime,
    System::Time::FileTimeToSystemTime,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    Accounts,
    Profiles,
    Guide,
}

pub(super) fn mode(id: PlatformId) -> Mode {
    match id.kind {
        PlatformKind::WorkBuddy => Mode::Accounts,
        PlatformKind::MiniMax if id.edition == Edition::China => Mode::Profiles,
        _ => Mode::Guide,
    }
}

pub(super) fn platform_label(id: PlatformId) -> String {
    format!("{} · {}", id.label(), id.edition_label())
}

pub(super) fn selected(state: &PlatformState) -> Option<&Account> {
    state
        .accounts
        .iter()
        .find(|a| state.selected.as_ref() == Some(&a.id))
}

pub(super) fn label(a: &Account) -> &str {
    if a.label.trim().is_empty() {
        "未命名"
    } else {
        a.label.trim()
    }
}

pub(super) fn busy(b: BusyKind) -> &'static str {
    match b {
        BusyKind::Switching => "正在启动",
        BusyKind::Renaming => "正在重命名",
        BusyKind::Removing => "正在移除",
        BusyKind::Claiming => "正在领取",
    }
}

pub(super) fn when(at: SystemTime) -> String {
    let Some(ticks) = at
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|t| u64::try_from(t.as_nanos() / 100).ok())
        .and_then(|t| t.checked_add(116_444_736_000_000_000))
    else {
        return "时间未知".into();
    };
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    let mut st = SYSTEMTIME::default();
    // SAFETY: 输入、输出都是调用期间存活的本地结构，不保留指针。
    unsafe {
        if FileTimeToLocalFileTime(&ft, &mut local) == 0
            || FileTimeToSystemTime(&local, &mut st) == 0
        {
            return "时间未知".into();
        }
    }
    format!(
        "{:02}/{:02} {:02}:{:02}",
        st.wMonth, st.wDay, st.wHour, st.wMinute
    )
}

pub(super) fn credits(s: Option<&StatusView>) -> (String, NoticeKind) {
    use NoticeKind::*;
    match s.map(|s| &s.credits) {
        Some(CreditsState::Ready(c)) if c.unlimited => ("不限量".into(), Success),
        Some(CreditsState::Ready(c)) if c.total.is_finite() && c.total >= 0. => {
            let amount = if c.total > 0. && c.total < 0.01 {
                "< 0.01".into()
            } else {
                format!("{:.2}", c.total)
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            };
            (amount, Info)
        }
        Some(CreditsState::NeedsLogin) => ("需重新登录".into(), Warning),
        Some(CreditsState::Unavailable(_) | CreditsState::Ready(_)) => ("暂不可用".into(), Warning),
        _ if s.is_some_and(|x| x.loading) => ("查询中".into(), Info),
        _ => ("未查询".into(), Info),
    }
}
pub(super) fn checkin(s: Option<&StatusView>) -> &'static str {
    match s.map(|x| &x.checkin) {
        Some(CheckinState::Available) => "可领取",
        Some(CheckinState::Claimed) => "已领取",
        Some(CheckinState::Unavailable) => "暂不可用",
        _ if s.is_some_and(|x| x.loading) => "查询中",
        _ => "未查询",
    }
}
pub(super) fn timestamp(s: Option<&StatusView>) -> String {
    if s.is_some_and(|x| x.loading) {
        return "正在更新".into();
    }
    if let Some(CreditsState::Ready(c)) = s.map(|x| &x.credits) {
        when(c.updated_at)
    } else {
        String::new()
    }
}
pub(super) fn accessible_row(
    mode: Mode,
    a: &Account,
    s: Option<&StatusView>,
    op: Option<BusyKind>,
) -> String {
    let mut info = vec![label(a).into(), a.detail.trim().to_string()];
    if mode == Mode::Accounts {
        if a.current {
            info.push("当前使用".into());
        }
        info.extend([
            format!("积分 {}", credits(s).0),
            timestamp(s),
            format!("今日签到 {}", checkin(s)),
        ]);
    } else {
        info.push(last_opened(a));
    }
    if let Some(op) = op {
        info.push(busy(op).into());
    }
    info.retain(|x| !x.is_empty());
    info.join("，")
}

pub(super) fn last_opened(a: &Account) -> String {
    a.last_started_at
        .map(when)
        .unwrap_or_else(|| "暂无记录".into())
}

pub(super) fn install(id: PlatformId, state: &PlatformState) -> String {
    if state.accounts_loading {
        return "正在刷新…".into();
    }
    if id.kind == PlatformKind::Codex {
        return "未连接 CLI    ·    手动查看".into();
    }
    match &state.install {
        InstallView::Loading => "正在检测安装…".into(),
        InstallView::Present(i) => {
            let mut parts = vec![if mode(id) == Mode::Accounts {
                if i.running {
                    "客户端运行中"
                } else {
                    "客户端未运行"
                }
            } else {
                "已检测到安装"
            }];
            if !i.version.is_empty() {
                parts.push(i.version.as_str());
            }
            if mode(id) == Mode::Guide {
                parts.push("手动查看");
            }
            parts.join("    ·    ")
        }
        InstallView::Missing => "未检测到安装".into(),
        InstallView::Failed(_) => "安装检测失败".into(),
    }
}

pub(super) fn color(k: NoticeKind, p: &Palette) -> Ink {
    match k {
        NoticeKind::Warning => p.warning,
        NoticeKind::Danger => p.danger,
        NoticeKind::Success => p.success,
        NoticeKind::Info => p.secondary,
    }
}

pub(super) fn notice(id: PlatformId, s: &PlatformState) -> (String, NoticeKind) {
    use NoticeKind::*;
    if let Some(err) = &s.accounts_error {
        return (format!("刷新失败：{err}"), Danger);
    }
    if let Some(op) = s.global_busy {
        return (
            match op {
                GlobalBusy::Adding => "正在准备登录…",
                GlobalBusy::Importing => "正在导入当前登录…",
            }
            .into(),
            Info,
        );
    }
    if let Some(n) = &s.notice {
        return (n.text.clone(), n.kind);
    }
    if let InstallView::Failed(reason) = &s.install
        && id.kind != PlatformKind::Codex
    {
        return (reason.clone(), Warning);
    }
    if mode(id) == Mode::Profiles {
        return (
            "请在终端用 /status 核对登录，/usage 查看用量。配置不代表已登录。".into(),
            Info,
        );
    }
    if mode(id) == Mode::Guide {
        return ("栖木未接管该平台的登录，页面不显示实时用量。".into(), Info);
    }
    if matches!(s.install, InstallView::Missing) {
        return (
            "安装客户端后请刷新。仍可管理本机已保存的账号。".into(),
            Warning,
        );
    }
    if let Some(a) = selected(s) {
        if let Some(status) = s.statuses.get(&a.id) {
            match &status.credits {
                CreditsState::Unavailable(reason) => return (reason.clone(), Warning),
                CreditsState::NeedsLogin => return ("请在客户端重新登录后刷新。".into(), Warning),
                _ => {}
            }
        }
        return ("方向键选择账号，按 Enter 或双击确认启动。".into(), Info);
    }
    (
        "刷新后会自动收录当前登录。解绑过的账号需手动导入。".into(),
        Info,
    )
}

pub(super) fn guide(id: PlatformId) -> [(&'static str, &'static str); 3] {
    match id.kind {
        PlatformKind::ZCode => [
            ("登录中国区", "登录页选中国区，再用浏览器授权。"),
            ("套餐余量", "设置 → 使用统计，选择个人套餐或组织。"),
            ("切换套餐", "设置 → 模型设置 → 连接方式。"),
        ],
        PlatformKind::Qoder => [
            (
                "活动入口",
                if id.edition == Edition::China {
                    "中国站客户端左下角头像 → 权益中心。"
                } else {
                    "国际版左下角用量面板 → 礼物图标。"
                },
            ),
            ("查看余额", "对应站点官网头像 → Settings → Usage。"),
            ("核对资格", "活动资格与领取结果以当前账号页面为准。"),
        ],
        PlatformKind::Antigravity => [
            ("登录终端", "在官方终端确认当前 CLI 的登录。"),
            ("查看配额", "在该终端输入 /usage。"),
            ("核对窗口", "分模型组与时间窗口查看，不累加为积分。"),
        ],
        PlatformKind::Codex => [
            ("当前会话", "在官方 Codex CLI 中输入 /status。"),
            ("用量详情", "在 ChatGPT 的设置中打开用量。"),
            ("核对窗口", "确认账号和工作区，分别查看各时间窗口。"),
        ],
        _ => [
            ("账号管理", "请在官方客户端核对登录。"),
            ("用量", "请在客户端查看。"),
            ("活动", "以官方回执为准。"),
        ],
    }
}

pub(super) fn empty(id: PlatformId, s: &PlatformState) -> (&'static str, &'static str) {
    if s.accounts_loading {
        return ("正在刷新…", "");
    }
    if s.accounts_error.is_some() {
        return ("读取失败", "请检查权限后再刷新。");
    }
    if matches!(s.install, InstallView::Missing) {
        return ("未找到客户端", "安装后点「刷新」重新检测。");
    }
    if mode(id) == Mode::Profiles {
        return ("还没有独立配置", "添加配置后，在官方终端完成登录。");
    }
    (
        "还没有保存的账号",
        "在客户端登录后点「刷新」，或添加新账号。",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::Credits;
    #[test]
    fn independent_types_and_no_fake_zero() {
        let mut s = StatusView::default();
        assert_eq!(credits(Some(&s)).0, "未查询");
        s.loading = true;
        assert_eq!(credits(Some(&s)).0, "查询中");
        s.credits = CreditsState::Unavailable("离线".into());
        assert_eq!(credits(Some(&s)).0, "暂不可用");
        s.credits = CreditsState::Ready(Credits {
            total: 0.,
            unlimited: false,
            updated_at: SystemTime::now(),
        });
        assert_eq!(credits(Some(&s)).0, "0");
        let cn = PlatformId::new(PlatformKind::Qoder, Edition::China);
        let intl = PlatformId::new(PlatformKind::Qoder, Edition::International);
        assert_ne!(guide(cn)[0], guide(intl)[0]);
        for id in crate::app::PLATFORMS {
            if !matches!(id.kind, PlatformKind::WorkBuddy | PlatformKind::MiniMax) {
                assert_eq!(mode(id), Mode::Guide);
            }
        }
    }
}
