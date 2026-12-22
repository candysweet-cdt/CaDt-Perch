//! 文案由可验证的操作能力决定，不从安装迹象或打开终端推断平台认证。
//! 这里只表达既有接入状态；任何新可执行入口必须先有可信适配器合同。
use crate::core::model::{Edition, PlatformId, PlatformKind};

/// 是否支持导入/导出账号文件（含凭据的明文 JSON）。
pub(super) fn supports_transfer(id: PlatformId) -> bool {
    id.edition == Edition::International
        && matches!(
            id.kind,
            PlatformKind::Claude | PlatformKind::Antigravity | PlatformKind::Codex
        )
}

/// 是否通过官方 OAuth 授权添加桌面账号。
pub(super) fn oauth_add(id: PlatformId) -> bool {
    supports_transfer(id)
}

/// 是否支持保存并验证 API Key 账户。
pub(super) fn api_add(id: PlatformId) -> bool {
    id.kind == PlatformKind::Claude
}

/// 是否支持重置卡列表与消费。
pub(super) fn reset_cards(id: PlatformId) -> bool {
    id.kind == PlatformKind::Codex && id.edition == Edition::International
}

/// 是否支持手动预热。
pub(super) fn warmup(id: PlatformId) -> bool {
    id.kind == PlatformKind::Codex && id.edition == Edition::International
}

/// 是否使用活动套餐领取（当前 ZCode）：按钮文案与领取流程不同。
pub(super) fn activity_claim(id: PlatformId) -> bool {
    id.kind == PlatformKind::ZCode
}

/// 是否支持活动套餐自动领取设置。
pub(super) fn auto_claim(id: PlatformId) -> bool {
    id.kind == PlatformKind::ZCode && id.edition == Edition::China
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AccountAccess {
    /// 已接管本机账号列表及切换，例如 WorkBuddy / Qoder / ZCode。
    Managed,
    /// 只保存/启动相互独立的配置；登录由本人在官方客户端完成。
    LocalProfile,
    /// 同一页面叠加桌面账号（可切换、查积分与签到）和 CLI 独立配置。
    Overlay,
    /// 账号与登录全部留在官方客户端。
    Manual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Reading {
    /// 每账号额度/积分查询接口。
    PerAccount,
    /// 只指引用户在官方客户端手动核对。
    OfficialClient,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Capabilities {
    pub accounts: AccountAccess,
    pub readings: Reading,
    /// 是否可在栖木内直接领取积分（需要平台接口无需额外人工验证）。
    pub claim: bool,
    /// 账号行是否显示“今日签到”列与签到操作。
    pub checkin: bool,
}

pub(super) fn of(id: PlatformId) -> Capabilities {
    use AccountAccess as A;
    use Reading as R;
    // MiniMax 叠加页：桌面账号与 CLI 独立配置在同一页分区呈现，桌面账号可查可领。
    if id.kind == PlatformKind::MiniMax {
        return Capabilities {
            accounts: A::Overlay,
            readings: R::PerAccount,
            claim: true,
            checkin: true,
        };
    }
    // Codex 叠加页：桌面账号与 CLI 独立配置共用列表；AI 能按账号来源区分操作。
    if id.kind == PlatformKind::Codex && id.edition == Edition::International {
        return Capabilities {
            accounts: A::Overlay,
            readings: R::PerAccount,
            claim: false,
            checkin: false,
        };
    }
    if id.kind == PlatformKind::Claude && id.edition == Edition::International {
        return Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: false,
            checkin: false,
        };
    }
    if id.kind == PlatformKind::Antigravity && id.edition == Edition::International {
        return Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: false,
            checkin: false,
        };
    }
    if crate::app::official::profile(id).is_some() {
        return Capabilities {
            accounts: A::LocalProfile,
            readings: R::OfficialClient,
            claim: false,
            checkin: false,
        };
    }
    match (id.kind, id.edition) {
        (PlatformKind::WorkBuddy, _) => Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: true,
            checkin: true,
        },
        (PlatformKind::Qoder, _) => Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: true,
            checkin: true,
        },
        // ZCode 可只读查询积分与活动套餐；领取由独立验证码窗口完成。
        (PlatformKind::ZCode, Edition::China) => Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: true,
            checkin: true,
        },
        // 智谱清言：桌面登录快照 + 每日登录积分只读核对（幂等领取接口未确认）。
        (PlatformKind::ZhipuQingyan, Edition::China) => Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: false,
            checkin: true,
        },
        // TRAE 中国版：每日签到状态与手动领取；设备绑定，不做定时批量自动领。
        (PlatformKind::Trae, Edition::China) => Capabilities {
            accounts: A::Managed,
            readings: R::PerAccount,
            claim: true,
            checkin: true,
        },
        // 豆包工作：首版仅本机检测 + 官方入口指引，不读取加密登录态。
        (PlatformKind::DoubaoWork, Edition::China) => Capabilities {
            accounts: A::Manual,
            readings: R::OfficialClient,
            claim: false,
            checkin: false,
        },
        _ => Capabilities {
            accounts: A::Manual,
            readings: R::OfficialClient,
            claim: false,
            checkin: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn official_login_is_not_the_same_as_managed_accounts_or_read_access() {
        use AccountAccess as A;
        use Reading as R;
        for id in crate::app::PLATFORMS {
            let c = of(id);
            match id.kind {
                PlatformKind::WorkBuddy | PlatformKind::Qoder => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Managed,
                        readings: R::PerAccount,
                        claim: true,
                        checkin: true,
                    }
                ),
                PlatformKind::ZCode => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Managed,
                        readings: R::PerAccount,
                        claim: true,
                        checkin: true,
                    }
                ),
                PlatformKind::MiniMax => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Overlay,
                        readings: R::PerAccount,
                        claim: true,
                        checkin: true,
                    }
                ),
                PlatformKind::Codex => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Overlay,
                        readings: R::PerAccount,
                        claim: false,
                        checkin: false,
                    }
                ),
                PlatformKind::Claude | PlatformKind::Antigravity => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Managed,
                        readings: R::PerAccount,
                        claim: false,
                        checkin: false,
                    }
                ),
                PlatformKind::ZhipuQingyan => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Managed,
                        readings: R::PerAccount,
                        claim: false,
                        checkin: true,
                    }
                ),
                PlatformKind::Trae => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Managed,
                        readings: R::PerAccount,
                        claim: true,
                        checkin: true,
                    }
                ),
                PlatformKind::DoubaoWork => assert_eq!(
                    c,
                    Capabilities {
                        accounts: A::Manual,
                        readings: R::OfficialClient,
                        claim: false,
                        checkin: false,
                    }
                ),
            }
        }
        let unknown_id = PlatformId::new(PlatformKind::Antigravity, Edition::China);
        let unknown = of(unknown_id);
        assert_eq!(unknown.accounts, A::Manual);
        assert_ne!(unknown.readings, R::PerAccount);
        assert!(!unknown.claim);
        assert!(!oauth_add(unknown_id));
        assert!(oauth_add(PlatformId::new(
            PlatformKind::Claude,
            Edition::International
        )));
        assert!(api_add(PlatformId::new(
            PlatformKind::Claude,
            Edition::International
        )));
        assert!(!api_add(PlatformId::new(
            PlatformKind::Codex,
            Edition::International
        )));
    }
}
