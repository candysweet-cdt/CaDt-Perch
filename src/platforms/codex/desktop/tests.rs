use super::*;
#[test]
fn exact_family_and_main_package_only() {
    let valid = "OpenAI.Codex_26.1212.5555.0_x64__2p2nqsd0c76g0";
    assert_eq!(recognized_version(valid, 0), Some([26, 1212, 5555, 0]));
    for flags in [
        PACKAGE_PROPERTY_DEVELOPMENT_MODE,
        PACKAGE_PROPERTY_RESOURCE,
        PACKAGE_PROPERTY_FRAMEWORK,
    ] {
        assert!(recognized_version(valid, flags).is_none());
    }
    for bad in [
        "OpenAI.ChatGPT_26.1212.5555.0_x64__2p2nqsd0c76g0",
        "OpenAI.Codex_26.1212.5555.0_x64__attacker",
        "OpenAI.Codex_26.1212.5555.0_x64_resources_2p2nqsd0c76g0",
        "OpenAI.Codex_26.1212.5555.0.1_x64__2p2nqsd0c76g0",
        "OpenAI.Codex_26.1212.99999.0_x64__2p2nqsd0c76g0",
        "OpenAI.Codex_26.1212.+55.0_x64__2p2nqsd0c76g0",
    ] {
        assert!(recognized_version(bad, 0).is_none(), "{bad}");
    }
}
#[test]
fn registry_buffers_reject_invalid_pointers_or_missing_terminator() {
    let a = [65, 0, 66];
    assert_eq!(read_wide(&a, a.as_ptr()), Some(&a[..1]));
    assert!(read_wide(&a, a[2..].as_ptr()).is_none());
    assert!(read_wide(&a, std::ptr::null()).is_none());
}
#[test]
#[ignore = "local Store registration must be present; read only"]
fn detect_installed_store_codex_without_activating() {
    let d = detect();
    eprintln!("{}", d.label());
    assert!(d.found());
}
