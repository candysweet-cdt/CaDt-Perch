//! Windows 系统剪贴板：只做纯文本读写，并负责把剪贴板快捷键接到 egui 事件上。
//!
//! 不开 eframe 的 `clipboard` 特性：它会经 egui-winit 拉入 arboard（连带 image 解码器），
//! 而栖木只需要文本，所以快捷键在 `main.rs` 的 `raw_input_hook` / `output_hook` 里用
//! clipboard-win 自己处理。

use eframe::egui::{Event, Key, Modifiers, OutputCommand};

/// 读取系统剪贴板文本；没有文本，或剪贴板正被其他进程占用时返回 None。
pub fn text() -> Option<String> {
    clipboard_win::get_clipboard_string().ok().map(normalize)
}

/// 写入系统剪贴板文本；剪贴板被占用是瞬时状态，失败时静默忽略。
pub fn set_text(text: &str) {
    let _ = clipboard_win::set_clipboard_string(text);
}

/// 剪贴板文本统一为 `\n` 换行，避免单行输入框里出现多余空白。
fn normalize(raw: String) -> String {
    raw.replace("\r\n", "\n")
}

/// 把剪贴板快捷键的按键事件改写成 egui 的剪贴板事件。
///
/// 窗口选项关闭了 `clipboard_shortcuts`（否则 egui-winit 会吞掉 Ctrl+C/V/X 却读不到系统剪贴板），
/// 组合键会以普通 `Event::Key` 到达；这里补上真正的系统剪贴板读写。
/// 改写后的 `Event::Copy/Cut/Paste` 由持有焦点的输入框自行处理，无焦点时不会产生副作用。
pub fn translate_shortcuts(events: &mut Vec<Event>) {
    translate_with(events, text);
}

fn translate_with(events: &mut Vec<Event>, read: impl Fn() -> Option<String>) {
    let mut injected = Vec::new();
    events.retain(|event| {
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return true;
        };
        match shortcut(*modifiers, *key) {
            Some(Shortcut::Cut) => injected.push(Event::Cut),
            Some(Shortcut::Copy) => injected.push(Event::Copy),
            Some(Shortcut::Paste) => {
                if let Some(text) = read() {
                    injected.push(Event::Paste(text));
                }
            }
            None => return true,
        }
        false
    });
    events.extend(injected);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shortcut {
    Cut,
    Copy,
    Paste,
}

/// 与 egui-winit 在 Windows 上认可的剪贴板组合键保持一致：
/// Ctrl+X/C/V、Shift+Delete、Ctrl+Insert、Shift+Insert，以及键盘上的专用剪贴板键。
fn shortcut(modifiers: Modifiers, key: Key) -> Option<Shortcut> {
    if key == Key::Cut
        || (modifiers.command_only() && key == Key::X)
        || (modifiers.shift && key == Key::Delete)
    {
        Some(Shortcut::Cut)
    } else if key == Key::Copy
        || (modifiers.command_only() && key == Key::C)
        || (modifiers.ctrl && key == Key::Insert)
    {
        Some(Shortcut::Copy)
    } else if key == Key::Paste
        || (modifiers.command_only() && key == Key::V)
        || (modifiers.shift && key == Key::Insert)
    {
        Some(Shortcut::Paste)
    } else {
        None
    }
}

/// 把 egui 的复制结果写进系统剪贴板，并从命令列表里移除。
///
/// 移除后 egui-winit 不会再收到 `CopyText`，也就不会写入它那个进程内兜底剪贴板。
pub fn flush_copies(commands: &mut Vec<OutputCommand>) {
    flush_with(commands, set_text);
}

fn flush_with(commands: &mut Vec<OutputCommand>, mut write: impl FnMut(&str)) {
    commands.retain(|command| {
        if let OutputCommand::CopyText(text) = command {
            write(text);
            false
        } else {
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// 与 egui-winit 上报的真实按键修饰一致：Windows 上按 Ctrl 时 ctrl 与 command 同时为真。
    fn ctrl() -> Modifiers {
        Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        }
    }

    #[test]
    fn ctrl_shortcuts_become_egui_clipboard_events() {
        let mut events = vec![
            key(Key::C, ctrl()),
            key(Key::X, ctrl()),
            key(Key::V, ctrl()),
        ];
        translate_with(&mut events, || Some("code=abc".into()));
        assert_eq!(
            events,
            vec![Event::Copy, Event::Cut, Event::Paste("code=abc".into())]
        );
    }

    #[test]
    fn paste_without_clipboard_text_is_dropped_not_injected() {
        let mut events = vec![key(Key::V, ctrl())];
        translate_with(&mut events, || None);
        assert!(events.is_empty());
    }

    #[test]
    fn non_clipboard_keys_and_modified_combinations_pass_through() {
        let mut events = vec![
            key(Key::V, Modifiers::NONE),
            key(Key::V, Modifiers::CTRL | Modifiers::SHIFT),
            Event::Text("v".into()),
        ];
        let before = events.clone();
        translate_with(&mut events, || Some("x".into()));
        assert_eq!(events, before);
    }

    #[test]
    fn insert_and_delete_variants_match_windows_conventions() {
        let mut events = vec![
            key(Key::Insert, ctrl()),
            key(Key::Insert, Modifiers::SHIFT),
            key(Key::Delete, Modifiers::SHIFT),
        ];
        translate_with(&mut events, || Some("t".into()));
        assert_eq!(
            events,
            vec![Event::Copy, Event::Paste("t".into()), Event::Cut]
        );
    }

    #[test]
    fn flush_writes_copied_text_and_keeps_other_commands() {
        let mut commands = vec![
            OutputCommand::CopyText("first".into()),
            OutputCommand::CopyImage(eframe::egui::ColorImage::default()),
            OutputCommand::CopyText("second".into()),
        ];
        let mut written = Vec::new();
        flush_with(&mut commands, |text| written.push(text.to_owned()));
        assert_eq!(written, ["first", "second"]);
        assert_eq!(commands.len(), 1);
        assert!(matches!(commands[0], OutputCommand::CopyImage(_)));
    }

    #[test]
    fn crlf_is_normalized() {
        assert_eq!(normalize("a\r\nb\r\n".into()), "a\nb\n");
    }
}
