//! Windows SDK / MinGW 编译图标资源；构建只读 ICO，产物写入 OUT_DIR。
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

fn sdk_rc() -> OsString {
    if let Some(rc) = env::var_os("RC") {
        return rc;
    }
    // 资源编译器是宿主机工具，并非目标平台上的程序。
    let host = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    let exe = |dir: &Path| dir.join(host).join("rc.exe");
    if let Some(dir) = env::var_os("WindowsSdkVerBinPath") {
        let rc = exe(Path::new(&dir));
        if rc.is_file() {
            return rc.into_os_string();
        }
    }
    if let Some(base) = env::var_os("ProgramFiles(x86)") {
        let bin = Path::new(&base).join("Windows Kits/10/bin");
        if let Ok(entries) = bin.read_dir()
            && let Some(rc) = entries
                .flatten()
                .map(|e| exe(&e.path()))
                .filter(|path| path.is_file())
                .max()
        {
            return rc.into_os_string();
        }
    }
    "rc.exe".into()
}

fn main() {
    for input in ["assets/perch.rc", "assets/perch.ico"] {
        println!("cargo:rerun-if-changed={input}");
    }
    for key in ["RC", "WINDRES", "WindowsSdkVerBinPath"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("missing Cargo OUT_DIR"));
    let (file, result) = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let file = out.join("perch.res");
        let result = Command::new(sdk_rc())
            .args(["/nologo", "/fo"])
            .arg(&file)
            .arg("assets/perch.rc")
            .status();
        (file, result)
    } else {
        let file = out.join("perch.o");
        let result = Command::new(env::var_os("WINDRES").unwrap_or_else(|| "windres".into()))
            .args(["-i", "assets/perch.rc", "-O", "coff", "-o"])
            .arg(&file)
            .status();
        (file, result)
    };
    assert!(
        result
            .expect("请安装 Windows SDK 的 rc.exe 或 MinGW windres，也可设置 RC / WINDRES")
            .success(),
        "图标编译失败，请检查 assets/perch.ico 与本机资源编译器"
    );
    println!("cargo:rustc-link-arg={}", file.display());
}
