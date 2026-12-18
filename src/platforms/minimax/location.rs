//! 手动位置只保存路径，不读取或复制登录态。选取不启动；CLI 和桌面端分别校验。
use super::{
    Locations, PlatformError,
    desktop::{self, Desktop},
    paths::{local_file, read_small},
    secret,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const LIMIT: u64 = 64 * 1024;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choices {
    desktop: Option<PathBuf>,
    cli: Option<PathBuf>,
}

fn invalid() -> PlatformError {
    PlatformError::Message("安装位置不可用，请重新选择或恢复自动检测。".into())
}
fn is_marker(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("mcode.cmd") || s.eq_ignore_ascii_case("mcode.ps1"))
}

impl Locations {
    fn preferences(&self) -> PathBuf {
        self.home.join(r".cadt-perch\minimax-locations.v1.bin")
    }

    fn choices(&self) -> Result<Choices, PlatformError> {
        let path = self.preferences();
        if !local_file(&path)? {
            return Ok(Choices::default());
        }
        let cipher = read_small(&path, LIMIT)?;
        let bytes = secret::unprotect(&cipher).map_err(|_| invalid())?;
        serde_json::from_slice(&bytes).map_err(|_| invalid())
    }

    fn save_choices(&self, choices: &Choices) -> Result<(), PlatformError> {
        let path = self.preferences();
        let body = serde_json::to_vec(choices).map_err(|_| invalid())?;
        let cipher = secret::protect(&body)?;
        if cipher.len() as u64 > LIMIT {
            return Err(invalid());
        }
        for p in [
            &path,
            &path.with_file_name("minimax-locations.v1.bin.1.bak"),
            &path.with_file_name("minimax-locations.v1.bin.2.bak"),
        ] {
            local_file(p)?;
        }
        secret::write_with_backup(&path, &cipher, 2)?;
        Ok(())
    }

    pub(super) fn restore_auto(&self) -> Result<(), PlatformError> {
        self.save_choices(&Choices::default())
    }
    pub(super) fn selected_root(&self) -> Result<PathBuf, PlatformError> {
        let Some(marker) = self.choices()?.cli else {
            return Ok(self.home.join(".minimax-code"));
        };
        if !is_marker(&marker) || !local_file(&marker)? {
            return Err(PlatformError::Message(
                "所选 CLI 已失效，请重新选择或恢复自动检测。".into(),
            ));
        }
        Ok(marker.parent().ok_or_else(invalid)?.to_owned())
    }

    pub(super) fn select(&self, path: &Path) -> Result<&'static str, PlatformError> {
        if !local_file(path)? {
            return Err(invalid());
        }
        let mut choices = self.choices()?;
        let notice = if is_marker(path) {
            let cli = self.detect_at(path.parent().ok_or_else(invalid)?)?;
            self.pins.verify(&cli.version, &cli.node, &cli.entry)?;
            choices.cli = Some(path.to_owned());
            "已保存 CLI 位置，未启动终端。"
        } else if path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(desktop::EXE))
        {
            Desktop::verify(path)?;
            choices.desktop = Some(path.to_owned());
            "已保存桌面版位置，未打开客户端。"
        } else {
            return Err(PlatformError::Message(
                "请选择 MiniMax Code.exe、mcode.cmd 或 mcode.ps1。".into(),
            ));
        };
        self.save_choices(&choices)?;
        Ok(notice)
    }
}

pub(crate) fn desktop_status() -> Result<Option<Desktop>, PlatformError> {
    let choices = Locations::local()?.choices()?;
    desktop::find(choices.desktop.as_deref())
}

pub(crate) fn choose(path: &Path) -> Result<&'static str, PlatformError> {
    Locations::local()?.select(path)
}

pub(crate) fn reset() -> Result<&'static str, PlatformError> {
    Locations::local()?.restore_auto()?;
    Ok("已恢复桌面版和 CLI 的自动检测。")
}
