use super::*;
use crate::core::model::{ClaimReceipt, ClaimSource};
use serde_json::json;

fn offer(plan_id: &str) -> ClaimOffer {
    ClaimOffer {
        plan_id: plan_id.into(),
        name: "示例套餐".into(),
        description: String::new(),
        priority: 1,
        grants: Vec::new(),
        starts_at: None,
        ends_at: None,
        effective_at: None,
        source: ClaimSource::Billing,
        campaign_id: None,
    }
}

#[test]
fn headers_include_mid_only_when_present() {
    let with_mid = headers(
        "4.2.0",
        "fixture-token",
        Some("mid-1"),
        "req-1",
        Some("UTC"),
    );
    let get = |name: &str| {
        with_mid
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(get("User-Agent"), Some("ZCode/4.2.0"));
    assert_eq!(get("X-ZCode-App-Version"), Some("4.2.0"));
    assert_eq!(get("Authorization"), Some("Bearer fixture-token"));
    assert_eq!(get("X-Device-Mid"), Some("mid-1"));
    assert_eq!(get("X-Client-Timezone"), Some("UTC"));
    assert_eq!(get("X-Platform"), Some("win32-x64"));
    assert!(!with_mid.iter().any(|(key, _)| key == "Content-Type"));
    let without = headers("4.2.0", "fixture-token", None, "req-2", None);
    assert!(!without.iter().any(|(key, _)| key == "X-Device-Mid"));
    assert!(!without.iter().any(|(key, _)| key == "X-Client-Timezone"));
}

#[test]
fn preview_parses_offers_grants_times_and_ignores_blank_ids() {
    let value = json!({"code": 0, "data": {"plans": [
        {
            "plan_id": "p1",
            "name": "Start Plan",
            "description": "限时免费",
            "priority": 7,
            "starts_at": 1_800_000_000,
            "ends_at": 1_800_086_400,
            "entitlements": [
                {"show_name": "GLM-5.3-Flash", "grant_units": 300000000, "period": "one_time", "effective_at": 1_800_000_000},
                {"show_name": "其他", "grant_units": 2000, "period": "daily"}
            ]
        },
        {"planId": "p2"},
        {"plan_id": "   "},
        {}
    ]}});
    let offers = parse_preview_offers(&value);
    assert_eq!(offers.len(), 2);
    assert_eq!(offers[0].plan_id, "p1");
    assert_eq!(offers[0].name, "Start Plan");
    assert_eq!(offers[0].priority, 7);
    assert_eq!(offers[0].grants.len(), 2);
    assert_eq!(offers[0].grants[0].units, 300_000_000.0);
    assert!(offers[0].starts_at.is_some());
    assert!(offers[0].ends_at.is_some());
    assert!(offers[0].effective_at.is_some());
    assert_eq!(offers[1].plan_id, "p2");
    assert!(parse_preview_offers(&json!({"code": 0})).is_empty());
}

#[test]
fn marketing_extracts_nested_plan_and_campaign_without_duplicates() {
    let value = json!({"code": 0, "data": {"deliveries": [
        {
            "campaign_id": "camp-1",
            "banner": {"buttons": [
                {"text": "领取", "action": {"type": "claim_zcode_plan", "args": {
                    "plan_id": "zcode-v3-start-plan-gb-1104",
                    "zcode_plan": {"plan_id": "zcode-v3-start-plan-gb-1104", "name": "Global Build", "priority": 9,
                        "entitlements": [{"show_name": "GLM", "grant_units": 300000000}]}
                }}}
            ]},
            "popup": {"args": {"zcode_plan": {"plan_id": "zcode-v3-start-plan-gb-1104", "name": "Global Build", "priority": 9}}},
            "bad": {"entitlement_id": "zcode-v3-start-plan-gb-1104-1"}
        }
    ]}});
    let offers = parse_marketing_offers(&value);
    assert_eq!(offers.len(), 1);
    let plan = &offers[0];
    assert_eq!(plan.plan_id, "zcode-v3-start-plan-gb-1104");
    assert_eq!(plan.name, "Global Build");
    assert_eq!(plan.priority, 9);
    assert_eq!(plan.source, ClaimSource::Marketing);
    assert_eq!(plan.campaign_id.as_deref(), Some("camp-1"));
    assert_eq!(plan.grants.len(), 1);
}

#[test]
fn merge_combines_sources_dedupes_and_sorts_by_priority() {
    let mut billing = parse_preview_offers(&json!({"code":0,"data":{"plans":[
        {"plan_id":"low","name":"Low","priority":1},
        {"plan_id":"shared","name":"","priority":5}
    ]}}));
    billing[1].grants.push(Grant {
        name: "额度".into(),
        units: 10.0,
        period: "one_time".into(),
    });
    let mut marketing = parse_marketing_offers(&json!({"code":0,"data":{"deliveries":[
        {"campaign_id":"c1","args":{"zcode_plan":{"plan_id":"high","name":"High","priority":9}}},
        {"campaign_id":"c1","args":{"zcode_plan":{"plan_id":"shared","name":"Shared Name","priority":5}}}
    ]}}));
    marketing.reverse();
    let merged = merge_offers(billing, marketing);
    let ids: Vec<&str> = merged.iter().map(|o| o.plan_id.as_str()).collect();
    assert_eq!(ids, vec!["high", "shared", "low"]);
    let shared = merged.iter().find(|o| o.plan_id == "shared").unwrap();
    assert_eq!(shared.name, "Shared Name");
    assert_eq!(shared.source, ClaimSource::Marketing);
    assert_eq!(shared.campaign_id.as_deref(), Some("c1"));
    assert_eq!(shared.grants.len(), 1);
}

#[test]
fn pending_effective_at_only_when_all_active_grants_are_future() {
    let now = SystemTime::now();
    let soon = now + Duration::from_secs(3600);
    let later = now + Duration::from_secs(7200);
    let secs = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs().to_string();
    let pending = json!({"data": {"plans": [
        {"status": "active", "entitlements": [
            {"grant_units": 100000000, "effective_at": secs(later)},
            {"grant_units": 1000, "effective_at": secs(soon)}
        ]}
    ]}});
    let at = pending_effective_at(&pending, now).expect("pending");
    let diff = at
        .duration_since(soon)
        .or_else(|_| soon.duration_since(at))
        .unwrap();
    assert!(diff < Duration::from_secs(1));
    let started = json!({"data": {"plans": [{"status": "active", "entitlements": [
        {"grant_units": 3000000, "effective_at": 0}
    ]}]}});
    assert!(pending_effective_at(&started, now).is_none());
    assert!(pending_effective_at(&json!({"data": {"plans": []}}), now).is_none());
    assert!(pending_effective_at(&json!({"code": 0}), now).is_none());
}

#[test]
fn active_offer_plan_detects_claimed_campaign_but_not_daily_start_plan() {
    let campaign = json!({"data": {"plans": [{
        "status": "active",
        "plan_id": "zcode-v3-start-plan-1225-x",
        "entitlements": [{"grant_units": 100000000, "period": "one_time"}]
    }]}});
    assert!(has_active_offer_plan(&campaign));
    let daily = json!({"data": {"plans": [{
        "status": "active",
        "plan_id": "zcode-v3-start-plan-0817",
        "entitlements": [
            {"grant_units": 3000000, "period": "daily"},
            {"grant_units": 5000000, "period": "daily"}
        ]
    }]}});
    assert!(!has_active_offer_plan(&daily));
    let expired = json!({"data": {"plans": [{
        "status": "expired",
        "entitlements": [{"grant_units": 1, "period": "one_time"}]
    }]}});
    assert!(!has_active_offer_plan(&expired));
    assert!(!has_active_offer_plan(&json!({"code": 0})));
}

#[test]
fn balance_sums_and_current_ids_parse() {
    let value = json!({"code": 0, "data": {"balances": [
        {"remaining_units": 1200.5, "total_units": 2000},
        {"available_units": 300},
        {"total_units": 10}
    ]}});
    assert_eq!(balance_remaining(&value), Some(1500.5));
    assert_eq!(
        balance_remaining(&json!({"code": 0, "data": {"balances": []}})),
        None
    );
    assert_eq!(
        active_plan_ids(&json!({"code":0,"data":{"plans":[{"plan_id":"p1"},{"planId":"p2"},{}]}})),
        vec!["p1", "p2"]
    );
}

#[test]
fn captcha_config_requires_scene_when_enabled() {
    let off =
        parse_captcha_config(&json!({"code":0,"data":{"configs":{"captcha":{"enabled":false}}}}))
            .unwrap();
    assert!(!off.enabled);
    let on = parse_captcha_config(&json!({"code":0,"data":{"configs":{"captcha":{
        "enabled":true,"region":"cn","prefix":"no8xfe","sceneId":"11xygtvd"
    }}}}))
    .unwrap();
    assert_eq!(on.scene_id, "11xygtvd");
    assert!(
        parse_captcha_config(&json!({"code":0,"data":{"configs":{"captcha":{
            "enabled":true,"region":"cn"
        }}}}))
        .is_err()
    );
}

#[test]
fn classify_http_maps_auth_rate_and_business_codes() {
    assert_eq!(classify_http(401, &json!({})), Err(FetchError::NeedsLogin));
    assert_eq!(
        classify_http(200, &json!({"code":401})),
        Err(FetchError::NeedsLogin)
    );
    assert_eq!(
        classify_http(200, &json!({"code":1006})),
        Err(FetchError::NeedsLogin)
    );
    assert_eq!(classify_http(429, &json!({})), Err(FetchError::RateLimited));
    assert_eq!(
        classify_http(200, &json!({"code":3007})),
        Err(FetchError::Unavailable)
    );
    assert_eq!(classify_http(500, &json!({})), Err(FetchError::Unavailable));
    assert_eq!(classify_http(200, &json!({"code":0})), Ok(0));
}

#[test]
fn classify_claim_maps_terminal_codes_and_receipt() {
    let offer = offer("plan-1");
    let success = json!({"code":0,"data":{"plan":{
        "plan_id":"plan-1","name":"Global Build","ends_at":1_800_086_400,
        "entitlements":[{"show_name":"GLM-5.3-Flash","grant_units":300000000,"effective_at":1_800_000_000}]
    }}});
    match classify_claim(200, &success, &offer).unwrap() {
        ClaimDecision::Claimed(ClaimReceipt {
            plan_id,
            name,
            total_units,
            effective_at,
            ends_at,
            ..
        }) => {
            assert_eq!(plan_id, "plan-1");
            assert_eq!(name, "Global Build");
            assert_eq!(total_units, 300_000_000.0);
            assert!(effective_at.is_some());
            assert!(ends_at.is_some());
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        classify_claim(200, &json!({"code":1003}), &offer).unwrap(),
        ClaimDecision::AlreadyClaimed
    );
    assert_eq!(
        classify_claim(200, &json!({"code":3007}), &offer).unwrap(),
        ClaimDecision::CaptchaRejected
    );
    for (code, text) in [
        (1001, "不存在"),
        (1002, "未开始"),
        (1004, "范围"),
        (1005, "用完"),
        (3001, "校验"),
    ] {
        match classify_claim(200, &json!({"code": code}), &offer).unwrap() {
            ClaimDecision::NotAvailable(reason) => assert!(reason.contains(text), "{reason}"),
            other => panic!("unexpected {code}: {other:?}"),
        }
    }
    assert_eq!(
        classify_claim(401, &json!({}), &offer),
        Err(FetchError::NeedsLogin)
    );
    assert_eq!(
        classify_claim(429, &json!({}), &offer),
        Err(FetchError::RateLimited)
    );
    assert!(matches!(
        classify_claim(200, &json!({"code":0}), &offer).unwrap(),
        ClaimDecision::NotAvailable(_)
    ));
    assert!(matches!(
        classify_claim(200, &json!({"code":9999}), &offer).unwrap(),
        ClaimDecision::NotAvailable(_)
    ));
}

#[test]
fn claimable_window_uses_server_times() {
    let now = SystemTime::now();
    let mut p = offer("p");
    assert!(p.claimable_at(now));
    p.starts_at = Some(now + Duration::from_secs(3600));
    assert!(!p.claimable_at(now));
    p.starts_at = Some(now - Duration::from_secs(3600));
    p.ends_at = Some(now - Duration::from_secs(1));
    assert!(!p.claimable_at(now));
    p.ends_at = Some(now + Duration::from_secs(60));
    assert!(p.claimable_at(now));
}
