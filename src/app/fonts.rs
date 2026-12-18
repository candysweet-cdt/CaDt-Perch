//! 读取系统自带的中文字体，供界面渲染；不复制或分发字体文件。
//! 字体读取属于系统资源访问，不放在纯展示的 `ui` 模块里。

use std::{env, fs, path::PathBuf};

fn font_dir() -> Option<PathBuf> {
    let windir = env::var_os("WINDIR")?;
    Some(PathBuf::from(windir).join("Fonts"))
}

fn read_first(names: &[&str]) -> Option<Vec<u8>> {
    let dir = font_dir()?;
    names.iter().find_map(|name| fs::read(dir.join(name)).ok())
}

/// 正则与粗体字体字节（Microsoft YaHei / Microsoft YaHei UI）。
/// 找不到时返回 None，由界面退回内置字体并提示缺少中文显示能力。
pub(crate) fn system_fonts() -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    (
        read_first(&["msyh.ttc", "msyh.ttf"]),
        read_first(&["msyhbd.ttc", "msyhbd.ttf"]),
    )
}
