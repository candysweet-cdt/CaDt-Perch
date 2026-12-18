//! Local browser aliases. No login data is read, saved or returned by this module.
use super::account_order;
mod edge;
mod state;
mod store;
pub(crate) use state::{Book, Draft};
pub(super) use state::{Event, Mutation};
pub(super) use store::Store;

use crate::core::model::{Edition, PlatformId, PlatformKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Site {
    QoderChina,
    QoderGlobal,
    ZCodeChina,
}
impl Site {
    pub(crate) const fn of(id: PlatformId) -> Option<Self> {
        match (id.kind, id.edition) {
            (PlatformKind::Qoder, Edition::China) => Some(Self::QoderChina),
            (PlatformKind::Qoder, Edition::International) => Some(Self::QoderGlobal),
            (PlatformKind::ZCode, Edition::China) => Some(Self::ZCodeChina),
            _ => None,
        }
    }

    /// 当前是否对外启用浏览器资料别名入口。Qoder 与 ZCode 已由平台适配器接管
    /// 客户端登录切换，不再启用浏览器模式；保留 `of` 供浏览器模块内部与旧绑定校验使用。
    pub(crate) const fn active(id: PlatformId) -> Option<Self> {
        let _ = id;
        None
    }
    pub(crate) const fn host(self) -> &'static str {
        match self {
            Self::QoderChina => "qoder.cn",
            Self::QoderGlobal => "qoder.com",
            Self::ZCodeChina => "zchat.z.ai",
        }
    }
    const fn url(self) -> &'static str {
        match self {
            Self::QoderChina => "https://qoder.cn/users/sign-in",
            Self::QoderGlobal => "https://qoder.com/users/sign-in",
            Self::ZCodeChina => "https://zchat.z.ai/",
        }
    }
    pub(crate) const fn step(self) -> &'static str {
        match self {
            Self::QoderChina => "在 Edge 打开 Qoder 中国站。请本人登录，并在 IDE 内核对账号。",
            Self::QoderGlobal => "在 Edge 打开 Qoder 国际站。请本人登录，并在 IDE 内核对账号。",
            Self::ZCodeChina => "打开 Z.ai 中国站账号页。ZCode 客户端仍须本人发起并完成官方授权。",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    directory: String,
    volume: u32,
    index: u64,
    created: u64,
}
impl Profile {
    pub(crate) fn label(&self) -> &str {
        &self.directory
    }
    fn valid(&self) -> bool {
        valid_dir(&self.directory) && self.index != 0
    }
}
fn valid_dir(s: &str) -> bool {
    s == "Default"
        || s.strip_prefix("Profile ")
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| (1..=99999).contains(&n) && s == format!("Profile {n}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Browser,
    Profile,
    Policy,
    NoProfiles,
    ProfileUsed,
    Read,
    Save,
    Alias,
    Open,
}
impl Error {
    pub(super) fn text(self) -> &'static str {
        match self {
            Self::Browser => "未找到可核验的 Microsoft Edge 稳定版。请先安装官方版。",
            Self::Profile => "原 Edge 资料已移除或更换。请重新绑定，不会改用其他资料。",
            Self::Policy => "Edge 资料目录由系统策略指定，未打开任何账号页。",
            Self::ProfileUsed => {
                "这份 Edge 资料已绑定其他别名。请在 Edge 新建资料，或先移除原绑定。"
            }
            Self::NoProfiles => "未找到可用资料。请先在 Edge 创建个人资料，再绑定。",
            Self::Read => "无法读取本机别名，未修改原数据。",
            Self::Save => "未能保存本机绑定，已保留原设置。",
            Self::Alias => "别名需为 1–48 个字符，且不能与同区服的已有别名重复。",
            Self::Open => "未能打开官方账号页，未切换任何账号。",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Engine {
    pub(super) discover: fn() -> Result<Vec<Profile>, Error>,
    pub(super) launch: fn(Site, &Profile) -> Result<(), Error>,
}
impl Engine {
    pub(super) fn production() -> Self {
        Self {
            discover: edge::discover,
            launch: edge::launch,
        }
    }
    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            discover: || {
                Ok(vec![
                    Profile {
                        directory: "Default".into(),
                        volume: 42,
                        index: 4,
                        created: 1,
                    },
                    Profile {
                        directory: "Profile 1".into(),
                        volume: 42,
                        index: 8,
                        created: 1,
                    },
                    Profile {
                        directory: "Profile 2".into(),
                        volume: 42,
                        index: 12,
                        created: 1,
                    },
                ])
            },
            launch: |_, p| {
                if matches!(p.index, 4 | 12) {
                    Ok(())
                } else {
                    Err(Error::Profile)
                }
            },
        }
    }
}
