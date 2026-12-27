use super::*;
use crate::core::{
    model::{ResetCredit, WeeklyReading},
    settings::Settings,
};
#[test]
fn stale_receipts_and_sleep_never_replay() {
    let mut m = Monitor {
        loaded: true,
        flight: Some(1),
        generation: 1,
        ..Default::default()
    };
    m.forget("cxa-test");
    assert!(!m.accept(1));
    assert!(m.flight.is_none());
    m.flight = Some(2);
    assert!(!m.accept(1));
    assert!(m.accept(2));
    assert!(!m.accept(2));
    m.advance_clock(100);
    m.sample("cxa-test".into(), false, week(5.), 100, 1800);
    m.advance_clock(10000);
    m.sample("cxa-test".into(), false, cards(&[]), 10000, 1800);
    assert_eq!(m.next["cxa-test"], 11800);
    m.advance_clock(80);
    assert!(m.next.is_empty());
    assert_eq!(m.data.accounts["cxa-test"].week_at, 0);
}
fn week(value: f64) -> ResetProbe {
    ResetProbe {
        week: Some(WeeklyReading {
            plan: "plus".into(),
            remaining: value,
            reset: 1000,
        }),
        ..Default::default()
    }
}
fn cards(ids: &[&str]) -> ResetProbe {
    ResetProbe {
        cards: Some(
            ids.iter()
                .map(|id| ResetCredit {
                    id: id.to_string(),
                    available: true,
                    expires_at: None,
                })
                .collect(),
        ),
        ..Default::default()
    }
}
#[test]
fn partial_recovers_after_confirmation() {
    let mut b = rules::Baseline::default();
    assert!(b.sample(week(20.), 100).is_empty());
    assert!(b.sample(week(24.99), 110).is_empty());
    assert_eq!(b.confirm_at, None);
    b.sample(week(20.), 120);
    b.sample(week(25.), 130);
    assert_eq!(b.confirm_at, Some(190));
    assert!(b.sample(week(25.), 189).is_empty());
    assert!(b.sample(ResetProbe::default(), 190).is_empty());
    assert_eq!(b.sample(week(25.), 191).len(), 1);
    assert!(b.sample(week(25.), 201).is_empty());
}
#[test]
fn no_alert_after_manual_or_rollover_or_dip() {
    let mut b = rules::Baseline::default();
    b.sample(week(20.), 100);
    b.sample(week(100.), 120);
    assert!(b.sample(week(21.), 181).is_empty());
    assert_eq!(b.confirm_at, None);
    b.sample(week(99.), 200);
    b.suppress();
    assert!(b.sample(week(100.), 261).is_empty());
    assert_eq!(b.confirm_at, None);
    b.sample(week(10.), 900);
    b.sample(week(90.), 950);
    let mut next = week(100.);
    next.week.as_mut().unwrap().reset = 2000;
    assert!(b.sample(next, 1010).is_empty());
    assert_eq!(b.confirm_at, None);
}
#[test]
fn new_card_with_same_count_and_restart() {
    let mut m = Monitor::default();
    let id = "cxa-test".to_owned();
    let mut p = cards(&["test-card-a", "expired"]);
    p.cards.as_mut().unwrap()[1].expires_at = clock::from_unix_secs(10);
    m.sample(id.clone(), false, p, 100, 1800);
    assert_eq!(m.data.accounts[&id].count, Some(1));
    assert!(m.pending.is_empty());
    m.sample(id.clone(), false, ResetProbe::default(), 200, 1800);
    m.sample(
        id.clone(),
        false,
        cards(&["test-card-b", "test-card-b"]),
        300,
        1800,
    );
    assert_eq!(m.pending.len(), 1);
    let bytes = serde_json::to_string(&m.data).unwrap();
    assert!(!bytes.contains("test-card"));
    let mut restarted = Monitor {
        data: serde_json::from_str(&bytes).unwrap(),
        loaded: true,
        ..Default::default()
    };
    restarted.sample(
        id.clone(),
        false,
        cards(&["test-card-a", "test-card-b"]),
        400,
        1800,
    );
    assert!(restarted.pending.is_empty());
    restarted.forget(&id);
    assert!(!restarted.data.accounts.contains_key(&id));
    assert!(restarted.generation > 0);
}
#[test]
fn settings_opt_in_only() {
    let mut old = serde_json::to_value(Settings::default()).unwrap();
    for k in ["reset_enabled", "reset_minutes", "reset_accounts"] {
        old.as_object_mut().unwrap().remove(k);
    }
    let mut s: Settings = serde_json::from_value(old).unwrap();
    assert!(!s.reset_enabled);
    assert!(s.reset_accounts.is_empty());
    assert_eq!(s.reset_minutes, 30);
    s.reset_minutes = 1;
    assert_eq!(s.normalized().reset_minutes, 5);
}
