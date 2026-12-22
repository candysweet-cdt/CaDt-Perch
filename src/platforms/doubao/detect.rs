//! 只读检测豆包工作 / 豆包电脑版安装与运行状态。
//! 运行中的进程路径优先于常见安装目录；不启动、不关闭、不写任何客户端文件。

use super::{
    paths::{self, Locations},
    version,
};
use crate::core::{
    platform::{Installation, PlatformError},
    process::{self, ProcessInfo},
};
use std::path::{Path, PathBuf};

pub(super) fn detect(locations: &Locations) -> Result<Installation, PlatformError> {
    let processes = process::list_processes()?;
    locate(locations.candidate_installs(), &processes, version::read)
}

pub(super) fn is_client_exe(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            paths::CLIENT_EXES
                .iter()
                .any(|exe| name.eq_ignore_ascii_case(exe))
        })
}

pub(super) fn locate(
    candidates: impl IntoIterator<Item = PathBuf>,
    processes: &[ProcessInfo],
    mut probe: impl FnMut(&Path) -> Option<String>,
) -> Result<Installation, PlatformError> {
    let running: Vec<&ProcessInfo> = processes
        .iter()
        .filter(|process| is_client_exe(Path::new(&process.image_name)))
        .collect();
    let running_paths: Vec<PathBuf> = running
        .iter()
        .filter_map(|process| process.executable.clone())
        .collect();

    let mut ordered = Vec::new();
    for path in &running_paths {
        push_unique(&mut ordered, path.clone());
    }
    for path in candidates {
        push_unique(&mut ordered, path);
    }

    let mut stopped = None;
    for path in ordered {
        if !is_client_exe(&path) || !path.is_file() {
            continue;
        }
        if running_paths
            .iter()
            .any(|running_path| same_path(running_path, &path))
        {
            return Ok(Installation {
                version: probe(&path).unwrap_or_default(),
                running: true,
            });
        }
        if stopped.is_none() {
            stopped = Some(path);
        }
    }

    if let Some(path) = stopped {
        return Ok(Installation {
            version: probe(&path).unwrap_or_default(),
            running: !running.is_empty(),
        });
    }
    Err(PlatformError::NotInstalled)
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|seen| same_path(seen, &path)) {
        paths.push(path);
    }
}
