//! 只读探测客户端安装；同一安装在中国区和全球站之间共用。
//! 官方安装页未承诺固定位置，因此先看完整进程路径，再检查常见安装目录。
//! 同名与产品元数据只能支持展示，不能作为启动或接触账号数据的信任依据。

use super::version;
use crate::core::{
    platform::{Installation, PlatformError},
    process::{self, ProcessInfo},
};
use std::{
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};

const EXE: &str = "ZCode.exe";

pub(super) fn installed_client() -> Result<Installation, PlatformError> {
    let processes = process::find_by_image(EXE)?;
    let programs = env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs"));
    let roots = programs.into_iter().chain(
        ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from),
    );
    locate(&processes, roots, inspect)
}

fn candidate(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.all(|p| matches!(p, Component::Normal(_)))
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(EXE))
}

pub(super) fn locate(
    processes: &[ProcessInfo],
    roots: impl IntoIterator<Item = PathBuf>,
    mut probe: impl FnMut(&Path) -> Result<Option<String>, ()>,
) -> Result<Installation, PlatformError> {
    // Electron 的多个子进程通常指向同一个程序。一次刷新只探测同一路径一次。
    let mut seen = Vec::<PathBuf>::new();
    let mut uncertain = false;
    for process in processes
        .iter()
        .filter(|p| p.image_name.eq_ignore_ascii_case(EXE))
    {
        let Some(path) = process.executable.as_deref().filter(|p| candidate(p)) else {
            uncertain = true;
            continue;
        };
        if seen.iter().any(|p| p == path) {
            continue;
        }
        seen.push(path.to_owned());
        match probe(path) {
            Ok(Some(version)) => {
                return Ok(Installation {
                    version,
                    running: true,
                });
            }
            Ok(None) => {}
            Err(()) => uncertain = true,
        }
    }
    let unknown_running = uncertain;
    for root in roots {
        let path = root.join("ZCode").join(EXE);
        if !candidate(&path) || seen.contains(&path) {
            continue;
        }
        match probe(&path) {
            Ok(Some(version)) if !unknown_running => {
                return Ok(Installation {
                    version,
                    running: false,
                });
            }
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(()) => uncertain = true,
        }
        seen.push(path);
    }
    if uncertain {
        Err(PlatformError::Message(
            "无法核实 ZCode 的安装或运行状态，请从开始菜单打开客户端后刷新。".into(),
        ))
    } else {
        Err(PlatformError::NotInstalled)
    }
}

fn inspect(path: &Path) -> Result<Option<String>, ()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(());
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(());
    };
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: root 是以 NUL 结尾的盘符根路径；只允许本地固定磁盘 (DRIVE_FIXED)。
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
        return Err(());
    }

    // 不沿目录链接、联接或云占位文件探测，也不从 PATH 或当前项目猜测应用。
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let attributes = match fs::symlink_metadata(part) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        };
        if attributes.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(());
        }
        if part == path && !attributes.is_file() {
            return Ok(None);
        }
    }
    version::zcode_version(path)
}
