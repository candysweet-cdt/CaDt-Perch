//! 豆包工作官方手动入口说明；不表示签到成功，也不包含账号或凭据。

use crate::core::model::Edition;

pub(crate) const GUIDE_ROWS: [(&str, &str); 3] = [
    (
        "账号",
        "打开豆包电脑版或豆包工作电脑版，登录同一字节账号；栖木不保存或改写其登录文件。",
    ),
    (
        "签到",
        "在客户端左下角打开签到弹窗；也可点头像 → 侧边栏「免费用豆包」进入活动页手动签到。",
    ),
    (
        "规则",
        "每日赠送额度与翻倍规则、赠送额度有效期，以官方活动页实时显示为准。",
    ),
];

/// 供主会话接入官方说明；豆包工作仅国内版注册，国际版参数目前返回同一固定文案。
pub(crate) const fn guide(_edition: Edition) -> [(&'static str, &'static str); 3] {
    GUIDE_ROWS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_is_fixed_official_and_does_not_claim_outcome() {
        assert!(crate::platforms::doubao::GUIDE_URL.starts_with("https://www.doubao.com/"));
        let rows = guide(Edition::China);
        assert_eq!(rows, GUIDE_ROWS);
        assert!(
            rows.iter()
                .all(|(title, body)| !title.is_empty() && !body.is_empty())
        );
        assert!(rows[0].1.contains("同一字节账号"));
        assert!(rows[1].1.contains("左下角"));
        assert!(rows[1].1.contains("签到弹窗"));
        assert!(rows[1].1.contains("头像"));
        assert!(rows[1].1.contains("侧边栏"));
        assert!(rows[1].1.contains("免费用豆包"));
        assert!(rows[2].1.contains("每日赠送额度"));
        assert!(rows[2].1.contains("翻倍规则"));
        assert!(rows[2].1.contains("有效期"));
        assert!(rows[2].1.contains("官方活动页"));
        for marker in ["200", "400", "30 天"] {
            assert!(!rows[2].1.contains(marker));
        }
        assert!(!rows[2].1.chars().any(|ch| ch.is_ascii_digit()));
        for (_, body) in rows {
            assert!(!body.contains("已领取"));
            assert!(!body.contains("可领取"));
            assert!(!body.contains("签到成功"));
        }
    }
}
