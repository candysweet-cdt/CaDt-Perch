//! ZCode 领取验证码的独立 WebView2 辅助小窗口。
//! 主界面仍是 egui；本模块只在领取步骤打开独立窗口，注入阿里云验证码 SDK，
//! 通过 IPC 把一次性验证码参数交回 Rust 内存，随后关闭窗口并删除临时资料目录。
//! 不读取或传递账号凭据；WebView2 不可用时返回可降级的短句。

#[cfg(windows)]
mod platform {
    use crate::core::{model::CaptchaSpec, secret, wide_str};
    use raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    use serde_json::Value;
    use std::{
        fs,
        num::NonZeroIsize,
        ptr,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicIsize, Ordering},
        },
        thread,
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            HiDpi::GetDpiForSystem,
            WindowsAndMessaging::{
                CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GWLP_USERDATA, GetMessageW, GetSystemMetrics, IDC_ARROW, KillTimer, LoadCursorW,
                MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
                SW_SHOW, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
                SetWindowPos, ShowWindow, TranslateMessage, WINDOW_STYLE, WM_APP, WM_CLOSE,
                WM_DESTROY, WM_NCCREATE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
            },
        },
    };
    use wry::{
        NewWindowResponse, PermissionResponse, Rect, WebContext, WebViewBuilder,
        WebViewBuilderExtWindows,
    };

    const WINDOW_CLASS: &str = "CaDtPerchZCodeCaptcha";
    const WINDOW_TITLE: &str = "ZCode 领取验证";
    const ZCODE_ORIGIN: &str = "https://zcode.z.ai/cn";
    const CAPTCHA_SDK: &str =
        "https://o.alicdn.com/captcha-frontend/aliyunCaptcha/AliyunCaptcha.js";
    const WIDTH_DIP: f64 = 460.0;
    const HEIGHT_DIP: f64 = 640.0;
    const TIMER_SHOW: usize = 1;
    const TIMER_TIMEOUT: usize = 2;
    const SHOW_AFTER_MS: u32 = 3_500;
    const TIMEOUT_MS: u32 = 90_000;
    const WM_CAPTCHA_DONE: u32 = WM_APP + 0x51;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) enum Outcome {
        Success { param: String, region: String },
        Cancelled,
        Failed(String),
    }

    struct Control {
        hwnd: AtomicIsize,
        cancelled: AtomicBool,
    }

    pub(crate) struct Handle {
        control: Arc<Control>,
    }

    impl Handle {
        pub(crate) fn cancel(&self) {
            self.control.cancelled.store(true, Ordering::SeqCst);
            let hwnd = self.control.hwnd.load(Ordering::SeqCst);
            if hwnd != 0 {
                // SAFETY: hwnd 属于本进程辅助窗口线程；只投递关闭消息，不跨线程销毁窗口。
                unsafe {
                    PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                }
            }
        }
    }

    struct WindowShared {
        outcome: Mutex<Option<Outcome>>,
        region: String,
    }

    fn finish(shared: &WindowShared, outcome: Outcome) -> bool {
        let mut slot = shared
            .outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_some() {
            return false;
        }
        *slot = Some(outcome);
        true
    }

    /// 只有 zcode.z.ai 的 https 页面允许顶层导航；其余地址拒绝。
    pub(super) fn allowed_navigation(url: &str) -> bool {
        let rest = match url.strip_prefix("https://") {
            Some(rest) => rest,
            None => return false,
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        host.eq_ignore_ascii_case("zcode.z.ai")
    }

    fn valid_spec(spec: &CaptchaSpec) -> bool {
        let safe = |text: &str| {
            !text.is_empty()
                && text.len() <= 64
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        };
        spec.enabled
            && safe(&spec.region)
            && safe(&spec.scene_id)
            && (spec.prefix.is_empty() || safe(&spec.prefix))
    }

    /// 解析页面 IPC 消息。只接受短小的成功参数或已知错误码，不把任意文本带进界面。
    pub(super) fn parse_ipc_message(body: &str, region: &str) -> Option<Outcome> {
        let value: Value = serde_json::from_str(body).ok()?;
        let ok = value.get("ok").and_then(Value::as_bool)?;
        if ok {
            let param = value
                .get("param")
                .and_then(Value::as_str)?
                .trim()
                .to_string();
            if param.is_empty() || param.len() > 32 * 1024 {
                return None;
            }
            let returned_region = value
                .get("region")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .unwrap_or(region);
            return Some(Outcome::Success {
                param,
                region: returned_region.to_string(),
            });
        }
        let reason = match value.get("error").and_then(Value::as_str).unwrap_or("") {
            "sdk_load" => "验证码组件加载失败",
            "sdk_error" => "验证码组件初始化失败",
            "captcha_failed" => "验证码未通过",
            _ => "验证码窗口出错",
        };
        Some(Outcome::Failed(format!(
            "{reason}，请在 ZCode 客户端领取。"
        )))
    }

    fn init_script(spec: &CaptchaSpec) -> String {
        let config = serde_json::json!({
            "region": spec.region,
            "prefix": spec.prefix,
            "sceneId": spec.scene_id,
        });
        format!(
            r##"(function() {{
  const CFG = {config};
  const SDK = {sdk};
  if (location.hostname !== "zcode.z.ai") return;
  let started = false;
  let finished = false;
  function post(value) {{
    try {{ window.ipc.postMessage(JSON.stringify(value)); }} catch (_) {{}}
  }}
  function fail(code) {{
    if (finished) return;
    finished = true;
    post({{ ok: false, error: code }});
  }}
  function start() {{
    if (started || finished || location.hostname !== "zcode.z.ai" || !document.body) return;
    started = true;
    const s = document.createElement("script");
    s.src = SDK;
    s.onerror = () => fail("sdk_load");
    const holder = document.createElement("div");
    holder.id = "cadt-captcha-holder";
    const btn = document.createElement("button");
    btn.id = "cadt-captcha-btn";
    btn.type = "button";
    btn.style.display = "none";
    (document.head || document.documentElement).appendChild(s);
    document.body.appendChild(holder);
    document.body.appendChild(btn);
    s.onload = () => {{
      if (finished) return;
      try {{
        if (typeof window.initAliyunCaptcha !== "function") throw new Error("missing");
        window.AliyunCaptchaConfig = {{ region: CFG.region, prefix: CFG.prefix }};
        window.initAliyunCaptcha({{
          SceneId: CFG.sceneId,
          prefix: CFG.prefix,
          mode: "popup",
          region: CFG.region,
          language: "zh-CN",
          showErrorTip: false,
          element: "#cadt-captcha-holder",
          button: "#cadt-captcha-btn",
          getInstance: function(instance) {{ window.__cadtCaptcha = instance; }},
          captchaVerifyCallback: async function(param) {{
            const text = typeof param === "string" ? param : JSON.stringify(param || "");
            if (!text) {{ fail("captcha_failed"); return {{ captchaResult: false, bizResult: false }}; }}
            if (!finished) {{ finished = true; post({{ ok: true, param: text, region: CFG.region }}); }}
            return {{ captchaResult: true, bizResult: true }};
          }},
          onBizResultCallback: function() {{}}
        }});
        setTimeout(function() {{
          try {{ btn.click(); }} catch (_) {{}}
        }}, 1800);
        setTimeout(function() {{
          if (!finished) fail("captcha_failed");
        }}, 80000);
      }} catch (_) {{
        fail("sdk_error");
      }}
    }};
  }}
  if (document.readyState === "loading") {{
    document.addEventListener("DOMContentLoaded", start, {{ once: true }});
  }} else {{
    start();
  }}
  let attempts = 0;
  let poll = setInterval(function() {{
    if (finished) {{ clearInterval(poll); return; }}
    attempts += 1;
    if (attempts > 80) {{ clearInterval(poll); fail("sdk_load"); return; }}
    if (location.hostname !== "zcode.z.ai") return;
    if (document.body) {{ clearInterval(poll); start(); return; }}
  }}, 250);
}})();"##,
            config = config,
            sdk = serde_json::to_string(CAPTCHA_SDK).unwrap_or_else(|_| "\"\"".into()),
        )
    }

    fn wide(text: &str) -> Vec<u16> {
        wide_str(text).unwrap_or_default()
    }

    struct HostWindow {
        hwnd: isize,
    }

    impl HasWindowHandle for HostWindow {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let hwnd = NonZeroIsize::new(self.hwnd).ok_or(HandleError::Unavailable)?;
            let handle = Win32WindowHandle::new(hwnd);
            // SAFETY: 窗口句柄由当前线程创建并在窗口销毁前保持有效。
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
        }
    }

    // SAFETY: 取回 GWLP_USERDATA 中由本线程窗口创建时写入的 `WindowShared` 指针；
    // Arc 由 work_loop 持有直到消息循环退出，窗口销毁前不会失效。
    unsafe fn window_state(hwnd: HWND) -> Option<&'static WindowShared> {
        let raw = unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
        } as *const WindowShared;
        if raw.is_null() {
            None
        } else {
            Some(unsafe { &*raw })
        }
    }

    fn show_window(hwnd: HWND) {
        let (screen_w, screen_h) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let width = (WIDTH_DIP * dpi as f64 / 96.0) as i32;
        let height = (HEIGHT_DIP * dpi as f64 / 96.0) as i32;
        let x = ((screen_w - width) / 2).max(0);
        let y = ((screen_h - height) / 2).max(0);
        // SAFETY: hwnd 属于本线程辅助窗口，SetWindowPos 只调整本进程窗口位置。
        unsafe {
            SetWindowPos(hwnd, ptr::null_mut(), x, y, width, height, SWP_SHOWWINDOW);
            SetForegroundWindow(hwnd);
            ShowWindow(hwnd, SW_SHOW);
            KillTimer(hwnd, TIMER_SHOW);
        }
    }

    unsafe extern "system" fn captcha_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TIMER => {
                if let Some(shared) = unsafe { window_state(hwnd) } {
                    if wparam == TIMER_SHOW {
                        show_window(hwnd);
                    } else if wparam == TIMER_TIMEOUT {
                        let _ = finish(
                            shared,
                            Outcome::Failed("验证码操作超时，请重新领取。".into()),
                        );
                        unsafe {
                            DestroyWindow(hwnd);
                        }
                    }
                }
                0
            }
            WM_CAPTCHA_DONE => {
                // SAFETY: 消息只发给本线程创建的辅助窗口。
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_CLOSE => {
                if let Some(shared) = unsafe { window_state(hwnd) } {
                    let _ = finish(shared, Outcome::Cancelled);
                }
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                0
            }
            WM_NCCREATE => {
                let create = lparam as *const CREATESTRUCTW;
                if !create.is_null() {
                    let shared = unsafe { (*create).lpCreateParams } as *const WindowShared;
                    if !shared.is_null() {
                        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, shared as isize) };
                    }
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn clearer_failed() -> Outcome {
        Outcome::Failed("无法启动验证码窗口（WebView2 不可用），请在 ZCode 客户端领取。".into())
    }

    fn run(spec: CaptchaSpec, control: Arc<Control>) -> Outcome {
        if !valid_spec(&spec) {
            return Outcome::Failed("验证码配置无效，请在 ZCode 客户端领取。".into());
        }
        let temp = std::env::temp_dir().join(format!(
            "cadt-perch-zcode-captcha-{}",
            secret::random_hex(8).unwrap_or_default()
        ));
        let _ = fs::create_dir_all(&temp);
        // SAFETY: 该线程独占 COM 单元，结束时成对 Uninitialize。
        unsafe {
            let _ = CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED as u32);
        }
        let outcome = run_window(spec, &control, &temp);
        // 先释放 webview/context 后清理临时资料目录。
        let _ = fs::remove_dir_all(&temp);
        // SAFETY: 与上面的 CoInitializeEx 成对。
        unsafe {
            CoUninitialize();
        }
        control.hwnd.store(0, Ordering::SeqCst);
        outcome
    }

    fn run_window(spec: CaptchaSpec, control: &Arc<Control>, temp: &std::path::Path) -> Outcome {
        // SAFETY: 以下窗口创建、消息循环与销毁只在本线程内操作本线程创建的窗口。
        unsafe {
            let hinst = GetModuleHandleW(ptr::null());
            if hinst.is_null() {
                return clearer_failed();
            }
            let class_name = wide(WINDOW_CLASS);
            let title = wide(WINDOW_TITLE);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(captcha_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: ptr::null_mut(),
                hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            RegisterClassExW(&wc);
            let dpi = GetDpiForSystem().max(96);
            let width = (WIDTH_DIP * dpi as f64 / 96.0) as i32;
            let height = (HEIGHT_DIP * dpi as f64 / 96.0) as i32;
            let shared = Arc::new(WindowShared {
                outcome: Mutex::new(None),
                region: spec.region.clone(),
            });
            let shared_ptr = Arc::as_ptr(&shared);
            // 创建在屏幕外；无痕验证失败或需要滑块时由定时器移到屏幕中央。
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name.as_ptr(),
                title.as_ptr(),
                (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE) as WINDOW_STYLE,
                -32000,
                -32000,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                shared_ptr as *const core::ffi::c_void,
            );
            if hwnd.is_null() {
                return clearer_failed();
            }
            control.hwnd.store(hwnd as isize, Ordering::SeqCst);
            if control.cancelled.load(Ordering::SeqCst) {
                let _ = finish(&shared, Outcome::Cancelled);
                DestroyWindow(hwnd);
                return Outcome::Cancelled;
            }
            SetTimer(hwnd, TIMER_SHOW, SHOW_AFTER_MS, None);
            SetTimer(hwnd, TIMER_TIMEOUT, TIMEOUT_MS, None);

            let mut context = WebContext::new(Some(temp.to_path_buf()));
            let control_for_ipc = Arc::clone(control);
            let shared_for_ipc = Arc::clone(&shared);
            let host = HostWindow {
                hwnd: hwnd as isize,
            };
            let builder = WebViewBuilder::new_with_web_context(&mut context)
                .with_url(ZCODE_ORIGIN)
                .with_initialization_script(init_script(&spec))
                .with_bounds(Rect {
                    position: wry::dpi::LogicalPosition::new(0.0, 0.0).into(),
                    size: wry::dpi::LogicalSize::new(WIDTH_DIP, HEIGHT_DIP).into(),
                })
                .with_devtools(false)
                .with_browser_accelerator_keys(false)
                .with_default_context_menus(false)
                .with_clipboard(false)
                .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_permission_handler(|_| PermissionResponse::Deny)
                .with_navigation_handler(|url| allowed_navigation(&url))
                .with_ipc_handler(move |request| {
                    let body = request.body();
                    if let Some(outcome) = parse_ipc_message(body, &shared_for_ipc.region)
                        && finish(&shared_for_ipc, outcome)
                    {
                        let target = control_for_ipc.hwnd.load(Ordering::SeqCst);
                        if target != 0 {
                            PostMessageW(target as HWND, WM_CAPTCHA_DONE, 0, 0);
                        }
                    }
                });
            let webview = match builder.build_as_child(&host) {
                Ok(webview) => webview,
                Err(_) => {
                    let _ = finish(&shared, clearer_failed());
                    KillTimer(hwnd, TIMER_SHOW);
                    KillTimer(hwnd, TIMER_TIMEOUT);
                    DestroyWindow(hwnd);
                    return clearer_failed();
                }
            };

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            drop(webview);
            drop(context);
            KillTimer(hwnd, TIMER_SHOW);
            KillTimer(hwnd, TIMER_TIMEOUT);
            shared
                .outcome
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
                .unwrap_or(Outcome::Cancelled)
        }
    }

    /// 打开辅助窗口并在完成后回调一次；回调在工作线程中执行，只传值不触碰窗口。
    pub(crate) fn start(
        spec: CaptchaSpec,
        on_done: impl FnOnce(Outcome) + Send + 'static,
    ) -> Result<Handle, String> {
        let control = Arc::new(Control {
            hwnd: AtomicIsize::new(0),
            cancelled: AtomicBool::new(false),
        });
        let thread_control = Arc::clone(&control);
        thread::Builder::new()
            .name("perch-zcode-captcha".into())
            .spawn(move || {
                let outcome = run(spec, thread_control);
                on_done(outcome);
            })
            .map_err(|_| "无法启动验证码辅助窗口。".to_string())?;
        Ok(Handle { control })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn spec() -> CaptchaSpec {
            CaptchaSpec {
                enabled: true,
                region: "cn".into(),
                prefix: "no8xfe".into(),
                scene_id: "11xygtvd".into(),
            }
        }

        #[test]
        fn navigation_allows_only_zcode_https() {
            assert!(allowed_navigation("https://zcode.z.ai/cn"));
            assert!(allowed_navigation("https://zcode.z.ai/api/x?q=1"));
            assert!(!allowed_navigation("https://zcode.z.ai.evil.test/"));
            assert!(!allowed_navigation("http://zcode.z.ai/cn"));
            assert!(!allowed_navigation("https://evil.test/"));
        }

        #[test]
        fn ipc_parser_accepts_success_and_sanitizes_errors() {
            assert_eq!(
                parse_ipc_message(r#"{"ok":true,"param":"abc123"}"#, "cn"),
                Some(Outcome::Success {
                    param: "abc123".into(),
                    region: "cn".into()
                })
            );
            assert_eq!(
                parse_ipc_message(r#"{"ok":false,"error":"sdk_load","detail":"x"}"#, "cn"),
                Some(Outcome::Failed(
                    "验证码组件加载失败，请在 ZCode 客户端领取。".into()
                ))
            );
            assert_eq!(
                parse_ipc_message(r#"{"ok":false,"error":"other"}"#, "cn"),
                Some(Outcome::Failed(
                    "验证码窗口出错，请在 ZCode 客户端领取。".into()
                ))
            );
            assert!(parse_ipc_message("not json", "cn").is_none());
            assert!(parse_ipc_message(r#"{"ok":true,"param":""}"#, "cn").is_none());
        }

        #[test]
        fn script_uses_config_and_only_posts_result() {
            let script = init_script(&spec());
            assert!(script.contains("zcode.z.ai"));
            assert!(script.contains("11xygtvd"));
            assert!(script.contains("captchaVerifyCallback"));
            assert!(script.contains("window.ipc.postMessage"));
            assert!(valid_spec(&spec()));
            let mut bad = spec();
            bad.scene_id = "x\");alert(1);//".into();
            assert!(!valid_spec(&bad));
        }

        #[test]
        #[ignore = "需要本机 WebView2 Runtime；离屏打开辅助窗口后取消，不接触账号或验证码"]
        fn real_webview2_window_starts_and_cancels() {
            let (tx, rx) = std::sync::mpsc::channel();
            let handle = start(spec(), move |outcome| {
                let _ = tx.send(outcome);
            })
            .expect("spawn captcha thread");
            std::thread::sleep(std::time::Duration::from_millis(900));
            handle.cancel();
            let outcome = rx
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("captcha window should close after cancel");
            assert!(
                matches!(outcome, Outcome::Cancelled | Outcome::Failed(_)),
                "unexpected outcome: {outcome:?}"
            );
        }
    }
}

#[cfg(windows)]
pub(crate) use platform::{Handle, Outcome, start};
