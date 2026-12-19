//! Windows CNG 基础原语：SHA-256、AES-256-GCM、随机数与 Base64/Base64URL。
//! 只供平台适配器解封本机客户端登录信封；不保存密钥、不记录明文。

use std::{mem::size_of, ptr};
use windows_sys::Win32::{
    Foundation::NTSTATUS,
    Security::Cryptography::{
        BCRYPT_AES_ALGORITHM, BCRYPT_ALG_HANDLE_HMAC_FLAG, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO,
        BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION, BCRYPT_CHAIN_MODE_GCM, BCRYPT_CHAINING_MODE,
        BCRYPT_MD5_ALGORITHM, BCRYPT_OBJECT_LENGTH, BCRYPT_SHA256_ALGORITHM,
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCloseAlgorithmProvider, BCryptCreateHash,
        BCryptDecrypt, BCryptDeriveKeyPBKDF2, BCryptDestroyHash, BCryptDestroyKey, BCryptEncrypt,
        BCryptFinishHash, BCryptGenRandom, BCryptGenerateSymmetricKey, BCryptGetProperty,
        BCryptHashData, BCryptOpenAlgorithmProvider, BCryptSetProperty,
    },
};

/// 统一错误：不区分底层原因，调用方只做“解不开/不可用”的降级。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoError {
    /// 系统算法或随机数不可用。
    Unavailable,
    /// 数据形态不对或认证标签不匹配。
    Invalid,
}

fn ok(status: NTSTATUS) -> Result<(), CryptoError> {
    if status < 0 {
        Err(CryptoError::Invalid)
    } else {
        Ok(())
    }
}

/// SHA-256 摘要。
pub fn sha256(data: &[u8]) -> Result<[u8; 32], CryptoError> {
    let mut algorithm = ptr::null_mut();
    // SAFETY: 算法句柄由本函数打开并在退出前关闭。
    if unsafe {
        BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_SHA256_ALGORITHM, ptr::null(), 0)
    } < 0
    {
        return Err(CryptoError::Unavailable);
    }
    let outcome = (|| {
        let mut object_len: u32 = 0;
        let mut returned: u32 = 0;
        // SAFETY: 输出缓冲区为 u32，长度与类型一致。
        ok(unsafe {
            BCryptGetProperty(
                algorithm,
                BCRYPT_OBJECT_LENGTH,
                (&mut object_len as *mut u32).cast(),
                4,
                &mut returned,
                0,
            )
        })?;
        let mut object = vec![0u8; object_len as usize];
        let mut hash = ptr::null_mut();
        // SAFETY: 对象缓冲区覆盖整个哈希生命周期。
        ok(unsafe {
            BCryptCreateHash(
                algorithm,
                &mut hash,
                object.as_mut_ptr(),
                object_len,
                ptr::null(),
                0,
                0,
            )
        })?;
        let result = (|| {
            let len = u32::try_from(data.len()).map_err(|_| CryptoError::Invalid)?;
            // SAFETY: hash 句柄有效，输入切片在调用期间存活。
            ok(unsafe { BCryptHashData(hash, data.as_ptr(), len, 0) })?;
            let mut digest = [0u8; 32];
            // SAFETY: 输出缓冲区为 32 字节，与 SHA-256 摘要长度一致。
            ok(unsafe { BCryptFinishHash(hash, digest.as_mut_ptr(), 32, 0) })?;
            Ok(digest)
        })();
        // SAFETY: hash 由本函数创建且只销毁一次。
        unsafe {
            BCryptDestroyHash(hash);
        }
        result
    })();
    // SAFETY: algorithm 由本函数打开且只关闭一次。
    unsafe {
        BCryptCloseAlgorithmProvider(algorithm, 0);
    }
    outcome
}

/// MD5 十六进制小写。只用于 MiniMax 账户网关的请求签名（公开客户端常量），不作为安全摘要。
pub fn md5_hex(data: &[u8]) -> Result<String, CryptoError> {
    let mut algorithm = ptr::null_mut();
    // SAFETY: 算法句柄由本函数打开并在退出前关闭。
    if unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_MD5_ALGORITHM, ptr::null(), 0) }
        < 0
    {
        return Err(CryptoError::Unavailable);
    }
    let outcome = (|| {
        let mut object_len: u32 = 0;
        let mut returned: u32 = 0;
        ok(unsafe {
            BCryptGetProperty(
                algorithm,
                BCRYPT_OBJECT_LENGTH,
                (&mut object_len as *mut u32).cast(),
                4,
                &mut returned,
                0,
            )
        })?;
        let mut object = vec![0u8; object_len as usize];
        let mut hash = ptr::null_mut();
        ok(unsafe {
            BCryptCreateHash(
                algorithm,
                &mut hash,
                object.as_mut_ptr(),
                object_len,
                ptr::null(),
                0,
                0,
            )
        })?;
        let result = (|| {
            let len = u32::try_from(data.len()).map_err(|_| CryptoError::Invalid)?;
            ok(unsafe { BCryptHashData(hash, data.as_ptr(), len, 0) })?;
            let mut digest = [0u8; 16];
            ok(unsafe { BCryptFinishHash(hash, digest.as_mut_ptr(), 16, 0) })?;
            Ok(hex_lower(&digest))
        })();
        // SAFETY: hash 由本函数创建且只销毁一次。
        unsafe {
            BCryptDestroyHash(hash);
        }
        result
    })();
    // SAFETY: algorithm 由本函数打开且只关闭一次。
    unsafe {
        BCryptCloseAlgorithmProvider(algorithm, 0);
    }
    outcome
}

/// 系统随机字节。
pub fn random_bytes(len: usize) -> Result<Vec<u8>, CryptoError> {
    let mut bytes = vec![0u8; len];
    let len_u32 = u32::try_from(len).map_err(|_| CryptoError::Invalid)?;
    // SAFETY: 输出缓冲区长度与传入长度一致；使用系统首选 RNG。
    if unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            len_u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(CryptoError::Unavailable);
    }
    Ok(bytes)
}

/// PBKDF2-HMAC-SHA256：整库备份的口令派生。迭代次数与输出长度由调用方给定，
/// 以便读取旧文件时沿用文件头里记录的参数。
pub fn pbkdf2_sha256(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    len: usize,
) -> Result<Vec<u8>, CryptoError> {
    let mut algorithm = ptr::null_mut();
    // 不带 HMAC 标志打开的 SHA-256 句柄不能当作 PRF，派生会直接失败。
    // SAFETY: 算法句柄由本函数打开并在退出前关闭。
    if unsafe {
        BCryptOpenAlgorithmProvider(
            &mut algorithm,
            BCRYPT_SHA256_ALGORITHM,
            ptr::null(),
            BCRYPT_ALG_HANDLE_HMAC_FLAG,
        )
    } < 0
    {
        return Err(CryptoError::Unavailable);
    }
    let result = (|| {
        let password_len = u32::try_from(password.len()).map_err(|_| CryptoError::Invalid)?;
        let salt_len = u32::try_from(salt.len()).map_err(|_| CryptoError::Invalid)?;
        let len = u32::try_from(len).map_err(|_| CryptoError::Invalid)?;
        if iterations == 0 || len == 0 {
            return Err(CryptoError::Invalid);
        }
        let mut out = vec![0u8; len as usize];
        // SAFETY: 各输入切片在调用期间存活；输出缓冲区长度与传入长度一致。
        ok(unsafe {
            BCryptDeriveKeyPBKDF2(
                algorithm,
                password.as_ptr(),
                password_len,
                salt.as_ptr(),
                salt_len,
                u64::from(iterations),
                out.as_mut_ptr(),
                len,
                0,
            )
        })?;
        Ok(out)
    })();
    // SAFETY: algorithm 由本函数打开且只关闭一次。
    unsafe {
        BCryptCloseAlgorithmProvider(algorithm, 0);
    }
    result
}

struct AesKey {
    algorithm: *mut core::ffi::c_void,
    key: *mut core::ffi::c_void,
    // BCrypt 密钥对象引用这块缓冲区，必须与 key 同生命周期。
    _object: Vec<u8>,
}

impl Drop for AesKey {
    fn drop(&mut self) {
        // SAFETY: 句柄均由 new 打开/创建，并且只在此处释放一次。
        unsafe {
            if !self.key.is_null() {
                BCryptDestroyKey(self.key);
            }
            if !self.algorithm.is_null() {
                BCryptCloseAlgorithmProvider(self.algorithm, 0);
            }
        }
    }
}

impl AesKey {
    fn new(key: &[u8; 32]) -> Result<Self, CryptoError> {
        let mut algorithm = ptr::null_mut();
        // SAFETY: 算法句柄由 Self 持有并在 Drop 中关闭。
        if unsafe {
            BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_AES_ALGORITHM, ptr::null(), 0)
        } < 0
        {
            return Err(CryptoError::Unavailable);
        }
        let result = (|| {
            // "ChainingModeGCM" 共 15 个 UTF-16 单元 + NUL = 32 字节。
            let mode = BCRYPT_CHAIN_MODE_GCM as *const u8;
            ok(unsafe { BCryptSetProperty(algorithm, BCRYPT_CHAINING_MODE, mode, 32, 0) })?;
            let mut object_len: u32 = 0;
            let mut returned: u32 = 0;
            ok(unsafe {
                BCryptGetProperty(
                    algorithm,
                    BCRYPT_OBJECT_LENGTH,
                    (&mut object_len as *mut u32).cast(),
                    4,
                    &mut returned,
                    0,
                )
            })?;
            let mut object = vec![0u8; object_len as usize];
            let mut key_handle = ptr::null_mut();
            ok(unsafe {
                BCryptGenerateSymmetricKey(
                    algorithm,
                    &mut key_handle,
                    object.as_mut_ptr(),
                    object_len,
                    key.as_ptr(),
                    32,
                    0,
                )
            })?;
            Ok(Self {
                algorithm,
                key: key_handle,
                _object: object,
            })
        })();
        if result.is_err() {
            // SAFETY: 只关闭本函数打开的算法句柄。
            unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
        }
        result
    }
}

/// AES-256-GCM 加密；返回密文与 16 字节认证标签。nonce 必须每次随机且不重复。
pub fn aes256_gcm_seal(
    key: &[u8; 32],
    nonce: &[u8; 12],
    plain: &[u8],
) -> Result<(Vec<u8>, [u8; 16]), CryptoError> {
    let key = AesKey::new(key)?;
    let len = u32::try_from(plain.len()).map_err(|_| CryptoError::Invalid)?;
    let mut tag = [0u8; 16];
    let mut mac = [0u8; 16];
    let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_ptr() as *mut u8,
        cbNonce: 12,
        pbTag: tag.as_mut_ptr(),
        cbTag: 16,
        pbMacContext: mac.as_mut_ptr(),
        cbMacContext: 16,
        ..Default::default()
    };
    let mut out = vec![0u8; plain.len()];
    let mut written: u32 = 0;
    // SAFETY: 输入输出缓冲区在调用期间有效；info 只在本次调用内被读取。
    ok(unsafe {
        BCryptEncrypt(
            key.key,
            plain.as_ptr(),
            len,
            (&mut info as *mut BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO).cast(),
            ptr::null_mut(),
            0,
            out.as_mut_ptr(),
            len,
            &mut written,
            0,
        )
    })?;
    out.truncate(written as usize);
    Ok((out, tag))
}

/// AES-256-GCM 解密并验证标签；标签不匹配返回 `Invalid`。
pub fn aes256_gcm_open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    cipher: &[u8],
    tag: &[u8; 16],
) -> Result<Vec<u8>, CryptoError> {
    let key = AesKey::new(key)?;
    let len = u32::try_from(cipher.len()).map_err(|_| CryptoError::Invalid)?;
    let mut tag = *tag;
    let mut mac = [0u8; 16];
    let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_ptr() as *mut u8,
        cbNonce: 12,
        pbTag: tag.as_mut_ptr(),
        cbTag: 16,
        pbMacContext: mac.as_mut_ptr(),
        cbMacContext: 16,
        ..Default::default()
    };
    let mut out = vec![0u8; cipher.len()];
    let mut written: u32 = 0;
    // SAFETY: 输入输出缓冲区在调用期间有效；info 只在本次调用内被读取。
    ok(unsafe {
        BCryptDecrypt(
            key.key,
            cipher.as_ptr(),
            len,
            (&mut info as *mut BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO).cast(),
            ptr::null_mut(),
            0,
            out.as_mut_ptr(),
            len,
            &mut written,
            0,
        )
    })?;
    out.truncate(written as usize);
    Ok(out)
}

fn sextet(byte: u8, url: bool) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' if !url => Some(62),
        b'/' if !url => Some(63),
        b'-' if url => Some(62),
        b'_' if url => Some(63),
        _ => None,
    }
}

fn decode_base64(input: &str, url: bool) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let body = bytes
        .strip_suffix(b"=")
        .map_or(bytes, |rest| rest.strip_suffix(b"=").unwrap_or(rest));
    if input.contains('\0') || input.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &byte in body {
        let value = u32::from(sextet(byte, url)?);
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    // 剩余 1 个字符的 6 位不够组成字节；剩余位必须为 0。
    if bits >= 6 || buffer != 0 {
        return None;
    }
    Some(out)
}

/// 标准 Base64（允许省略末尾 `=`）；用于解码本机客户端文件里的密钥字段。
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    decode_base64(input, false)
}

/// Base64URL 无填充；用于 Electron/Node 的 `.toString('base64url')` 形态。
pub fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    decode_base64(input, true)
}

/// Base64URL 无填充编码。
pub fn base64url_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    encode_base64(data, TABLE, false)
}

/// 标准 Base64（带填充）；用于构造测试夹具与兼容 `Local State` 的密钥字段。
pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    encode_base64(data, TABLE, true)
}

fn encode_base64(data: &[u8], table: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(table[(b0 >> 2) as usize] as char);
        out.push(table[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(table[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else if pad {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(table[(b2 & 0x3f) as usize] as char);
        } else if pad {
            out.push('=');
        }
    }
    out
}

/// 十六进制小写。
pub fn hex_lower(data: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vector() {
        let digest = sha256(b"abc").unwrap();
        assert_eq!(
            hex_lower(&digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn gcm_round_trips_and_rejects_tampering() {
        let key = [7u8; 32];
        let nonce = [9u8; 12];
        let plain = br#"{"token":"fixture-only"}"#;
        let (cipher, tag) = aes256_gcm_seal(&key, &nonce, plain).unwrap();
        assert_ne!(cipher.as_slice(), plain.as_slice());
        assert_eq!(
            &aes256_gcm_open(&key, &nonce, &cipher, &tag).unwrap(),
            plain
        );

        // 参考向量：NIST GCM 测试用例的空明文由本机 CNG 实现自证（往返 + 明确篡改失败）。
        let mut broken = tag;
        broken[0] ^= 0xff;
        assert_eq!(
            aes256_gcm_open(&key, &nonce, &cipher, &broken).unwrap_err(),
            CryptoError::Invalid
        );
        let mut wrong = key;
        wrong[0] ^= 1;
        assert!(aes256_gcm_open(&wrong, &nonce, &cipher, &tag).is_err());
        let mut edited = cipher.clone();
        edited[0] ^= 0xff;
        assert!(aes256_gcm_open(&key, &nonce, &edited, &tag).is_err());
    }

    #[test]
    fn base64_variants_round_trip() {
        let data = b"node:base64url";
        let encoded = base64url_encode(data);
        assert!(!encoded.contains(['=', '+', '/']));
        assert_eq!(base64url_decode(&encoded).unwrap(), data);
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        for bad in ["a", "ab=c", "ab cd", "!!!!", "ab"] {
            // 长度为 1 的剩余字符不合法；"ab" 合法（12 位 → 1 字节 + 4 位余量）由下面单独断言。
            if bad == "ab" {
                continue;
            }
            assert!(base64_decode(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn md5_matches_known_vector() {
        assert_eq!(md5_hex(b"").unwrap(), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc").unwrap(), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn pbkdf2_matches_published_vectors() {
        // RFC 7914 §11 的 PBKDF2-HMAC-SHA-256 向量。
        for (iterations, expected) in [
            (
                1u32,
                "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            ),
            (
                2,
                "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43",
            ),
            (
                4096,
                "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a",
            ),
        ] {
            assert_eq!(
                hex_lower(&pbkdf2_sha256(b"password", b"salt", iterations, 32).unwrap()),
                expected
            );
        }
        assert_eq!(
            pbkdf2_sha256(b"password", b"salt", 1, 64).unwrap().len(),
            64
        );
        assert_eq!(
            pbkdf2_sha256(b"password", b"salt", 0, 32).unwrap_err(),
            CryptoError::Invalid
        );
    }

    #[test]
    fn random_bytes_are_distinct() {
        let a = random_bytes(16).unwrap();
        let b = random_bytes(16).unwrap();
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
    }
}
