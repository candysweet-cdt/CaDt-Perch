//! 固定本机目录，核对 Windows 离线签名及产品信息；调用方持有句柄直至启动结束。
use super::{wide_os, wide_str};
use std::{
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr, slice,
};
use windows_sys::Win32::{
    Security::{
        Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW},
        WinTrust::*,
    },
    Storage::FileSystem::*,
};

pub(crate) fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut value = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: initialized output and borrowed valid handle.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut value) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}

pub(crate) fn pin_dir(path: &Path) -> io::Result<File> {
    let dir = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(dir)
}

/// Reject junctions, UNC, network roots and unexpected path components. Hold the handles
/// so checked parent directories and the selected profile cannot be renamed during spawn.
pub(crate) fn pin_tree(path: &Path) -> io::Result<Vec<File>> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut cursor = PathBuf::from(prefix.as_os_str());
    cursor.push(r"\");
    let wide = wide_os(cursor.as_os_str()).ok_or(io::ErrorKind::InvalidData)?;
    // SAFETY: fixed-drive query on a NUL-terminated local root. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut pinned = Vec::new();
    for component in parts {
        let Component::Normal(segment) = component else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        cursor.push(segment);
        pinned.push(pin_dir(&cursor)?);
    }
    Ok(pinned)
}

pub(crate) fn pin_image(path: &Path) -> io::Result<File> {
    let image = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let data = info(&image)?;
    if !image.metadata()?.is_file()
        || data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || data.nNumberOfLinks != 1
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(image)
}

/// 离线签名有效时返回签发者的显示名（如 “OpenAI, Inc.”）；签名无效或取不到时为 None。
/// `image` 必须是 `pin_image` 固定住的同一个文件，校验期间不要释放。
pub(crate) fn signer_name(path: &Path, image: &File) -> Option<String> {
    let name = wide_os(path.as_os_str())?;
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        hFile: image.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: all structs and the image handle outlive the call; the provider state is closed below.
    unsafe {
        let status = WinVerifyTrust(
            ptr::null_mut(),
            &mut action,
            ptr::from_mut(&mut data).cast(),
        );
        let mut result = None;
        if status == 0 && !data.hWVTStateData.is_null() {
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            if !provider.is_null() {
                let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
                if let Some(signer) = signer.as_ref()
                    && signer.csCertChain > 0
                    && let Some(leaf) = signer.pasCertChain.as_ref()
                    && !leaf.pCert.is_null()
                {
                    let mut company = [0; 128];
                    let len = CertGetNameStringW(
                        leaf.pCert,
                        CERT_NAME_SIMPLE_DISPLAY_TYPE,
                        0,
                        ptr::null_mut(),
                        company.as_mut_ptr(),
                        company.len() as u32,
                    );
                    if len > 1 && len as usize <= company.len() {
                        result = Some(String::from_utf16_lossy(&company[..len as usize - 1]));
                    }
                }
            }
        }
        if !data.hWVTStateData.is_null() {
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(
                ptr::null_mut(),
                &mut action,
                ptr::from_mut(&mut data).cast(),
            );
        }
        result
    }
}

/// 签名有效且签发者与 `publisher` 完全一致。
pub(crate) fn signed_by(path: &Path, image: &File, publisher: &str) -> bool {
    signer_name(path, image).is_some_and(|signer| signer == publisher)
}

pub(crate) fn product_matches(
    path: &Path,
    mut matches: impl FnMut(&dyn Fn(&str) -> Option<String>) -> bool,
) -> bool {
    let Some(file) = wide_os(path.as_os_str()) else {
        return false;
    };
    // SAFETY: version API writes a bounded buffer, and its returned values point into that buffer.
    unsafe {
        let size = GetFileVersionInfoSizeW(file.as_ptr(), ptr::null_mut());
        if size == 0 || size > 1_048_576 {
            return false;
        }
        let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
        if GetFileVersionInfoW(file.as_ptr(), 0, size, buffer.as_mut_ptr().cast()) == 0 {
            return false;
        }
        let query = |key: &str| {
            let value = wide_str(key)?;
            let mut out = ptr::null_mut();
            let mut len = 0;
            (VerQueryValueW(buffer.as_ptr().cast(), value.as_ptr(), &mut out, &mut len) != 0
                && !out.is_null())
            .then_some((out, len))
        };
        let mut translations = vec![(0x0409u16, 0x04b0u16), (0x0409, 0x04e4)];
        if let Some((p, n)) = query(r"\VarFileInfo\Translation") {
            for pair in slice::from_raw_parts(p.cast::<u16>(), (n as usize).min(128) / 2)
                .as_chunks::<2>()
                .0
            {
                translations.push((pair[0], pair[1]));
            }
        }
        translations.into_iter().any(|(lang, cp)| {
            let props = |key: &str| {
                let (out, n) = query(&format!(r"\StringFileInfo\{lang:04x}{cp:04x}\{key}"))?;
                (n > 1 && n <= 256).then(|| {
                    String::from_utf16_lossy(slice::from_raw_parts(
                        out.cast::<u16>(),
                        n as usize - 1,
                    ))
                })
            };
            matches(&props)
        })
    }
}
