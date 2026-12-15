//! Qoder 中国站与国际版：只读识别、分区服手动核对。没有账号或领取回执。

pub(crate) mod campaign;
mod detect;
mod guide;
pub(crate) use guide::guide;
mod version;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
};

/// 供界面在用户主动点击“查看中国站活动规则”后使用，不附带账号、参数或回调。
pub(crate) const GUIDE_URL: &str = "https://docs.qoder.cn/events/100credits";
pub(crate) const GUIDE: &str = "在 Qoder CN 客户端点左下角头像 → 权益中心，手动核对活动。余额见中国站官网头像 → Settings → Usage。资格与领取状态以当前账号页面为准。";

/// 不保留登录、套餐、积分或上一次用户打开说明的时间，避免把手动动作当作平台确认。
pub(crate) struct Qoder {
    id: PlatformId,
}

impl Qoder {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        Ok(Self {
            id: PlatformId::new(PlatformKind::Qoder, edition),
        })
    }
}

fn manual_account() -> PlatformError {
    PlatformError::Message("栖木未接管 Qoder 账号，请在客户端手动管理登录。".into())
}

impl Platform for Qoder {
    fn id(&self) -> PlatformId {
        self.id
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        detect::installed(self.id.edition)
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        // 这里只表示栖木本机没有已保存的账号，不能由此断言客户端未登录。
        Ok(Vec::new())
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        Err(manual_account())
    }

    fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(manual_account())
    }

    fn refresh_credits(&mut self, _account_id: &str) -> Result<CreditsState, PlatformError> {
        Ok(CreditsState::Unknown)
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unknown)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        // NotAvailable 也是资格判断；没有官方回执时不能返回任何 ClaimOutcome。
        Err(PlatformError::Message(guide(self.id.edition).text.into()))
    }

    fn rename(&mut self, _account_id: &str, _label: &str) -> Result<(), PlatformError> {
        Err(manual_account())
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(manual_account())
    }

    fn remove(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(manual_account())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_keep_separate_platform_keys() {
        assert_eq!(Qoder::new(Edition::China).unwrap().id().key(), "qoder-cn");
        assert_eq!(
            Qoder::new(Edition::International).unwrap().id().key(),
            "qoder-intl"
        );
    }

    #[test]
    fn actions_do_not_imply_eligibility_or_a_receipt() {
        for edition in [Edition::China, Edition::International] {
            let mut client = Qoder::new(edition).unwrap();
            for key in ["user-a", "user-b", "user-a", ""] {
                assert_eq!(
                    client.claim_daily(key),
                    Err(PlatformError::Message(guide(edition).text.into()))
                );
                assert!(client.switch(key).is_err());
                assert_eq!(client.refresh_checkin(key), Ok(CheckinState::Unknown));
                assert_eq!(client.refresh_credits(key), Ok(CreditsState::Unknown));
            }
        }
    }

    #[test]
    fn manual_management_never_persists_accounts_or_echoes_input() {
        for edition in [Edition::China, Edition::International] {
            let mut client = Qoder::new(edition).unwrap();
            assert_eq!(client.accounts(), Ok(vec![]));
            assert_eq!(client.import_current(), Err(manual_account()));
            assert_eq!(client.begin_add_account(), Err(manual_account()));
            assert_eq!(client.rename("a", "ignored"), Err(manual_account()));
            assert_eq!(client.remove("a"), Err(manual_account()));
            assert_eq!(client.accounts(), Ok(vec![]));
        }
    }
}
