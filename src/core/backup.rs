//! 整库备份的加密容器：口令 → PBKDF2-HMAC-SHA256 → AES-256-GCM。
//! 这里只管“字节 + 口令”；装哪些内容由 `app::backup` 决定（不含反代 Key 与缓存）。
//! 文件头里的魔数与迭代次数在密文内再存一份，由认证标签保护——被改过的头部不会
//! 逼出一次超长计算，只会按损坏处理。

use super::crypto;
use std::fmt;

const MAGIC: &[u8; 8] = b"CADTBK1\0";
const ITERATIONS_LEN: usize = 4;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const PREFIX_LEN: usize = MAGIC.len() + ITERATIONS_LEN;
const HEADER_LEN: usize = PREFIX_LEN + SALT_LEN + NONCE_LEN;
/// 导出时的派生迭代次数（OWASP 2023 对 PBKDF2-SHA-256 的建议值）。
pub const ITERATIONS: u32 = 600_000;
/// 读取时的上限：再高的值只可能来自损坏或恶意构造的文件。
const MAX_ITERATIONS: u32 = 10_000_000;
const MAX_PLAIN: usize = 32 * 1024 * 1024;
/// 备份文件的最大体积（头 + 密文 + 标签）；超过的文件在读入内存之前就拒绝。
pub const MAX_FILE: usize = HEADER_LEN + MAX_PLAIN + TAG_LEN;
/// 口令最少的字符数（按字符而不是字节，中文口令不会被多算）。
pub const MIN_CHARS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// 口令太短。
    TooShort,
    /// 口令里有无法使用的字符。
    InvalidChar,
    /// 文件头或长度不像备份文件。
    Corrupt,
    /// 口令不对，或内容被改动过（GCM 分不清这两种情况）。
    WrongPassphrase,
    /// 系统加密原语不可用。
    Unavailable,
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooShort => "口令至少需要 8 个字符。",
            Self::InvalidChar => "口令里含有无法使用的字符。",
            Self::Corrupt => "这不是有效的栖木备份文件，或文件已损坏。",
            Self::WrongPassphrase => "口令不正确，或备份文件被改动过。",
            Self::Unavailable => "系统的加密组件不可用，请稍后再试。",
        })
    }
}

/// 备份口令。`Debug` 输出固定为脱敏文字，避免被带进日志或调试输出。
pub struct Passphrase(String);

impl fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Passphrase(***)")
    }
}

impl Passphrase {
    /// 按字符数校验最短长度；首尾的空白视为口令的一部分（所见即所得）。
    pub fn new(text: String) -> Result<Self, BackupError> {
        if text.contains('\0') {
            return Err(BackupError::InvalidChar);
        }
        if text.chars().count() < MIN_CHARS {
            return Err(BackupError::TooShort);
        }
        Ok(Self(text))
    }

    fn key(&self, salt: &[u8], iterations: u32) -> Result<[u8; 32], BackupError> {
        crypto::pbkdf2_sha256(self.0.as_bytes(), salt, iterations, 32)
            .map_err(|_| BackupError::Unavailable)?
            .try_into()
            .map_err(|_| BackupError::Unavailable)
    }
}

/// 加密并封装；每次调用都重新取随机盐与随机数，同样的内容两次导出的文件并不相同。
pub fn seal(pass: &Passphrase, plain: &[u8]) -> Result<Vec<u8>, BackupError> {
    let salt = crypto::random_bytes(SALT_LEN).map_err(|_| BackupError::Unavailable)?;
    let nonce = crypto::random_bytes(NONCE_LEN).map_err(|_| BackupError::Unavailable)?;
    let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("随机数长度固定为 12 字节");
    seal_with(
        pass,
        plain,
        salt.try_into().expect("盐长度固定为 16 字节"),
        nonce,
        ITERATIONS,
    )
}

fn prefix(iterations: u32) -> [u8; PREFIX_LEN] {
    let mut out = [0u8; PREFIX_LEN];
    out[..MAGIC.len()].copy_from_slice(MAGIC);
    out[MAGIC.len()..].copy_from_slice(&iterations.to_be_bytes());
    out
}

fn seal_with(
    pass: &Passphrase,
    plain: &[u8],
    salt: [u8; SALT_LEN],
    nonce: [u8; NONCE_LEN],
    iterations: u32,
) -> Result<Vec<u8>, BackupError> {
    let head = prefix(iterations);
    let mut body = Vec::with_capacity(head.len() + plain.len());
    body.extend_from_slice(&head);
    body.extend_from_slice(plain);
    let key = pass.key(&salt, iterations)?;
    let (cipher, tag) =
        crypto::aes256_gcm_seal(&key, &nonce, &body).map_err(|_| BackupError::Unavailable)?;
    let mut out = Vec::with_capacity(HEADER_LEN + cipher.len() + TAG_LEN);
    out.extend_from_slice(&head);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&cipher);
    out.extend_from_slice(&tag);
    Ok(out)
}

/// 解封；任何一步不符都只给出 `BackupError`，不透露口令或内容。
pub fn open(pass: &Passphrase, blob: &[u8]) -> Result<Vec<u8>, BackupError> {
    if blob.len() < HEADER_LEN + PREFIX_LEN + TAG_LEN || blob.len() > MAX_FILE {
        return Err(BackupError::Corrupt);
    }
    let (head, rest) = blob.split_at(PREFIX_LEN);
    if head[..MAGIC.len()] != *MAGIC {
        return Err(BackupError::Corrupt);
    }
    let iterations =
        u32::from_be_bytes(head[MAGIC.len()..].try_into().expect("迭代次数固定 4 字节"));
    if iterations == 0 || iterations > MAX_ITERATIONS {
        return Err(BackupError::Corrupt);
    }
    let (salt, rest) = rest.split_at(SALT_LEN);
    let (nonce, body) = rest.split_at(NONCE_LEN);
    let salt: [u8; SALT_LEN] = salt.try_into().expect("按长度切分");
    let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("按长度切分");
    let (cipher, tag) = body.split_at(body.len() - TAG_LEN);
    let key = pass.key(&salt, iterations)?;
    let plain = crypto::aes256_gcm_open(
        &key,
        &nonce,
        cipher,
        tag.try_into().expect("标签固定 16 字节"),
    )
    .map_err(|_| BackupError::WrongPassphrase)?;
    // 头部（魔数 + 迭代次数）在密文里有一份受认证的副本；明文里的副本必须与文件头一致。
    if plain.len() < PREFIX_LEN || plain[..PREFIX_LEN] != *head {
        return Err(BackupError::Corrupt);
    }
    Ok(plain[PREFIX_LEN..].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(text: &str) -> Passphrase {
        Passphrase::new(text.to_owned()).unwrap()
    }

    #[test]
    fn passphrase_minimum_counts_characters_and_hides_debug() {
        assert!(Passphrase::new("1234567".to_owned()).is_err());
        assert_eq!(
            Passphrase::new(String::new()).unwrap_err(),
            BackupError::TooShort
        );
        assert_eq!(
            Passphrase::new("1234\u{0}5678".to_owned()).unwrap_err(),
            BackupError::InvalidChar
        );
        // 8 个汉字算 8 个字符，不按 UTF-8 字节数算。
        let long = Passphrase::new("口令口令口令口令".to_owned()).unwrap();
        assert_eq!(format!("{long:?}"), "Passphrase(***)");
        assert_eq!(format!("{:?}", pass("abcdefgh")), "Passphrase(***)");
    }

    #[test]
    fn round_trip_keeps_content_and_changes_bytes() {
        let plain = br#"{"version":1,"note":"fixture-only"}"#;
        let a = seal(&pass("correct horse"), plain).unwrap();
        let b = seal(&pass("correct horse"), plain).unwrap();
        assert_eq!(&a[..8], b"CADTBK1\0");
        // 盐与随机数每次不同，所以两次导出的密文不同。
        assert_ne!(a, b);
        assert_eq!(open(&pass("correct horse"), &a).unwrap(), plain);
        assert_eq!(open(&pass("correct horse"), &b).unwrap(), plain);
        // 空内容也能往返。
        let empty = seal(&pass("correct horse"), b"").unwrap();
        assert!(open(&pass("correct horse"), &empty).unwrap().is_empty());
    }

    #[test]
    fn wrong_passphrase_and_tampering_are_rejected() {
        let blob = seal(&pass("correct horse"), b"fixture-only").unwrap();
        assert_eq!(
            open(&pass("wrong horse!"), &blob).unwrap_err(),
            BackupError::WrongPassphrase
        );
        let mut edited = blob.clone();
        *edited.last_mut().unwrap() ^= 0xff;
        assert_eq!(
            open(&pass("correct horse"), &edited).unwrap_err(),
            BackupError::WrongPassphrase
        );
        // 改头部记录的迭代次数：先派生再认证，最终按损坏/口令错误处理，但不会通过。
        let mut bumped = blob.clone();
        bumped[8..12].copy_from_slice(&1u32.to_be_bytes());
        assert!(open(&pass("correct horse"), &bumped).is_err());
    }

    #[test]
    fn malformed_input_is_reported_as_corrupt() {
        let pass = pass("correct horse");
        let blob = seal(&pass, b"fixture-only").unwrap();
        assert_eq!(open(&pass, &[]).unwrap_err(), BackupError::Corrupt);
        assert_eq!(
            open(&pass, &blob[..HEADER_LEN]).unwrap_err(),
            BackupError::Corrupt
        );
        let mut wrong_magic = blob.clone();
        wrong_magic[3] = b'X';
        assert_eq!(open(&pass, &wrong_magic).unwrap_err(), BackupError::Corrupt);
        let mut huge = blob.clone();
        huge[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(open(&pass, &huge).unwrap_err(), BackupError::Corrupt);
        let mut zero = blob.clone();
        zero[8..12].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(open(&pass, &zero).unwrap_err(), BackupError::Corrupt);
    }

    #[test]
    fn header_copies_in_ciphertext_must_match() {
        // 用 A 的迭代次数封装，却把文件头改成 B：认证标签覆盖的是密文内的副本，
        // 两者不一致时必须拒绝，而不是接受一个被篡改的参数。
        let pass = pass("correct horse");
        let salt = [3u8; SALT_LEN];
        let nonce = [5u8; NONCE_LEN];
        let blob = seal_with(&pass, b"fixture-only", salt, nonce, 1_000).unwrap();
        assert_eq!(open(&pass, &blob).unwrap(), b"fixture-only");
        let mut swapped = blob.clone();
        swapped[8..12].copy_from_slice(&2_000u32.to_be_bytes());
        assert!(matches!(
            open(&pass, &swapped).unwrap_err(),
            BackupError::Corrupt | BackupError::WrongPassphrase
        ));
    }
}
