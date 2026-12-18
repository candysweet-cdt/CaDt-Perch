//! 仅在主动启动时验证运行时及 CLI 启动代码。不能替代用户对安装来源和依赖的确认。
use super::{
    PlatformError,
    paths::{local_entry, open_checked},
};
use std::{fs, io::Read, path::Path, ptr};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData,
};

pub(super) struct Pins {
    pub cli: &'static [(&'static str, &'static str)],
    pub node: &'static [&'static str],
}

// 取样和复核方法见 docs/research/minimax-cn.md。新版本不按区间或补丁号放行。
pub(super) const RELEASES: Pins = Pins {
    cli: &[
        (
            "0.8.5",
            "9e479da029bb25c2936b829e26851f231e69c58c83223f6fd2e6b0292c45576c",
        ),
        (
            "0.8.6",
            "f5a36de8a06c51cfdaa9c111ffdd627e9aa7ad62058d818034e37750522a7983",
        ),
        (
            "0.8.7",
            "1e8b96d062545809d6fac6c8f0b89b0db70348e82595ed2686246d1dce864655",
        ),
        (
            "0.8.8",
            "721e3b4675ecfca51fa61be60a9ff36bdce2844570210ab1cea1262c3facbea8",
        ),
    ],
    // nodejs.org/dist/v<version>/SHASUMS256.txt，依次为 arm64、x64。
    node: &[
        // 22.19.0：官方安装器当前的托管版本。
        "e22d8ae9e47ff62ae4a9a21ecd52feb229c32c1a1d3024ec60c100abb940df30",
        "995a3fb3cefad590cd3f4b321532a4b9582fb9c6575320ed2e3e894caac3e362",
        // 22.24.0
        "9f698fb1ce34f5441dda74f36bc1cc3a8ccc0b602117db17fc6c96544d6ed0ac",
        "f691be7921d1e32d13307f3ed4ef16958d2ea36b69586c5a51043cbd220ca825",
        // 24.24.0
        "d195496fd982b3eb399836039a4e94a110c887aa500d33ac3e4c0a4f347de096",
        "48d1892809ac34d21aed7b21b3fbf6d6a4273b34a6637215e02f2d8fcefcb38e",
        // 25.9.0
        "6f7a7c2a12b95acd70e0cfdb9b3ef498c9664f45399f2e9f283630d274124f44",
        "98843732431bad6c2c165908bb7dde6fe2a221ddbc491a955d548a2e6ab9ebff",
        // 26.15.0
        "f685d121a87ce4effdea6380a064e50f209f315d31894e32d65a425e9e52a971",
        "833569f1bb586ea2e7547383f02b5f1fc3fb70fd9204399c40625603c3794588",
    ],
};

fn mismatch() -> PlatformError {
    PlatformError::Message("未核实此版 Node 或 CLI 启动文件，已停止。请在官方终端手动操作。".into())
}

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: 只包装已成功创建的独占哈希句柄，CNG 自行释放内部存储。
        unsafe {
            BCryptDestroyHash(self.0);
        }
    }
}

fn sha256(mut reader: impl Read, budget: &mut u64) -> Result<[u8; 32], PlatformError> {
    let mut raw = ptr::null_mut();
    // SAFETY: 系统伪句柄无需关闭，输出指针有效，无密钥，由 CNG 分配哈希对象。
    if unsafe {
        BCryptCreateHash(
            BCRYPT_SHA256_ALG_HANDLE,
            &mut raw,
            ptr::null_mut(),
            0,
            ptr::null(),
            0,
            0,
        )
    } < 0
    {
        return Err(PlatformError::System);
    }
    let hash = Hash(raw);
    let mut buffer = [0u8; 32 * 1024];
    loop {
        let n = reader.read(&mut buffer).map_err(|_| mismatch())?;
        if n == 0 {
            break;
        }
        *budget = budget.checked_sub(n as u64).ok_or_else(mismatch)?;
        // SAFETY: n 不超过固定缓冲区长度，本次读取区域在调用期间始终有效。
        if unsafe { BCryptHashData(hash.0, buffer.as_ptr(), n as u32, 0) } < 0 {
            return Err(PlatformError::System);
        }
    }
    let mut out = [0u8; 32];
    // SAFETY: SHA-256 输出恰为 32 字节，缓冲区可写，句柄仍由 hash 持有。
    if unsafe { BCryptFinishHash(hash.0, out.as_mut_ptr(), out.len() as u32, 0) } < 0 {
        return Err(PlatformError::System);
    }
    Ok(out)
}

fn matches_digest(hash: &[u8; 32], expected: &str) -> bool {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    hash.iter()
        .flat_map(|v| [DIGITS[(v >> 4) as usize], DIGITS[(v & 15) as usize]])
        .eq(expected.bytes())
}

fn bundle_hash(package: &Path) -> Result<[u8; 32], PlatformError> {
    let chunks = package.join("chunks");
    if !local_entry(&chunks, true)? {
        return Err(mismatch());
    }
    let mut files = vec!["cli.js".to_owned()];
    for entry in fs::read_dir(&chunks).map_err(|_| mismatch())? {
        let name = entry
            .map_err(|_| mismatch())?
            .file_name()
            .into_string()
            .map_err(|_| mismatch())?;
        if name.ends_with(".js") {
            if files.len() >= 160 || !name.is_ascii() {
                return Err(mismatch());
            }
            files.push(format!("chunks/{name}"));
        }
    }
    files.sort_unstable();
    let mut manifest = Vec::new();
    let mut budget = 48 * 1024 * 1024;
    for path in files {
        let bytes = sha256(open_checked(&package.join(&path))?, &mut budget)?;
        manifest.extend_from_slice(path.as_bytes());
        manifest.push(0);
        manifest.extend_from_slice(&bytes);
    }
    sha256(&manifest[..], &mut (64 * 1024))
}

impl Pins {
    pub fn verify(&self, version: &str, node: &Path, entry: &Path) -> Result<(), PlatformError> {
        let (_, expected) = self
            .cli
            .iter()
            .find(|(name, _)| *name == version)
            .ok_or_else(mismatch)?;
        let runtime = sha256(open_checked(node)?, &mut (192 * 1024 * 1024))?;
        if !self.node.iter().any(|pin| matches_digest(&runtime, pin))
            || !matches_digest(
                &bundle_hash(entry.parent().ok_or_else(mismatch)?)?,
                expected,
            )
        {
            return Err(mismatch());
        }
        Ok(())
    }
}
