//! 命令行的控制台接管：文本输出与原始按键读取。
//! exe 是 GUI 子系统：从终端启动时先接入父控制台；输出被重定向到文件或管道时按 UTF-8 写入。
//! 结果走标准输出，提示与诊断走标准错误，重定向标准输出时拿到的只有结果。

use std::{
    io::{self, Write},
    os::windows::io::FromRawHandle,
    ptr,
    sync::{OnceLock, mpsc},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::Console::{
        ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, CONSOLE_SCREEN_BUFFER_INFO, COORD,
        ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS, ENABLE_LINE_INPUT, ENABLE_WINDOW_INPUT,
        FillConsoleOutputCharacterW, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle,
        INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, SMALL_RECT, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetConsoleCursorPosition, SetConsoleMode, SetConsoleWindowInfo,
        WriteConsoleW,
    },
};

/// 进程内共用的标准输出；第一次使用时取得句柄（要在 `attach` 之后）。
static OUT: OnceLock<Out> = OnceLock::new();
static ERR: OnceLock<Out> = OnceLock::new();

pub(crate) fn out() -> &'static Out {
    OUT.get_or_init(|| Out::for_std(STD_OUTPUT_HANDLE))
}

/// 提示、诊断与风险警告；不与结果混在一起。
pub(crate) fn err() -> &'static Out {
    ERR.get_or_init(|| Out::for_std(STD_ERROR_HANDLE))
}

/// 标准输出或标准错误。句柄按整数保存，这样可以放进静态变量。
pub(crate) struct Out {
    handle: isize,
    /// 句柄指向控制台（用 WriteConsoleW）；否则是文件或管道（按 UTF-8 写入）。
    console: bool,
}

impl Out {
    fn for_std(kind: u32) -> Self {
        // SAFETY: 只查询本进程的标准句柄。
        let handle = unsafe { GetStdHandle(kind) };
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

/// 屏幕缓冲与窗口的信息；输出不是控制台（被重定向）时为 None。
fn screen_info(out: &Out) -> Option<CONSOLE_SCREEN_BUFFER_INFO> {
    if !out.console {
        return None;
    }
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: info 是本函数栈上的可写结构。
    (unsafe { GetConsoleScreenBufferInfo(out.handle as HANDLE, &mut info) } != 0).then_some(info)
}

/// 控制台窗口当前可见的行数；输出不是控制台时为 None，由调用方按不限行数处理。
pub(crate) fn window_rows(out: &Out) -> Option<usize> {
    let window = screen_info(out)?.srWindow;
    usize::try_from(i32::from(window.Bottom) - i32::from(window.Top) + 1).ok()
}

/// 与当前视口同尺寸、锚在缓冲区左上角的窗口矩形：界面永远从第 0 行画起。
fn top_window(info: &CONSOLE_SCREEN_BUFFER_INFO) -> SMALL_RECT {
    SMALL_RECT {
        Left: 0,
        Top: 0,
        Right: info.srWindow.Right - info.srWindow.Left,
        Bottom: info.srWindow.Bottom - info.srWindow.Top,
    }
}

/// 清屏：用空格填满缓冲区、把光标移回左上角，并把窗口视口拉回最上面；
/// 输出不是控制台时什么都不做。
pub(crate) fn clear(out: &Out) {
    let Some(info) = screen_info(out) else {
        return;
    };
    let handle = out.handle as HANDLE;
    let cells = u32::try_from(i32::from(info.dwSize.X) * i32::from(info.dwSize.Y)).unwrap_or(0);
    let mut written = 0;
    // 界面每次都从第 0 行画起：用户用滚动条拖动过窗口后，不让它停在一片空白上。
    let window = top_window(&info);
    // SAFETY: 句柄有效；cells 不超过缓冲区大小，written 指向本栈变量，
    // window 的宽高取自当前窗口、左上角是缓冲区原点，不会越界。
    unsafe {
        FillConsoleOutputCharacterW(
            handle,
            u16::from(b' '),
            cells,
            COORD { X: 0, Y: 0 },
            &mut written,
        );
        SetConsoleCursorPosition(handle, COORD { X: 0, Y: 0 });
        SetConsoleWindowInfo(handle, 1, &window);
    }
}

/// 缓冲区宽度（字符格数）；输出不是控制台时为 None。
pub(crate) fn buffer_width(out: &Out) -> Option<u16> {
    u16::try_from(screen_info(out)?.dwSize.X).ok()
}

/// 窗口视口不在缓冲区左上角时拉回左上角，已在左上角时不动；
/// 输出不是控制台时什么都不做。
pub(crate) fn snap_to_top(out: &Out) {
    let Some(info) = screen_info(out) else {
        return;
    };
    if info.srWindow.Left == 0 && info.srWindow.Top == 0 {
        return;
    }
    // SAFETY: window 的宽高取自当前窗口、左上角是缓冲区原点，不会越界。
    unsafe {
        SetConsoleWindowInfo(out.handle as HANDLE, 1, &top_window(&info));
    }
}

/// 用空格填满缓冲区第 `row` 行，不动光标；行号超出缓冲区或输出不是控制台时忽略。
pub(crate) fn fill_row(out: &Out, row: u16) {
    let Some(info) = screen_info(out) else {
        return;
    };
    if i32::from(row) >= i32::from(info.dwSize.Y) {
        return;
    }
    let mut written = 0;
    // SAFETY: 坐标与长度都不超过缓冲区尺寸，written 指向本栈变量。
    unsafe {
        FillConsoleOutputCharacterW(
            out.handle as HANDLE,
            u16::from(b' '),
            u32::try_from(i32::from(info.dwSize.X)).unwrap_or(0),
            COORD {
                X: 0,
                Y: row as i16,
            },
            &mut written,
        );
    }
}

/// 把一行文本覆盖到缓冲区第 `row` 行：先填满空格（新内容比旧行短时不留残影），
/// 再把光标移到行首写 `text`，不写换行符。返回 false 表示写完光标没停在这一行——
/// 行太长折行、缓冲区滚动都会打破“一行一格”的假设，调用方要整屏重画。
pub(crate) fn write_row(out: &Out, row: u16, text: &str) -> bool {
    let Some(info) = screen_info(out) else {
        return false;
    };
    if i32::from(row) >= i32::from(info.dwSize.Y) {
        return false;
    }
    fill_row(out, row);
    // SAFETY: 行号已确认在缓冲区内。
    if unsafe {
        SetConsoleCursorPosition(
            out.handle as HANDLE,
            COORD {
                X: 0,
                Y: row as i16,
            },
        )
    } == 0
    {
        return false;
    }
    out.write(text);
    let Some(cursor) = screen_info(out) else {
        return false;
    };
    i32::from(cursor.dwCursorPosition.Y) == i32::from(row)
}

/// 终端界面认得的按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Quit,
    /// c：领取光标所在平台的可领账号。
    Claim,
    /// r：刷新账号与状态。
    Refresh,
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

    /// 在独立线程上持续读键并送入通道，调用方不必为了等按键而阻塞。
    /// 返回的句柄用于在退出前恢复控制台模式：读键线程通常还阻塞在读键上，等不到它自己收尾。
    pub(crate) fn read_async(self) -> (mpsc::Receiver<io::Result<Key>>, Restore) {
        let (sender, receiver) = mpsc::channel();
        let restore = Restore {
            handle: self.handle,
            previous: self.previous,
        };
        // 线程起不来时 `self` 随闭包一起释放，通道关闭，调用方按读键失败处理。
        let _ = std::thread::Builder::new()
            .name("perch-cli-keys".into())
            .spawn(move || {
                // 读不出来时上报一次就结束；进程退出会直接回收还阻塞在读键上的线程。
                while let Ok(key) = self.key()
                    && sender.send(Ok(key)).is_ok()
                {}
                let _ = sender.send(Err(io::Error::other("无法读取按键")));
            });
        (receiver, restore)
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
                _ if ch == 'c' || ch == 'C' => Key::Claim,
                _ if ch == 'r' || ch == 'R' => Key::Refresh,
                _ => Key::Other,
            });
        }
    }
}

/// 恢复控制台输入模式的凭据；不拥有句柄，可复制。
#[derive(Clone, Copy)]
pub(crate) struct Restore {
    handle: isize,
    previous: u32,
}

impl Restore {
    /// 恢复进入原始模式之前的输入模式；可重复调用。
    pub(crate) fn restore(&self) {
        // SAFETY: 句柄在 `In::raw` 里确认是有效的控制台输入句柄。
        unsafe {
            SetConsoleMode(self.handle as HANDLE, self.previous);
        }
    }
}

impl Drop for In {
    fn drop(&mut self) {
        Restore {
            handle: self.handle,
            previous: self.previous,
        }
        .restore();
    }
}
