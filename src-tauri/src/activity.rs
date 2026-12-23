//! Pure: log events to per-project activity.
use crate::logs::{ProjectLog, Projects, SessionLog};
use crate::model::{Activity, Day, Project};
use crate::sessions::BusySession;
use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use std::collections::{BTreeSet, HashSet};

const DAYS: usize = 7;
const MAX_GAP_MS: i64 = 10 * 60_000;
/// Without session files, a project counts as working this long after its last log line.
const RECENT_MS: i64 = 2 * 60_000;

/// Everything `build` needs, as last seen on disk.
#[derive(Debug, Default)]
pub struct Seen {
    pub projects: Projects,
    /// `None`: session files say nothing, so "working" is judged from the logs.
    pub busy: Option<Vec<BusySession>>,
    /// Keys of projects whose folder still exists.
    pub folders_found: HashSet<String>,
}

/// Epoch ms of local midnight at the start of `date` (first valid instant if midnight does not exist).
fn day_start_ms<Tz: TimeZone>(tz: &Tz, date: NaiveDate) -> i64 {
    for hour in 0..3 {
        if let Some(t) = date.and_hms_opt(hour, 0, 0).and_then(|n| tz.from_local_datetime(&n).earliest()) {
            return t.timestamp_millis();
        }
    }
    date.and_hms_opt(0, 0, 0).map_or(0, |n| n.and_utc().timestamp_millis())
}

/// The oldest log time `build` needs: one day before the window, for a gap that runs into it.
pub fn cutoff_ms<Tz: TimeZone>(now: &DateTime<Tz>) -> i64 {
    day_start_ms(&now.timezone(), now.date_naive() - Duration::days(DAYS as i64))
}

/// One project's numbers for the 7-day window, before shares are known.
struct Totals<'a> {
    key: &'a str,
    log: &'a ProjectLog,
    last_active_ms: i64,
    day_ms: [i64; DAYS],
    today_weight: f64,
    week_weight: f64,
}

pub fn build<Tz: TimeZone>(seen: &Seen, now: &DateTime<Tz>) -> (Vec<Project>, Vec<Day>) {
    let now_ms = now.timestamp_millis();
    let today = now.date_naive();
    let dates: [NaiveDate; DAYS] = std::array::from_fn(|i| today - Duration::days((DAYS - 1 - i) as i64));
    let starts = dates.map(|d| day_start_ms(&now.timezone(), d));
    let (week_start, today_start) = (starts[0], starts[DAYS - 1]);

    let totals: Vec<Totals> = seen
        .projects
        .iter()
        .filter_map(|(key, log)| {
            // A clock that ran ahead may have written future times.
            let stamps: BTreeSet<i64> = log.sessions.values().flat_map(|s| &s.stamps).map(|t| *t.min(&now_ms)).collect();
            let last_active_ms = *stamps.last().filter(|t| **t >= week_start)?;
            let weight_since = |start: i64| log.weights.iter().filter(|(t, _)| *t >= start).fold(0.0, |sum, (_, w)| sum + w);
            Some(Totals {
                key,
                log,
                last_active_ms,
                day_ms: active_per_day(&stamps, &starts),
                today_weight: weight_since(today_start),
                week_weight: weight_since(week_start),
            })
        })
        .collect();

    let today_total: f64 = totals.iter().map(|t| t.today_weight).sum();
    let week_total: f64 = totals.iter().map(|t| t.week_weight).sum();
    let share = |part: f64, total: f64| if total > 0.0 { part / total } else { 0.0 };
    let working = working_keys(seen, now_ms);
    let colors = color_order(&seen.projects);

    let mut projects: Vec<Project> = totals
        .iter()
        .map(|t| Project {
            project_key: t.key.to_string(),
            name: t.log.folder.as_deref().and_then(basename).unwrap_or(t.key).to_string(),
            color_index: colors.iter().position(|k| *k == t.key).unwrap_or(0) as u32,
            working: working.contains(t.key),
            last_active_ms: t.last_active_ms,
            latest_title: latest_session(t.log).and_then(SessionLog::title).map(str::to_string),
            folder_found: seen.folders_found.contains(t.key),
            today: Activity {
                active_ms: t.day_ms[DAYS - 1],
                share: share(t.today_weight, today_total),
                sessions: sessions_since(t.log, today_start),
            },
            last7_days: Activity {
                active_ms: t.day_ms.iter().sum(),
                share: share(t.week_weight, week_total),
                sessions: sessions_since(t.log, week_start),
            },
        })
        .collect();
    projects.sort_by(|a, b| {
        b.working.cmp(&a.working).then(b.last_active_ms.cmp(&a.last_active_ms)).then_with(|| a.project_key.cmp(&b.project_key))
    });

    let days = dates
        .iter()
        .enumerate()
        .map(|(i, d)| Day { date: d.format("%Y-%m-%d").to_string(), active_ms: totals.iter().map(|t| t.day_ms[i]).sum() })
        .collect();
    (projects, days)
}

/// Sum of the gaps of at most 10 minutes, each split over the local days it touches.
fn active_per_day(stamps: &BTreeSet<i64>, starts: &[i64; DAYS]) -> [i64; DAYS] {
    let mut days = [0; DAYS];
    for (&a, &b) in stamps.iter().zip(stamps.iter().skip(1)) {
        if b - a > MAX_GAP_MS {
            continue;
        }
        for (i, day) in days.iter_mut().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(i64::MAX);
            *day += (b.min(end) - a.max(starts[i])).max(0);
        }
    }
    days
}

fn sessions_since(log: &ProjectLog, start: i64) -> u64 {
    log.sessions.values().filter(|s| s.stamps.last().is_some_and(|t| *t >= start)).count() as u64
}

fn latest_session(log: &ProjectLog) -> Option<&SessionLog> {
    log.sessions.values().filter(|s| !s.stamps.is_empty()).max_by_key(|s| s.stamps.last())
}

/// Oldest project first, so a project keeps its colour when others come and go.
fn color_order(projects: &Projects) -> Vec<&str> {
    let mut order: Vec<(i64, &str)> = projects.iter().filter_map(|(k, p)| Some((p.first_active_ms?, k.as_str()))).collect();
    order.sort();
    order.into_iter().map(|(_, k)| k).collect()
}

fn working_keys(seen: &Seen, now_ms: i64) -> HashSet<&str> {
    let Some(busy) = &seen.busy else {
        let recent = |p: &ProjectLog| latest_session(p).and_then(|s| s.stamps.last()).is_some_and(|t| *t >= now_ms - RECENT_MS);
        return seen.projects.iter().filter(|(_, p)| recent(p)).map(|(k, _)| k.as_str()).collect();
    };
    busy.iter()
        .filter_map(|b| {
            // The same session can be logged under two projects; it is working in the one it wrote to last.
            let by_id = seen.projects.iter().filter_map(|(k, p)| Some((p.sessions.get(&b.session_id)?.stamps.last(), k))).max().map(|(_, k)| k);
            let by_cwd = || seen.projects.iter().find(|(_, p)| p.folder.as_deref().is_some_and(|f| same_path(f, &b.cwd))).map(|(k, _)| k);
            by_id.or_else(by_cwd).map(String::as_str)
        })
        .collect()
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

fn basename(path: &str) -> Option<&str> {
    path.rsplit(['\\', '/']).find(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, MappedLocalTime, NaiveDateTime, Utc};

    const MIN: i64 = 60_000;
    const DAY: i64 = 24 * 60 * MIN;

    fn now() -> DateTime<Utc> {
        "2026-12-22T12:00:00Z".parse().unwrap()
    }
    /// Epoch ms, `days` before today, at hh:mm UTC.
    fn at(days: i64, hour: i64, min: i64) -> i64 {
        now().timestamp_millis() - days * DAY + (hour - 12) * 60 * MIN + min * MIN
    }
    fn session(stamps: &[i64]) -> SessionLog {
        SessionLog { stamps: stamps.iter().copied().collect(), ..Default::default() }
    }
    fn project(folder: &str, sessions: &[(&str, SessionLog)]) -> ProjectLog {
        ProjectLog {
            folder: Some(folder.into()),
            first_active_ms: sessions.iter().filter_map(|(_, s)| s.stamps.first().copied()).min(),
            sessions: sessions.iter().map(|(id, s)| (id.to_string(), s.clone())).collect(),
            weights: vec![],
        }
    }
    fn seen<const N: usize>(projects: [(&str, ProjectLog); N]) -> Seen {
        Seen { projects: projects.map(|(k, p)| (k.to_string(), p)).into(), busy: Some(vec![]), ..Default::default() }
    }
    fn keys(p: &[Project]) -> Vec<&str> {
        p.iter().map(|p| p.project_key.as_str()).collect()
    }
    fn busy(id: &str, cwd: &str) -> Option<Vec<BusySession>> {
        Some(vec![BusySession { session_id: id.into(), cwd: cwd.into() }])
    }

    #[test]
    fn nothing_logged_still_gives_seven_days() {
        let (p, days) = build(&Seen::default(), &now());
        assert!(p.is_empty());
        let dates: Vec<_> = days.iter().map(|d| d.date.as_str()).collect();
        assert_eq!(dates, ["2026-12-16", "2026-12-17", "2026-12-18", "2026-12-19", "2026-12-20", "2026-12-21", "2026-12-22"]);
        assert!(days.iter().all(|d| d.active_ms == 0));
    }

    #[test]
    fn overlapping_sessions_count_once_and_long_gaps_do_not_count() {
        let a = session(&[at(0, 9, 0), at(0, 9, 10), at(0, 9, 30)]);
        let b = session(&[at(0, 9, 5), at(0, 9, 12)]);
        let (p, _) = build(&seen([("k", project("C:\\w\\App", &[("a", a), ("b", b)]))]), &now());
        assert_eq!((p[0].today.active_ms, p[0].today.sessions), (12 * MIN, 2));
        assert_eq!(p[0].name, "App");
    }

    #[test]
    fn a_gap_of_exactly_ten_minutes_counts() {
        let build_one = |end: i64| build(&seen([("k", project("C:\\App", &[("a", session(&[at(0, 9, 0), end]))]))]), &now()).0[0].today.active_ms;
        assert_eq!(build_one(at(0, 9, 10)), 10 * MIN);
        assert_eq!(build_one(at(0, 9, 10) + 1), 0);
    }

    #[test]
    fn a_gap_over_midnight_is_split_between_the_days() {
        let s = session(&[at(1, 23, 57), at(0, 0, 4)]);
        let (p, days) = build(&seen([("k", project("C:\\App", &[("a", s)]))]), &now());
        assert_eq!((p[0].today.active_ms, p[0].last7_days.active_ms), (4 * MIN, 7 * MIN));
        assert_eq!((days[5].active_ms, days[6].active_ms), (3 * MIN, 4 * MIN));
    }

    #[test]
    fn the_window_is_today_and_six_days_before() {
        let edge = session(&[at(7, 23, 58), at(6, 0, 3)]);
        let old = session(&[at(7, 23, 59)]);
        let (p, days) = build(&seen([("edge", project("C:\\E", &[("a", edge)])), ("old", project("C:\\O", &[("b", old)]))]), &now());
        assert_eq!(keys(&p), ["edge"]);
        assert_eq!((p[0].last7_days.active_ms, p[0].last7_days.sessions, p[0].today.sessions), (3 * MIN, 1, 0));
        assert_eq!(days[0].active_ms, 3 * MIN);
        assert!(cutoff_ms(&now()) <= at(7, 23, 50));
    }

    #[test]
    fn days_add_up_to_the_projects() {
        let a = project("C:\\A", &[("a", session(&[at(2, 9, 0), at(2, 9, 6), at(0, 8, 0), at(0, 8, 1)]))]);
        let b = project("C:\\B", &[("b", session(&[at(2, 9, 0), at(2, 9, 5)]))]);
        let (p, days) = build(&seen([("a", a), ("b", b)]), &now());
        assert_eq!(days[4].active_ms, 11 * MIN);
        assert_eq!(days.iter().map(|d| d.active_ms).sum::<i64>(), p.iter().map(|p| p.last7_days.active_ms).sum::<i64>());
    }

    #[test]
    fn share_is_the_part_of_the_work_in_the_same_period() {
        let mut a = project("C:\\A", &[("a", session(&[at(3, 9, 0)]))]);
        let mut b = project("C:\\B", &[("b", session(&[at(0, 9, 0)]))]);
        a.weights = vec![(at(7, 9, 0), 1000.0), (at(3, 9, 0), 30.0)];
        b.weights = vec![(at(3, 9, 0), 4.0), (at(0, 9, 0), 6.0)];
        let (p, _) = build(&seen([("a", a), ("b", b)]), &now());
        assert_eq!(keys(&p), ["b", "a"]);
        assert_eq!((p[0].today.share, p[0].last7_days.share), (1.0, 0.25));
        assert_eq!((p[1].today.share, p[1].last7_days.share), (0.0, 0.75));
        assert!(p[1].today.share.is_sign_positive(), "would be shown as -0%");
    }

    #[test]
    fn share_is_zero_when_there_was_no_work_to_weigh() {
        let (p, _) = build(&seen([("a", project("C:\\A", &[("a", session(&[at(0, 9, 0)]))]))]), &now());
        assert_eq!((p[0].today.share, p[0].last7_days.share), (0.0, 0.0));
    }

    #[test]
    fn working_projects_come_first_then_the_most_recent() {
        let one = |folder: &str, id: &str, t: i64| project(folder, &[(id, session(&[t]))]);
        let mut s = seen([("a", one("C:\\A", "a", at(3, 9, 0))), ("b", one("C:\\B", "b", at(1, 9, 0))), ("c", one("C:\\C", "c", at(0, 9, 0)))]);
        assert_eq!(keys(&build(&s, &now()).0), ["c", "b", "a"]);
        s.busy = busy("a", "C:\\C");
        let (p, _) = build(&s, &now());
        assert_eq!(keys(&p), ["a", "c", "b"]);
        assert_eq!(p.iter().map(|p| p.working).collect::<Vec<_>>(), [true, false, false]);
        s.busy = busy("just started", "c:/b/");
        assert_eq!(keys(&build(&s, &now()).0), ["b", "c", "a"]);
    }

    #[test]
    fn without_session_files_recent_activity_means_working() {
        let one = |t: i64| project("C:\\A", &[("s", session(&[t]))]);
        let mut s = seen([("a", one(at(0, 11, 58))), ("b", one(at(0, 11, 57)))]);
        let working = |s: &Seen| build(s, &now()).0.iter().map(|p| p.working).collect::<Vec<_>>();
        assert_eq!(working(&s), [false, false]);
        s.busy = None;
        assert_eq!(working(&s), [true, false]);
    }

    #[test]
    fn a_project_keeps_its_colour_when_older_ones_drop_out_of_the_list() {
        let mut old = project("C:\\Z", &[("z", session(&[]))]);
        old.first_active_ms = Some(at(40, 9, 0));
        let mut newer = project("C:\\A", &[("a", session(&[at(0, 9, 0)]))]);
        newer.first_active_ms = Some(at(20, 9, 0));
        let (p, _) = build(&seen([("a", newer), ("z", old)]), &now());
        assert_eq!((keys(&p), p[0].color_index), (vec!["a"], 1));
    }

    #[test]
    fn the_title_is_that_of_the_most_recent_session() {
        let titled = |t: i64, title: Option<&str>| SessionLog { ai_title: title.map(Into::into), ..session(&[t]) };
        let title = |a: SessionLog, b: SessionLog| build(&seen([("k", project("C:\\A", &[("a", a), ("b", b)]))]), &now()).0[0].latest_title.clone();
        assert_eq!(title(titled(at(0, 9, 0), Some("new")), titled(at(1, 9, 0), Some("old"))).as_deref(), Some("new"));
        assert_eq!(title(titled(at(0, 9, 0), None), titled(at(1, 9, 0), Some("old"))), None);
    }

    #[test]
    fn future_times_are_shown_as_now() {
        let (p, _) = build(&seen([("k", project("C:\\A", &[("a", session(&[at(0, 11, 59), at(-2, 9, 0)]))]))]), &now());
        assert_eq!((p[0].last_active_ms, p[0].today.active_ms), (now().timestamp_millis(), MIN));
    }

    /// UTC until 2026-12-21 00:00, when clocks jump to 01:00, so that day has no midnight.
    #[derive(Debug, Clone, Copy)]
    struct NoMidnight;
    impl NoMidnight {
        fn offset(after: bool) -> FixedOffset {
            FixedOffset::east_opt(if after { 3600 } else { 0 }).unwrap()
        }
        fn jump() -> NaiveDateTime {
            NaiveDate::from_ymd_opt(2026, 12, 21).unwrap().and_hms_opt(0, 0, 0).unwrap()
        }
    }
    impl TimeZone for NoMidnight {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            NoMidnight
        }
        fn offset_from_local_date(&self, d: &NaiveDate) -> MappedLocalTime<FixedOffset> {
            self.offset_from_local_datetime(&d.and_hms_opt(12, 0, 0).unwrap())
        }
        fn offset_from_local_datetime(&self, l: &NaiveDateTime) -> MappedLocalTime<FixedOffset> {
            let since = *l - Self::jump();
            if since >= Duration::zero() && since < Duration::hours(1) {
                return MappedLocalTime::None;
            }
            MappedLocalTime::Single(Self::offset(since >= Duration::zero()))
        }
        fn offset_from_utc_date(&self, d: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&d.and_hms_opt(12, 0, 0).unwrap())
        }
        fn offset_from_utc_datetime(&self, u: &NaiveDateTime) -> FixedOffset {
            Self::offset(*u >= Self::jump())
        }
    }

    #[test]
    fn a_day_without_midnight_starts_at_its_first_moment() {
        let s = session(&[at(1, 0, -4), at(1, 0, 5)]);
        let (p, days) = build(&seen([("k", project("C:\\A", &[("a", s)]))]), &now().with_timezone(&NoMidnight));
        assert_eq!((days[4].active_ms, days[5].active_ms), (4 * MIN, 5 * MIN));
        assert_eq!(p[0].last7_days.active_ms, 9 * MIN);
    }
}
