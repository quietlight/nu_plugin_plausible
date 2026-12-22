//! The week in one record: this week against the one before and the same
//! weekdays last year.

use std::collections::HashMap;

use chrono::{Days, NaiveDate};
use nu_protocol::{LabeledError, Record, Span, Value, record};
use serde_json::Value as Json;

use crate::api::{self, Client, Query, Row};
use crate::visits;

/// 52 weeks, so Mondays are compared with Mondays.
pub const YEAR: Days = Days::new(364);

const TOTALS: [&str; 5] = [
    "visitors",
    "visits",
    "pageviews",
    "bounce_rate",
    "visit_duration",
];
const TOP: usize = 10;

/// Goals that mean someone may want a pack.
const LEADS: [&str; 3] = ["Contact Submit", "Order Now", "Buy Now"];

pub fn weekly(client: &Client, end: NaiveDate, span: Span) -> Result<Value, LabeledError> {
    let week = |end: NaiveDate| (end - Days::new(6), end);
    let periods = [week(end), week(end - Days::new(7)), week(end - YEAR)];
    let ranges = periods.map(|(a, b)| api::dates(a, b));

    let mut q = Vec::new();
    for r in &ranges {
        q.push(Query::new(&TOTALS, &[], r));
    }
    for dimension in [
        "event:goal",
        "visit:source",
        "visit:country_name",
        "event:page",
    ] {
        for r in &ranges {
            q.push(Query::new(&["visitors"], &[dimension], r));
        }
    }
    q.extend(visits::queries(&ranges[0]));
    let r = client.run_all(&q)?;

    let label = |(a, b): (NaiveDate, NaiveDate)| Value::string(format!("{a} to {b}"), span);
    let leads: Vec<_> = visits::assemble(&r[15], &r[16], &r[17], span)?
        .into_iter()
        .filter(|v| v.has_goal(&LEADS))
        .collect();
    Ok(Value::record(
        record! {
            "this_week" => label(periods[0]),
            "previous_week" => label(periods[1]),
            "last_year" => label(periods[2]),
            "totals" => totals(&r[0..3], span),
            "goals" => compare("goal", &r[3..6], usize::MAX, span),
            "sources" => compare("source", &r[6..9], TOP, span),
            "countries" => compare("country", &r[9..12], TOP, span),
            "pages" => compare("page", &r[12..15], TOP, span),
            "lead_visits" => visits::table(&leads, false, span),
        },
        span,
    ))
}

const COLUMNS: [&str; 3] = ["this_week", "previous_week", "last_year"];

fn totals(periods: &[Vec<Row>], span: Span) -> Value {
    let rows = TOTALS
        .iter()
        .enumerate()
        .map(|(i, metric)| {
            let name = match *metric {
                "bounce_rate" => "bounce_rate_percent",
                "visit_duration" => "visit_seconds",
                m => m,
            };
            let mut row = record! { "metric" => Value::string(name, span) };
            for (column, rows) in COLUMNS.iter().zip(periods) {
                let n = rows.first().map_or(0, |r| r.count(i));
                row.push(*column, Value::int(n, span));
            }
            Value::record(row, span)
        })
        .collect();
    Value::list(rows, span)
}

/// Visitors per name in each period: the top `limit` by this week, then by
/// the earlier periods, so something that dropped to nothing still shows.
fn compare(name: &str, periods: &[Vec<Row>], limit: usize, span: Span) -> Value {
    let mut counts: HashMap<&str, [i64; 3]> = HashMap::new();
    for (i, rows) in periods.iter().enumerate() {
        for row in rows {
            counts.entry(&row.dimensions[0]).or_default()[i] = row.count(0);
        }
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let rows = counts
        .into_iter()
        .take(limit)
        .map(|(key, n)| {
            let mut row = Record::new();
            row.push(name, Value::string(key, span));
            for (column, n) in COLUMNS.iter().zip(n) {
                row.push(*column, Value::int(n, span));
            }
            Value::record(row, span)
        })
        .collect();
    Value::list(rows, span)
}

/// Daily visitors over inclusive dates; days Plausible leaves out are 0.
pub fn fill_days(rows: &[Row], start: NaiveDate, end: NaiveDate) -> Vec<f64> {
    let by_day: HashMap<&str, i64> = rows
        .iter()
        .map(|r| (r.dimensions[0].as_str(), r.count(0)))
        .collect();
    start
        .iter_days()
        .take_while(|d| *d <= end)
        .map(|d| *by_day.get(d.to_string().as_str()).unwrap_or(&0) as f64)
        .collect()
}

pub fn daily(start: NaiveDate, end: NaiveDate) -> Query {
    let range: Json = api::dates(start, end);
    Query::new(&["visitors"], &["time:day"], &range)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(name: &str, n: i64) -> Row {
        Row {
            dimensions: vec![name.into()],
            metrics: vec![json!(n)],
        }
    }

    #[test]
    fn compare_keeps_what_disappeared() {
        let span = Span::test_data();
        let t = compare(
            "source",
            &[vec![row("Google", 5)], vec![row("Bing", 9)], vec![]],
            10,
            span,
        );
        let rows = t.as_list().unwrap();
        let get = |i: usize, c: &str| rows[i].as_record().unwrap().get(c).unwrap().clone();
        assert_eq!(get(0, "source").as_str().unwrap(), "Google");
        assert_eq!(get(1, "source").as_str().unwrap(), "Bing");
        assert_eq!(get(1, "this_week").as_int().unwrap(), 0);
        assert_eq!(get(1, "previous_week").as_int().unwrap(), 9);
    }

    #[test]
    fn missing_days_are_zero() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let days = fill_days(
            &[row("2026-12-01", 4), row("2026-12-03", 6)],
            d("2026-12-01"),
            d("2026-12-04"),
        );
        assert_eq!(days, [4.0, 0.0, 6.0, 0.0]);
    }
}
