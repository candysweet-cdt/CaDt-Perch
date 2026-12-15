//! 小型约束检查。只扫描工程 UI，不扫描生成物或用户目录。
use std::{fs, path::Path};

fn visit(path: &Path) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if !entry.file_type().unwrap().is_symlink() {
                visit(&entry.path());
            }
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") && !path.ends_with("ui/tokens.rs") {
        let text = fs::read_to_string(path).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            let raw_color = code.split("0x").skip(1).any(|rest| {
                let len = rest
                    .chars()
                    .take_while(|c| c.is_ascii_hexdigit() || *c == '_')
                    .filter(|c| *c != '_')
                    .count();
                matches!(len, 6 | 8)
            });
            let leaked = [
                "rgb(",
                "Microsoft YaHei",
                "crate::platform",
                "std::net::",
                "WinHttp",
                "crate::store",
                "std::fs::",
            ]
            .into_iter()
            .find(|word| code.contains(word));
            assert!(
                !raw_color && leaked.is_none(),
                "{}:{}: 颜色、字体归 tokens；I/O 和平台适配归业务层。",
                path.display(),
                n + 1
            );
        }
    }
}

#[test]
fn ui_does_not_own_colors_or_platform_io() {
    visit(Path::new("src/ui"));
    visit(Path::new("src/main.rs"));
}

#[test]
fn optical_icon_frames_are_present_and_well_formed() {
    let ico = include_bytes!("../assets/perch.ico");
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    assert_eq!(&ico[..6], &[0, 0, 1, 0, 7, 0]);
    let mut cursor = 6 + 16 * sizes.len();
    for (i, side) in sizes.into_iter().enumerate() {
        let header = &ico[6 + i * 16..6 + (i + 1) * 16];
        assert_eq!(&header[..8], &[side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        let bytes = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        assert_eq!(offset, cursor);
        let png = &ico[offset..offset + bytes];
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..20], &side.to_be_bytes());
        assert_eq!(&png[20..24], &side.to_be_bytes());
        assert_eq!(&png[24..26], &[8, 6], "PNG 必须带独立 Alpha 通道");
        cursor += bytes;
    }
    assert_eq!(cursor, ico.len());
}
