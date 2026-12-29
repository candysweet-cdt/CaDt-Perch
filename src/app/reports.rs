//! 月预算只触发提示，不参与任何账号操作。
use super::{App, AppEvent, file_dialog};
use crate::{
    analysis::{Snapshot, pricing::Prices},
    core::{clock, secret, tray},
};
use std::time::{Instant, SystemTime};

#[derive(Default)]
pub(super) struct State {
    exporting: bool,
    export_result: Option<String>,
}

pub(crate) fn parse_price(
    model: &str,
    fields: &[String; 3],
) -> Result<(String, [u64; 3]), &'static str> {
    let key = model.trim().to_ascii_lowercase();
    if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
        return Err("请选择有效的模型名称。");
    }
    let mut price = [0; 3];
    for (item, text) in price.iter_mut().zip(fields) {
        let text = text.trim();
        let value = text
            .parse::<f64>()
            .ok()
            .filter(|n| (0.0..=1_000_000.0).contains(n))
            .filter(|_| text.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .filter(|_| text.split_once('.').is_none_or(|(_, f)| f.len() <= 6))
            .ok_or("请填写 0 到 1000000 之间的单价，最多 6 位小数。")?;
        *item = (value * 1_000_000.0).round() as u64;
    }
    Ok((key, price))
}

fn reached(snapshot: &Snapshot, limit: u32, now: SystemTime) -> Option<(u16, u8)> {
    let current = clock::local_parts(now)?;
    let scanned = clock::unix_to_local_parts(snapshot.generated_at)?;
    let (_, total) = snapshot.report.months.first()?;
    (limit > 0
        && (current.year, current.month) == (scanned.year, scanned.month)
        && total.cost_usd >= f64::from(limit))
    .then_some((current.year, current.month))
}

impl App {
    pub(crate) fn monthly_budget(&self) -> u32 {
        self.settings.monthly_budget_usd
    }
    pub(crate) fn prices(&self) -> &Prices {
        &self.settings.model_prices
    }
    pub(crate) fn set_price(&mut self, key: String, price: Option<[u64; 3]>) {
        if self.analysis_loading {
            return;
        }
        if let Some(p) = price {
            self.settings.model_prices.insert(key, p);
        } else {
            self.settings.model_prices.remove(&key);
        }
        self.save_settings();
        self.request_analysis();
    }
    pub(crate) fn set_monthly_budget(&mut self, usd: u32) {
        if self.monthly_budget() == usd {
            return;
        }
        self.settings.monthly_budget_usd = usd;
        self.background.budget_notified = None;
        self.save_settings();
        self.check_budget();
    }
    pub(super) fn tick_analysis(&mut self, now: Instant) {
        if (self.monthly_budget() > 0 || (self.analysis.is_some() && tray::main_window_visible()))
            && self.background.next_analysis.is_none_or(|next| now >= next)
        {
            self.request_analysis();
        }
    }
    pub(super) fn check_budget(&mut self) {
        if let Some(snapshot) = &self.analysis
            && let Some(month) = reached(snapshot, self.monthly_budget(), SystemTime::now())
            && self.background.budget_notified != Some(month)
        {
            self.background.budget_notified = Some(month);
            tray::notify(
                "用量预算提醒",
                &format!(
                    "本月估算费用已达到 {} 美元的预算，请查看用量分析。",
                    self.monthly_budget()
                ),
            );
        }
    }
    pub(crate) fn export_status(&self) -> (bool, Option<&str>) {
        (
            self.background.reports.exporting,
            self.background.reports.export_result.as_deref(),
        )
    }
    pub(crate) fn export_usage(&mut self) {
        if self.background.reports.exporting {
            return;
        }
        let Some(snapshot) = self.analysis.as_ref() else {
            return;
        };
        self.background.reports.export_result = None;
        let path = match file_dialog::save_usage() {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(_) => {
                self.background.reports.export_result = Some("无法打开保存窗口，请重试。".into());
                return;
            }
        };
        let csv = snapshot.report.daily_csv();
        self.background.reports.exporting = true;
        if self
            .queue
            .spawn(move |sink| {
                let ok = secret::write_with_backup(&path, csv.as_bytes(), 1).is_ok();
                sink.send(AppEvent::UsageExported(ok));
            })
            .is_err()
        {
            self.export_finished(false);
        }
    }
    pub(super) fn export_finished(&mut self, ok: bool) {
        self.background.reports.exporting = false;
        self.background.reports.export_result = Some(
            if ok {
                "已导出每日用量。"
            } else {
                "导出失败，请确认文件可写后重试。"
            }
            .to_owned(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prices_validate_all_fields_and_preserve_precision() {
        let fields = |s: &str| ["1".into(), s.into(), "2.5".into()];
        for s in ["NaN", "inf", "-5", "0.0000001", "", "1000001"] {
            assert!(parse_price("sample", &fields(s)).is_err());
        }
        assert_eq!(
            parse_price(" Model ", &fields("0.000001")).unwrap(),
            ("model".into(), [1_000_000, 1, 2_500_000])
        );
    }
    #[test]
    fn budget_requires_current_calendar_month() {
        let now = SystemTime::now();
        let mut snapshot = Snapshot {
            generated_at: clock::unix_secs(now),
            ..Default::default()
        };
        snapshot.report.months.push((
            String::new(),
            crate::analysis::insights::Totals {
                cost_usd: 10.,
                ..Default::default()
            },
        ));
        assert!(reached(&snapshot, 0, now).is_none());
        assert!(reached(&snapshot, 10, now).is_some());
        assert!(reached(&snapshot, 11, now).is_none());
        snapshot.generated_at = 0;
        assert!(reached(&snapshot, 10, now).is_none());
    }
}
