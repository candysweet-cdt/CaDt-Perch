//! 界面动作权限与二次确认文案：由同一份平台状态推导，不直接执行 I/O。

use super::{
    capability,
    view::{self, Mode},
};
use crate::{
    app::{
        Workbench,
        types::{InstallView, PlatformState},
    },
    core::model::{Account, AccountSource, CheckinState, PlatformId},
};

pub(crate) const ID_REFRESH: u32 = 101;
pub(crate) const ID_IMPORT: u32 = 102;
pub(crate) const ID_ADD: u32 = 103;
pub(crate) const ID_ADD_CLOSE: u32 = 140;
pub(crate) const ID_CLAIM: u32 = 104;
pub(crate) const ID_SWITCH: u32 = 105;
pub(crate) const ID_RENAME: u32 = 106;
pub(crate) const ID_REMOVE: u32 = 107;
pub(crate) const ID_ORDER_UP: u32 = 114;
pub(crate) const ID_ORDER_DOWN: u32 = 115;
pub(crate) const ID_OFFICIAL_GUIDE: u32 = 116;
pub(crate) const ID_PROFILE_LOGIN: u32 = 117;
pub(crate) const ID_MINIMAX_PICK: u32 = 128;
pub(crate) const ID_MINIMAX_RESET: u32 = 129;
pub(crate) const ID_MINIMAX_OPEN: u32 = 130;
pub(crate) const ID_MINIMAX_PICK_DESKTOP: u32 = 131;
pub(crate) const ID_MINIMAX_PICK_CLI: u32 = 132;
pub(crate) const ID_SWITCH_CLOSE: u32 = 133;
pub(crate) const ID_PROFILE_ADD: u32 = 134;
pub(crate) const ID_IMPORT_ACCOUNTS: u32 = 135;
pub(crate) const ID_EXPORT_ACCOUNTS: u32 = 136;
pub(crate) const ID_WARMUP: u32 = 137;
pub(crate) const ID_RESET_CREDITS: u32 = 138;
pub(crate) const ID_API_ADD: u32 = 139;
pub(crate) const ID_AUTO_CLAIM: u32 = 141;
pub(crate) const ID_AUTO_INTERVAL: u32 = 142;
pub(crate) const ID_HISTORY: u32 = 143;
pub(crate) const ID_REFRESH_ACCOUNT: u32 = 144;
pub(crate) const ID_PROXY_SYSTEM: u32 = 145;
pub(crate) const ID_PROXY_DIRECT: u32 = 146;
pub(crate) const ID_TOGGLE_FROZEN: u32 = 147;
pub(crate) const ID_PLATFORM_BASE: u32 = 200;
pub(crate) const ID_TOOL_ANALYSIS: u32 = 300;
pub(crate) const ID_TOOL_PROXY: u32 = 301;
pub(crate) const ID_TOOL_SETTINGS: u32 = 302;
pub(crate) const ID_TOOL_CODEX_CONFIG: u32 = 303;
pub(crate) const ID_TOOL_OVERVIEW: u32 = 305;
pub(crate) const ID_TOOL_AUTO_CLAIM: u32 = 304;

#[derive(Debug)]
pub(crate) struct Actions {
    pub mode: Mode,
    pub refresh: bool,
    pub import: bool,
    pub add: bool,
    /// 客户端运行中时，添加账号需经确认先关闭客户端。
    pub add_close: bool,
    pub manage: bool,
    pub profile_login: bool,
    pub switch: bool,
    /// 桌面账号运行时，经确认先关闭客户端再切换。
    pub switch_close: bool,
    pub claim: bool,
    pub unverified: bool,
    pub open_label: &'static str,
    pub claim_label: &'static str,
    pub export: bool,
    pub import_accounts: bool,
    pub warmup: bool,
    pub reset_cards: bool,
    pub api_add: bool,
    pub profile_add: bool,
    /// 所选账号会记录额度读数（桌面账号），可查看「额度历史」。
    pub history: bool,
}

impl Actions {
    pub fn new(id: PlatformId, s: &PlatformState) -> Self {
        Self::for_account(id, s, view::selected(s))
    }

    /// 以指定账号为上下文计算权限。账号行菜单传入行账号，避免依赖下一帧才更新的全局选中。
    pub fn for_account(id: PlatformId, s: &PlatformState, account: Option<&Account>) -> Self {
        let mode = view::mode(id);
        let unlocked = !s.minimax.busy
            && s.minimax.oauth.is_none()
            && s.oauth.is_none()
            && !s.reset_cards.open
            && s.global_busy.is_none()
            && s.busy.is_empty()
            && !s.accounts_loading;
        let ready = unlocked && s.accounts_error.is_none();
        let installed = matches!(s.install, InstallView::Present(_));
        let desktop_verified = match id.kind {
            crate::core::model::PlatformKind::MiniMax => s.minimax.version().is_some(),
            _ => true,
        };
        let desktop_running = match id.kind {
            crate::core::model::PlatformKind::MiniMax => s.minimax.running,
            // Codex 桌面版与独立 CLI 分开检测：未装 CLI 时也要如实反映桌面/CLI 进程，
            // 才能像其他平台一样在运行中提供「关闭并切换」。
            crate::core::model::PlatformKind::Codex => {
                s.codex_running || matches!(&s.install, InstallView::Present(i) if i.running)
            }
            _ => matches!(&s.install, InstallView::Present(i) if i.running),
        };
        let source = account.map(|a| a.source);
        let overlay = mode == Mode::Overlay;
        let desktop_selected = overlay && source == Some(AccountSource::Desktop);
        let profile_selected =
            mode == Mode::Profiles || (overlay && source == Some(AccountSource::CliProfile));
        let managed = mode == Mode::Accounts || desktop_selected;
        let current = managed && account.is_some_and(|a| a.current);
        let manage = mode != Mode::Guide && ready && account.is_some();
        let status = account.and_then(|a| s.statuses.get(&a.id));
        let claimed = status.is_some_and(|v| v.checkin == CheckinState::Claimed);
        let checking = status.is_some_and(|v| v.loading);
        let open_label = if desktop_selected {
            if current {
                if desktop_running {
                    "正在使用"
                } else {
                    "启动客户端"
                }
            } else if desktop_running {
                "关闭并切换"
            } else {
                "切换并启动"
            }
        } else if profile_selected {
            "打开终端"
        } else if mode == Mode::Accounts {
            if current {
                if desktop_running {
                    "正在使用"
                } else {
                    "启动客户端"
                }
            } else if desktop_running {
                "关闭并切换"
            } else {
                "切换并启动"
            }
        } else if current {
            "启动客户端"
        } else {
            "切换并启动"
        };
        // 运行中的客户端可经确认关闭后再切换：叠加页桌面账号与账号管理模式都支持。
        let switch_close = if desktop_selected {
            manage && desktop_verified && !current && desktop_running
        } else if mode == Mode::Accounts {
            manage && installed && !current && desktop_running
        } else {
            false
        };
        let switch = if desktop_selected {
            manage && desktop_verified && !(current && desktop_running)
        } else if profile_selected {
            manage && installed
        } else if mode == Mode::Accounts {
            manage && installed && !(current && desktop_running)
        } else {
            manage && installed
        };
        let unverified = !status.is_some_and(|v| v.checkin == CheckinState::Available);
        let activity = capability::activity_claim(id);
        let claim_label = if checking {
            "查询中"
        } else if claimed {
            if activity {
                "已领取"
            } else {
                "今日已领取"
            }
        } else if !unverified {
            if activity {
                "领取套餐"
            } else {
                "领取积分"
            }
        } else {
            "尝试领取"
        };
        let caps = capability::of(id);
        let transfer_allowed = ready && mode != Mode::Guide && capability::supports_transfer(id);
        Self {
            mode,
            refresh: unlocked && !s.statuses.values().any(|v| v.loading),
            import: (mode == Mode::Accounts && ready) || (overlay && ready && desktop_verified),
            add: mode != Mode::Guide && ready && (installed || (overlay && desktop_verified)),
            add_close: mode == Mode::Accounts
                && ready
                && installed
                && desktop_running
                && !capability::oauth_add(id),
            manage,
            profile_login: profile_selected
                && manage
                && installed
                && crate::app::official::profile(id).is_some_and(|p| p.can_login()),
            switch,
            switch_close,
            claim: manage
                && managed
                && caps.claim
                && capability::of(id).checkin
                && !claimed
                && !checking,
            open_label,
            claim_label,
            unverified,
            export: transfer_allowed,
            import_accounts: transfer_allowed,
            warmup: desktop_selected && manage && capability::warmup(id),
            reset_cards: desktop_selected && manage && capability::reset_cards(id),
            api_add: ready && mode != Mode::Guide && capability::api_add(id),
            profile_add: overlay
                && ready
                && installed
                && crate::app::official::profile(id).is_some(),
            history: manage && account.is_some_and(|a| a.source == AccountSource::Desktop),
        }
    }
}

/// 仅给账号管理模式使用。进程状态是刷新时的快照，不能用它阻止用户先退出再确认。
pub(crate) fn add_hint(state: &PlatformState) -> Option<&'static str> {
    if state.global_busy.is_some() || !state.busy.is_empty() {
        return Some("当前账号操作尚未结束，请稍后再添加。");
    }
    if state.accounts_loading || matches!(state.install, InstallView::Loading) {
        return Some("正在读取账号和安装信息，请稍候。");
    }
    if state.accounts_error.is_some() {
        return Some("账号列表读取失败，请先检查权限并刷新。");
    }
    match &state.install {
        InstallView::Missing => {
            Some("未找到此版本的客户端。请核对区服，打开对应客户端后点「刷新」。")
        }
        InstallView::Failed(_) => Some("安装检测失败。请核对下方提示后点「刷新」。"),
        InstallView::Present(i) if i.running => Some(
            "确认后会先关闭正在运行的客户端（未及时退出时会结束同一安装路径的进程），请先保存工作。仅关闭窗口可能仍在后台运行。",
        ),
        _ => None,
    }
}

pub(crate) fn permitted(id: u32, a: &Actions) -> bool {
    match id {
        ID_REFRESH => a.refresh,
        ID_IMPORT => a.import,
        ID_ADD => a.add,
        ID_ADD_CLOSE => a.add_close,
        ID_PROFILE_LOGIN => a.profile_login,
        ID_SWITCH => a.switch && !a.switch_close,
        ID_SWITCH_CLOSE => a.switch_close,
        ID_CLAIM => a.claim,
        ID_RENAME | ID_REMOVE => a.manage,
        ID_PROFILE_ADD => a.profile_add,
        ID_IMPORT_ACCOUNTS => a.import_accounts,
        ID_EXPORT_ACCOUNTS => a.export,
        ID_WARMUP => a.warmup,
        ID_RESET_CREDITS => a.reset_cards,
        ID_API_ADD => a.api_add,
        ID_HISTORY => a.history,
        ID_REFRESH_ACCOUNT | ID_PROXY_SYSTEM | ID_PROXY_DIRECT => a.manage,
        _ => false,
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub platform: PlatformId,
    pub account: Option<Account>,
}

impl Target {
    pub fn read(wb: &Workbench) -> Option<Self> {
        Some(Self {
            platform: wb.active(),
            account: view::selected(wb.active_state()?).cloned(),
        })
    }

    pub fn description(&self) -> String {
        let mut name = view::platform_label(self.platform);
        if let Some(a) = &self.account {
            name.push_str(&format!("\n「{}」", view::label(a)));
            let detail = view::detail(a);
            if !detail.is_empty() {
                name.push_str("  ");
                name.push_str(&detail);
            }
            if let Some(platform) = a.auth_platform {
                name.push_str(&format!(" · {}", platform.label()));
            }
        }
        name
    }
}

/// 需要模态确认的动作快照；确认前状态变化则放弃执行。
#[derive(Clone)]
pub(crate) struct Confirmation {
    pub action: u32,
    pub target: Target,
    pub unverified: bool,
    pub title: String,
    pub body: String,
}

/// 判断某个动作是否需要确认，并生成确认框文案；None 表示可直接执行。
pub(crate) fn confirmation_for(
    id: u32,
    target: &Target,
    mode: Mode,
    unverified: bool,
) -> Option<Confirmation> {
    let client = target.platform.label();
    let platform = view::platform_label(target.platform);
    let described = target.description();
    let overlay = mode == Mode::Overlay;
    let profile_mode = mode == Mode::Profiles
        || (overlay
            && target
                .account
                .as_ref()
                .is_some_and(|a| a.source == AccountSource::CliProfile));
    if id == ID_ADD && capability::oauth_add(target.platform) {
        return None;
    }
    if id == ID_EXPORT_ACCOUNTS {
        return Some(Confirmation {
            action: id,
            target: target.clone(),
            unverified,
            title: "导出账号（含凭据）".to_string(),
            body: format!(
                "{described}\n\n将把该平台的账号与登录凭据以明文 JSON 保存到你选择的文件。任何拿到该文件的人都能接管账号；请妥善保管，勿上传或分享。"
            ),
        });
    }
    if id == ID_WARMUP {
        return Some(Confirmation {
            action: id,
            target: target.clone(),
            unverified,
            title: "预热账号".to_string(),
            body: format!(
                "{described}\n\n将向 {platform} 发送一次最小的 hello 请求，可能真实消耗少量额度并激活 5 小时窗口。若窗口已在使用或本周额度用尽会跳过。"
            ),
        });
    }
    if id == ID_PROFILE_ADD {
        let profile = crate::app::official::profile(target.platform)?;
        return Some(Confirmation {
            action: id,
            target: target.clone(),
            unverified,
            title: "添加独立配置".to_string(),
            body: format!(
                "{platform}\n\n{} 将新建一份独立配置。",
                profile.verify_message()
            ),
        });
    }
    let (title, body) = if profile_mode {
        let profile = crate::app::official::profile(target.platform)?;
        match id {
            ID_PROFILE_LOGIN => (
                "启动官方登录".to_string(),
                format!(
                    "{described}\n\n{}\n\n将打开此区服的官方授权。完成授权可能替换这份独立配置中的登录，不会切换其他配置。",
                    profile.verify_message()
                ),
            ),
            ID_ADD => (
                "添加独立配置".to_string(),
                format!(
                    "{platform}\n\n{} 将新建一份独立配置。",
                    profile.verify_message()
                ),
            ),
            ID_SWITCH => (
                "打开独立终端".to_string(),
                format!("{described}\n\n{} ", profile.verify_message()),
            ),
            ID_REMOVE => (
                "移除配置".to_string(),
                format!("{described}\n\n只移除栖木中的配置入口，不会退出终端登录或删除 CLI 数据。"),
            ),
            _ => return None,
        }
    } else if overlay {
        match id {
            ID_SWITCH if target.account.as_ref().is_some_and(|a| a.current) => (
                "启动客户端".to_string(),
                format!(
                    "{described}\n\n将用此账号启动 {client}。如果客户端的登录已变，继续可能覆盖本机登录，请先取消并刷新。"
                ),
            ),
            ID_SWITCH => (
                "确认切换或启动".to_string(),
                format!(
                    "{described}\n\n切换前请先保存工作并退出 {client}。栖木会先保存当前登录快照，再把所选账号写回本机登录并启动客户端。"
                ),
            ),
            ID_SWITCH_CLOSE => (
                "关闭并切换".to_string(),
                format!(
                    "{described}\n\n将先请求关闭正在运行的 {client}（未及时退出时会结束同一安装路径的进程），再把所选账号写回本机登录并重新启动；进行中的对话可能中断。"
                ),
            ),
            ID_REMOVE => (
                "解绑账号".to_string(),
                format!("{described}\n\n仅移除栖木保存的账号快照与备份，不会退出官方客户端登录。"),
            ),
            ID_CLAIM if unverified => (
                "确认尝试领取".to_string(),
                format!("{described}\n\n尚未确认今日签到状态。继续将提交一次领取请求。"),
            ),
            ID_EXPORT_ACCOUNTS => (
                "导出账号（含凭据）".to_string(),
                format!(
                    "{described}\n\n将把该平台的账号与登录凭据以明文 JSON 保存到你选择的文件。任何拿到该文件的人都能接管账号；请妥善保管，勿上传或分享。"
                ),
            ),
            _ => return None,
        }
    } else {
        match id {
            ID_SWITCH if target.account.as_ref().is_some_and(|a| a.current) => (
                "启动客户端".to_string(),
                format!(
                    "{described}\n\n将用此账号启动 {client}。如果客户端的登录已变，继续可能覆盖本机登录，请先取消并刷新。"
                ),
            ),
            ID_SWITCH => (
                "确认切换或启动".to_string(),
                format!(
                    "{described}\n\n切换前请先保存工作并退出 {client}。栖木会用所选账号替换本机登录，并启动客户端。可能需要重新登录。"
                ),
            ),
            ID_SWITCH_CLOSE => (
                "关闭并切换".to_string(),
                format!(
                    "{described}\n\n将先请求关闭正在运行的 {client}（未及时退出时会结束同一安装路径的进程），再把所选账号写回本机登录并重新启动；进行中的对话可能中断。"
                ),
            ),
            ID_ADD => (
                "添加账号".to_string(),
                format!(
                    "{platform}\n\n请先保存工作并退出 {client}。栖木会清除此版本已有的本机登录，再启动客户端。请手动登录新账号。"
                ),
            ),
            ID_ADD_CLOSE => (
                "关闭并添加账号".to_string(),
                format!(
                    "{platform}\n\n将先请求关闭正在运行的 {client}（未及时退出时会结束同一安装路径的进程），再清除此版本已有的本机登录并启动客户端。请手动登录新账号；进行中的对话可能中断。"
                ),
            ),
            ID_REMOVE => (
                "解绑账号".to_string(),
                format!(
                    "{described}\n\n仅移除栖木能确认属于该账号的快照与备份，无法确认归属的旧备份会保留。客户端不会退出。"
                ),
            ),
            ID_CLAIM if unverified => (
                "确认尝试领取".to_string(),
                format!("{described}\n\n尚未确认今日签到状态。继续将提交一次领取请求。"),
            ),
            ID_EXPORT_ACCOUNTS => (
                "导出账号（含凭据）".to_string(),
                format!(
                    "{described}\n\n将把该平台的账号与登录凭据以明文 JSON 保存到你选择的文件。任何拿到该文件的人都能接管账号；请妥善保管，勿上传或分享。"
                ),
            ),
            _ => return None,
        }
    };
    Some(Confirmation {
        action: id,
        target: target.clone(),
        unverified,
        title,
        body,
    })
}

/// 将当前选中账号在可排序组内上移/下移一位，生成给应用层的排序步骤。
pub(crate) fn move_place(wb: &Workbench, down: bool) -> Option<crate::app::Place> {
    let selected = wb.active_state()?.selected.clone()?;
    move_place_of(wb, &selected, down)
}

/// 按指定账号（账号行菜单打开的那一行）生成上移/下移步骤，不依赖全局选中。
pub(crate) fn move_place_of(
    wb: &Workbench,
    account_id: &str,
    down: bool,
) -> Option<crate::app::Place> {
    let s = wb.active_state()?;
    let rows = wb.reorder_rows(s);
    let i = rows.iter().position(|a| a.id == account_id)?;
    let j = if down {
        i.checked_add(1)?
    } else {
        i.checked_sub(1)?
    };
    let anchor = rows.get(j)?;
    Some(crate::app::Place {
        moved: rows[i].id.clone(),
        anchor: anchor.id.clone(),
        after: down,
    })
}

/// 确认返回后复核：目标平台/账号、动作权限与领取状态快照一致。
pub(crate) fn still_valid(wb: &Workbench, pending: &Confirmation) -> Option<Actions> {
    if wb.active() != pending.target.platform {
        return None;
    }
    if Target::read(wb).as_ref() != Some(&pending.target) {
        return None;
    }
    let state = wb.active_state()?;
    let current = Actions::new(pending.target.platform, state);
    if !permitted(pending.action, &current) {
        return None;
    }
    if pending.action == ID_CLAIM && current.unverified != pending.unverified {
        return None;
    }
    Some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform_state() -> PlatformState {
        PlatformState::default()
    }

    #[test]
    fn profile_missing_or_unverified_fails_closed_even_with_saved_references() {
        let id = PlatformId::new(
            crate::core::model::PlatformKind::Codex,
            crate::core::model::Edition::International,
        );
        for install in [
            InstallView::Missing,
            InstallView::Failed("fixture not trusted".into()),
        ] {
            let mut state = platform_state();
            state.accounts.push(Account {
                id: "cdx-fixture000000000000000000".into(),
                label: "fixture".into(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: crate::core::model::AccountSource::CliProfile,
                auth_platform: None,
            });
            state.install = install;
            state.selected = Some("cdx-fixture000000000000000000".into());
            let unavailable = Actions::new(id, &state);
            // CLI 独立配置在未核验终端时失败关闭；桌面账号的 OAuth 添加与导入不依赖 CLI 安装。
            assert!(!unavailable.switch && !unavailable.profile_login && !unavailable.profile_add);
            assert!(!unavailable.claim);
            assert!(unavailable.add && unavailable.import);
            state.install = InstallView::Present(crate::core::platform::Installation {
                version: "fixture candidate".into(),
                running: false,
            });
            let candidate = Actions::new(id, &state);
            assert!(candidate.switch);
            assert_eq!(candidate.open_label, "打开终端");
            assert!(candidate.profile_add);
            assert!(candidate.import && !candidate.claim);
        }
    }

    #[test]
    fn workbuddy_add_explains_missing_busy_and_running_without_blocking_a_stale_snapshot() {
        use crate::core::model::{Edition, PlatformKind};
        let id = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
        let mut state = platform_state();
        state.install = InstallView::Missing;
        assert!(!Actions::new(id, &state).add);
        assert!(add_hint(&state).unwrap().contains("刷新"));
        state.install = InstallView::Present(crate::core::platform::Installation {
            version: "5.13.1".into(),
            running: true,
        });
        let running_actions = Actions::new(id, &state);
        assert!(running_actions.add);
        assert!(running_actions.add_close);
        assert!(permitted(ID_ADD_CLOSE, &running_actions));
        let target = Target {
            platform: id,
            account: None,
        };
        let prompt = confirmation_for(ID_ADD_CLOSE, &target, Mode::Accounts, true).unwrap();
        assert_eq!(prompt.title, "关闭并添加账号");
        assert!(prompt.body.contains("关闭正在运行的 WorkBuddy"));
        assert!(add_hint(&state).unwrap().contains("退出"));
        state.global_busy = Some(crate::app::types::GlobalBusy::Adding);
        assert!(!Actions::new(id, &state).add);
        assert!(add_hint(&state).unwrap().contains("稍后"));
        state.global_busy = None;
        state.accounts_error = Some("fixture".into());
        assert!(!Actions::new(id, &state).add);
        assert!(add_hint(&state).unwrap().contains("读取失败"));
    }

    #[test]
    fn account_prompts_name_only_the_target_client_and_edition() {
        use crate::core::model::PlatformKind;

        let mut managed = 0;
        for platform in crate::app::PLATFORMS {
            let mode = view::mode(platform);
            let mut target = Target {
                platform,
                account: None,
            };
            if mode == Mode::Profiles {
                let prompt = confirmation_for(ID_ADD, &target, mode, true).unwrap();
                assert!(prompt.body.starts_with(&view::platform_label(platform)));
                assert!(prompt.body.contains("独立配置"));
                assert!(!prompt.body.contains("清除"));
                continue;
            }
            if mode != Mode::Accounts {
                continue;
            }
            managed += 1;
            let oauth_platform = capability::oauth_add(platform);
            if oauth_platform {
                assert!(confirmation_for(ID_ADD, &target, mode, true).is_none());
            }
            for (action, current, expected) in [
                (ID_ADD, false, "手动登录新账号"),
                (ID_SWITCH, false, "替换本机登录"),
                (ID_SWITCH, true, "取消并刷新"),
            ] {
                if action == ID_ADD && oauth_platform {
                    continue;
                }
                target.account = (action == ID_SWITCH).then(|| Account {
                    id: "sample".into(),
                    label: "示例".into(),
                    detail: String::new(),
                    current,
                    last_started_at: None,
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                });
                let prompt = confirmation_for(action, &target, mode, true).unwrap();
                assert_eq!(prompt.target.platform, platform);
                assert_eq!(
                    prompt.body.lines().next(),
                    Some(view::platform_label(platform).as_str())
                );
                let (_, instructions) = prompt.body.split_once("\n\n").unwrap();
                assert!(instructions.contains(platform.label()));
                assert!(instructions.contains(expected));
                if platform.kind != PlatformKind::WorkBuddy {
                    assert!(!prompt.body.contains("WorkBuddy"));
                }
            }
        }
        assert!(managed >= 5);
    }

    #[test]
    fn running_managed_client_offers_close_and_switch_with_confirmation() {
        use crate::core::model::Edition;
        for (kind, edition) in [
            (crate::core::model::PlatformKind::WorkBuddy, Edition::China),
            (crate::core::model::PlatformKind::Qoder, Edition::China),
            (crate::core::model::PlatformKind::ZCode, Edition::China),
            (
                crate::core::model::PlatformKind::Antigravity,
                Edition::International,
            ),
        ] {
            let id = PlatformId::new(kind, edition);
            assert_eq!(view::mode(id), Mode::Accounts);
            let mut state = platform_state();
            state.install = InstallView::Present(crate::core::platform::Installation {
                version: "1".into(),
                running: true,
            });
            for (account, current) in [("a", true), ("b", false)] {
                state.accounts.push(Account {
                    id: account.into(),
                    label: account.into(),
                    detail: String::new(),
                    current,
                    last_started_at: None,
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                });
            }
            // 非当前账号：客户端运行中时显示“关闭并切换”，需确认后走关闭切换命令。
            state.selected = Some("b".into());
            let a = Actions::new(id, &state);
            assert_eq!(a.open_label, "关闭并切换", "{id:?}");
            assert!(a.switch_close && a.switch && permitted(ID_SWITCH_CLOSE, &a));
            assert!(!permitted(ID_SWITCH, &a));
            let target = Target {
                platform: id,
                account: state.accounts.last().cloned(),
            };
            let prompt = confirmation_for(ID_SWITCH_CLOSE, &target, a.mode, a.unverified).unwrap();
            assert_eq!(prompt.title, "关闭并切换");
            assert!(prompt.body.contains("关闭正在运行的"));
            // 客户端运行中时添加账号也需确认关闭客户端；OAuth 添加的平台不走此路径。
            let expects_close_add = !capability::oauth_add(id);
            assert_eq!(a.add_close, expects_close_add);
            assert_eq!(permitted(ID_ADD_CLOSE, &a), expects_close_add);
            if expects_close_add {
                let add_target = Target {
                    platform: id,
                    account: None,
                };
                let add_prompt =
                    confirmation_for(ID_ADD_CLOSE, &add_target, a.mode, a.unverified).unwrap();
                assert_eq!(add_prompt.title, "关闭并添加账号");
                assert!(add_prompt.body.contains("关闭正在运行的"));
            }
            // 当前账号且运行中：显示“正在使用”，不可启动或切换。
            state.selected = Some("a".into());
            let a = Actions::new(id, &state);
            assert_eq!(a.open_label, "正在使用", "{id:?}");
            assert!(!a.switch && !a.switch_close);
        }
    }

    #[test]
    fn confirmations_are_only_built_for_guarded_actions() {
        let id = PlatformId::new(
            crate::core::model::PlatformKind::WorkBuddy,
            crate::core::model::Edition::China,
        );
        let mut state = platform_state();
        state.install = InstallView::Present(crate::core::platform::Installation {
            version: "1".into(),
            running: false,
        });
        state.accounts.push(Account {
            id: "a".into(),
            label: "示例".into(),
            detail: "d***@example.com".into(),
            current: false,
            last_started_at: None,
            source: crate::core::model::AccountSource::Desktop,
            auth_platform: None,
        });
        state.selected = Some("a".into());
        let target = Target {
            platform: id,
            account: state.accounts.first().cloned(),
        };
        assert!(confirmation_for(ID_SWITCH, &target, Mode::Accounts, true).is_some());
        assert!(confirmation_for(ID_ADD, &target, Mode::Accounts, true).is_some());
        assert!(confirmation_for(ID_REMOVE, &target, Mode::Accounts, true).is_some());
        assert!(confirmation_for(ID_CLAIM, &target, Mode::Accounts, false).is_none());
        assert!(confirmation_for(ID_CLAIM, &target, Mode::Accounts, true).is_some());
        assert!(confirmation_for(ID_REFRESH, &target, Mode::Accounts, true).is_none());
        let pending = confirmation_for(ID_SWITCH, &target, Mode::Accounts, true).unwrap();
        assert!(pending.body.contains("切换前请先保存工作并退出 WorkBuddy"));
    }

    #[test]
    fn codex_desktop_running_without_cli_offers_close_and_switch() {
        use crate::core::model::{Edition, PlatformKind};
        let id = PlatformId::new(PlatformKind::Codex, Edition::International);
        let mut state = platform_state();
        // 只装了官方桌面版、未核验独立 CLI：install 缺失但进程在运行。
        state.install = InstallView::Missing;
        state.codex_running = true;
        for (account, current) in [("a", true), ("b", false)] {
            state.accounts.push(Account {
                id: account.into(),
                label: account.into(),
                detail: String::new(),
                current,
                last_started_at: None,
                source: AccountSource::Desktop,
                auth_platform: None,
            });
        }
        state.selected = Some("b".into());
        let a = Actions::new(id, &state);
        assert_eq!(a.open_label, "关闭并切换");
        assert!(a.switch_close && a.switch);
        assert!(permitted(ID_SWITCH_CLOSE, &a));
        assert!(!permitted(ID_SWITCH, &a));
        let target = Target {
            platform: id,
            account: state.accounts.last().cloned(),
        };
        let prompt = confirmation_for(ID_SWITCH_CLOSE, &target, a.mode, a.unverified).unwrap();
        assert_eq!(prompt.title, "关闭并切换");
        assert!(prompt.body.contains("关闭正在运行的 Codex"));

        // 当前账号且运行中：显示“正在使用”。
        state.selected = Some("a".into());
        let a = Actions::new(id, &state);
        assert_eq!(a.open_label, "正在使用");
        assert!(!a.switch && !a.switch_close);

        // 未检测到运行进程时仍提供普通切换。
        state.selected = Some("b".into());
        state.codex_running = false;
        let a = Actions::new(id, &state);
        assert_eq!(a.open_label, "切换并启动");
        assert!(a.switch && !a.switch_close);
        assert!(permitted(ID_SWITCH, &a));
    }
}

#[cfg(test)]
mod minimax_overlay_tests {
    use super::*;
    use crate::{
        app::types::{Command, JobResult},
        core::{
            model::{AccountSource, CheckinState, CreditsState, Edition, PlatformKind},
            platform::Installation,
        },
    };

    fn setup(accounts: Vec<Account>, running: bool) -> (PlatformId, Workbench) {
        let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
        let mut wb = Workbench::new([id]);
        let req = wb.refresh()[0].request();
        crate::app::minimax::stage_fixture(&mut wb, id, req);
        let cmds = wb.apply(
            id,
            JobResult::Refreshed {
                request: req,
                installation: Ok(Installation {
                    version: "fixture".into(),
                    running: false,
                }),
                accounts: Ok(accounts),
            },
        );
        for command in cmds {
            if let Command::Status {
                request,
                account_id,
                ..
            } = command
            {
                wb.apply(
                    id,
                    JobResult::Status {
                        request,
                        account_id,
                        credits: Ok(CreditsState::Unavailable("离线".into())),
                        checkin: Ok(CheckinState::Available),
                        offers: Ok(Vec::new()),
                    },
                );
            }
        }
        wb.test_set_minimax_running(id, running);
        (id, wb)
    }

    fn account(id: &str, source: AccountSource, current: bool) -> Account {
        Account {
            id: id.into(),
            label: "示例".into(),
            detail: String::new(),
            current,
            last_started_at: None,
            source,
            auth_platform: None,
        }
    }

    #[test]
    fn running_desktop_offers_close_and_switch_with_confirmation() {
        let accounts = vec![
            account("desk-a", AccountSource::Desktop, true),
            account("desk-b", AccountSource::Desktop, false),
        ];
        let (id, mut wb) = setup(accounts, true);
        wb.select_account(Some("desk-b"));
        let a = Actions::new(id, wb.active_state().unwrap());
        assert_eq!(a.open_label, "关闭并切换");
        assert!(a.switch_close && a.switch);
        assert!(permitted(ID_SWITCH_CLOSE, &a));
        assert!(!permitted(ID_SWITCH, &a));
        assert!(a.claim);
        let target = Target::read(&wb).unwrap();
        let prompt = confirmation_for(ID_SWITCH_CLOSE, &target, a.mode, a.unverified).unwrap();
        assert_eq!(prompt.title, "关闭并切换");
        assert!(prompt.body.contains("关闭正在运行的 MiniMax Code"));

        // 当前账号运行中：按钮显示“正在使用”且不可切换。
        wb.select_account(Some("desk-a"));
        let a = Actions::new(id, wb.active_state().unwrap());
        assert_eq!(a.open_label, "正在使用");
        assert!(!a.switch && !a.switch_close);
        assert!(a.import && a.add);
    }

    #[test]
    fn cli_profile_selection_keeps_terminal_semantics_in_overlay() {
        let accounts = vec![
            account("desk-a", AccountSource::Desktop, true),
            account(
                "perchcn0000000000000000000000",
                AccountSource::CliProfile,
                false,
            ),
        ];
        let (id, mut wb) = setup(accounts, false);
        wb.select_account(Some("perchcn0000000000000000000000"));
        let a = Actions::new(id, wb.active_state().unwrap());
        assert_eq!(a.open_label, "打开终端");
        assert!(a.switch && !a.switch_close && !a.claim);
        assert!(a.profile_login);
        let target = Target::read(&wb).unwrap();
        let prompt = confirmation_for(ID_SWITCH, &target, a.mode, a.unverified).unwrap();
        assert_eq!(prompt.title, "打开独立终端");
        // 添加配置仍走既有确认；桌面账号的 OAuth 添加不经过通用确认框。
        let add = confirmation_for(ID_ADD, &target, a.mode, a.unverified).unwrap();
        assert_eq!(add.title, "添加独立配置");
        let desk_target = Target {
            platform: id,
            account: Some(account("desk-a", AccountSource::Desktop, true)),
        };
        assert!(confirmation_for(ID_ADD, &desk_target, a.mode, a.unverified).is_none());
        let remove = confirmation_for(ID_REMOVE, &target, a.mode, a.unverified).unwrap();
        assert_eq!(remove.title, "移除配置");
        let desk_remove = confirmation_for(ID_REMOVE, &desk_target, a.mode, a.unverified).unwrap();
        assert_eq!(desk_remove.title, "解绑账号");
    }

    #[test]
    fn missing_desktop_fails_closed_without_hiding_profiles() {
        let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
        let mut wb = Workbench::new([id]);
        let req = wb.refresh()[0].request();
        wb.apply(
            id,
            JobResult::Refreshed {
                request: req,
                installation: Ok(Installation {
                    version: "fixture".into(),
                    running: false,
                }),
                accounts: Ok(vec![account(
                    "perchcn0000000000000000000000",
                    AccountSource::CliProfile,
                    false,
                )]),
            },
        );
        let a = Actions::new(id, wb.active_state().unwrap());
        assert_eq!(a.open_label, "打开终端");
        assert!(a.switch && a.add && !a.import && !a.claim);
    }
}
