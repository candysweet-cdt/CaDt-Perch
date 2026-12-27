mod rules;
mod store;
#[cfg(test)]
mod tests;
mod view;
use super::{App, AppEvent, codex_warmup::CODEX, exclusive};
use crate::core::{
    clock, http,
    model::{CreditsState, ResetProbe},
    tray,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::SystemTime,
};
use store::Data;

pub(super) enum Event {
    Loaded(Result<(Data, bool), ()>),
    Saved(bool),
    Sample(String, u64, bool, ResetProbe),
}
#[derive(Default)]
pub(super) struct Monitor {
    data: Data,
    loaded: bool,
    io: bool,
    dirty: bool,
    retry: u64,
    error: Option<&'static str>,
    pub(super) generation: u64,
    flight: Option<u64>,
    next: BTreeMap<String, u64>,
    last_tick: u64,
    gap: u64,
    failed: BTreeMap<String, &'static str>,
    paused: BTreeSet<String>,
    suppress: BTreeSet<String>,
    discard: BTreeSet<String>,
    pending: Vec<(String, String)>,
    notify_at: u64,
}
fn now() -> u64 {
    clock::unix_secs(SystemTime::now())
}
impl Monitor {
    fn invalidate(&mut self, id: &str) {
        self.generation += 1;
        self.next.remove(id);
        self.failed.remove(id);
        self.paused.remove(id);
    }
    fn forget(&mut self, id: &str) {
        self.invalidate(id);
        self.pending.retain(|(key, _)| key != id);
        if !self.loaded {
            self.discard.insert(id.into());
        }
        self.dirty |= self.data.accounts.remove(id).is_some();
    }
    pub(super) fn manual(&mut self, id: &str) {
        self.invalidate(id);
        if !self.loaded {
            self.suppress.insert(id.into());
        }
        if let Some(base) = self.data.accounts.get_mut(id) {
            base.suppress();
            self.dirty = true;
        }
    }
    fn advance_clock(&mut self, at: u64) {
        if at < self.last_tick {
            self.next.clear();
            self.retry = 0;
            self.gap = 0;
            self.notify_at = at;
            self.generation += 1;
            for base in self.data.accounts.values_mut() {
                base.suppress();
                self.dirty = true;
            }
        }
        self.last_tick = at;
    }
    fn accept(&mut self, g: u64) -> bool {
        if self.flight != Some(g) {
            return false;
        }
        self.flight = None;
        g == self.generation
    }
    fn sample(&mut self, id: String, weekly: bool, mut p: ResetProbe, at: u64, interval: u64) {
        p.week = p.week.filter(|w| w.reset > at && w.reset - at <= 604800);
        let status = if p.needs_login && p.week.is_none() && p.cards.is_none() {
            self.paused.insert(id.clone());
            Some("需重新登录后刷新额度")
        } else if p.week.is_none() && !weekly && p.cards.is_none() {
            Some("两项查询均失败")
        } else if p.week.is_none() {
            Some("周额度暂不可用")
        } else if !weekly && p.cards.is_none() {
            Some("重置卡暂不可用")
        } else {
            None
        };
        if let Some(msg) = status {
            self.failed.insert(id.clone(), msg);
        } else if !weekly {
            self.failed.remove(&id);
        }
        let base = self.data.accounts.entry(id.clone()).or_default();
        let changes = base.sample(p, at);
        // 复查失败保留原基线，回到常规间隔，不密集重试。
        let delay = if base.confirm_at.is_some_and(|t| t > at) {
            60
        } else if status.is_some() {
            interval.max(900)
        } else {
            interval
        };
        self.next.insert(id.clone(), at + delay);
        for change in changes {
            if self.pending.is_empty() {
                self.notify_at = at + 10;
            }
            self.pending.push((id.clone(), change.text()));
            self.data.history.insert(0, (at, id.clone(), change));
            self.data.history.truncate(100);
        }
        self.dirty = true;
    }
}
impl App {
    pub(super) fn reset_event(&mut self, event: Event) {
        let at = now();
        let r = &mut self.reset;
        match event {
            Event::Loaded(result) => {
                r.io = false;
                let Ok((mut data, bad)) = result else {
                    r.error = Some("无法读取检测记录，稍后重试");
                    r.retry = at + 60;
                    return;
                };
                r.error = bad.then_some("检测记录损坏，正在重建基线");
                let before = data.accounts.len();
                data.accounts.retain(|id, _| {
                    self.settings.reset_enabled
                        && self.settings.reset_accounts.contains(id)
                        && !r.discard.contains(id)
                });
                r.dirty = before != data.accounts.len();
                r.discard.clear();
                r.data = data;
                r.loaded = true;
                for id in std::mem::take(&mut r.suppress) {
                    r.manual(&id);
                }
            }
            Event::Saved(ok) => {
                r.io = false;
                if !ok {
                    r.error = Some("检测记录保存失败，稍后重试");
                    r.dirty = true;
                    r.retry = at + 60;
                } else {
                    r.error = None;
                }
            }
            Event::Sample(id, g, weekly, p) => {
                r.advance_clock(at);
                if !r.accept(g) {
                    return;
                }
                r.gap = at + 3;
                if self.settings.reset_enabled
                    && self.settings.reset_accounts.contains(&id)
                    && !self.workbench.is_frozen(CODEX, &id)
                    && self
                        .workbench
                        .state(CODEX)
                        .is_some_and(|s| s.accounts.iter().any(|a| a.id == id))
                {
                    r.sample(id, weekly, p, at, self.settings.reset_minutes * 60);
                }
            }
        }
    }
    pub(super) fn tick_reset(&mut self) {
        let at = now();
        let r = &mut self.reset;
        r.advance_clock(at);
        if r.io || at < r.retry {
            return;
        }
        if !r.loaded || r.dirty {
            let snapshot = r.loaded.then(|| r.data.clone());
            r.io = self
                .queue
                .spawn(move |sink| {
                    let event = match snapshot {
                        Some(data) => Event::Saved(data.save()),
                        None => Event::Loaded(Data::load()),
                    };
                    sink.send(AppEvent::Reset(Box::new(event)));
                })
                .is_ok();
            if r.io {
                r.dirty = false;
            } else {
                r.retry = at + 60;
                r.error = Some("检测记录任务未启动");
            }
            return;
        }
        let Some(s) = self.workbench.state(CODEX) else {
            return;
        };
        if s.accounts_loading {
            return;
        }
        if s.list_request == 0 || s.accounts_error.is_some() {
            if self.settings.reset_enabled
                && !self.settings.reset_accounts.is_empty()
                && at >= r.gap
            {
                r.gap = at + 60;
                let commands = self.workbench.ensure_warmup_accounts(CODEX);
                self.dispatch(commands);
            }
            return;
        }
        let exists = |id: &String| s.accounts.iter().any(|a| a.id == *id);
        let removed: Vec<_> = self
            .settings
            .reset_accounts
            .iter()
            .filter(|id| !exists(id))
            .cloned()
            .collect();
        let len = r.data.history.len();
        r.data.history.retain(|(_, id, _)| exists(id));
        r.dirty |= len != r.data.history.len();
        if !removed.is_empty() {
            for id in removed {
                r.forget(&id);
                self.settings.reset_accounts.remove(&id);
            }
            self.save_settings();
            return;
        }
        if !self.settings.reset_enabled || self.settings.reset_accounts.is_empty() {
            return;
        }
        if !r.pending.is_empty() && at >= r.notify_at {
            let body = if r.pending.len() == 1 {
                r.pending[0].1.clone()
            } else {
                format!("发现 {} 条变化，请在 Codex 配置中查看", r.pending.len())
            };
            tray::notify("Codex 重置提醒", &body);
            r.pending.clear();
        }
        if r.flight.is_some()
            || at < r.gap
            || self.codex_auto_warmup_inflight.is_some()
            || s.global_busy.is_some()
            || !s.busy.is_empty()
            || s.reset_cards.loading
            || s.statuses.values().any(|v| v.loading)
        {
            return;
        }
        let Some(id) = self
            .settings
            .reset_accounts
            .iter()
            .filter(|id| {
                !self.workbench.is_frozen(CODEX, id)
                    && !r.paused.contains(*id)
                    && !self.codex_auto_warmup_needs_login.contains(*id)
                    && !s
                        .statuses
                        .get(*id)
                        .is_some_and(|v| matches!(v.credits, CreditsState::NeedsLogin))
                    && r.next.get(*id).is_none_or(|t| *t <= at)
            })
            .min_by_key(|id| r.next.get(*id).copied().unwrap_or_default())
            .cloned()
        else {
            return;
        };
        let Some(slot) = self.platforms.get(&CODEX).cloned() else {
            return;
        };
        let weekly = r
            .data
            .accounts
            .get(&id)
            .and_then(|b| b.confirm_at)
            .is_some_and(|t| t <= at && at - t < 300);
        r.generation += 1;
        let g = r.generation;
        let route = self.workbench.account_proxy_route(CODEX, &id);
        if self
            .queue
            .spawn(move |sink| {
                let p = http::with_proxy_route(route, || {
                    exclusive(&slot, |platform| platform.reset_probe(&id, weekly))
                });
                sink.send(AppEvent::Reset(Box::new(Event::Sample(id, g, weekly, p))));
            })
            .is_ok()
        {
            r.flight = Some(g);
        } else {
            r.gap = at + 60;
            r.error = Some("检测任务启动失败");
        }
    }
    pub(super) fn resume_reset(&mut self, id: &str) {
        if self.reset.paused.remove(id) {
            self.reset.next.remove(id);
        }
    }
}
