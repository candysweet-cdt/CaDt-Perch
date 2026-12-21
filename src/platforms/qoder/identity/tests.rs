use super::*;
use std::path::PathBuf;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-qoder-identity-{name}-{}",
            crypto::hex_lower(&crypto::random_bytes(4).unwrap_or_default())
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn install(root: &Path) -> Install {
    Install {
        root: root.to_path_buf(),
        executable: root.join("Qoder.exe"),
        version: "0.0.0".into(),
    }
}

#[test]
fn hostname_is_cleaned_like_the_client() {
    assert_eq!(clean_hostname("  DESKTOP-1  "), Some("DESKTOP-1".into()));
    assert_eq!(clean_hostname("   "), None);
    // 不可打印字符折成 `-`：相邻的连字符合并，首尾的连字符去掉，再附 8 位短哈希。
    let mixed = "PC-\u{6211}\u{7684}";
    assert_eq!(
        clean_hostname(mixed),
        Some(format!("PC-{}", short_hash(mixed)))
    );
    let leading = "\u{4e2d}\u{6587}-PC";
    assert_eq!(
        clean_hostname(leading),
        Some(format!("PC-{}", short_hash(leading)))
    );
    let bare = "\u{4e2d}\u{6587}";
    assert_eq!(
        clean_hostname(bare),
        Some(format!("unknown-{}", short_hash(bare)))
    );
    // 本机总有机器名：DNS 主机名或环境变量里的机器名至少一个可用。
    let hostname = hostname().expect("hostname");
    assert!(printable(&hostname) && hostname.len() <= HOSTNAME_MAX);
}

#[test]
fn long_hostnames_are_clipped_with_a_short_hash() {
    let long = "a".repeat(200);
    let clipped = clean_hostname(&long).unwrap();
    assert_eq!(
        clipped,
        format!(
            "{}-{}",
            "a".repeat(HOSTNAME_MAX - HOSTNAME_HASH - 1),
            short_hash(&long)
        )
    );
    // 截断点落在连字符上时去掉。
    let dashed = format!(
        "{}-{}",
        "b".repeat(HOSTNAME_MAX - HOSTNAME_HASH - 2),
        "c".repeat(30)
    );
    assert_eq!(
        clean_hostname(&dashed),
        Some(format!(
            "{}-{}",
            "b".repeat(HOSTNAME_MAX - HOSTNAME_HASH - 2),
            short_hash(&dashed)
        ))
    );
    // 截断后只剩连字符时退回带哈希的占位名。
    let bare = "-".repeat(120);
    assert_eq!(
        clean_hostname(&bare),
        Some(format!("unknown-{}", short_hash(&bare)))
    );
}

#[test]
fn machine_os_and_environment_follow_the_client() {
    let arch = match std::env::consts::ARCH {
        "arm64" => "aarch64",
        "x64" => "x86_64",
        other => other,
    };
    assert_eq!(machine_os(), format!("{arch}_win32"));
    assert_eq!(environment(Edition::China), 0);
    assert_eq!(environment(Edition::International), 3);
}

#[test]
fn risk_requires_three_printable_values_from_the_first_line() {
    let ok = Risk::parse(
        r#"{"machineToken":"t-1","machineCode":"c-1","machineType":"m"}
        {"ignored":true}"#,
    )
    .unwrap();
    assert_eq!(
        (ok.token.as_str(), ok.code.as_str(), ok.kind.as_str()),
        ("t-1", "c-1", "m")
    );
    for bad in [
        "{}",
        "not json",
        // 中间的空白可以，首尾的空白会被去掉，制表符不是可打印字符。
        r#"{"machineToken":"tab\there","machineCode":"c","machineType":"m"}"#,
        r#"{"machineToken":123,"machineCode":"c","machineType":"m"}"#,
        r#"{"machineToken":"","machineCode":"c","machineType":"m"}"#,
    ] {
        assert_eq!(Risk::parse(bad).unwrap_err(), Failure::Failed, "{bad}");
    }
    let long = "x".repeat(VALUE_MAX + 1);
    assert_eq!(
        Risk::parse(&format!(
            r#"{{"machineToken":"{long}","machineCode":"c","machineType":"m"}}"#
        ))
        .unwrap_err(),
        Failure::Failed
    );
    let trimmed = Risk::parse(
        r#"{"machineToken":" has spaces inside ","machineCode":"c","machineType":"m"}"#,
    )
    .unwrap();
    assert_eq!(trimmed.token, "has spaces inside");
}

#[test]
fn headers_only_carry_available_identity() {
    let risk =
        Risk::parse(r#"{"machineToken":"t-1","machineCode":"c-1","machineType":"m"}"#).unwrap();
    let full = Identity {
        client_version: Some("0.6.6".into()),
        hostname: Some("HOST".into()),
        machine_id: Some("01234567-89ab-4cde-8f01-23456789abcd".into()),
        risk: Ok(risk),
    };
    let headers = full.headers();
    let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Cosy-Version",
            "Cosy-MachineOS",
            "Cosy-MachineHostname",
            "Cosy-MachineId",
            "Cosy-MachineToken",
            "Cosy-MachineCode",
            "Cosy-MachineType"
        ]
    );
    assert_eq!(headers[4].1, "t-1");
    assert!(full.unavailable().is_none());

    // 版本号里夹着控制字符、主机名与机器标识缺失时都不发；组件不可用时说明原因。
    let partial = Identity {
        client_version: Some("0.6.6\u{7}x".into()),
        hostname: None,
        machine_id: None,
        risk: Err(Failure::Untrusted),
    };
    let partial_headers = partial.headers();
    let names: Vec<&str> = partial_headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["Cosy-MachineOS"]);
    assert_eq!(
        partial.unavailable(),
        Some(needs_identity(Failure::Untrusted.reason()))
    );
}

#[test]
fn machine_id_and_version_come_from_client_files() {
    let temp = TempDir::new("files");
    assert!(machine_id(&temp.0).is_none());
    let id = "01234567-89ab-4cde-8f01-23456789abcd";
    fs::write(temp.0.join("auth.machine-id"), format!("{id}\r\n")).unwrap();
    assert_eq!(machine_id(&temp.0).as_deref(), Some(id));
    for bad in [
        "",
        "not-a-uuid",
        // 版本位与变体位不在客户端接受的范围内。
        "01234567-89ab-cdef-0123-456789abcdef",
        "01234567-89ab-4cde-0f01-23456789abcd",
    ] {
        fs::write(temp.0.join("auth.machine-id"), bad).unwrap();
        assert!(machine_id(&temp.0).is_none(), "{bad}");
    }

    assert!(client_version(&temp.0).is_none());
    fs::write(
        temp.0.join("build-manifest.json"),
        br#"{"productVersion":"0.6.6"}"#,
    )
    .unwrap();
    assert_eq!(client_version(&temp.0).as_deref(), Some("0.6.6"));
    fs::write(
        temp.0.join("build-manifest.json"),
        format!(r#"{{"productVersion":"{}"}}"#, "9".repeat(40)),
    )
    .unwrap();
    assert!(client_version(&temp.0).is_none());
}

#[test]
fn missing_component_yields_no_risk_but_keeps_machine_identity() {
    let temp = TempDir::new("resolve");
    let identity = resolve(
        Some(&install(&temp.0)),
        &temp.0,
        Edition::International,
        "fixture-account-missing",
    );
    assert_eq!(identity.risk().unwrap_err(), Failure::Missing);
    let headers = identity.headers();
    let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
    // 机器层面的身份照常发送；只有按账号生成的三项风控身份缺失。
    assert!(names.contains(&"Cosy-MachineOS"));
    assert!(names.iter().all(|name| !matches!(
        *name,
        "Cosy-MachineToken" | "Cosy-MachineCode" | "Cosy-MachineType"
    )));
    assert!(
        identity
            .unavailable()
            .is_some_and(|text| text.contains("未找到"))
    );
}
