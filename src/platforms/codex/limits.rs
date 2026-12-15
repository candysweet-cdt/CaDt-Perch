//! 只保存窗口用量、工作区余额和重置次数。三种数值语义不同，不在此处做任何折算。

use super::transport::ReadError;
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use std::{collections::BTreeMap, fmt};

#[derive(PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) buckets: Vec<Bucket>,
    pub(crate) available_resets: Option<u32>,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bucket {
    pub(crate) limit_id: Option<String>,
    pub(crate) primary: Option<Window>,
    pub(crate) secondary: Option<Window>,
    #[serde(rename = "credits")]
    pub(crate) workspace_credits: Option<WorkspaceCredits>,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Window {
    #[serde(default, deserialize_with = "unsigned")]
    pub(crate) used_percent: Option<u8>,
    #[serde(default, deserialize_with = "unsigned")]
    pub(crate) window_duration_mins: Option<u32>,
    /// Unix 秒，不能拿来当毫秒。
    #[serde(default, deserialize_with = "unsigned")]
    pub(crate) resets_at: Option<u64>,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceCredits {
    pub(crate) has_credits: Option<bool>,
    pub(crate) unlimited: Option<bool>,
    /// 原始十进制字符串。缺失不是余额为零，也不能与其他桶相加。
    pub(crate) balance: Option<String>,
}

// 单独校验每个标量，异常值不能把其他已知窗口也抹掉。
fn unsigned<'de, D: Deserializer<'de>, T: TryFrom<u64>>(d: D) -> Result<Option<T>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| T::try_from(n).ok()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Legacy {
    rate_limits: Option<Bucket>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Response {
    rate_limits_by_limit_id: Option<ById>,
    rate_limit_reset_credits: Option<Resets>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resets {
    #[serde(default, deserialize_with = "unsigned")]
    available_count: Option<u32>,
}

struct ById(BTreeMap<String, Bucket>);

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

impl<'de> Deserialize<'de> for ById {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Buckets;
        impl<'de> Visitor<'de> for Buckets {
            type Value = ById;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("Codex 限额映射")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ById, A::Error> {
                let mut out = BTreeMap::new();
                while let Some((id, mut bucket)) = map.next_entry::<String, Bucket>()? {
                    if out.len() >= 64
                        || !valid_id(&id)
                        || out.contains_key(&id)
                        || bucket.limit_id.as_ref().is_some_and(|key| key != &id)
                    {
                        return Err(A::Error::custom("限额标识异常"));
                    }
                    bucket.limit_id = Some(id.clone());
                    out.insert(id, bucket);
                }
                Ok(ById(out))
            }
        }
        de.deserialize_map(Buckets)
    }
}

fn valid_balance(value: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    value.len() <= 32
        && match value.split_once('.') {
            Some((a, b)) => digits(a) && digits(b),
            None => digits(value),
        }
}

impl Response {
    pub(super) fn snapshot(
        self,
        legacy: impl FnOnce() -> Result<Legacy, ReadError>,
    ) -> Result<Snapshot, ReadError> {
        // 仅在需要时直接从原始行解码旧视图，防止通用 JSON 对象合并同名字段。
        let mut buckets: Vec<Bucket> = match self.rate_limits_by_limit_id {
            Some(ById(map)) => map.into_values().collect(),
            None => legacy()?.rate_limits.into_iter().collect(),
        };
        let available_resets = self
            .rate_limit_reset_credits
            .and_then(|v| v.available_count);
        let mut known = available_resets.is_some();
        for bucket in &mut buckets {
            if bucket.limit_id.as_deref().is_some_and(|v| !valid_id(v)) {
                return Err(ReadError::Incompatible);
            }
            for window in [&mut bucket.primary, &mut bucket.secondary]
                .into_iter()
                .flatten()
            {
                window.used_percent = window.used_percent.filter(|v| *v <= 100);
                window.window_duration_mins = window.window_duration_mins.filter(|v| *v > 0);
                window.resets_at = window
                    .resets_at
                    .filter(|v| (1..=253_402_300_799).contains(v));
                known |= window.used_percent.is_some() || window.resets_at.is_some();
            }
            if let Some(credits) = &mut bucket.workspace_credits {
                credits.balance = credits.balance.take().filter(|v| valid_balance(v));
                known |= credits.balance.is_some()
                    || credits.unlimited.is_some()
                    || credits.has_credits.is_some();
            }
        }
        if !known {
            return Err(ReadError::Unknown);
        }
        Ok(Snapshot {
            buckets,
            available_resets,
        })
    }
}
