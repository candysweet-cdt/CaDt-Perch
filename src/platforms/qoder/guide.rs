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
}
