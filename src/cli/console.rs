//! 命令行的控制台接管：文本输出与原始按键读取。
//! exe 是 GUI 子系统：从终端启动时先接入父控制台；输出被重定向到文件或管道时按 UTF-8 写入。

use std::{
    io::{self, Write},
    os::windows::io::FromRawHandle,
    ptr,
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::Console::{
        ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, CONSOLE_SCREEN_BUFFER_INFO, COORD,
        ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS, ENABLE_LINE_INPUT, ENABLE_WINDOW_INPUT,
        FillConsoleOutputCharacterW, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle,
        INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        SetConsoleCursorPosition, SetConsoleMode, WriteConsoleW,
    },
};

/// 进程内共用的标准输出；第一次使用时取得句柄（要在 `attach` 之后）。
static OUT: OnceLock<Out> = OnceLock::new();

pub(crate) fn out() -> &'static Out {
    OUT.get_or_init(Out::stdout)
}

/// 标准输出。句柄按整数保存，这样可以放进静态变量。
pub(crate) struct Out {
    handle: isize,
    /// 句柄指向控制台（用 WriteConsoleW）；否则是文件或管道（按 UTF-8 写入）。
    console: bool,
}

impl Out {
    pub(crate) fn stdout() -> Self {
        // SAFETY: 只查询本进程的标准输出句柄。
        let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        let mut mode = 0;
        // SAFETY: 句柄无效时 GetConsoleMode 返回 0，mode 不会被使用。
        let console = !handle.is_null()
            && handle != INVALID_HANDLE_VALUE
            && unsafe { GetConsoleMode(handle, &mut mode) } != 0;
        Self {
            handle: handle as isize,
            console,
        }
    }

    pub(crate) fn write(&self, text: &str) {
        let handle = self.handle as HANDLE;
        if handle.is_null() {
            return;
        }
        if self.console {
            let units: Vec<u16> = text.encode_utf16().collect();
            for chunk in units.chunks(8 * 1024) {
                let mut written = 0;
                // SAFETY: 缓冲区在调用期间存活，长度与 chunk 一致。
                unsafe {
                    WriteConsoleW(
                        handle,
                        chunk.as_ptr(),
                        chunk.len() as u32,
                        &mut written,
                        ptr::null(),
                    );
                }
            }
            return;
        }
        // 文件或管道：包成标准 File 按 UTF-8 写入。句柄属于进程，用 ManuallyDrop 避免关闭它。
        let mut file =
            std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle) });
        let _ = file.write_all(text.as_bytes());
    }
}

/// 接入父进程的控制台；没有父控制台（比如从资源管理器带参数启动）时新开一个，输出不至于丢失。
pub(crate) fn attach() {
    // SAFETY: 只请求接入父进程的控制台。
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
        // SAFETY: 为本进程分配一个新的控制台窗口。
        unsafe {
            AllocConsole();
        }
    }
}

/// 清屏：用空格填满缓冲区并把光标移回左上角；输出不是控制台时什么都不做。
pub(crate) fn clear(out: &Out) {
    if !out.console {
        return;
    }
    let handle = out.handle as HANDLE;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: info 是本函数栈上的可写结构。
    if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0 {
        return;
    }
    let cells = u32::try_from(i32::from(info.dwSize.X) * i32::from(info.dwSize.Y)).unwrap_or(0);
    let mut written = 0;
    // SAFETY: 句柄有效；cells 不超过缓冲区大小，written 指向本栈变量。
    unsafe {
        FillConsoleOutputCharacterW(
            handle,
            u16::from(b' '),
            cells,
            COORD { X: 0, Y: 0 },
            &mut written,
        );
        SetConsoleCursorPosition(handle, COORD { X: 0, Y: 0 });
    }
}

/// 终端界面认得的按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Quit,
    Other,
}

/// 原始按键输入；离开作用域时恢复原来的控制台模式。
pub(crate) struct In {
    handle: isize,
    previous: u32,
}

impl In {
    /// 切到原始按键模式：关闭行输入与回显。不是控制台（输入被重定向）时返回错误。
    pub(crate) fn raw() -> io::Result<Self> {
        // SAFETY: 只查询本进程的标准输入句柄。
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let mut mode = 0;
        // SAFETY: 句柄无效时返回 0，此时不继续。
        if handle.is_null() || unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
            return Err(io::Error::other("标准输入不是控制台"));
        }
        let next = (mode & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT))
            | ENABLE_EXTENDED_FLAGS
            | ENABLE_WINDOW_INPUT;
        // SAFETY: 句柄有效，next 由刚读到的模式推导。
        if unsafe { SetConsoleMode(handle, next) } == 0 {
            return Err(io::Error::other("无法切换控制台输入模式"));
        }
        Ok(Self {
            handle: handle as isize,
            previous: mode,
        })
    }

    /// 等待下一个按键；只认按下事件，忽略松开与窗口事件。
    pub(crate) fn key(&self) -> io::Result<Key> {
        let mut record = INPUT_RECORD::default();
        let mut read = 0;
        loop {
            // SAFETY: record 可写，传入的记录数 1 与缓冲区一致。
            if unsafe { ReadConsoleInputW(self.handle as HANDLE, &mut record, 1, &mut read) } == 0
                || read == 0
            {
                return Err(io::Error::other("无法读取按键"));
            }
            if record.EventType != KEY_EVENT as u16 {
                continue;
            }
            // SAFETY: EventType 已确认是 KeyEvent，把记录按值拷贝出联合体后再使用。
            let key = unsafe { record.Event.KeyEvent };
            if key.bKeyDown == 0 {
                continue;
            }
            // SAFETY: UnicodeChar 是 KEY_EVENT_RECORD_0 里宽字符的读法。
            let ch =
                char::from_u32(u32::from(unsafe { key.uChar.UnicodeChar })).unwrap_or_default();
            return Ok(match key.wVirtualKeyCode {
                0x26 => Key::Up,
                0x28 => Key::Down,
                0x0D => Key::Enter,
                0x1B => Key::Escape,
                _ if ch == 'q' || ch == 'Q' => Key::Quit,
                _ => Key::Other,
            });
        }
    }
}

impl Drop for In {
    fn drop(&mut self) {
        // SAFETY: 恢复进入时保存的输入模式。
        unsafe {
            SetConsoleMode(self.handle as HANDLE, self.previous);
        }
    }
}
