//! 只比较同一订阅的周窗口，不用显示文案或倒计时推断恢复。
use crate::core::{
    clock, crypto,
    model::{ResetProbe, WeeklyReading},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Baseline {
    week: Option<WeeklyReading>,
    pub week_at: u64,
    pub cards_at: u64,
    pub count: Option<usize>,
    seen: BTreeSet<[u8; 32]>,
    pub confirm_at: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Change {
    Cards(usize),
    Recovery(f64, f64),
}
impl Change {
    pub fn text(&self) -> String {
        match self {
            Self::Cards(n) => format!("新增 {n} 张可用重置卡"),
            Self::Recovery(from, to) if *to == 100.0 => {
                format!("周额度提前恢复至 100%（原 {from:.1}%）")
            }
            Self::Recovery(from, to) => format!("周额度提前恢复：{from:.1}% → {to:.1}%"),
        }
    }
}
impl Baseline {
    pub fn suppress(&mut self) {
        self.week = None;
        self.confirm_at = None;
        self.week_at = 0;
    }
    pub fn sample(&mut self, probe: ResetProbe, now: u64) -> Vec<Change> {
        let mut changes = Vec::new();
        if let Some(cards) = probe.cards
            && let Ok(keys) = cards
                .into_iter()
                .filter(|c| c.available && c.expires_at.is_none_or(|at| clock::unix_secs(at) > now))
                .map(|c| crypto::sha256(c.id.as_bytes()))
                .collect::<Result<BTreeSet<_>, _>>()
        {
            let added = keys.difference(&self.seen).count();
            if self.count.is_some() && added > 0 {
                changes.push(Change::Cards(added));
            }
            self.count = Some(keys.len());
            self.cards_at = now;
            self.seen.extend(keys);
        }
        let Some(w) = probe
            .week
            .filter(|w| w.reset > now && w.reset - now <= 604800)
        else {
            return changes;
        };
        if let Some(old) = &self.week
            && now >= self.week_at
            && now < old.reset
            && old.plan == w.plan
            && w.remaining - old.remaining >= 5.0
        {
            // 复查沿用候选出现前的读数，不能用候选覆盖基线。
            if now < *self.confirm_at.get_or_insert(now + 60) {
                return changes;
            }
            changes.push(Change::Recovery(old.remaining, w.remaining));
        }
        self.week = Some(w);
        self.week_at = now;
        self.confirm_at = None;
        changes
    }
}
