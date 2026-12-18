//! 用户主动查看说明时才由宿主打开对应官网。本模块不启动浏览器、不回传账户。

use crate::core::model::Edition;

use super::{GUIDE, GUIDE_URL};

const INTERNATIONAL_URL: &str = "https://docs.qoder.com/zh/events/100credits";
const INTERNATIONAL_TEXT: &str = "在 Qoder 国际版客户端点左下角用量面板 → 礼物图标，手动核对活动。余额见国际站官网头像 → Settings → Usage。资格与领取状态以当前账号页面为准。";

#[derive(Clone, Copy)]
pub(crate) struct Guide {
    pub(crate) url: &'static str,
    pub(crate) text: &'static str,
}

pub(crate) const fn guide(edition: Edition) -> Guide {
    match edition {
        Edition::China => Guide {
            url: GUIDE_URL,
            text: GUIDE,
        },
        Edition::International => Guide {
            url: INTERNATIONAL_URL,
            text: INTERNATIONAL_TEXT,
        },
    }
}

/// 供宿主按用户选择的区服展示；不表示检测到 CLI、打开链接或切换了账号。
#[derive(Clone, Copy)]
pub(crate) struct AccountHandoff {
    pub(crate) rows: [(&'static str, &'static str); 3],
    pub(crate) text: &'static str,
    pub(crate) url: &'static str,
    pub(super) login: &'static str,
}

// /logout 是需要用户确认的交互命令，不是启动参数；环境令牌优先于浏览器登录。
// 配置目录不是受保证的账号隔离边界，不能在这里拼命令、改环境或复用其他平台的配置方案。
pub(crate) const fn account_handoff(edition: Edition) -> AccountHandoff {
    const SWITCH: &str = "/status 核对 → 确认 /logout → /login → /status";
    const ACTIVITY: &str = "活动入口 · 余额见官网 Settings → Usage";
    match edition {
        Edition::China => AccountHandoff {
            rows: [
                (
                    "中国站 IDE · 换号无需升级迁移",
                    "退出后按原渠道登录，在设置中核对账号和组织。",
                ),
                ("qodercn 终端 · 若用环境令牌，请先停用", SWITCH),
                (ACTIVITY, "左下角头像 → 权益中心，手动核对资格。"),
            ],
            text: concat!(
                "中国站 IDE：退出当前账号，按目标账号原有渠道登录，在设置中核对账号和组织。不要升级或迁移原灵码账号。",
                "若只换 CLI：在 qodercn 内用 /status 核对。若有环境令牌先停用，确认 /logout 后用 /login 在浏览器授权，再用 /status 核对。",
            ),
            url: "https://docs.qoder.cn/cli/troubleshoot-auth",
            login: "栖木不保存 Qoder 中国站账号。请用原有渠道登录 IDE，不要升级迁移；或在 qodercn 内用 /login 登录、/status 核对。",
        },
        Edition::International => AccountHandoff {
            rows: [
                (
                    "国际版 IDE · 手动换号",
                    "退出后点右上角用户图标登录，返回核对账号。",
                ),
                ("qoder 终端 · 若用环境令牌，请先停用", SWITCH),
                (ACTIVITY, "左下角用量面板 → 礼物图标，手动核对资格。"),
            ],
            text: concat!(
                "国际版 IDE：退出当前账号，从右上角用户图标登录，在浏览器授权后返回 IDE 核对账号。",
                "若只换 CLI：在 qoder 内用 /status 核对。若有环境令牌先停用，确认 /logout 后用 /login 在浏览器授权，再用 /status 核对。",
            ),
            url: "https://docs.qoder.com/zh/cli/troubleshoot-auth",
            login: "栖木不保存 Qoder 国际版账号。请从 IDE 右上角用户图标登录；或在 qoder 内用 /login 登录、/status 核对。",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn country_specific_guides_are_fixed_and_do_not_claim_an_outcome() {
        let china = guide(Edition::China);
        let international = guide(Edition::International);
        assert_eq!(china.url, "https://docs.qoder.cn/events/100credits");
        assert!(china.text.contains("权益中心"));
        assert!(!china.text.contains("礼物图标"));
        assert_eq!(
            international.url,
            "https://docs.qoder.com/zh/events/100credits"
        );
        assert!(international.text.contains("礼物图标"));
        assert!(!international.text.contains("权益中心"));
        for info in [china, international] {
            assert!(!info.text.contains("已领取"));
            assert!(!info.text.contains("可领取"));
        }
    }

    #[test]
    fn handoff_routes_to_the_selected_edition_not_to_an_activity_or_a_migration() {
        let cn = account_handoff(Edition::China);
        let intl = account_handoff(Edition::International);
        assert_eq!(cn.url, "https://docs.qoder.cn/cli/troubleshoot-auth");
        assert_eq!(intl.url, "https://docs.qoder.com/zh/cli/troubleshoot-auth");
        assert!(cn.rows[0].0.contains("无需升级迁移"));
        assert!(cn.rows[2].1.contains("权益中心"));
        assert!(!cn.rows[2].1.contains("礼物图标"));
        assert!(intl.rows[2].1.contains("礼物图标"));
        assert!(!intl.rows[2].1.contains("权益中心"));
        assert!(cn.text.contains("不要升级或迁移"));
        assert!(intl.rows[0].1.contains("右上角"));
        assert!(!intl.text.contains("灵码"));
        for (info, cli) in [(cn, "qodercn"), (intl, "qoder")] {
            assert_eq!(info.rows[1].0.split_whitespace().next(), Some(cli));
            assert!(info.rows[2].0.contains("Settings → Usage"));
            for steps in [info.text, info.login] {
                assert!(steps.split_whitespace().any(|word| word == cli));
                assert!(!steps.contains("已切换"));
                assert!(!steps.contains("已登录"));
            }
            assert!(!info.login.contains("/logout"));
            assert!(!info.text.contains("--config-dir"));
            assert!(!info.text.contains("/profile"));
        }
    }

    #[test]
    fn both_guide_formats_check_the_identity_before_and_after_interactive_switch() {
        for edition in [Edition::China, Edition::International] {
            let info = account_handoff(edition);
            assert!(info.rows[1].0.contains("环境令牌"));
            assert!(info.text.contains("环境令牌"));
            for mut steps in [info.text, info.rows[1].1] {
                for marker in ["/status", "确认", "/logout", "/login", "/status"] {
                    steps = steps.split_once(marker).expect("换号步骤缺失或顺序错误").1;
                }
            }
        }
    }
}
