//! 本地自然日聚合。日期边界按本地日历推进，周一起算，空档也保留在趋势中。
use super::{
    Event,
    pricing::{Prices, Rate},
};
use crate::core::clock::{self, LocalDateTime};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct Totals {
    pub tokens: u64,
    pub cached: u64,
    pub input: u64,
    pub output: u64,
    pub cost_usd: f64,
    pub saved_usd: f64,
    pub unpriced: usize,
}

impl Totals {
    pub fn hit_rate(&self) -> Option<f64> {
        (self.input > 0).then(|| 100.0 * self.cached as f64 / self.input as f64)
    }
    fn add(&mut self, other: &Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.cached = self.cached.saturating_add(other.cached);
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cost_usd += other.cost_usd;
        self.saved_usd += other.saved_usd;
        self.unpriced += other.unpriced;
    }
}

#[derive(Default, Debug, Clone)]
pub struct Report {
    pub totals: Totals,
    pub daily: BTreeMap<LocalDateTime, Totals>,
    pub days: Vec<(String, Totals)>,
    pub weeks: Vec<(String, Totals)>,
    pub months: Vec<(String, Totals)>,
    pub today_sessions: usize,
    pub models: Vec<(String, Totals)>,
    pub top_projects: [Vec<(String, Totals)>; 2],
}

impl Report {
    pub fn daily_csv(&self) -> String {
        // 只导出日历日期和数值，不带路径、会话、账号或用户输入的名称。
        let mut csv = String::from(
            "\u{feff}日期,输入Token(含缓存),缓存命中Token,输出Token,总Token,估算费用USD,估算缓存节省USD,未计价记录\r\n",
        );
        for (d, v) in &self.daily {
            let _ = write!(
                csv,
                "{},{},{},{},{},{:.6},{:.6},{}\r\n",
                date(*d),
                v.input,
                v.cached,
                v.output,
                v.tokens,
                v.cost_usd,
                v.saved_usd,
                v.unpriced
            );
        }
        csv
    }
}

fn date(d: LocalDateTime) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

fn midnight(ts: u64) -> Option<LocalDateTime> {
    clock::unix_to_local_parts(ts).map(|dt| LocalDateTime {
        hour: 0,
        minute: 0,
        second: 0,
        ..dt
    })
}

fn month_start(d: LocalDateTime) -> LocalDateTime {
    LocalDateTime {
        day: 1,
        weekday: clock::weekday_from_ymd(d.year, d.month, 1).unwrap_or(d.weekday),
        ..d
    }
}

fn rank(map: BTreeMap<String, Totals>) -> Vec<(String, Totals)> {
    let mut rows: Vec<_> = map.into_iter().collect();
    rows.sort_by(|a, b| {
        b.1.cost_usd
            .total_cmp(&a.1.cost_usd)
            .then(b.1.tokens.cmp(&a.1.tokens))
    });
    rows
}

#[derive(Default)]
pub(super) struct Builder<'a> {
    report: Report,
    today: Option<LocalDateTime>,
    monday: Option<LocalDateTime>,
    previous: Option<LocalDateTime>,
    sessions: BTreeSet<(super::Source, &'a str)>,
    models: BTreeMap<String, Totals>,
    projects: [BTreeMap<String, Totals>; 2],
}

impl<'a> Builder<'a> {
    pub fn new(now: u64) -> Self {
        let today = midnight(now);
        let monday = today.and_then(|d| clock::add_local_minutes(d, -1440 * i64::from(d.weekday)));
        Self {
            today,
            monday,
            previous: monday.and_then(|d| clock::add_local_minutes(d, -7 * 1440)),
            ..Default::default()
        }
    }
    pub fn record(&mut self, event: &'a Event, prices: &Prices) -> Option<f64> {
        let model = event.model.trim();
        let rate = prices
            .get(&model.to_ascii_lowercase())
            .map(Rate::from_price)
            .or_else(|| super::pricing::rate_for(model, event.ts));
        let cost = rate.map(|r| r.estimate(event.uncached, event.cached, event.output));
        let v = Totals {
            tokens: event.tokens(),
            input: event.uncached.saturating_add(event.cached),
            cached: event.cached,
            output: event.output,
            cost_usd: cost.unwrap_or_default(),
            saved_usd: rate.map_or(0.0, |r| {
                (r.input - r.cached).max(0.0) * event.cached as f64 / 1_000_000.0
            }),
            unpriced: usize::from(cost.is_none()),
        };
        self.report.totals.add(&v);
        let model = if model.is_empty() {
            "未知模型"
        } else {
            model
        };
        self.models.entry(model.to_owned()).or_default().add(&v);
        if let Some(day) = midnight(event.ts) {
            self.report.daily.entry(day).or_default().add(&v);
            if Some(day) == self.today {
                self.sessions.insert((event.source, &event.session));
            }
            if Some(day) <= self.today && Some(day) >= self.previous && self.previous.is_some() {
                let week = usize::from(Some(day) >= self.monday);
                let project = event.project.trim();
                let name = if project.is_empty() {
                    "未标记项目"
                } else {
                    project
                };
                self.projects[week]
                    .entry(name.to_owned())
                    .or_default()
                    .add(&v);
            }
        }
        cost
    }
    pub fn finish(mut self) -> Report {
        let r = &mut self.report;
        r.today_sessions = self.sessions.len();
        r.models = rank(self.models);
        r.models.sort_by_key(|(_, v)| std::cmp::Reverse(v.tokens));
        r.top_projects = self.projects.map(|p| {
            let mut rows = rank(p);
            rows.truncate(3);
            rows
        });
        if let (Some(today), Some(monday)) = (self.today, self.monday) {
            let mut month = month_start(today);
            for i in 0..14 {
                if let Some(d) = clock::add_local_minutes(today, -1440 * i) {
                    r.days
                        .push((date(d), r.daily.get(&d).cloned().unwrap_or_default()));
                }
            }
            for i in 0..12 {
                if let Some(d) = clock::add_local_minutes(monday, -1440 * 7 * i) {
                    let end = clock::add_local_minutes(d, 6 * 1440)
                        .unwrap_or(d)
                        .min(today);
                    r.weeks.push((date(d), range(&r.daily, d, end)));
                }
                let end = clock::add_local_minutes(
                    month,
                    1440 * (i64::from(clock::days_in_month(month.year, month.month)) - 1),
                )
                .unwrap_or(month)
                .min(today);
                r.months.push((
                    format!("{:04}-{:02}", month.year, month.month),
                    range(&r.daily, month, end),
                ));
                if let Some(day) = clock::add_local_minutes(month, -1440) {
                    month = month_start(day);
                }
            }
        }
        self.report
    }
}

fn range(
    daily: &BTreeMap<LocalDateTime, Totals>,
    start: LocalDateTime,
    end: LocalDateTime,
) -> Totals {
    let mut total = Totals::default();
    for (_, v) in daily.range(start..=end) {
        total.add(v);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(year: u16, month: u8, day: u8) -> u64 {
        clock::local_to_unix_secs(LocalDateTime {
            year,
            month,
            day,
            weekday: 0,
            hour: 12,
            minute: 0,
            second: 0,
        })
        .unwrap()
    }
    #[test]
    fn calendar_and_cache_cost_cross_year_safely() {
        let now = stamp(2027, 1, 4); // 周一
        let event = Event {
            ts: now,
            model: "example".into(),
            uncached: 750_000,
            cached: 250_000,
            output: 100_000,
            project: "=ignored".into(),
            ..Default::default()
        };
        let events = [
            event.clone(),
            Event {
                ts: stamp(2026, 12, 31),
                model: "no-rate".into(),
                ..event.clone()
            },
            Event {
                ts: stamp(2027, 1, 3),
                ..event
            },
        ];
        let mut b = Builder::new(now);
        let prices = Prices::from([("example".into(), [2_000_000, 1_000_000, 3_000_000])]);
        for e in &events {
            b.record(e, &prices);
        }
        let r = b.finish();
        assert_eq!(r.days[2].1.tokens, 0);
        assert_eq!(r.weeks[0].1.tokens, 1_100_000);
        assert_eq!(r.weeks[1].1.tokens, 2_200_000);
        assert_eq!(r.months[0].1.tokens, 2_200_000);
        assert_eq!(r.months[1].1.unpriced, 1);
        assert_eq!(r.today_sessions, 1);
        assert_eq!(r.totals.hit_rate(), Some(25.0));
        assert_eq!(r.totals.saved_usd, 0.5);
        assert!((r.totals.cost_usd - 4.1).abs() < 1e-6);
        assert_eq!(r.top_projects[0][0].1.tokens, 2_200_000);
        let csv = r.daily_csv();
        assert!(!csv.contains("ignored") && csv.contains("2026-12-31"));
        assert_eq!(csv.lines().count(), 4);
    }
}
