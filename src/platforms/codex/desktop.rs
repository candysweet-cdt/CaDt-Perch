//! Official Store application registration, independent of CLI and its profiles.
use crate::{core::platform::PlatformError, wide};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
    Storage::Packaging::Appx::*,
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

const FAMILY: &str = "OpenAI.Codex_2p2nqsd0c76g0";
const ENTRY: &str = "OpenAI.Codex_2p2nqsd0c76g0!App";
const APP_SCOPE: &str = r"shell:AppsFolder\OpenAI.Codex_2p2nqsd0c76g0!App";
const ENTRY_MAX: usize = 64;
const BUFFER_MAX: usize = 64 * 1024;
const DISALLOWED: u32 = PACKAGE_PROPERTY_DEVELOPMENT_MODE
    | PACKAGE_PROPERTY_FRAMEWORK
    | PACKAGE_PROPERTY_RESOURCE
    | PACKAGE_PROPERTY_BUNDLE
    | PACKAGE_PROPERTY_OPTIONAL;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum Presence {
    #[default]
    Unknown,
    Missing,
    ReadFailed,
    Found([u16; 4]),
}

impl Presence {
    pub(crate) fn found(&self) -> bool {
        matches!(self, Self::Found(_))
    }

    pub(crate) fn read_failed(&self) -> bool {
        matches!(self, Self::ReadFailed)
    }
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Unknown => "桌面版待检测".into(),
            Self::Missing => "未找到官方桌面版".into(),
            Self::ReadFailed => "桌面版登记读取失败".into(),
            Self::Found([a, b, c, d]) => format!("桌面版 {a}.{b}.{c}.{d}"),
        }
    }
}

fn recognized_version(full: &str, properties: u32) -> Option<[u16; 4]> {
    if properties & DISALLOWED != 0 {
        return None;
    }
    let rest = full
        .strip_prefix("OpenAI.Codex_")?
        .strip_suffix("__2p2nqsd0c76g0")?;
    let (number, arch) = rest.split_once('_')?;
    if !matches!(arch, "x64" | "arm64" | "x86" | "neutral") {
        return None;
    }
    let mut parts = number.split('.');
    let mut version = [0; 4];
    for n in &mut version {
        let p = parts.next()?;
        if p.is_empty() || !p.bytes().all(|x| x.is_ascii_digit()) {
            return None;
        }
        *n = p.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(version)
}

fn read_wide(base: &[u16], p: *const u16) -> Option<&[u16]> {
    let offset = p.addr().checked_sub(base.as_ptr().addr())?;
    if offset % size_of::<u16>() != 0 {
        return None;
    }
    let rest = base.get(offset / size_of::<u16>()..)?;
    let n = rest.iter().position(|item| *item == 0)?;
    Some(&rest[..n])
}

struct Package(*mut _PACKAGE_INFO_REFERENCE);
impl Drop for Package {
    fn drop(&mut self) {
        // SAFETY: own the only reference returned by OpenPackageInfoByFullName.
        unsafe {
            ClosePackageInfo(self.0);
        }
    }
}

fn has_entry(name: &[u16]) -> Result<bool, ()> {
    let mut raw = null_mut();
    // SAFETY: name is a bounded NUL-terminated package registration result.
    if unsafe { OpenPackageInfoByFullName(name.as_ptr(), 0, &mut raw) } != ERROR_SUCCESS
        || raw.is_null()
    {
        return Err(());
    }
    let pkg = Package(raw);
    let mut len = 0;
    let mut count = 0;
    // SAFETY: size query with no buffer, valid reference and two writable integers.
    let code = unsafe { GetPackageApplicationIds(pkg.0, &mut len, null_mut(), &mut count) };
    if code == ERROR_SUCCESS {
        return Ok(false);
    }
    let orig = len as usize;
    if code != ERROR_INSUFFICIENT_BUFFER || orig == 0 || orig > BUFFER_MAX {
        return Err(());
    }
    let mut buf = vec![0usize; orig.div_ceil(size_of::<usize>())];
    // SAFETY: buffer is aligned for the returned PWSTR array followed by UTF-16 strings.
    if unsafe { GetPackageApplicationIds(pkg.0, &mut len, buf.as_mut_ptr().cast(), &mut count) }
        != ERROR_SUCCESS
    {
        return Err(());
    }
    let n = len as usize;
    let c = count as usize;
    if n > orig
        || c > ENTRY_MAX
        || c * size_of::<usize>() > n
        || !n.is_multiple_of(size_of::<u16>())
    {
        return Err(());
    }
    // SAFETY: buffer owns initialized memory and n has been checked against the allocation.
    let strings =
        unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u16>(), n / size_of::<u16>()) };
    let mut confirmed = false;
    for &pointer in &buf[..c] {
        let id = read_wide(strings, pointer as *const u16).ok_or(())?;
        confirmed |= id.iter().copied().eq(ENTRY.encode_utf16());
    }
    Ok(confirmed)
}

fn registered() -> Result<Option<[u16; 4]>, ()> {
    let family = wide(FAMILY);
    let mut count = 0;
    let mut len = 0;
    // SAFETY: sizing only; query the current user's main package registration for the fixed publisher family.
    let code = unsafe {
        FindPackagesByPackageFamily(
            family.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            null_mut(),
            &mut len,
            null_mut(),
            null_mut(),
        )
    };
    if code == ERROR_SUCCESS && count == 0 {
        return Ok(None);
    }
    let (initial_n, initial_len) = (count as usize, len as usize);
    if code != ERROR_INSUFFICIENT_BUFFER
        || !(1..=ENTRY_MAX).contains(&initial_n)
        || !(1..=BUFFER_MAX / 2).contains(&initial_len)
    {
        return Err(());
    }
    let mut names = vec![null_mut(); initial_n];
    let mut utf = vec![0u16; initial_len];
    let mut props = vec![0u32; initial_n];
    // SAFETY: exactly count name/property slots, len characters. Read-only package manager query.
    let code = unsafe {
        FindPackagesByPackageFamily(
            family.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            names.as_mut_ptr(),
            &mut len,
            utf.as_mut_ptr(),
            props.as_mut_ptr(),
        )
    };
    if code != ERROR_SUCCESS || count as usize > initial_n || len as usize > initial_len {
        return Err(());
    }
    let mut found = None;
    let utf = &utf[..len as usize];
    for (ptr, props) in names.into_iter().zip(props).take(count as usize) {
        let name = read_wide(utf, ptr).ok_or(())?;
        let version = String::from_utf16(name)
            .ok()
            .and_then(|full| recognized_version(&full, props));
        if let Some(version) = version {
            // Original string retains the documented trailing NUL inside the allocation.
            let offset = (name.as_ptr().addr() - utf.as_ptr().addr()) / size_of::<u16>();
            if has_entry(&utf[offset..offset + name.len() + 1])? {
                found = Some(found.map_or(version, |old: [u16; 4]| old.max(version)));
            }
        }
    }
    Ok(found)
}
pub(crate) fn detect() -> Presence {
    match registered() {
        Ok(Some(v)) => Presence::Found(v),
        Ok(None) => Presence::Missing,
        Err(()) => Presence::ReadFailed,
    }
}
pub(crate) fn open() -> Result<(), PlatformError> {
    if !detect().found() {
        return Err(PlatformError::Message(
            "未确认官方桌面版入口，请刷新后重试。".into(),
        ));
    }
    let verb = wide("open");
    let app = wide(APP_SCOPE);
    // SAFETY: constant Shell namespace entry, bypassing arbitrary paths, CLI binaries and user arguments.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err(PlatformError::System);
        }
        let launched = ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            app.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32;
        CoUninitialize();
        if launched {
            Ok(())
        } else {
            Err(PlatformError::Message(
                "Windows 未打开桌面版，可从开始菜单启动。".into(),
            ))
        }
    }
}

#[cfg(test)]
mod tests;
