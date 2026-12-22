//! Likely individual visits, pieced together from Plausible's aggregates.
//!
//! Plausible has no visitor ids. But on a quiet site, the
//! combination of hour, place, device, browser, source and entry page is
//! nearly always one person, so rows that share it are joined into a visit.
//! Two alike visitors in one hour blur together; `visitors` above 1 says so.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, NaiveDateTime, TimeDelta, Timelike};
use chrono_tz::Tz;
use nu_protocol::{LabeledError, Span, Value, record};
use serde_json::Value as Json;

use crate::api::{self, Client, Query, Row};

/// What tells one visit from another, besides the hour.
const TRAITS: [&str; 7] = [
    "visit:country_name",
    "visit:city_name",
    "visit:device",
    "visit:os",
    "visit:browser",
    "visit:source",
    "visit:entry_page",
];
const ENTRY: usize = 6;

type Traits = Vec<String>;

/// How far either side of `--around` to look for the rest of the visit.
const BEFORE: TimeDelta = TimeDelta::hours(12);
const AFTER: TimeDelta = TimeDelta::hours(3);

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Visit {
    traits: Traits,
    first: NaiveDateTime,
    last: NaiveDateTime,
    visitors: i64,
    /// Sessions Plausible counted, and their total seconds.
    sessions: i64,
    seconds: i64,
    exit: Option<String>,
    pages: BTreeMap<String, i64>,
    goals: BTreeMap<String, ()>,
    in_window: Vec<String>,
}

enum Kind {
    Page,
    Goal,
    Session,
}

/// One set of traits' rows, by hour.
type Hours<'a> = BTreeMap<NaiveDateTime, Vec<(Kind, &'a str, &'a Row)>>;

/// Hour, traits, then `last`.
fn query(metrics: &[&str], last: &str, range: &Json) -> Query {
    let mut dimensions = vec!["time:hour"];
    dimensions.extend(TRAITS);
    dimensions.push(last);
    Query::new(metrics, &dimensions, range)
}

fn page_query(range: &Json) -> Query {
    query(&["visitors", "pageviews"], "event:page", range)
}

fn goal_query(range: &Json) -> Query {
    // `events` cannot be asked for alongside the entry page, so no counts.
    query(&["visitors"], "event:goal", range)
}

/// The three queries `assemble` needs, in its order.
pub fn queries(range: &Json) -> Vec<Query> {
    vec![
        page_query(range),
        goal_query(range),
        query(&["visits", "visit_duration"], "visit:exit_page", range),
    ]
}

fn split(row: &Row, span: Span) -> Result<(NaiveDateTime, Traits, &str), LabeledError> {
    let bad = || api::err("unexpected row in Plausible's reply", span);
    let [hour, traits @ .., last] = row.dimensions.as_slice() else {
        return Err(bad());
    };
    let hour = NaiveDateTime::parse_from_str(hour, "%Y-%m-%d %H:%M:%S").map_err(|_| bad())?;
    Ok((hour, traits.to_vec(), last))
}

/// Join page, goal and session rows into visits, oldest first. Rows with the
/// same traits belong together while their hours are the same or adjacent.
pub fn assemble(
    pages: &[Row],
    goals: &[Row],
    sessions: &[Row],
    span: Span,
) -> Result<Vec<Visit>, LabeledError> {
    if [pages, goals, sessions]
        .iter()
        .any(|r| r.len() >= api::MAX_ROWS)
    {
        return Err(api::err("too many visits to list", span).with_help("use a shorter --range"));
    }
    let mut groups: BTreeMap<Traits, Hours> = BTreeMap::new();
    for (rows, kind) in [
        (pages, (|| Kind::Page) as fn() -> Kind),
        (goals, || Kind::Goal),
        (sessions, || Kind::Session),
    ] {
        for row in rows {
            let (hour, traits, last) = split(row, span)?;
            let hours = groups.entry(traits).or_default();
            hours.entry(hour).or_default().push((kind(), last, row));
        }
    }

    let mut visits = Vec::new();
    for (traits, hours) in groups {
        let mut current: Option<Visit> = None;
        for (hour, items) in hours {
            if let Some(v) = current.take_if(|v| hour - v.last > TimeDelta::hours(1)) {
                visits.push(v);
            }
            let v = current.get_or_insert_with(|| Visit {
                traits: traits.clone(),
                first: hour,
                ..Visit::default()
            });
            v.last = hour;
            for (kind, name, row) in items {
                match kind {
                    Kind::Page => {
                        v.visitors = v.visitors.max(row.count(0));
                        // No views: still reading a page opened last hour.
                        if row.count(1) > 0 {
                            *v.pages.entry(name.into()).or_default() += row.count(1);
                        }
                    }
                    Kind::Goal => {
                        v.visitors = v.visitors.max(row.count(0));
                        v.goals.insert(name.into(), ());
                    }
                    Kind::Session => {
                        v.sessions += row.count(0);
                        v.seconds += row.count(0) * row.count(1);
                        v.exit = Some(name.into());
                    }
                }
            }
        }
        visits.extend(current);
    }
    visits.retain(|v| !v.pages.is_empty() || !v.goals.is_empty());
    visits.sort_by(|a, b| (a.first, &a.traits).cmp(&(b.first, &b.traits)));
    Ok(visits)
}

/// Visits over a range.
pub fn list(client: &Client, range: &Json, span: Span) -> Result<Vec<Visit>, LabeledError> {
    let r = client.run_all(&queries(range))?;
    assemble(&r[0], &r[1], &r[2], span)
}

/// Visits that did something within `window` of a moment, each shown whole.
pub fn around(
    client: &Client,
    moment: DateTime<Tz>,
    window: TimeDelta,
    span: Span,
) -> Result<Vec<Visit>, LabeledError> {
    let now = api::now();
    let (from, to) = (moment - window, (moment + window).min(now));
    if from >= now {
        return Err(api::err("--around is in the future", span));
    }
    let narrow = api::times(from, to);
    let wide = api::times(from - BEFORE, (to + AFTER).min(now));
    let mut q = queries(&wide);
    q.push(page_query(&narrow));
    q.push(goal_query(&narrow));
    let r = client.run_all(&q)?;
    let visits = assemble(&r[0], &r[1], &r[2], span)?;
    pick(
        visits,
        &r[3],
        &r[4],
        from.naive_local(),
        to.naive_local(),
        span,
    )
}

/// Keep the visits seen in the window, noting what they did in it.
fn pick(
    visits: Vec<Visit>,
    pages: &[Row],
    goals: &[Row],
    from: NaiveDateTime,
    to: NaiveDateTime,
    span: Span,
) -> Result<Vec<Visit>, LabeledError> {
    let mut seen: BTreeMap<Traits, Vec<String>> = BTreeMap::new();
    let mut dup = HashSet::new();
    for row in goals.iter().chain(pages) {
        let (_, traits, name) = split(row, span)?;
        if dup.insert((traits.clone(), name.to_string())) {
            seen.entry(traits).or_default().push(name.into());
        }
    }
    Ok(visits
        .into_iter()
        .filter(|v| v.first <= to && v.last + TimeDelta::hours(1) > from)
        .filter_map(|mut v| {
            v.in_window = seen.get(&v.traits)?.clone();
            Some(v)
        })
        .collect())
}

fn time_label(v: &Visit) -> String {
    let first = v.first.format("%Y-%m-%d %H:00");
    if v.last == v.first {
        first.to_string()
    } else {
        format!("{first} to {:02}:00", v.last.hour())
    }
}

impl Visit {
    pub fn has_goal(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.goals.contains_key(*n))
    }

    /// Entry page first, exit page last, the rest by views. Plausible does
    /// not give the order in between.
    fn page_list(&self) -> Vec<String> {
        let mut pages: Vec<_> = self.pages.iter().collect();
        let entry = &self.traits[ENTRY];
        pages.sort_by_key(|(page, views)| {
            let place = if *page == entry {
                0
            } else if Some(*page) == self.exit.as_ref() {
                2
            } else {
                1
            };
            (place, -**views)
        });
        pages
            .into_iter()
            .map(|(page, views)| match views {
                1 => page.clone(),
                n => format!("{page} x{n}"),
            })
            .collect()
    }

    pub fn value(&self, windowed: bool, span: Span) -> Value {
        let s = |s: String| Value::string(s, span);
        let list = |v: Vec<String>| Value::list(v.into_iter().map(s).collect(), span);
        let join = |parts: &[usize]| {
            let parts: Vec<&str> = parts
                .iter()
                .map(|i| self.traits[*i].as_str())
                .filter(|p| !p.is_empty())
                .collect();
            s(parts.join(", "))
        };
        let mut record = record! {
            "hour" => s(time_label(self)),
            "place" => join(&[1, 0]),
            "device" => join(&[2, 3, 4]),
            "source" => join(&[5]),
            "seconds" => match self.sessions {
                0 => Value::nothing(span),
                n => Value::int(self.seconds / n, span),
            },
            "pages" => list(self.page_list()),
            "exit" => self.exit.clone().map_or_else(|| Value::nothing(span), s),
            "goals" => list(self.goals.keys().cloned().collect()),
            "visitors" => Value::int(self.visitors, span),
        };
        if windowed {
            record.push("in_window", list(self.in_window.clone()));
        }
        Value::record(record, span)
    }
}

pub fn table(visits: &[Visit], windowed: bool, span: Span) -> Value {
    Value::list(
        visits.iter().map(|v| v.value(windowed, span)).collect(),
        span,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPAN: Span = Span::test_data();

    fn row(hour: &str, city: &str, last: &str, metrics: &[i64]) -> Row {
        let d = [
            &format!("2026-03-04 {hour}:00:00"),
            "New Zealand",
            city,
            "Mobile",
            "iOS",
            "Safari",
            "Google",
            "/",
            last,
        ];
        Row {
            dimensions: d.iter().map(|s| s.to_string()).collect(),
            metrics: metrics.iter().map(|m| json!(m)).collect(),
        }
    }

    fn sample() -> Vec<Visit> {
        assemble(
            &[
                row("10", "Dunedin", "/pack-orders", &[1, 2]),
                row("10", "Dunedin", "/", &[1, 5]),
                row("10", "Dunedin", "/pages/faq", &[1, 1]),
                row("11", "Dunedin", "/pack-orders", &[1, 0]),
                row("15", "Dunedin", "/", &[1, 1]),
                row("10", "Nelson", "/", &[2, 2]),
            ],
            &[row("10", "Dunedin", "Contact Submit", &[1])],
            &[
                row("11", "Dunedin", "/pack-orders", &[1, 300]),
                row("15", "Dunedin", "/", &[1, 0]),
            ],
            SPAN,
        )
        .unwrap()
    }

    #[test]
    fn adjacent_hours_join_and_later_ones_do_not() {
        let v = sample();
        assert_eq!(v.len(), 3);
        assert_eq!(time_label(&v[0]), "2026-03-04 10:00 to 11:00");
        assert_eq!(v[0].page_list(), ["/ x5", "/pages/faq", "/pack-orders x2"]);
        assert_eq!((v[0].seconds, v[0].sessions), (300, 1));
        assert!(v[0].has_goal(&["Contact Submit"]));
        assert_eq!(v[1].visitors, 2);
        assert_eq!(time_label(&v[2]), "2026-03-04 15:00");
    }

    #[test]
    fn a_window_keeps_only_visits_seen_in_it() {
        let at = |t: &str| format!("2026-03-04T{t}").parse::<NaiveDateTime>().unwrap();
        let picked = pick(
            sample(),
            &[row("10", "Dunedin", "/pages/faq", &[1, 1])],
            &[row("10", "Dunedin", "Contact Submit", &[1])],
            at("10:20:00"),
            at("10:40:00"),
            SPAN,
        )
        .unwrap();
        // Dunedin at 15:00 has the same traits but is outside the window.
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].in_window, ["Contact Submit", "/pages/faq"]);
    }
}
