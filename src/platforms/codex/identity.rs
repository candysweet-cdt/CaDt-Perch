//! 只判断是否适用 ChatGPT 限额；跳过邮箱、账号标识或凭据等无关字段。

use super::transport::ReadError;
use serde::{Deserialize, Deserializer};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    #[serde(deserialize_with = "account")]
    account: Option<Current>,
    requires_openai_auth: bool,
}

#[derive(Deserialize)]
struct Current {
    #[serde(rename = "type")]
    mode: String,
}

// 字段缺失不是未登录。自定义反序列化避免 serde 把缺少字段也视为 null。
fn account<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Current>, D::Error> {
    Option::<Current>::deserialize(d)
}

impl Status {
    pub(super) fn require_chatgpt(self) -> Result<(), ReadError> {
        match (
            self.account.as_ref().map(|a| a.mode.as_str()),
            self.requires_openai_auth,
        ) {
            (None, true) => Err(ReadError::NeedsLogin),
            (Some("chatgpt"), true) => Ok(()),
            (Some("apiKey" | "amazonBedrock"), _) | (_, false) => Err(ReadError::NotApplicable),
            _ => Err(ReadError::Incompatible),
        }
    }
}
