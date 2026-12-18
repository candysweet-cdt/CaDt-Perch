//! Windows 原生文件选择框冒烟。只向测试自建的对话框返回命令，不枚举其他窗口。
use super::minimax::native_picker;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
};

// Explorer 对话框有时会在 CDN_INITDONE 返回后才填好名称。
thread_local! {
    static NAME: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) unsafe extern "system" fn answer(
    window: HWND,
    message: u32,
    timer: usize,
    data: isize,
) -> usize {
    const OPEN: usize = 0xC501;
    const CANCEL: usize = 0xC502;
    if message == WM_TIMER && matches!(timer, OPEN | CANCEL) {
        // SAFETY: 定时器仅属于本测试创建的子对话框，关闭时随窗口销毁。
        unsafe {
            KillTimer(window, timer);
            let dlg = GetParent(window);
            if timer == OPEN {
                NAME.with(|name| {
                    const EDIT1: usize = 0x0480;
                    SendMessageW(
                        dlg,
                        CDM_SETCONTROLTEXT,
                        EDIT1,
                        name.borrow().as_ptr() as isize,
                    );
                });
                SendMessageW(GetDlgItem(dlg, IDOK), BM_CLICK, 0, 0);
            } else {
                PostMessageW(dlg, WM_COMMAND, IDCANCEL as usize, 0);
            }
        }
    }
    if message == WM_NOTIFY && data != 0 {
        // SAFETY: 仅本测试注册的 Explorer 型打开文件回调；CDN_INITDONE 自带 OFNOTIFYW。
        unsafe {
            let header = data as *const windows_sys::Win32::UI::Controls::NMHDR;
            if (*header).code != CDN_INITDONE {
                return 0;
            }
            let event = &*(data as *const OFNOTIFYW);
            if !event.lpOFN.is_null() {
                if (*event.lpOFN).lCustData == 1 {
                    SetTimer(window, OPEN, 550, None);
                    SetTimer(window, CANCEL, 3500, None);
                } else {
                    SetTimer(window, CANCEL, 100, None);
                }
            }
        }
    }
    0
}

#[test]
#[ignore = "Windows 本机选择框：仅合成临时文件，取消和选择均不打开程序"]
fn native_minimax_picker_accept_and_cancel() {
    let base = std::env::temp_dir().join(format!(
        "Perch 测试 {}",
        crate::core::secret::random_hex(8).unwrap()
    ));
    std::fs::create_dir(&base).unwrap();
    let file = base.join("mcode.cmd");
    std::fs::write(&file, b"fixture; never executed").unwrap();
    let before = std::env::current_dir().unwrap();
    NAME.with(|name| *name.borrow_mut() = file.as_os_str().encode_wide().chain([0]).collect());
    for accept in [false, true] {
        let result = native_picker(
            super::minimax::PickKind::Either,
            file.as_os_str().encode_wide().collect(),
            Some(accept),
        );
        assert_eq!(result.unwrap().as_ref(), accept.then_some(&file));
        assert_eq!(before, std::env::current_dir().unwrap());
    }
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(base).unwrap();
}

#[test]
fn choose_one_product_cannot_redirect_to_the_other() {
    use super::minimax::PickKind;
    use std::path::Path;
    for (name, desktop, cli) in [
        ("MiniMax Code.exe", true, false),
        ("MCODE.CMD", false, true),
        ("mcode.ps1", false, true),
        ("uninstall.exe", false, false),
        ("mcode.cmd.exe", false, false),
    ] {
        let p = Path::new(name);
        assert_eq!(PickKind::Desktop.accepts(p), desktop);
        assert_eq!(PickKind::Cli.accepts(p), cli);
        assert_eq!(PickKind::Either.accepts(p), desktop || cli);
    }
}
