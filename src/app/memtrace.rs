//! 临时内存诊断（排查内存缓慢增长用，定位完成后整体删除）。
//! 只有设置环境变量 `CADT_PERCH_MEMTRACE` 指向一个输出文件时才启用：每 15 秒追加一行 CSV，
//! 记录进程提交量/工作集/句柄数、egui 字形图集与 galley 缓存，以及应用状态表规模。
//! 只写计数与时间，不写任何账号、凭据或界面文本。

use std::{
    fs::OpenOptions,
    io::Write,
    mem::size_of,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

use windows_sys::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
    Threading::{GetCurrentProcess, GetProcessHandleCount},
};

const INTERVAL: Duration = Duration::from_secs(15);
const HEADER: &str = "time,private_mb,working_mb,handles,atlas_w,atlas_h,atlas_fill,galleys,accounts,statuses,status_requests,analysis_sessions,proxy_pool,egui_passes";

pub(crate) struct MemTrace {
    path: PathBuf,
    last: Option<Instant>,
    wrote_header: bool,
}

impl MemTrace {
    pub(crate) fn from_env() -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("CADT_PERCH_MEMTRACE")?);
        Some(Self {
            path,
            last: None,
            wrote_header: false,
        })
    }

    pub(crate) fn tick(&mut self, ctx: &egui::Context, app: &super::App) {
        if let Some(last) = self.last
            && last.elapsed() < INTERVAL
        {
            return;
        }
        self.last = Some(Instant::now());
        let (private, working) = memory();
        let handles = handle_count();
        let (atlas_w, atlas_h, fill, galleys) = ctx.fonts(|fonts| {
            let [w, h] = fonts.font_image_resolution();
            (
                w,
                h,
                fonts.font_atlas_fill_ratio(),
                fonts.num_galleys_in_cache(),
            )
        });
        let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };
        if !self.wrote_header {
            self.wrote_header = true;
            let _ = writeln!(file, "{HEADER}");
        }
        let time = crate::core::clock::local_hms(SystemTime::now()).unwrap_or_default();
        let _ = writeln!(
            file,
            "{time},{private},{working},{handles},{atlas_w},{atlas_h},{fill:.3},{galleys},{},{}",
            app.trace_counts(),
            ctx.cumulative_pass_nr()
        );
    }
}

/// 本进程的私有提交量（PrivateUsage）与工作集，单位 MB。
fn memory() -> (u64, u64) {
    let mut info = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: info 是本栈上按结构大小填写 cb 的计数器；只查询本进程。
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut info).cast(), info.cb) };
    if ok == 0 {
        return (0, 0);
    }
    (
        info.PrivateUsage as u64 / (1024 * 1024),
        info.WorkingSetSize as u64 / (1024 * 1024),
    )
}

fn handle_count() -> u32 {
    let mut count = 0u32;
    // SAFETY: 只查询本进程的句柄计数。
    unsafe {
        GetProcessHandleCount(GetCurrentProcess(), &raw mut count);
    }
    count
}
