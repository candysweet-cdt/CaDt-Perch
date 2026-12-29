//! Codex 自动预热调度：主线程每帧 tick，一次只预热一个桌面账号；
//! 是否真正发送请求由平台层 `warmup` 的额度窗口规则决定（窗口已活跃或周额度用尽时跳过）。

use super::{
    App, AppEvent, exclusive_account,
    scheduler::{TaskRow, TaskSource},
};
use crate::{
    core::{
        clock,
        model::{CreditsState, Edition, PlatformId, PlatformKind},
        platform::{PlatformError, RetryReason},
        schedule::{JitterPolicy, RetryPolicy, TriggerRule, platform_display_name},
        settings,
    },
    platforms::codex,
};
use std::time::{Duration, Instant, SystemTime};

pub(super) const CODEX: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);
/// 列表中的内置预热任务 ID：只用于渲染与事件归属，不写入 schedules.json。
const CODEX_TASK_ID: &str = "codex-auto-warmup";
/// 常规退避的最小重试间隔：避免短间隔设置下频繁打官方接口。
const FAILURE_COOLDOWN: Duration = Duration::from_secs(600);
/// 连续失败后的退避上限（用户设置的间隔本身更长时以间隔为准）。
const FAILURE_BACKOFF_MAX: Duration = Duration::from_secs(6 * 3600);
/// 后台预热任务的最长等待：要覆盖“排在别的 Codex 写操作/手动预热之后 + 自身请求超时”的最坏串行耗时
/// （预热含完成后的额度回查约 190 秒，两次加上少量命令），超过它仍未收到回执才视为回执丢失。
const INFLIGHT_TIMEOUT: Duration = Duration::from_secs(600);
/// 账号列表自动兜底加载失败后的重试间隔：避免列表持续读失败时每帧重复派发刷新命令。
const ACCOUNTS_RETRY: Duration = Duration::from_secs(60);
/// 5 小时窗口重置后稍等片刻再检查：避免刚好在重置那一秒读取到旧窗口。
const RESET_GRACE: Duration = Duration::from_secs(15);
const FIVE_HOUR_WINDOW_SECS: u64 = codex::FIVE_HOUR_WINDOW_SECS;

/// 正在后台执行的自动预热：记录账号与开始时刻，供看门狗判断回执是否丢失。
pub(super) struct Inflight {
    account_id: String,
    since: Instant,
}

impl Inflight {
    pub(super) fn for_account(&self, id: &str) -> bool {
        self.account_id == id
    }
    fn matches(&self, id: &str, since: Instant) -> bool {
        self.account_id == id && self.since == since
    }
}

/// 失败后的下次重试延迟：从 `max(间隔, 10 分钟)` 起按连续失败次数翻倍，封顶 6 小时。
fn failure_delay(interval: Duration, failures: u32) -> Duration {
    let base = interval.max(FAILURE_COOLDOWN);
    let factor = 1u32 << failures.saturating_sub(1).min(6);
    base.saturating_mul(factor)
        .min(interval.max(FAILURE_BACKOFF_MAX))
}

const QUICK_RETRY_MINUTES: [u64; 3] = [1, 3, 5];

/// 每个账号独立计数，网络与窗口未确认交替发生也不能无限刷新快速重试次数。
#[derive(Default)]
pub(super) struct RetryState {
    quick: usize,
    backoff: u32,
    offline_since: Option<SystemTime>,
}

impl RetryState {
    fn schedule(&mut self, error: &PlatformError, interval: Duration, now: SystemTime) -> Duration {
        self.offline_since =
            matches!(error, PlatformError::Retry(RetryReason::Network, _)).then_some(now);
        if matches!(error, PlatformError::Retry(..))
            && self.backoff == 0
            && let Some(minutes) = QUICK_RETRY_MINUTES.get(self.quick)
        {
            self.quick += 1;
            return Duration::from_secs(minutes * 60);
        }
        // 快速重试耗尽后，普通额度刷新不能再绕开退避。
        self.offline_since = None;
        self.backoff = self.backoff.saturating_add(1).min(8);
        failure_delay(interval, self.backoff)
    }

    // 只采信故障发生后取得的新额度读数；不重置次数，避免偶发断网反复触发首轮重试。
    pub(super) fn recovered(&mut self, observed: SystemTime) -> bool {
        if self.offline_since.is_some_and(|since| observed > since) {
            self.offline_since = None;
            return true;
        }
        false
    }
}

// 恢复休眠或主循环长时间停顿后重新核对窗口，不依赖页面刷新。
fn resumed(previous: Option<SystemTime>, now: SystemTime) -> bool {
    previous
        .and_then(|last| now.duration_since(last).ok())
        .is_some_and(|gap| gap >= Duration::from_secs(300))
}

/// 账号是否参与自动预热：未配置过（`None`）时全部参与；显式列表里一个都没勾时不预热任何账号。
fn warmup_account_selected(selected: Option<&[String]>, account_id: &str) -> bool {
    selected.is_none_or(|ids| ids.iter().any(|id| id == account_id))
}

/// 选出一个到期的预热账号：跳过需重新登录与已冻结的账号，冻结不影响排期顺序之外的其他账号。
fn due_warmup_account(
    state: &crate::app::types::PlatformState,
    selected: Option<&[String]>,
    needs_login: &std::collections::BTreeSet<String>,
    is_frozen: impl Fn(&str) -> bool,
    next: &std::collections::BTreeMap<String, Instant>,
    now: Instant,
) -> Option<String> {
    state
        .accounts
        .iter()
        .find(|account| {
            account.id.starts_with("cxa-")
                && warmup_account_selected(selected, &account.id)
                && !needs_login.contains(&account.id)
                && !is_frozen(&account.id)
                && next.get(&account.id).is_none_or(|at| now >= *at)
        })
        .map(|account| account.id.clone())
}

/// 5 小时窗口仍在使用中（已锚定重置时刻、剩余 < 100%，或由最近一次成功预热开启）且尚未重置时，
/// 返回距重置还要等多久。空闲窗口（每次查询都变成「此刻 + 5 小时」的 100% 读数）与已到重置时间
/// 的旧读数不算，避免把排期错误地提前。
fn active_five_hour_reset(
    credits: &CreditsState,
    anchor: Option<codex::WarmupAnchor>,
    now: SystemTime,
) -> Option<Duration> {
    let CreditsState::Usage(usage) = credits else {
        return None;
    };
    // 与平台层同一口径：取最接近 5 小时的窗口（允许少量取整误差），且只在误差内才算。
    let window = usage
        .windows
        .iter()
        .filter(|window| {
            window
                .seconds
                .is_some_and(|seconds| codex::window_near(seconds, FIVE_HOUR_WINDOW_SECS))
        })
        .min_by_key(|window| window.seconds.unwrap_or(0).abs_diff(FIVE_HOUR_WINDOW_SECS))?;
    let resets_at = window.resets_at?;
    let remaining = resets_at.duration_since(now).ok()?;
    if remaining.is_zero() {
        return None;
    }
    // 5 小时窗口距重置不可能超过窗口本身（加一点时钟偏差）；更远的读数视为异常，不参与提前排期。
    if remaining > Duration::from_secs(FIVE_HOUR_WINDOW_SECS + 300) {
        return None;
    }
    // 预热请求很短，用量可以低到 0%（剩余仍是 100%），但 reset_at 已锚定在预热时刻；
    // 只看剩余百分比会把这种正在计时的窗口误判成空闲窗口，排期就会停在固定间隔上。
    let in_use = window.remaining_percent? < 100.0;
    if !in_use && !anchor.is_some_and(|anchor| anchor.matches_reset(resets_at)) {
        return None;
    }
    Some(remaining)
}

/// 把排期提前到「5 小时窗口重置 + 缓冲」：窗口一重置，自动预热就能在后台自行恢复，
/// 不用等下一个固定的 30 分钟间隔，也不用手动刷新。
/// 时间加法用 checked_add：异常读数不会让界面线程 panic。
fn earlier_wake(now: Instant, remaining: Duration, scheduled: Instant) -> Instant {
    match now
        .checked_add(remaining)
        .and_then(|at| at.checked_add(RESET_GRACE))
    {
        Some(at) => at.min(scheduled),
        None => scheduled,
    }
}

fn clock_text(minute_of_day: u32) -> String {
    format!("{:02}:{:02}", (minute_of_day / 60) % 24, minute_of_day % 60)
}

fn interval_text(minutes: u64) -> String {
    if minutes >= 60 && minutes.is_multiple_of(60) {
        format!("{} 小时", minutes / 60)
    } else {
        format!("{minutes} 分钟")
    }
}

/// 预热规则摘要：限定时段时写起止时间（含跨午夜），否则写全天。
fn rule_summary(interval_minutes: u64, schedule: bool, start: u32, end: u32) -> String {
    let interval = interval_text(interval_minutes);
    if schedule && start != end {
        format!(
            "每天 {}–{} · 每 {interval}",
            clock_text(start),
            clock_text(end)
        )
    } else {
        format!("全天 · 每 {interval}")
    }
}

fn duration_text(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 3600 {
        format!("{} 小时 {} 分", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{} 分 {} 秒", secs / 60, secs % 60)
    } else {
        format!("{secs} 秒")
    }
}

/// 预热行「下次」文案：按启停、限定时段、账号状态与最早一轮的剩余时间生成。
#[allow(clippy::too_many_arguments)]
fn next_run_summary(
    enabled: bool,
    inflight: bool,
    accounts_loading: bool,
    accounts_total: usize,
    participants: usize,
    outside_window: Option<u32>,
    next_in: Option<Duration>,
) -> String {
    if !enabled {
        return "已停用".into();
    }
    if inflight {
        return "正在预热…".into();
    }
    if accounts_loading {
        return "等待账号列表".into();
    }
    if accounts_total == 0 {
        return "还没有 Codex 桌面账号".into();
    }
    if participants == 0 {
        return "未选择参与账号".into();
    }
    if let Some(start) = outside_window {
        return format!("下次 {} 进入时段", clock_text(start));
    }
    match next_in {
        Some(duration) if duration.as_secs() > 0 => {
            format!("下次 {}后", duration_text(duration))
        }
        _ => "下次 即将开始".into(),
    }
}

impl App {
    /// 「自动领取」列表里的 Codex 自动预热行：把设置里的预热参数折算成与普通定时任务
    /// 同形的只读视图；启停仍写回设置，任务本身由 `codex_warmup` 的帧 tick 执行。
    pub(crate) fn codex_warmup_task_row(&self) -> TaskRow {
        let enabled = self.settings.codex_auto_warmup;
        let interval_minutes = self
            .settings
            .codex_auto_warmup_interval_minutes
            .clamp(5, 1440);
        let (start, end) = self.settings.warmup_window();
        let schedule = self.settings.codex_auto_warmup_schedule;
        let selected = self.settings.codex_auto_warmup_accounts.as_deref();
        let frozen = |id: &str| self.workbench.is_frozen(CODEX, id);
        let state = self.workbench.state(CODEX);
        let accounts_loading = state.is_some_and(|state| state.accounts_loading);
        let accounts_error = state.is_some_and(|state| state.accounts_error.is_some());
        let platform_busy =
            state.is_some_and(|state| state.global_busy.is_some() || !state.busy.is_empty());
        let accounts: Vec<&str> = state
            .map(|state| {
                state
                    .accounts
                    .iter()
                    .filter(|account| account.id.starts_with("cxa-"))
                    .map(|account| account.id.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let accounts_total = accounts.len();
        let selected_accounts: Vec<&str> = accounts
            .iter()
            .copied()
            .filter(|id| warmup_account_selected(selected, id))
            .collect();
        let frozen_selected = selected_accounts.iter().filter(|id| frozen(id)).count();
        let selected_accounts: Vec<&str> = selected_accounts
            .into_iter()
            .filter(|id| !frozen(id))
            .collect();
        let selected_total = selected_accounts.len();
        let participants: Vec<&str> = selected_accounts
            .iter()
            .copied()
            .filter(|id| !self.codex_auto_warmup_needs_login.contains(*id))
            .collect();
        let needs_login_selected = selected_total - participants.len();
        let account_scope_text = match selected {
            None if frozen_selected > 0 => {
                format!("全部桌面账号（已跳过冻结 {frozen_selected} 个）")
            }
            None => "全部桌面账号".to_owned(),
            Some(_) if accounts_loading || accounts_total == 0 => "指定账号".to_owned(),
            Some(_) if selected_total == 0 && frozen_selected > 0 => {
                format!("指定账号（已跳过冻结 {frozen_selected} 个）")
            }
            Some(_) if selected_total == 0 => "未选择账号".to_owned(),
            Some(_) if frozen_selected > 0 => {
                format!("指定 {selected_total} 个账号（已跳过冻结 {frozen_selected} 个）")
            }
            Some(_) => format!("指定 {selected_total} 个账号"),
        };
        let outside_window = (enabled && schedule)
            .then(|| clock::local_minute(SystemTime::now()))
            .flatten()
            .filter(|minute| !settings::in_daily_window(start, end, *minute))
            .map(|_| start);
        let now = Instant::now();
        let next_in = participants
            .iter()
            .filter_map(|id| self.codex_auto_warmup_next.get(*id))
            .map(|at| at.saturating_duration_since(now))
            .min();
        // 是否已有账号到点（未排过期的账号视为立即到期）：只在到点却被其他操作挡住时提示。
        let has_due = participants.iter().any(|id| {
            self.codex_auto_warmup_next
                .get(*id)
                .is_none_or(|at| now >= *at)
        });
        let inflight = self.codex_auto_warmup_inflight.is_some();
        let active_status = if inflight {
            Some(("正在预热选中账号…".to_owned(), false))
        } else if outside_window.is_some() {
            Some(("不在限定时段，暂停预热".to_owned(), false))
        } else if enabled && accounts_error {
            Some(("Codex 账号列表读取失败，正在自动重试".to_owned(), true))
        } else if enabled
            && !accounts_loading
            && accounts_total > 0
            && frozen_selected > 0
            && selected_total == 0
        {
            Some((
                format!("{frozen_selected} 个账号已冻结，已跳过自动预热"),
                true,
            ))
        } else if enabled && !accounts_loading && accounts_total > 0 && selected_total == 0 {
            Some(("未选择参与预热的账号".to_owned(), true))
        } else if enabled && needs_login_selected > 0 && participants.is_empty() {
            Some((
                format!("{needs_login_selected} 个选中账号需重新登录，已暂停自动预热"),
                true,
            ))
        } else if enabled && needs_login_selected > 0 {
            Some((
                format!("{needs_login_selected} 个选中账号需重新登录，暂停其自动预热"),
                true,
            ))
        } else if enabled && platform_busy && has_due {
            Some(("Codex 正在执行其他操作，稍后继续预热".to_owned(), false))
        } else {
            None
        };
        let next_run_text = if enabled
            && !inflight
            && !accounts_loading
            && accounts_total > 0
            && participants.is_empty()
            && needs_login_selected > 0
        {
            "等待重新登录，定期复查额度".to_owned()
        } else if enabled
            && !inflight
            && !accounts_loading
            && frozen_selected > 0
            && participants.is_empty()
        {
            "选中账号均已冻结".to_owned()
        } else {
            next_run_summary(
                enabled,
                inflight,
                accounts_loading,
                accounts_total,
                participants.len(),
                outside_window,
                next_in,
            )
        };
        TaskRow {
            id: CODEX_TASK_ID.to_owned(),
            source: TaskSource::CodexWarmup,
            display_name: "Codex · 自动预热 5h 窗口".to_owned(),
            custom_name: String::new(),
            platform: CODEX,
            platform_label: platform_display_name(CODEX),
            platform_note: None,
            enabled,
            completed: false,
            rule: TriggerRule::Interval {
                minutes: interval_minutes as u32,
                anchor_secs: 0,
            },
            rule_text: rule_summary(interval_minutes, schedule, start, end),
            account_ids: None,
            account_scope_text,
            catch_up: false,
            jitter: JitterPolicy {
                enabled: false,
                max_secs: 0,
            },
            retry: RetryPolicy::default(),
            policy_text: "5 小时窗口重置后预热".to_owned(),
            next_run_text,
            active_status,
            last_run_text: self.codex_auto_warmup_status.clone(),
            last_status: None,
            running: inflight,
        }
    }

    pub(crate) fn tick_codex_auto_warmup(&mut self) {
        if !self.settings.codex_auto_warmup {
            self.codex_auto_warmup_next.clear();
            self.codex_auto_warmup_refresh_pending = None;
            self.codex_warmup_accounts_retry_at = None;
            return;
        }
        let wall = SystemTime::now();
        if resumed(self.codex_warmup_last_tick.replace(wall), wall) {
            self.codex_auto_warmup_next.retain(|id, _| {
                self.codex_auto_warmup_failures.contains_key(id)
                    || self
                        .codex_auto_warmup_inflight
                        .as_ref()
                        .is_some_and(|job| job.account_id == *id)
            });
        }
        if let Some(inflight) = &self.codex_auto_warmup_inflight {
            if inflight.since.elapsed() < INFLIGHT_TIMEOUT {
                return;
            }
            // 回执超时未到（例如后台线程异常退出）：释放占位并按失败进入冷却，
            // 避免任务永久卡在“正在预热…”。
            let account_id = inflight.account_id.clone();
            let anchor = self.codex_warmup_anchors.get(&account_id).copied();
            self.codex_auto_warmup_finished(
                inflight.since,
                account_id,
                Err(PlatformError::Retry(
                    RetryReason::WarmupUncertain,
                    "等待预热结果超时，将先复查额度。".into(),
                )),
                anchor,
            );
            return;
        }
        // 预热成功后若当时平台正忙没发出额度刷新，在这里补发。
        self.flush_codex_warmup_refresh();
        // 限定时段：本地时间不在 [start, end) 内时整轮跳过，等进入时段后自然恢复。
        if self.settings.codex_auto_warmup_schedule {
            let Some(minute) = clock::local_minute(SystemTime::now()) else {
                return;
            };
            let (start, end) = self.settings.warmup_window();
            if !crate::core::settings::in_daily_window(start, end, minute) {
                return;
            }
        }
        // 账号列表从未加载（如 --tray 启动且关闭后台刷新）或上次加载失败时，
        // 由预热自己发起一次只读加载，不等后台刷新间隔，也不依赖是否打开过 Codex 页。
        let needs_accounts = self.workbench.state(CODEX).is_some_and(|state| {
            !state.accounts_loading && (state.list_request == 0 || state.accounts_error.is_some())
        });
        if needs_accounts {
            let now = Instant::now();
            if self
                .codex_warmup_accounts_retry_at
                .is_none_or(|at| now >= at)
            {
                let commands = self.workbench.ensure_warmup_accounts(CODEX);
                if !commands.is_empty() {
                    self.codex_warmup_accounts_retry_at = Some(now + ACCOUNTS_RETRY);
                    self.dispatch(commands);
                }
            }
            return;
        }
        self.codex_warmup_accounts_retry_at = None;
        let Some(state) = self.workbench.state(CODEX) else {
            return;
        };
        // 额度查询由平台读写锁串行化，其他账号持续刷新不应阻止预热排队。
        // 打开重置卡/添加账号弹窗只是等待用户输入、不占平台锁，不再无限期挡住自动预热。
        if state.global_busy.is_some()
            || !state.busy.is_empty()
            || state.accounts_loading
            || state.accounts_error.is_some()
        {
            return;
        }
        let now = Instant::now();
        let interval = Duration::from_secs(
            self.settings
                .codex_auto_warmup_interval_minutes
                .clamp(5, 1440)
                * 60,
        );
        let selected = self.settings.codex_auto_warmup_accounts.as_deref();
        // 登录暂停时只探测额度。关闭常规后台刷新后也能发现重新登录。
        if let Some(id) = state
            .accounts
            .iter()
            .map(|a| &a.id)
            .find(|id| {
                self.codex_auto_warmup_needs_login.contains(*id)
                    && warmup_account_selected(selected, id)
                    && !self.workbench.is_frozen(CODEX, id)
                    && self
                        .codex_auto_warmup_next
                        .get(*id)
                        .is_none_or(|at| now >= *at)
            })
            .cloned()
        {
            self.codex_auto_warmup_next
                .insert(id.clone(), now + interval.max(FAILURE_COOLDOWN));
            let commands = self.workbench.auto_refresh_status(CODEX, &id);
            self.dispatch(commands);
            return;
        }
        // 已查询到的额度里若 5 小时窗口还在使用中，把下一轮排期提前到它重置之后：
        // 固定间隔会让重置后最多多等一个间隔，看起来像「只有手动刷新才预热」。
        let now_wall = SystemTime::now();
        let reset_hints: Vec<(String, Duration)> = state
            .accounts
            .iter()
            .filter(|account| {
                account.id.starts_with("cxa-")
                    && warmup_account_selected(selected, &account.id)
                    && !self.codex_auto_warmup_needs_login.contains(&account.id)
                    && !self.workbench.is_frozen(CODEX, &account.id)
                    && !self.codex_auto_warmup_failures.contains_key(&account.id)
                    && self.codex_auto_warmup_next.contains_key(&account.id)
            })
            .filter_map(|account| {
                let status = state.statuses.get(&account.id)?;
                // 锚点缓存由后台线程加载、预热结束时更新，帧回调不再同步读账号库。
                let anchor = self.codex_warmup_anchors.get(&account.id).copied();
                let remaining = active_five_hour_reset(&status.credits, anchor, now_wall)?;
                Some((account.id.clone(), remaining))
            })
            .collect();
        for (account_id, remaining) in reset_hints {
            if let Some(at) = self.codex_auto_warmup_next.get_mut(&account_id) {
                *at = earlier_wake(now, remaining, *at);
            }
        }
        let Some(account_id) = due_warmup_account(
            state,
            selected,
            &self.codex_auto_warmup_needs_login,
            |id| self.workbench.is_frozen(CODEX, id),
            &self.codex_auto_warmup_next,
            now,
        ) else {
            return;
        };
        let Some(slot) = self.platforms.get(&CODEX).cloned() else {
            return;
        };
        self.codex_auto_warmup_next
            .insert(account_id.clone(), now + interval);
        self.codex_auto_warmup_inflight = Some(Inflight {
            account_id: account_id.clone(),
            since: now,
        });
        let worker_account = account_id.clone();
        let spawned = self.queue.spawn(move |sink| {
            let result = exclusive_account(&slot, &worker_account, |platform| {
                // 过期任务即便终于拿到平台锁，也不能在冷却期补发写请求。
                if now.elapsed() >= INFLIGHT_TIMEOUT {
                    return Err(PlatformError::Message(
                        "等待预热排队超时，未发送请求。".into(),
                    ));
                }
                platform.warmup(&worker_account)
            });
            // 预热记录已在平台层落盘；在后台线程读取锚点，界面帧不再读账号库。
            let anchor = codex::last_warmup_anchor(&worker_account);
            sink.send(AppEvent::CodexAutoWarmup {
                since: now,
                account_id: worker_account,
                result,
                anchor,
            });
        });
        if spawned.is_err() {
            self.codex_auto_warmup_inflight = None;
            // 线程启动失败只等短冷却，不要把下一轮排到整个间隔之后。
            let retry = Instant::now() + interval.min(FAILURE_COOLDOWN);
            self.codex_auto_warmup_next.insert(account_id, retry);
            self.codex_auto_warmup_status = Some("自动预热未能启动后台任务，稍后会再试。".into());
        }
    }

    /// 预热成功后的额度刷新若因平台忙碌没发出，在平台空闲后补发一次。
    fn flush_codex_warmup_refresh(&mut self) {
        let Some(account_id) = self.codex_auto_warmup_refresh_pending.clone() else {
            return;
        };
        if self.workbench.is_frozen(CODEX, &account_id) {
            self.codex_auto_warmup_refresh_pending = None;
            return;
        }
        let exists = self.workbench.state(CODEX).is_some_and(|state| {
            state
                .accounts
                .iter()
                .any(|account| account.id == account_id)
        });
        if !exists {
            self.codex_auto_warmup_refresh_pending = None;
            return;
        }
        let commands = self.workbench.auto_refresh_status(CODEX, &account_id);
        if !commands.is_empty() {
            self.codex_auto_warmup_refresh_pending = None;
            self.dispatch(commands);
        }
    }

    pub(super) fn codex_auto_warmup_finished(
        &mut self,
        since: Instant,
        account_id: String,
        result: Result<String, PlatformError>,
        anchor: Option<codex::WarmupAnchor>,
    ) {
        if !self
            .codex_auto_warmup_inflight
            .as_ref()
            .is_some_and(|job| job.matches(&account_id, since))
        {
            return;
        }
        self.codex_auto_warmup_inflight = None;
        if !self.settings.codex_auto_warmup {
            return;
        }
        // 同步排期锚点缓存：有成功记录就记时刻，记录失效或失败则去掉旧锚点。
        match anchor {
            Some(at) => {
                self.codex_warmup_anchors.insert(account_id.clone(), at);
            }
            None => {
                self.codex_warmup_anchors.remove(&account_id);
            }
        }
        let label = self
            .workbench
            .state(CODEX)
            .and_then(|state| state.accounts.iter().find(|a| a.id == account_id))
            .map(|account| account.label.trim().to_owned())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| "已保存账号".into());
        let stamp = clock::local_datetime(SystemTime::now()).unwrap_or_default();
        match result {
            Ok(text) => {
                self.codex_auto_warmup_needs_login.remove(&account_id);
                self.codex_auto_warmup_failures.remove(&account_id);
                self.codex_auto_warmup_status =
                    Some(format!("上次自动预热 {stamp} · {label}：{text}"));
                // 刷新可能因平台正忙没发出：留待下一帧补发，避免额度状态停在旧窗口。
                self.codex_auto_warmup_refresh_pending = Some(account_id);
                self.flush_codex_warmup_refresh();
            }
            Err(PlatformError::NotLoggedIn) => {
                // 凭据已失效：暂停该账号的自动预热，直到重新登录（额度恢复可读或手动预热成功）。
                self.codex_auto_warmup_needs_login
                    .insert(account_id.clone());
                self.codex_auto_warmup_next
                    .insert(account_id.clone(), Instant::now() + FAILURE_COOLDOWN);
                self.codex_auto_warmup_failures.remove(&account_id);
                let error = PlatformError::NotLoggedIn;
                self.codex_auto_warmup_status = Some(format!(
                    "上次自动预热 {stamp} · {label} 未完成：{error}（已暂停预热，定期复查登录状态）"
                ));
            }
            Err(error) => {
                let interval = Duration::from_secs(
                    self.settings
                        .codex_auto_warmup_interval_minutes
                        .clamp(5, 1440)
                        * 60,
                );
                let retry = self
                    .codex_auto_warmup_failures
                    .entry(account_id.clone())
                    .or_default();
                let delay = retry.schedule(&error, interval, SystemTime::now());
                let action = match error {
                    PlatformError::Retry(RetryReason::WarmupIdle, _) => "重试",
                    _ => "复查",
                };
                self.codex_auto_warmup_next
                    .insert(account_id, Instant::now() + delay);
                self.codex_auto_warmup_status = Some(format!(
                    "上次自动预热 {stamp} · {label} 未完成：{error}（{}后{action}）",
                    interval_text(delay.as_secs() / 60)
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_summary_uses_window_and_interval() {
        assert_eq!(
            rule_summary(30, true, 360, 1320),
            "每天 06:00–22:00 · 每 30 分钟"
        );
        assert_eq!(rule_summary(120, false, 360, 1320), "全天 · 每 2 小时");
        // 起止相同视为全天，不再画出一段空时段。
        assert_eq!(rule_summary(45, true, 360, 360), "全天 · 每 45 分钟");
    }

    #[test]
    fn next_run_summary_covers_each_state() {
        let d = |secs| Some(Duration::from_secs(secs));
        assert_eq!(
            next_run_summary(true, false, false, 2, 2, None, d(90)),
            "下次 1 分 30 秒后"
        );
        assert_eq!(
            next_run_summary(true, false, false, 2, 2, Some(360), d(90)),
            "下次 06:00 进入时段"
        );
        assert_eq!(
            next_run_summary(false, false, false, 2, 2, None, d(90)),
            "已停用"
        );
        assert_eq!(
            next_run_summary(true, true, false, 2, 2, None, d(90)),
            "正在预热…"
        );
        assert_eq!(
            next_run_summary(true, false, true, 0, 0, None, None),
            "等待账号列表"
        );
        assert_eq!(
            next_run_summary(true, false, false, 0, 0, None, None),
            "还没有 Codex 桌面账号"
        );
        assert_eq!(
            next_run_summary(true, false, false, 2, 0, None, None),
            "未选择参与账号"
        );
        assert_eq!(
            next_run_summary(true, false, false, 2, 2, None, None),
            "下次 即将开始"
        );
    }

    #[test]
    fn unconfigured_selection_includes_every_account() {
        assert!(warmup_account_selected(None, "cxa-1"));
    }

    #[test]
    fn explicit_selection_only_includes_listed_accounts() {
        let picked = vec!["cxa-1".to_owned(), "cxa-3".to_owned()];
        assert!(warmup_account_selected(Some(&picked), "cxa-1"));
        assert!(!warmup_account_selected(Some(&picked), "cxa-2"));
        assert!(warmup_account_selected(Some(&picked), "cxa-3"));
    }

    #[test]
    fn empty_selection_warms_nothing() {
        let none: Vec<String> = Vec::new();
        assert!(!warmup_account_selected(Some(&none), "cxa-1"));
    }

    fn usage_with(remaining_percent: Option<f64>, resets_at: Option<SystemTime>) -> CreditsState {
        CreditsState::Usage(crate::core::model::Usage {
            lines: Vec::new(),
            windows: vec![
                crate::core::model::UsageWindow {
                    label: "5 小时窗口".into(),
                    line: 0,
                    remaining_percent,
                    unlimited: false,
                    seconds: Some(FIVE_HOUR_WINDOW_SECS),
                    resets_at,
                    show_used: false,
                },
                crate::core::model::UsageWindow {
                    label: "一周窗口".into(),
                    line: 1,
                    remaining_percent: Some(80.0),
                    unlimited: false,
                    seconds: Some(604_800),
                    resets_at: resets_at.map(|at| at + Duration::from_secs(86_400)),
                    show_used: false,
                },
            ],
            observed_at: SystemTime::UNIX_EPOCH,
            valid_until: SystemTime::UNIX_EPOCH,
            exhausted: false,
        })
    }

    #[test]
    fn active_five_hour_window_wakes_at_reset_plus_grace() {
        let now_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let reset = now_wall + Duration::from_secs(600);
        let remaining = active_five_hour_reset(&usage_with(Some(0.0), Some(reset)), None, now_wall)
            .expect("在用窗口应给出距重置的等待时间");
        assert_eq!(remaining, Duration::from_secs(600));

        let now = Instant::now();
        let scheduled = now + Duration::from_secs(1_800);
        assert_eq!(
            earlier_wake(now, remaining, scheduled),
            now + Duration::from_secs(615),
            "应提前到窗口重置后 15 秒，而不是等满 30 分钟"
        );
        // 排期本来就早于重置时刻时不动。
        let sooner = now + Duration::from_secs(60);
        assert_eq!(earlier_wake(now, remaining, sooner), sooner);
    }

    #[test]
    fn idle_or_stale_five_hour_window_does_not_pull_schedule() {
        let now_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        // 空闲窗口剩余 100%：上游的 reset_at 只是“从现在起 5 小时”，不是真实排期点。
        let idle_reset = now_wall + Duration::from_secs(18_000);
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(100.0), Some(idle_reset)), None, now_wall),
            None
        );
        // 已过重置时间的旧读数。
        let stale_reset = now_wall - Duration::from_secs(1);
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(0.0), Some(stale_reset)), None, now_wall),
            None
        );
        // 没有剩余百分比、没有重置时间或不是用量读数（查询失败等）都不参与提前。
        assert_eq!(
            active_five_hour_reset(&usage_with(None, Some(idle_reset)), None, now_wall),
            None
        );
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(50.0), None), None, now_wall),
            None
        );
        assert_eq!(
            active_five_hour_reset(&CreditsState::Unavailable("离线".into()), None, now_wall),
            None
        );
    }

    #[test]
    fn warmup_started_window_with_zero_usage_still_pulls_schedule() {
        // 预热请求只消耗了不到 0.1%：剩余仍显示 100%，但记录里保存了本次开启窗口的 reset_at。
        let warmed_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let reset = warmed_at + Duration::from_secs(18_000);
        let now_wall = warmed_at + Duration::from_secs(3_600);
        let anchor = codex::WarmupAnchor::for_test(warmed_at, Some(reset));
        let remaining = active_five_hour_reset(
            &usage_with(Some(100.0), Some(reset)),
            Some(anchor),
            now_wall,
        )
        .expect("锚定在成功预热上的 100% 窗口仍应算在使用中");
        assert_eq!(remaining, Duration::from_secs(18_000 - 3_600));
        let now = Instant::now();
        assert_eq!(
            earlier_wake(now, remaining, now + Duration::from_secs(21_600)),
            now + Duration::from_secs(18_000 - 3_600) + RESET_GRACE
        );

        // 本地时钟偏差不再影响精确匹配：即使 warmed_at 对不上，reset_at 一致仍算在用。
        let skewed =
            codex::WarmupAnchor::for_test(warmed_at + Duration::from_secs(7_200), Some(reset));
        assert!(
            active_five_hour_reset(
                &usage_with(Some(100.0), Some(reset)),
                Some(skewed),
                now_wall
            )
            .is_some()
        );

        // 窗口已经重置（reset_at 已过）或记录不是开启这个窗口的那次预热都不算。
        let after_reset = reset + Duration::from_secs(1);
        assert_eq!(
            active_five_hour_reset(
                &usage_with(Some(100.0), Some(reset)),
                Some(anchor),
                after_reset
            ),
            None
        );
        let other_window = reset + Duration::from_secs(18_000);
        assert_eq!(
            active_five_hour_reset(
                &usage_with(Some(100.0), Some(other_window)),
                Some(anchor),
                now_wall
            ),
            None
        );
        // 空闲窗口的“此刻 + 5 小时”与记录里的 reset_at 对不上。
        let synthetic = now_wall + Duration::from_secs(18_000);
        assert_eq!(
            active_five_hour_reset(
                &usage_with(Some(100.0), Some(synthetic)),
                Some(anchor),
                now_wall
            ),
            None
        );

        // 旧记录没有 opened_reset_at：退回“预热时刻 + 5 小时”的近似判断。
        let legacy = codex::WarmupAnchor::for_test(warmed_at, None);
        assert!(
            active_five_hour_reset(
                &usage_with(Some(100.0), Some(reset)),
                Some(legacy),
                now_wall
            )
            .is_some()
        );
    }

    #[test]
    fn near_five_hour_window_is_matched_within_tolerance() {
        let now_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let reset = now_wall + Duration::from_secs(600);
        let CreditsState::Usage(mut usage) = usage_with(Some(50.0), Some(reset)) else {
            panic!("fixture 应为用量读数");
        };
        usage.windows[0].seconds = Some(18_060);
        assert_eq!(
            active_five_hour_reset(&CreditsState::Usage(usage), None, now_wall),
            Some(Duration::from_secs(600))
        );
        let CreditsState::Usage(mut weekly) = usage_with(Some(50.0), Some(reset)) else {
            panic!("fixture 应为用量读数");
        };
        // 只有一周窗口时不能把它误当成 5 小时窗口。
        weekly.windows[0].seconds = Some(604_800);
        assert_eq!(
            active_five_hour_reset(&CreditsState::Usage(weekly), None, now_wall),
            None
        );
    }

    #[test]
    fn implausible_far_reset_is_ignored_and_schedule_cannot_overflow() {
        let now_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        // 5 小时窗口的 reset_at 不可能远于窗口本身：异常读数不参与提前排期。
        let far = now_wall + Duration::from_secs(86_400);
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(50.0), Some(far)), None, now_wall),
            None
        );
        // 时间加法用 checked_add：极端 remaining 不会 panic，排期保持原值。
        let now = Instant::now();
        let scheduled = now + Duration::from_secs(1_800);
        assert_eq!(earlier_wake(now, Duration::MAX, scheduled), scheduled);
    }

    #[test]
    fn late_reply_cannot_finish_another_attempt() {
        let since = Instant::now();
        let job = Inflight {
            account_id: "cxa-a".into(),
            since,
        };
        assert!(job.matches("cxa-a", since));
        assert!(!job.matches("cxa-b", since));
        assert!(!job.matches("cxa-a", since + INFLIGHT_TIMEOUT));
    }

    #[test]
    fn recovery_only_after_long_tick_gap() {
        let now = SystemTime::now();
        assert!(!resumed(None, now));
        assert!(!resumed(Some(now), now + Duration::from_secs(299)));
        assert!(resumed(Some(now), now + Duration::from_secs(300)));
        assert!(!resumed(Some(now), now - Duration::from_secs(3600)));
    }

    #[test]
    fn three_fast_checks_then_original_backoff_per_account() {
        let now = SystemTime::now();
        let interval = Duration::from_secs(1800);
        let mut retry = RetryState::default();
        let idle = PlatformError::Retry(RetryReason::WarmupIdle, String::new());
        for minutes in [1, 3, 5, 30, 60, 120, 240, 360, 360] {
            assert_eq!(
                retry.schedule(&idle, interval, now),
                Duration::from_secs(minutes * 60)
            );
        }
        let mut other = RetryState::default();
        assert_eq!(
            other.schedule(&idle, interval, now),
            Duration::from_secs(60)
        );
        assert_eq!(
            other.schedule(&PlatformError::RateLimited, interval, now),
            interval
        );
        assert_eq!(other.schedule(&idle, interval, now), interval * 2);
    }

    #[test]
    fn fresh_usage_wakes_only_network_failures_once() {
        let now = SystemTime::now();
        let later = now + Duration::from_secs(1);
        let mut retry = RetryState::default();
        let interval = Duration::from_secs(1800);
        let network = PlatformError::Retry(RetryReason::Network, String::new());
        let unknown = PlatformError::Retry(RetryReason::WarmupUncertain, String::new());
        assert_eq!(
            retry.schedule(&network, interval, now),
            Duration::from_secs(60)
        );
        assert!(!retry.recovered(now));
        assert!(retry.recovered(later));
        assert!(!retry.recovered(later));
        assert_eq!(
            retry.schedule(&unknown, interval, later),
            Duration::from_secs(180)
        );
        assert!(!retry.recovered(later + Duration::from_secs(1)));
        assert_eq!(
            retry.schedule(&network, interval, later),
            Duration::from_secs(300)
        );
        assert_eq!(retry.schedule(&network, interval, later), interval);
        assert!(!retry.recovered(later + Duration::from_secs(2)));
    }

    #[test]
    fn failure_delay_doubles_and_caps() {
        let half_hour = Duration::from_secs(1_800);
        assert_eq!(failure_delay(half_hour, 1), half_hour);
        assert_eq!(failure_delay(half_hour, 2), Duration::from_secs(3_600));
        assert_eq!(failure_delay(half_hour, 3), Duration::from_secs(7_200));
        assert_eq!(failure_delay(half_hour, 4), Duration::from_secs(14_400));
        // 封顶 6 小时。
        assert_eq!(failure_delay(half_hour, 8), FAILURE_BACKOFF_MAX);
        // 5 分钟间隔先抬到 10 分钟冷却，再翻倍。
        let five = Duration::from_secs(300);
        assert_eq!(failure_delay(five, 1), FAILURE_COOLDOWN);
        assert_eq!(failure_delay(five, 2), FAILURE_COOLDOWN * 2);
        // 用户设置了更长间隔（24 小时）时不会被退避上限缩短。
        let day = Duration::from_secs(86_400);
        assert_eq!(failure_delay(day, 1), day);
        assert_eq!(failure_delay(day, 4), day);
    }

    #[test]
    fn due_warmup_account_skips_frozen_and_needs_login_accounts() {
        use crate::core::model::{Account, AccountSource};
        let account = |id: &str| Account {
            id: id.into(),
            label: id.into(),
            detail: String::new(),
            current: false,
            last_started_at: None,
            source: AccountSource::Desktop,
            auth_platform: None,
        };
        let state = crate::app::types::PlatformState {
            accounts: vec![account("cxa-a"), account("cxa-b")],
            ..Default::default()
        };
        let now = Instant::now();
        let next = std::collections::BTreeMap::new();
        let needs_login = std::collections::BTreeSet::new();
        assert_eq!(
            due_warmup_account(&state, None, &needs_login, |id| id == "cxa-a", &next, now),
            Some("cxa-b".into()),
            "冻结账号不参与自动预热"
        );
        assert_eq!(
            due_warmup_account(&state, None, &needs_login, |_| true, &next, now),
            None
        );
        assert_eq!(
            due_warmup_account(&state, None, &needs_login, |_| false, &next, now),
            Some("cxa-a".into())
        );
    }
}
