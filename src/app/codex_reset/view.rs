use super::{App, CODEX, clock};
fn stamp(at: u64) -> String {
    clock::from_unix_secs(at)
        .and_then(clock::local_datetime)
        .unwrap_or_default()
}
impl App {
    pub(crate) fn reset_enabled(&self) -> bool {
        self.settings.reset_enabled
    }
    pub(crate) fn reset_minutes(&self) -> u64 {
        self.settings.reset_minutes
    }
    pub(crate) fn reset_accounts(&self) -> Vec<(String, String, bool)> {
        self.codex_warmup_accounts()
            .into_iter()
            .map(|(id, label, _)| {
                let selected = self.settings.reset_accounts.contains(&id);
                (id, label, selected)
            })
            .collect()
    }
    pub(crate) fn set_reset_enabled(&mut self, on: bool) {
        if self.settings.reset_enabled == on {
            return;
        }
        self.settings.reset_enabled = on;
        for id in &self.settings.reset_accounts {
            self.reset.forget(id);
        }
        self.save_settings();
    }
    pub(crate) fn set_reset_minutes(&mut self, n: u64) {
        if !(5..=1440).contains(&n) {
            return;
        }
        self.settings.reset_minutes = n;
        self.reset.next.clear();
        self.save_settings();
    }
    pub(crate) fn toggle_reset_account(&mut self, id: &str) {
        if !self.reset_accounts().iter().any(|(key, _, _)| key == id) {
            return;
        }
        if !self.settings.reset_accounts.remove(id) {
            self.settings.reset_accounts.insert(id.into());
        }
        self.reset.forget(id);
        self.save_settings();
    }
    pub(crate) fn reset_status(&self) -> Vec<String> {
        let r = &self.reset;
        let mut lines: Vec<_> = r.error.into_iter().map(String::from).collect();
        if !self.reset_enabled() {
            return lines;
        }
        for (id, name, checked) in self.reset_accounts() {
            if !checked {
                continue;
            }
            let base = r.data.accounts.get(&id);
            let detail = if self.workbench.is_frozen(CODEX, &id) {
                "已冻结，暂停检测"
            } else if r.paused.contains(&id)
                || self.codex_auto_warmup_needs_login.contains(&id)
                || self
                    .workbench
                    .state(CODEX)
                    .and_then(|s| s.statuses.get(&id))
                    .is_some_and(|s| matches!(s.credits, super::CreditsState::NeedsLogin))
            {
                "需重新登录后刷新额度"
            } else if let Some(msg) = r.failed.get(&id) {
                msg
            } else if base.is_some_and(|b| b.confirm_at.is_some()) {
                "等待复查"
            } else if base.is_some() {
                "检测正常"
            } else {
                "等待首次检测"
            };
            let mut line = format!("{name} · {detail}");
            if let Some(b) = base {
                if let Some(n) = b.count {
                    line.push_str(&format!(" · 可用卡 {n} 张（{}）", stamp(b.cards_at)));
                }
                if b.week_at != 0 {
                    line.push_str(&format!(" · 周额度更新于 {}", stamp(b.week_at)));
                }
            }
            lines.push(line);
        }
        lines
    }
    pub(crate) fn reset_history(&self) -> Vec<String> {
        let accounts = self.reset_accounts();
        self.reset
            .data
            .history
            .iter()
            .filter_map(|(at, id, c)| {
                let (_, name, _) = accounts.iter().find(|(key, _, _)| key == id)?;
                Some(format!("{} · {name} · {}", stamp(*at), c.text()))
            })
            .collect()
    }
}
