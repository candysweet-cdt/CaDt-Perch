//! 导入/导出账号用的系统文件选择器。只在持有窗口的主线程调用；不读不写文件内容。

use crate::core::platform::PlatformError;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::UI::{
    Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_DONTADDTORECENT,
        OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    },
    Input::KeyboardAndMouse::GetActiveWindow,
};

const JSON_FILTER: &str = "JSON 文件\0*.json\0\0";
const BACKUP_FILTER: &str = "栖木备份\0*.cadt-backup\0所有文件\0*.*\0\0";
const PROGRAM_FILTER: &str = "程序\0*.exe\0所有文件\0*.*\0\0";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn finish(buffer: &[u16], error: Option<u32>) -> Result<Option<PathBuf>, PlatformError> {
    if let Some(code) = error {
        if code == 0 {
            return Ok(None);
        }
        return Err(PlatformError::Message(
            "无法打开文件选择器，请重试。".into(),
        ));
    }
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .ok_or(PlatformError::System)?;
    if end == 0 {
        return Ok(None);
    }
    Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..end]))))
}

fn restore_cwd(original: Option<PathBuf>) {
    if let Some(original) = original
        && std::env::current_dir().ok().as_deref() != Some(original.as_path())
    {
        let _ = std::env::set_current_dir(&original);
    }
}

pub(crate) fn open_json() -> Result<Option<PathBuf>, PlatformError> {
    open_file("选择账号 JSON 文件", JSON_FILTER)
}

/// 选择一个 `.cadt-backup` 文件用于恢复。
pub(crate) fn open_backup() -> Result<Option<PathBuf>, PlatformError> {
    open_file("选择栖木备份文件", BACKUP_FILTER)
}

/// 选择一个本机程序（公网隧道用的 cloudflared.exe）。
pub(crate) fn open_program(dialog_title: &str) -> Result<Option<PathBuf>, PlatformError> {
    open_file(dialog_title, PROGRAM_FILTER)
}

fn open_file(dialog_title: &str, pattern: &str) -> Result<Option<PathBuf>, PlatformError> {
    let original = std::env::current_dir().ok();
    let title = wide(dialog_title);
    let filter: Vec<u16> = pattern.encode_utf16().collect();
    let mut buffer = vec![0u16; 32768];
    let error = {
        let mut spec = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: unsafe { GetActiveWindow() },
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_HIDEREADONLY
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_DONTADDTORECENT,
            ..Default::default()
        };
        // SAFETY: 窗口线程同步调用；所有宽字符串与缓冲区在调用期间存活。
        let ok = unsafe { GetOpenFileNameW(&mut spec) };
        (ok == 0).then(|| unsafe { CommDlgExtendedError() })
    };
    restore_cwd(original);
    finish(&buffer, error)
}

pub(crate) fn save_usage() -> Result<Option<PathBuf>, PlatformError> {
    save_file(
        "导出每日用量",
        "每日用量 (*.csv)\0*.csv\0\0",
        "perch-usage.csv",
        "csv",
    )
}

pub(crate) fn save_json(default_name: &str) -> Result<Option<PathBuf>, PlatformError> {
    save_file("导出账号文件", JSON_FILTER, default_name, "json")
}

/// 整库备份的保存位置；默认扩展名 `.cadt-backup`，覆盖前由系统对话框再确认一次。
pub(crate) fn save_backup(default_name: &str) -> Result<Option<PathBuf>, PlatformError> {
    save_file("导出整库备份", BACKUP_FILTER, default_name, "cadt-backup")
}

fn save_file(
    dialog_title: &str,
    pattern: &str,
    default_name: &str,
    ext: &str,
) -> Result<Option<PathBuf>, PlatformError> {
    let original = std::env::current_dir().ok();
    let title = wide(dialog_title);
    let filter: Vec<u16> = pattern.encode_utf16().collect();
    let default_ext = wide(ext);
    let mut buffer = vec![0u16; 32768];
    let name: Vec<u16> = default_name.encode_utf16().collect();
    if name.len() + 1 < buffer.len() {
        buffer[..name.len()].copy_from_slice(&name);
    }
    let error = {
        let mut spec = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: unsafe { GetActiveWindow() },
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            lpstrDefExt: default_ext.as_ptr(),
            Flags: OFN_EXPLORER
                | OFN_HIDEREADONLY
                | OFN_OVERWRITEPROMPT
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_DONTADDTORECENT,
            ..Default::default()
        };
        // SAFETY: 同上；缓冲区初始含默认文件名并以 NUL 结尾。
        let ok = unsafe { GetSaveFileNameW(&mut spec) };
        (ok == 0).then(|| unsafe { CommDlgExtendedError() })
    };
    restore_cwd(original);
    finish(&buffer, error)
}
