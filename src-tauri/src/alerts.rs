//! One Windows notification when any provider's usage limit reaches 80%, once per limit window, persisted.
use crate::limits::{clock_time, whole_percent, SAME_WINDOW_MS};
use crate::model::{LimitWindow, Limits, ProviderId};
use crate::settings;
use chrono::{Local, TimeZone};
use std::collections::BTreeMap;
use std::sync::Mutex;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

const FILE_NAME: &str = "limit-alerts.json";
const ALERT_AT_PERCENT: i64 = 80;

/// Reset time of the limit window last announced, keyed by provider and limit ("gemini:weekly").
type Announced = BTreeMap<String, i64>;

#[derive(Debug, PartialEq)]
struct Alert {
    title: String,
    body: String,
}

/// Kept in memory too, so a failed write can't repeat a notification on every refresh.
static ANNOUNCED: Mutex<Option<Announced>> = Mutex::new(None);

fn load_announced(bytes: &[u8]) -> Announced {
    let values: BTreeMap<String, Option<i64>> = serde_json::from_slice(bytes).unwrap_or_default();
    values.into_iter().filter_map(|(key, value)| {
        let key = match key.as_str() {
            "fiveHour" => "claude:5-hour".into(),
            "sevenDay" => "claude:weekly".into(),
            _ => key,
        };
        Some((key, value?))
    }).collect()
}

pub fn check(app: &AppHandle, limits: &Limits) {
    let Ok(path) = settings::config_dir(app).map(|d| d.join(FILE_NAME)) else { return };
    let mut guard = ANNOUNCED.lock().unwrap_or_else(|p| p.into_inner());
    let announced = guard.get_or_insert_with(|| {
        std::fs::read(&path).ok().map(|b| load_announced(&b)).unwrap_or_default()
    });
    let alerts = evaluate(limits, announced, chrono::Utc::now().timestamp_millis());
    if alerts.is_empty() {
        return;
    }
    let _ = settings::write_json_atomic(&path, announced);
    drop(guard);
    if settings::current(app).alerts_enabled {
        for alert in alerts {
            let _ = app.notification().builder().title(alert.title).body(alert.body).show();
        }
    }
}

/// Alerts that are due now. Records them in `announced`.
fn evaluate(limits: &Limits, announced: &mut Announced, now_ms: i64) -> Vec<Alert> {
    limits
        .providers
        .iter()
        .flat_map(|p| [(p, "5-hour", p.five_hour), (p, "weekly", p.seven_day)])
        .filter_map(|(provider, name, window)| {
            let LimitWindow::Known { used_percent, resets_at_ms, .. } = window else { return None };
            let percent = whole_percent(used_percent);
            let key = format!("{}:{name}", id_key(provider.id));
            let already = announced.get(&key).is_some_and(|l| l.abs_diff(resets_at_ms) <= SAME_WINDOW_MS as u64);
            if resets_at_ms <= now_ms || percent < ALERT_AT_PERCENT || already {
                return None;
            }
            announced.insert(key, resets_at_ms);
            Some(Alert { title: format!("{} {name} limit reached {percent}%", provider.name), body: reset_text(resets_at_ms, now_ms) })
        })
        .collect()
}

fn id_key(id: ProviderId) -> &'static str {
    match id {
        ProviderId::Claude => "claude",
        ProviderId::Gemini => "gemini",
        ProviderId::Codex => "codex",
    }
}

fn reset_text(resets_at_ms: i64, now_ms: i64) -> String {
    let local = |ms| Local.timestamp_millis_opt(ms).single();
    let time = clock_time(resets_at_ms);
    match (local(resets_at_ms), local(now_ms)) {
        (Some(reset), Some(now)) if reset.date_naive() != now.date_naive() => {
            format!("It resets {} at {time}.", reset.format("%A"))
        }
        _ => format!("It resets at {time}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Connection, ProviderLimits};

    const HOUR: i64 = 60 * 60 * 1000;

    /// December 2026, local time. The 22nd is a Tuesday.
    fn at(day: u32, hour: u32, minute: u32) -> i64 {
        Local.with_ymd_and_hms(2026, 12, day, hour, minute, 0).unwrap().timestamp_millis()
    }

    fn known(used_percent: f64, resets_at_ms: i64) -> LimitWindow {
        LimitWindow::Known { used_percent, resets_at_ms, captured_at_ms: 0 }
    }

    fn provider(id: ProviderId, name: &str, five_hour: LimitWindow, seven_day: LimitWindow) -> ProviderLimits {
        ProviderLimits { id, name: name.into(), five_hour, seven_day }
    }

    fn limits(five_hour: LimitWindow, seven_day: LimitWindow) -> Limits {
        Limits { connection: Connection::Connected, providers: vec![provider(ProviderId::Claude, "Claude", five_hour, seven_day)] }
    }

    #[test]
    fn upgrade_keeps_claude_history_and_skips_expired_limits() {
        let mut seen = load_announced(br#"{"fiveHour":3600000,"sevenDay":null}"#);
        assert_eq!(evaluate(&limits(known(82.0, HOUR), known(90.0, 1)), &mut seen, 1), []);
    }

    #[test]
    fn every_provider_is_watched_and_announced_on_its_own() {
        let now = at(22, 13, 0);
        let high = known(85.0, now + HOUR);
        let l = Limits {
            connection: Connection::NotConnected,
            providers: vec![
                provider(ProviderId::Claude, "Claude", high, LimitWindow::Unknown),
                provider(ProviderId::Gemini, "Gemini", high, known(79.0, now + HOUR)),
                provider(ProviderId::Codex, "GPT Astra", LimitWindow::Unknown, high),
            ],
        };
        let mut seen = Announced::default();
        let titles: Vec<String> = evaluate(&l, &mut seen, now).into_iter().map(|a| a.title).collect();
        assert_eq!(titles, ["Claude 5-hour limit reached 85%", "Gemini 5-hour limit reached 85%", "GPT Astra weekly limit reached 85%"]);
        assert_eq!(evaluate(&l, &mut seen, now), []);
    }

    #[test]
    fn both_limits_are_announced_in_plain_words() {
        let mut seen = Announced::default();
        let l = limits(known(83.7, at(22, 15, 45)), known(80.0, at(24, 9, 0)));
        assert_eq!(
            evaluate(&l, &mut seen, at(22, 13, 0)),
            [
                Alert { title: "Claude 5-hour limit reached 83%".into(), body: "It resets at 3:45 PM.".into() },
                Alert { title: "Claude weekly limit reached 80%".into(), body: "It resets Thursday at 9:00 AM.".into() },
            ]
        );
    }

    #[test]
    fn nothing_below_80_or_without_a_current_reading() {
        let mut seen = Announced::default();
        let now = at(22, 13, 0);
        for w in [known(79.99, now + HOUR), LimitWindow::Unknown, LimitWindow::Reset { reset_at_ms: now - 1, captured_at_ms: 0 }] {
            assert_eq!(evaluate(&limits(w, w), &mut seen, now), []);
        }
        assert_eq!(seen, Announced::default());
    }

    #[test]
    fn once_per_window_even_when_the_reset_time_jitters_or_the_app_restarts() {
        let now = at(22, 13, 0);
        let mut seen = Announced::default();
        let count = |used, reset, seen: &mut Announced| evaluate(&limits(known(used, reset), LimitWindow::Unknown), seen, now).len();
        assert_eq!(count(80.0, now + HOUR, &mut seen), 1);
        assert_eq!(count(95.0, now + HOUR + 60_000, &mut seen), 0);
        let mut restarted: Announced = serde_json::from_str(&serde_json::to_string(&seen).unwrap()).unwrap();
        assert_eq!(count(95.0, now + HOUR - 60_000, &mut restarted), 0);
        assert_eq!(count(81.0, now + 6 * HOUR, &mut restarted), 1);
    }
}
