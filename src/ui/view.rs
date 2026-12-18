//! 展示策略由同一份平台状态推导。未接管登录的区服只展示指引，不给它们账号命令。
use super::{
    capability::{self, AccountAccess, Reading},
    tokens::{Ink, Palette},
};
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
    /// 桌面账号与 CLI 独立配置在同一页分上下两个模块展示。
    Overlay,
    Browser,
    Guide,
}

pub(super) fn mode(id: PlatformId) -> Mode {
    if crate::app::browser::Site::active(id).is_some() {
        return Mode::Browser;
    }
    match capability::of(id).accounts {
        AccountAccess::Managed => Mode::Accounts,
        AccountAccess::LocalProfile => Mode::Profiles,
        AccountAccess::Overlay => Mode::Overlay,
        AccountAccess::Manual => Mode::Guide,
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
        BusyKind::ProfileLogin => "正在打开官方登录",
        BusyKind::Renaming => "正在重命名",
        BusyKind::Removing => "正在移除",
        BusyKind::Claiming => "正在领取",
        BusyKind::Warming => "正在预热",
        BusyKind::Resetting => "正在使用重置卡",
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
        Some(CreditsState::Usage(usage)) => {
            let line = usage
                .lines
                .first()
                .cloned()
                .unwrap_or_else(|| "暂不可用".into());
            (line, if usage.exhausted { Warning } else { Info })
        }
        Some(CreditsState::Unavailable(_) | CreditsState::Ready(_)) => ("暂不可用".into(), Warning),
        _ if s.is_some_and(|x| x.loading) => ("查询中".into(), Info),
        _ => ("未查询".into(), Info),
    }
}
pub(super) fn format_tokens(units: f64) -> String {
    if units >= 100_000_000.0 {
        let value = units / 100_000_000.0;
        if (value - value.round()).abs() < 0.05 {
            format!("{:.0}亿", value.round())
        } else {
            format!("{value:.1}亿")
        }
    } else if units >= 10_000.0 {
        format!("{:.1}万", units / 10_000.0)
    } else if units > 0.0 {
        format!("{units:.0}")
    } else {
        String::new()
    }
}

/// 弹窗中的套餐单行摘要（名称、Token 额度、来源与时间窗）。
pub(super) fn offer_line(offer: &crate::core::model::ClaimOffer) -> String {
    let units = format_tokens(offer.total_units());
    let name = offer.name.trim();
    let name = if name.is_empty() {
        offer.plan_id.as_str()
    } else {
        name
    };
    let now = SystemTime::now();
    let state = if offer.claimable_at(now) {
        offer.source.label()
    } else if offer.starts_at.is_some_and(|start| now < start) {
        "未开始"
    } else {
        "已结束"
    };
    if units.is_empty() {
        format!("{name} · {state}")
    } else {
        format!("{name} · {units} tokens · {state}")
    }
}

/// 账号摘要：优先级最高的可领活动套餐（含 Token 额度/来源/状态）。
pub(super) fn offer_summary(s: Option<&StatusView>) -> Option<String> {
    let status = s?;
    let offer = status.offers.first()?;
    let now = SystemTime::now();
    let state = if offer.claimable_at(now) {
        offer.source.label()
    } else {
        "未开始"
    };
    let units = format_tokens(offer.total_units());
    let name = if offer.name.trim().is_empty() {
        offer.plan_id.as_str()
    } else {
        offer.name.trim()
    };
    let mut text = if units.is_empty() {
        format!("可领：{name} · {state}")
    } else {
        format!("可领：{name} · {units} tokens · {state}")
    };
    if status.offers.len() > 1 {
        text.push_str(&format!(" 等{}个", status.offers.len()));
    }
    Some(text)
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
    } else if let Some(CreditsState::Usage(u)) = s.map(|x| &x.credits) {
        when(u.observed_at)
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
    let desktop_overlay =
        mode == Mode::Overlay && a.source == crate::core::model::AccountSource::Desktop;
    let profile_like = mode == Mode::Profiles
        || (mode == Mode::Overlay && a.source == crate::core::model::AccountSource::CliProfile);
    if mode == Mode::Accounts || desktop_overlay {
        if a.current {
            info.push("当前使用".into());
        }
        let credit_text = match s.map(|value| &value.credits) {
            Some(CreditsState::Usage(usage))
                if a.source == crate::core::model::AccountSource::Desktop =>
            {
                usage.lines.join("；")
            }
            _ => format!("积分 {}", credits(s).0),
        };
        info.extend([
            credit_text,
            timestamp(s),
            format!("今日签到 {}", checkin(s)),
        ]);
        if let Some(summary) = offer_summary(s) {
            info.push(summary);
        }
        if let Some(error) = s.and_then(|value| value.offers_error.as_deref()) {
            info.push(error.to_string());
        }
    } else if profile_like {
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
    if let Some(site) = crate::app::browser::Site::active(id) {
        return format!("官方账号页 · {}", site.host());
    }
    if state.accounts_loading {
        return "正在刷新…".into();
    }
    if id.kind == PlatformKind::Codex {
        let cli = match &state.install {
            InstallView::Present(i) => format!("独立 CLI {}", i.version),
            InstallView::Missing => "未找到独立 CLI".into(),
            InstallView::Failed(_) => "独立 CLI 未核验".into(),
            InstallView::Loading => "独立 CLI 待检测".into(),
        };
        return format!("{} · {cli}", state.codex_desktop.label());
    }
    if id.kind == PlatformKind::MiniMax {
        let cli = match &state.install {
            InstallView::Present(i) => format!("CLI {}", i.version),
            InstallView::Failed(_) => "CLI 未核验".into(),
            InstallView::Loading => "检测中…".into(),
            InstallView::Missing => "未找到 CLI".into(),
        };
        return match state.minimax.version() {
            Some(version) => format!("桌面版 {version} · {cli}"),
            None if state.minimax.issue.is_some() => format!("桌面版未核验 · {cli}"),
            None => cli,
        };
    }
    let c = capability::of(id);
    match &state.install {
        InstallView::Loading => "正在检测安装…".into(),
        InstallView::Present(i) => {
            let mut parts = vec![if mode(id) == Mode::Accounts {
                if i.running {
                    "客户端运行中"
                } else {
                    "客户端未运行"
                }
            } else if c.accounts == AccountAccess::LocalProfile {
                "检测到候选终端"
            } else {
                "已检测到安装"
            }];
            if !i.version.is_empty() {
                parts.push(i.version.as_str());
            }
            match c.readings {
                Reading::OfficialClient if c.accounts == AccountAccess::Manual => {
                    parts.push("官方端手动管理")
                }
                Reading::OfficialClient => parts.push("积分以客户端为准"),
                _ => {}
            }
            if mode(id) == Mode::Accounts && i.running {
                parts.push("添加前请先保存工作并退出客户端");
            }
            if mode(id) == Mode::Accounts && id.kind == PlatformKind::WorkBuddy {
                parts.push("切号请用栖木，勿在客户端点「登录其他账号」");
            }
            parts.join("    ·    ")
        }
        InstallView::Missing if c.accounts == AccountAccess::LocalProfile => {
            "未检测到受支持的官方终端".into()
        }
        InstallView::Missing if id.kind == PlatformKind::WorkBuddy => {
            "未找到此版本 · 请打开对应客户端后刷新".into()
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
                GlobalBusy::ClaimAll { done, total } => {
                    return (format!("正在核实并领取 · 已处理 {done}/{total}"), Info);
                }
                GlobalBusy::Adding if mode(id) == Mode::Profiles => "正在准备独立配置…",
                GlobalBusy::Adding => "正在准备登录…",
                GlobalBusy::Importing => "正在导入当前登录…",
                GlobalBusy::Exporting => "正在导出账号…",
                GlobalBusy::ImportingFile => "正在导入账号文件…",
                GlobalBusy::AddingApi => "正在验证并保存 API Key 账户…",
            }
            .into(),
            Info,
        );
    }
    if let Some(n) = &s.notice {
        return (n.text.clone(), n.kind);
    }
    if let Some(site) = crate::app::browser::Site::active(id) {
        if !s.accounts.is_empty() && selected(s).is_none() {
            return ("先选别名，再登录。".into(), Info);
        }
        return (site.step().into(), Info);
    }
    if let Some(problem) = &s.minimax.issue {
        return (problem.clone(), Warning);
    }
    if id.kind == PlatformKind::MiniMax && mode(id) == Mode::Overlay {
        if let InstallView::Failed(reason) = &s.install {
            return (reason.clone(), Warning);
        }
        if let Some(a) = selected(s) {
            if let Some(status) = s.statuses.get(&a.id) {
                match &status.credits {
                    CreditsState::Unavailable(reason) => return (reason.clone(), Warning),
                    CreditsState::NeedsLogin => {
                        return ("请在桌面客户端重新登录后刷新。".into(), Warning);
                    }
                    _ => {}
                }
                if status.loading {
                    return ("正在查询额度与签到…".into(), Info);
                }
            }
            return if a.source == crate::core::model::AccountSource::Desktop {
                ("方向键选择账号，按 Enter 或双击确认切换。".into(), Info)
            } else {
                ("方向键选择配置，按 Enter 或双击打开终端。".into(), Info)
            };
        }
        return (
            "桌面账号可保存快照并切换；CLI 配置只打开官方终端，不读登录。".into(),
            Info,
        );
    }
    if id.kind == PlatformKind::Codex
        && s.codex_desktop.found()
        && !matches!(s.install, InstallView::Present(_))
    {
        return (
            "桌面版可直接打开。独立配置与查额度需要已核验的独立 CLI。".into(),
            Info,
        );
    }
    if let InstallView::Failed(reason) = &s.install {
        return (reason.clone(), Warning);
    }
    if let Some(profile) = crate::app::official::profile(id) {
        if !matches!(s.install, InstallView::Present(_)) {
            return (
                "未核验到可用的官方终端。在官方终端手动管理，不改现有配置。".into(),
                Info,
            );
        }
        return (profile.guidance().into(), Info);
    }
    if mode(id) == Mode::Guide {
        return (
            "由官方客户端管理登录；栖木不保存该平台的登录信息。".into(),
            Info,
        );
    }
    if matches!(s.install, InstallView::Missing) {
        return (
            if id.kind == PlatformKind::WorkBuddy {
                "请核对区服，启动对应版本后点「刷新」。".into()
            } else {
                "安装客户端后请刷新。仍可管理本机已保存的账号。".into()
            },
            Warning,
        );
    }
    if let Some(a) = selected(s) {
        if let Some(status) = s.statuses.get(&a.id) {
            match &status.credits {
                CreditsState::Unavailable(reason) => return (reason.clone(), Warning),
                CreditsState::NeedsLogin => {
                    return (
                        if id.kind == PlatformKind::WorkBuddy {
                            "登录已失效：请在客户端重新登录后刷新；切号请用栖木，勿点客户端「登录其他账号」。"
                        } else {
                            "请在客户端重新登录后刷新。"
                        }
                        .into(),
                        Warning,
                    );
                }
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
    if let Some(g) = crate::app::official::guide(id) {
        return g.rows;
    }
    match id.kind {
        PlatformKind::ZCode => [
            ("账号", "在 ZCode 登录页选中国区，再用官方浏览器入口授权。"),
            ("套餐余量", "设置 → 使用统计，选择个人套餐或组织。"),
            ("切换套餐", "设置 → 模型设置 → 连接方式；不是切换账号。"),
        ],
        PlatformKind::Qoder => [
            (
                "账号",
                if id.edition == Edition::China {
                    "在中国站客户端核对或更换账号。"
                } else {
                    "在国际版客户端核对或更换账号。"
                },
            ),
            (
                "活动入口",
                if id.edition == Edition::China {
                    "中国站客户端左下角头像 → 权益中心。"
                } else {
                    "国际版左下角用量面板 → 礼物图标。"
                },
            ),
            ("查看余额", "对应站点官网头像 → Settings → Usage。"),
        ],
        PlatformKind::Antigravity => [
            ("账号", "仅在官方终端或客户端管理账号。"),
            ("查看配额", "在该终端输入 /usage。"),
            ("核对窗口", "分模型组与时间窗口查看，不累加为积分。"),
        ],
        PlatformKind::Codex => [
            ("当前身份", "只在官方 Codex CLI 核对当前账号。"),
            ("用量", "查看会话 /status，或 ChatGPT 的用量页（如可见）。"),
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
    if crate::app::browser::Site::active(id).is_some() {
        return ("还没有浏览器别名", "添加一个别名，选择对应的 Edge 资料。");
    }
    if s.accounts_error.is_some() {
        return ("读取失败", "请检查权限后再刷新。");
    }
    if id.kind == PlatformKind::Codex && !matches!(s.install, InstallView::Present(_)) {
        return if s.codex_desktop.found() {
            (
                "已找到 Codex 桌面版",
                "可直接打开桌面版。独立配置和额度查询另需官方独立 CLI。",
            )
        } else if s.codex_desktop_read_failed() {
            (
                "无法读取桌面版登记",
                "可从开始菜单检查 Codex；独立 CLI 的状态见上方。",
            )
        } else {
            (
                "未找到可用的 Codex",
                "桌面版和独立 CLI 分开检测，请根据上方状态和安装说明处理。",
            )
        };
    }
    if matches!(s.install, InstallView::Missing) {
        if id.kind == PlatformKind::MiniMax {
            return (
                "还没有桌面账号",
                "用「添加账号」在官方网页授权，或在桌面客户端登录后点「保存当前」。",
            );
        }
        if id.kind == PlatformKind::WorkBuddy {
            return ("未找到客户端", "请打开对应版本后点「刷新」。");
        }
        return ("未找到客户端", "安装后点「刷新」重新检测。");
    }
    if mode(id) == Mode::Profiles {
        return if matches!(s.install, InstallView::Present(_)) {
            ("还没有独立配置", "添加配置后，在官方终端完成登录。")
        } else {
            ("尚未核验官方终端", "可在官方客户端手动管理登录。")
        };
    }
    (
        "还没有保存的账号",
        "在客户端登录后点「刷新」，或添加新账号。",
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn codex_desktop_and_cli_are_independent_status_columns() {
        use crate::core::{
            model::{Edition, PlatformId, PlatformKind},
            platform::Installation,
        };
        let id = PlatformId::new(PlatformKind::Codex, Edition::International);
        for desk in [false, true] {
            for cli in [false, true] {
                let mut state = super::PlatformState::default();
                state.test_set_codex_desktop(desk);
                state.install = if cli {
                    super::InstallView::Present(Installation {
                        version: "0.177.4".into(),
                        running: false,
                    })
                } else {
                    super::InstallView::Missing
                };
                let label = super::install(id, &state);
                assert_eq!(label.contains("桌面版 26.1212"), desk);
                assert_eq!(label.contains("独立 CLI 0.177.4"), cli);
                assert_eq!(
                    super::empty(id, &state).0 == "已找到 Codex 桌面版",
                    desk && !cli
                );
                let actions = crate::ui::actions::Actions::new(id, &state);
                assert!(actions.add);
                assert_eq!(actions.profile_add, cli);
            }
        }
    }
    use super::*;
    use crate::core::model::Credits;
    #[test]
    fn profile_view_does_not_infer_current_login() {
        let a = Account {
            id: "fixture".into(),
            label: "合成配置".into(),
            detail: String::new(),
            current: true,
            last_started_at: None,
            source: crate::core::model::AccountSource::CliProfile,
        };
        let profile = accessible_row(Mode::Profiles, &a, None, None);
        assert!(!profile.contains("当前使用") && !profile.contains("积分"));
        assert!(accessible_row(Mode::Accounts, &a, None, None).contains("当前使用"));
    }
    #[test]
    fn workbuddy_warns_against_in_client_account_switching() {
        let id = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
        let mut state = PlatformState::default();
        state.install = InstallView::Present(crate::core::platform::Installation {
            version: "5.13.2".into(),
            running: false,
        });
        assert!(super::install(id, &state).contains("勿在客户端点「登录其他账号」"));
        // 其他平台不出现 WorkBuddy 的专属提示。
        let qoder = PlatformId::new(PlatformKind::Qoder, Edition::China);
        assert!(!super::install(qoder, &state).contains("登录其他账号"));
        let account = Account {
            id: "user-1".into(),
            label: "合成账号".into(),
            detail: String::new(),
            current: true,
            last_started_at: None,
            source: crate::core::model::AccountSource::Desktop,
        };
        state.selected = Some(account.id.clone());
        state.accounts.push(account);
        state.statuses.insert(
            "user-1".into(),
            StatusView {
                credits: CreditsState::NeedsLogin,
                ..Default::default()
            },
        );
        assert!(
            super::notice(id, &state)
                .0
                .contains("勿点客户端「登录其他账号」")
        );
        assert_eq!(super::notice(qoder, &state).0, "请在客户端重新登录后刷新。");
    }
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
        assert_ne!(guide(cn)[1], guide(intl)[1]);
        for id in crate::app::PLATFORMS {
            let expected = match id.kind {
                PlatformKind::WorkBuddy
                | PlatformKind::Qoder
                | PlatformKind::ZCode
                | PlatformKind::Claude
                | PlatformKind::Antigravity => Mode::Accounts,
                PlatformKind::Codex | PlatformKind::MiniMax => Mode::Overlay,
            };
            assert_eq!(mode(id), expected);
        }
    }
}
