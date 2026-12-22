//! 从已验证适配器投影官方手动说明与本机配置能力。链接不是切号操作。
use crate::{
    core::model::{Edition, PlatformId, PlatformKind},
    wide,
};
use std::ptr;
use windows_sys::Win32::{
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub(crate) type Steps = [(&'static str, &'static str); 3];

#[derive(Clone, Copy)]
pub(crate) struct Link {
    pub label: &'static str,
    pub compact: &'static str,
    url: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) struct Guide {
    pub rows: Steps,
    pub link: Option<Link>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProfileKind {
    MiniMax,
    Codex,
}
impl ProfileKind {
    pub(crate) fn can_login(self) -> bool {
        match self {
            Self::MiniMax => true,
            Self::Codex => false,
        }
    }
    pub(crate) fn verify_message(self) -> &'static str {
        match self {
            Self::MiniMax => {
                "请确认信任本机官方安装和依赖。栖木会核对 Node 与 CLI 入口文件，不验证全部依赖；请在官方界面完成登录。"
            }
            Self::Codex => {
                "先核验官方 Windows 独立 CLI，再打开独立配置。不切换默认终端或 ChatGPT 桌面端。登录后用 /status 核对。"
            }
        }
    }
    pub(crate) fn guidance(self) -> &'static str {
        match self {
            Self::MiniMax => "请在对应区服的官方终端中确认登录和用量。独立配置不等于已登录。",
            Self::Codex => {
                "账号分别在官方终端登录。选中配置可查额度，打开只影响新终端；默认优先选回上次打开的配置。"
            }
        }
    }
}

pub(crate) fn profile(id: PlatformId) -> Option<ProfileKind> {
    if !super::PLATFORMS.contains(&id) {
        return None;
    }
    match (id.kind, id.edition) {
        (PlatformKind::MiniMax, _) => Some(ProfileKind::MiniMax),
        (PlatformKind::Codex, Edition::International) => Some(ProfileKind::Codex),
        _ => None,
    }
}

// Official actions stay invisible until the corresponding adapter supplies a fixed handoff.
pub(crate) fn guide(id: PlatformId) -> Option<Guide> {
    use crate::platforms::{antigravity, codex, doubao, qingyan, qoder, trae, zcode};
    let (rows, link) = match id.kind {
        PlatformKind::ZhipuQingyan if id.edition == Edition::China => (
            qingyan::guide(id.edition),
            Link {
                label: "智谱清言官网",
                compact: "官网",
                url: qingyan::GUIDE_URL,
            },
        ),
        PlatformKind::Trae if id.edition == Edition::China => (
            trae::guide(id.edition),
            Link {
                label: "TRAE 中国版",
                compact: "官网",
                url: trae::GUIDE_URL,
            },
        ),
        PlatformKind::DoubaoWork if id.edition == Edition::China => (
            doubao::guide(id.edition),
            Link {
                label: "豆包工作",
                compact: "官网",
                url: doubao::GUIDE_URL,
            },
        ),
        PlatformKind::ZCode if id.edition == Edition::China => (
            zcode::guide(id.edition),
            Link {
                label: "官方登录说明",
                compact: "官方说明",
                url: zcode::LOGIN_URL,
            },
        ),
        PlatformKind::Qoder => {
            let handoff = qoder::account_handoff(id.edition);
            (
                handoff.rows,
                Link {
                    label: "CLI 换号说明",
                    compact: "CLI 说明",
                    url: handoff.url,
                },
            )
        }
        PlatformKind::Antigravity if id.edition == Edition::International => (
            antigravity::SWITCH_GUIDE,
            Link {
                label: antigravity::SWITCH_LABEL,
                compact: "官方说明",
                url: antigravity::SWITCH_GUIDE_URL,
            },
        ),
        PlatformKind::MiniMax => (
            [
                ("安装", "按官方说明安装 Windows CLI，不执行非官方脚本。"),
                (
                    "登录",
                    if id.edition == Edition::China {
                        "请在官方终端选择国内版登录。"
                    } else {
                        "请在官方终端选择国际版登录。"
                    },
                ),
                (
                    "核对",
                    "登录后用 /status 核对签入身份，用 /usage 查看用量。",
                ),
            ],
            Link {
                label: "官方安装说明",
                compact: "安装说明",
                url: "https://github.com/MiniMax-AI/minimax-code#quick-start",
            },
        ),
        PlatformKind::Codex if id.edition == Edition::International => (
            [
                ("当前身份", "在官方 Codex CLI 手动登录和核对。"),
                (
                    "用量窗口",
                    "在已登记配置点「查额度」；也可在对应的官方终端输入 /status。",
                ),
                (
                    "桌面版",
                    "桌面版可以独立打开，既有登录不变。额度查询不读取桌面端。",
                ),
            ],
            Link {
                label: "独立 CLI 安装说明",
                compact: "CLI 安装",
                url: codex::INSTALL_URL,
            },
        ),
        _ => return None,
    };
    Some(Guide {
        rows,
        link: link.trusted().then_some(link),
    })
}

/// A link is a handoff to the user's browser, not access to its signed-in account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MiniMaxPage {
    Account,
    UsageGuide,
}

impl MiniMaxPage {
    pub(crate) fn link(self, platform: PlatformId) -> Option<Link> {
        if platform.kind != PlatformKind::MiniMax {
            return None;
        }
        let url = match (self, platform.edition) {
            (Self::Account, Edition::China) => "https://agent.minimax.cn/",
            (Self::Account, Edition::International) => "https://agent.minimax.io/",
            (Self::UsageGuide, Edition::China) => "https://code.minimax.cn/docs/code/account/usage",
            (Self::UsageGuide, Edition::International) => {
                "https://code.minimax.io/docs/code/account/usage"
            }
        };
        let label = match self {
            Self::Account => "网页账号",
            Self::UsageGuide => "用量说明",
        };
        Some(Link {
            label,
            compact: label,
            url,
        })
    }
}

/// 只接受固定官方主机的 https 地址；用于 OAuth 授权页等由服务端返回的链接。
pub(crate) fn trusted_https(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|address| {
        let authority = address.split('/').next().unwrap_or_default();
        !authority.is_empty()
            && !authority.contains(['@', ':', '?', '#'])
            && !address.contains(['\\', ' '])
            && !address.chars().any(char::is_control)
    })
}

/// 只接受 MiniMax 官方账户站或已由适配器校验的固定说明地址。
pub(crate) fn trusted_minimax_auth_url(url: &str) -> bool {
    if !trusted_https(url) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(host.as_str(), "account.minimax.cn" | "account.minimax.io")
}

pub(crate) fn open_https(url: &str) -> bool {
    if !trusted_https(url) {
        return false;
    }
    // SAFETY: invoked on an explicit user's guide action in a new worker thread.
    // Open the verified fixed HTTPS address with the system association, no command arguments.
    unsafe {
        if CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return false;
        }
        let result = ShellExecuteW(
            ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        ) as isize;
        CoUninitialize();
        result > 32
    }
}

impl Link {
    fn trusted(&self) -> bool {
        // Constructor stays inside this module and accepts only adapter's static public URLs.
        trusted_https(self.url)
    }
    pub(super) fn open(self) -> bool {
        open_https(self.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minimax_links_match_region_and_destination_and_reject_other_platforms() {
        use MiniMaxPage::{Account, UsageGuide};
        for (edition, account, usage) in [
            (
                Edition::China,
                "https://agent.minimax.cn/",
                "https://code.minimax.cn/docs/code/account/usage",
            ),
            (
                Edition::International,
                "https://agent.minimax.io/",
                "https://code.minimax.io/docs/code/account/usage",
            ),
        ] {
            for (page, expected) in [(Account, account), (UsageGuide, usage)] {
                assert!(
                    page.link(PlatformId::new(PlatformKind::Codex, edition))
                        .is_none()
                );
                let link = page
                    .link(PlatformId::new(PlatformKind::MiniMax, edition))
                    .unwrap();
                assert!(link.trusted());
                assert_eq!(link.url, expected);
            }
        }
    }
    #[test]
    fn minimax_web_handoff_rejects_repeats_and_a_click_from_the_previous_edition() {
        use crate::app::Workbench;
        let cn = PlatformId::new(PlatformKind::MiniMax, Edition::China);
        let intl = PlatformId::new(PlatformKind::MiniMax, Edition::International);
        let mut wb = Workbench::new([cn, intl]);
        assert!(wb.begin_guide(cn));
        assert!(!wb.begin_guide(cn));
        wb.select_platform(intl);
        assert!(!wb.begin_guide(cn));
        assert!(wb.begin_guide(intl));
        wb.finish_guide(cn, false);
        assert!(wb.guiding());
        assert!(wb.active_state().unwrap().notice.is_none());
        wb.finish_guide(intl, true);
        assert!(!wb.guiding());
    }
    #[test]
    fn links_are_fixed_https_and_manual_for_each_edition() {
        let get = |kind, edition| guide(PlatformId::new(kind, edition)).unwrap().link.unwrap();
        let cn = get(PlatformKind::Qoder, Edition::China);
        let intl = get(PlatformKind::Qoder, Edition::International);
        assert_ne!(cn.url, intl.url);
        assert!(cn.url.starts_with("https://docs.qoder.cn/"));
        assert!(intl.url.starts_with("https://docs.qoder.com/"));
        assert!(get(PlatformKind::ZCode, Edition::China).trusted());
        assert!(get(PlatformKind::Antigravity, Edition::International).trusted());
        assert!(
            !Link {
                url: "https://official.example@another.example/path",
                label: "fixture",
                compact: "fixture"
            }
            .trusted()
        );
        assert!(
            !Link {
                url: "file:///C:/example",
                label: "fixture",
                compact: "fixture"
            }
            .trusted()
        );
        let workbuddy = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
        assert!(guide(workbuddy).is_none());
    }
}
