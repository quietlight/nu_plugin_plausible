//! `nu_plugin_plausible`: fiordlandpacks.nz's Plausible stats as nu commands.
//!
//! ```nu
//! plausible chart | save -f visitors.png
//! plausible report
//! plausible visits --around 'Wed, 4 Mar 2026 10:31:07 +1300'
//! ```
//!
//! The plugin is a narrow capability: one read-only endpoint, one site. See
//! `api.rs` for the limits.

use chrono::{DateTime, Days, FixedOffset, TimeDelta};
use nu_plugin::{EngineInterface, EvaluatedCall, Plugin, SimplePluginCommand};
use nu_protocol::{
    Category, Example, LabeledError, Record, Signature, Span, SyntaxShape, Type, Value,
};
use serde_json::{Value as Json, json};

mod api;
mod chart;
mod report;
mod visits;

pub struct PlausiblePlugin;

impl Plugin for PlausiblePlugin {
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").into()
    }

    fn commands(&self) -> Vec<Box<dyn nu_plugin::PluginCommand<Plugin = Self>>> {
        vec![
            Box::new(Plausible),
            Box::new(Chart),
            Box::new(Report),
            Box::new(Visits),
            Box::new(Stats),
        ]
    }
}

fn signature(name: &str, output: Type) -> Signature {
    Signature::build(name)
        .input_output_type(Type::Nothing, output)
        .category(Category::Custom("plausible".into()))
}

fn client(engine: &EngineInterface, call: &EvaluatedCall) -> Result<api::Client, LabeledError> {
    let key = api::api_key(engine.get_env_var(api::KEY_ENV)?, call.head)?;
    Ok(api::Client::new(key, call.head))
}

fn range(call: &EvaluatedCall) -> Result<Json, LabeledError> {
    let text: Option<String> = call.get_flag("range")?;
    api::parse_range(text.as_deref().unwrap_or("7d"), call.head)
}

const RANGE_HELP: &str = "day (today so far), 24h, 7d, 28d, 30d, 91d, month (this month so far), 6mo, 12mo, year (this year so far), all, one date (2026-03-04) or two (2026-03-01..2026-03-31). 7d to 91d end yesterday. Default 7d.";

// ── plausible ───────────────────────────────────────────────────────────────

pub struct Plausible;

impl SimplePluginCommand for Plausible {
    type Plugin = PlausiblePlugin;

    fn name(&self) -> &str {
        "plausible"
    }

    fn description(&self) -> &str {
        "Read the visitor statistics of the website fiordlandpacks.nz, from Plausible Analytics."
    }

    fn extra_description(&self) -> &str {
        r#"Plausible (https://plausible.io) is a privacy-friendly web analytics service: it
counts visits without cookies or visitor ids. This plugin reads the statistics
of one website, fiordlandpacks.nz. It cannot change anything or read other sites.

WHICH COMMAND
  plausible report   how the last 7 days went, compared with earlier weeks
  plausible chart    a graph of visitor numbers, as a PNG image
  plausible visits   what individual visitors probably did, page by page
  plausible stats    any other question: counts by source, page, country, day...
Run `help` on any of them, e.g. `help plausible report`.

WORDS USED
  visitor  one person (approximately), counted once in the period
  visit    one sitting on the site; ends after 30 minutes without activity
  goal     an action the site records, such as sending the contact form
  source   where a visitor came from, such as Google; "Direct / None" = unknown

All dates and times are New Zealand time.

Setup: put a Plausible "Stats API" key in the file ~/.config/plausible/api_key.
If there is no file, $env.PLAUSIBLE_API_KEY is used. Plausible allows 600
requests an hour: report uses 18, visits 3 to 5, chart 2, stats 1."#
    }

    fn signature(&self) -> Signature {
        Signature::build(self.name()).category(Category::Custom("plausible".into()))
    }

    fn run(
        &self,
        _plugin: &PlausiblePlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _input: &Value,
    ) -> Result<Value, LabeledError> {
        Ok(Value::string(engine.get_help()?, call.head))
    }
}

// ── plausible chart ─────────────────────────────────────────────────────────

pub struct Chart;

impl SimplePluginCommand for Chart {
    type Plugin = PlausiblePlugin;

    fn name(&self) -> &str {
        "plausible chart"
    }

    fn description(&self) -> &str {
        "Draw a graph of daily visitors compared with last year. Returns a PNG image; pipe it to `save -f visitors.png`."
    }

    fn extra_description(&self) -> &str {
        r#"Draws two lines: unique visitors per day over the last --days days, and over the
same weekdays 52 weeks earlier. Each point is the average of that day and the 6
before it, which smooths out weekends. Today is left out because it is not over.

The result is the image itself (binary), so save it to a file. It is 1520 x 880
pixels on a white background, about 40 kB, and suits an email."#
    }

    fn signature(&self) -> Signature {
        signature(self.name(), Type::Binary).named(
            "days",
            SyntaxShape::Int,
            "How many days to show, 7 to 365. Default 30.",
            Some('d'),
        )
    }

    fn examples(&self) -> Vec<Example<'_>> {
        vec![Example {
            example: "plausible chart | save -f visitors.png",
            description: "Save a graph of the last 30 days",
            result: None,
        }]
    }

    fn run(
        &self,
        _plugin: &PlausiblePlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _input: &Value,
    ) -> Result<Value, LabeledError> {
        let span = call.head;
        let days: i64 = call.get_flag("days")?.unwrap_or(30);
        if !(7..=365).contains(&days) {
            return Err(api::err(
                format!("--days must be 7 to 365, got {days}"),
                span,
            ));
        }
        let end = api::yesterday();
        // The first average needs the days before it.
        let start = end - Days::new(days as u64 + chart::WINDOW as u64 - 2);
        let (end_then, start_then) = (end - report::YEAR, start - report::YEAR);
        let r = client(engine, call)?.run_all(&[
            report::daily(start, end),
            report::daily(start_then, end_then),
        ])?;
        let now = chart::moving_average(&report::fill_days(&r[0], start, end));
        let then = chart::moving_average(&report::fill_days(&r[1], start_then, end_then));
        chart::png(&chart::svg(&now, &then, end))
            .map(|png| Value::binary(png, span))
            .map_err(|e| api::err(format!("drawing the chart failed: {e}"), span))
    }
}

// ── plausible report ────────────────────────────────────────────────────────

pub struct Report;

impl SimplePluginCommand for Report {
    type Plugin = PlausiblePlugin;

    fn name(&self) -> &str {
        "plausible report"
    }

    fn description(&self) -> &str {
        "Summarise the last 7 days on the website, compared with the week before and last year. Pipe to `to yaml` to read it all."
    }

    fn extra_description(&self) -> &str {
        r#"Covers the last 7 complete days, ending yesterday. Every table has the columns
this_week, previous_week (the 7 days before) and last_year (the same weekdays 52
weeks ago).

RESULT: a record with these fields
  this_week, previous_week, last_year   the dates each column covers
  totals       visitors, visits, pageviews,
               bounce_rate_percent (visits that saw one page and left),
               visit_seconds (average length of a visit)
  goals        visitors who did each action:
                 25 Classic, 55 Alpine ...  clicked that pack on the home page
                 Shop ...                   clicked that item in the shop list
                 Buy Now, Order Now         pressed that button in the pack builder
                 Contact Submit             sent the contact form
                 Outbound Link: Click       followed a link to another site
  sources      top 10 places visitors came from
  countries    top 10 countries
  pages        top 10 pages, by visitors
  lead_visits  each visit that included Contact Submit, Order Now or Buy Now;
               columns as in `help plausible visits`
Numbers are visitors unless named otherwise.

When the counts are small, a change of a few visitors is chance, not a trend."#
    }

    fn signature(&self) -> Signature {
        signature(self.name(), Type::record())
    }

    fn examples(&self) -> Vec<Example<'_>> {
        vec![
            Example {
                example: "plausible report | to yaml",
                description: "Read the whole report",
                result: None,
            },
            Example {
                example: "plausible report | get goals",
                description: "Just one table",
                result: None,
            },
        ]
    }

    fn run(
        &self,
        _plugin: &PlausiblePlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _input: &Value,
    ) -> Result<Value, LabeledError> {
        report::weekly(&client(engine, call)?, api::yesterday(), call.head)
    }
}

// ── plausible visits ────────────────────────────────────────────────────────

pub struct Visits;

impl SimplePluginCommand for Visits {
    type Plugin = PlausiblePlugin;

    fn name(&self) -> &str {
        "plausible visits"
    }

    fn description(&self) -> &str {
        "List individual visits: when, from where, pages seen, actions taken. Can find who was on the site when an email was sent. Pipe to `to yaml`."
    }

    fn extra_description(&self) -> &str {
        r#"Shows one row per visit: where the person was, what they used, the pages they saw
and the actions they took. Choose the visits in one of two ways:
  --range   everything in a period (default: the last 7 complete days)
  --around  only people active near one moment, e.g. when an email was sent

RESULT: a table with these columns
  hour       the hour the visit began; "10:00 to 11:00" if it ran into the next
  place      city and country, estimated from the network address
  device     type of device, operating system, browser
  source     where they came from; "Direct / None" = unknown
  seconds    length of the visit; 0 = one page, then nothing more
  pages      pages seen; "/map x3" = viewed 3 times. The first page is first and
             the last is last, but the order in between is not known
  exit       the last page
  goals      actions taken, such as Contact Submit (`help plausible report`
             lists them)
  visitors   normally 1. More means several similar people share this row
  in_window  only with --around: the pages and actions within the time window

THIS IS AN ESTIMATE
  Plausible does not identify visitors. This command groups its hourly counts by
  place, device, browser, source and first page, which on a quiet site nearly
  always separates one person from another. So:
  - A Contact Submit at the time an email was sent is a likely match, not proof.
  - No match means nothing: ad blockers hide some visitors.
  - Place can be wrong, especially on mobile networks and VPNs.
  Keep any link between a named person and a visit private.

TIMES
  --around takes a nu date or text. Text must include a UTC offset, as an email's
  Date header does; New Zealand is +1300 in summer and +1200 in winter."#
    }

    fn signature(&self) -> Signature {
        signature(self.name(), Type::table())
            .named(
                "range",
                SyntaxShape::String,
                format!("Period to list: {RANGE_HELP} Long periods can be too much to list."),
                Some('r'),
            )
            .named(
                "around",
                SyntaxShape::OneOf(vec![SyntaxShape::DateTime, SyntaxShape::String]),
                "List only people active near this moment, e.g. 'Wed, 4 Mar 2026 10:31:07 +1300'. Use instead of --range.",
                Some('a'),
            )
            .named(
                "window",
                SyntaxShape::Duration,
                "How far before and after --around to look, 1min to 6hr. Default 5min.",
                Some('w'),
            )
    }

    fn examples(&self) -> Vec<Example<'_>> {
        vec![
            Example {
                example: "plausible visits --around 'Wed, 4 Mar 2026 10:31:07 +1300' | to yaml",
                description: "Who was on the site when an email was sent, using its Date header",
                result: None,
            },
            Example {
                example: "plausible visits --range 30d | where {|v| 'Contact Submit' in $v.goals } | to yaml",
                description: "Visits in the last 30 days that sent the contact form",
                result: None,
            },
        ]
    }

    fn run(
        &self,
        _plugin: &PlausiblePlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _input: &Value,
    ) -> Result<Value, LabeledError> {
        let span = call.head;
        let window: Option<i64> = call.get_flag("window")?;
        let Some(moment) = call.get_flag::<Value>("around")? else {
            if window.is_some() {
                return Err(api::err("--window needs --around", span));
            }
            let found = visits::list(&client(engine, call)?, &range(call)?, span)?;
            return Ok(visits::table(&found, false, span));
        };
        if call.get_flag::<String>("range")?.is_some() {
            return Err(api::err("use --around or --range, not both", span));
        }
        let window = window.map_or(TimeDelta::minutes(5), TimeDelta::nanoseconds);
        if window < TimeDelta::minutes(1) || window > TimeDelta::hours(6) {
            return Err(api::err("--window must be 1min to 6hr", span));
        }
        let moment = moment_of(&moment)?.with_timezone(&api::TIMEZONE);
        let found = visits::around(&client(engine, call)?, moment, window, span)?;
        Ok(visits::table(&found, true, span))
    }
}

// ── plausible stats ─────────────────────────────────────────────────────────

pub struct Stats;

impl SimplePluginCommand for Stats {
    type Plugin = PlausiblePlugin;

    fn name(&self) -> &str {
        "plausible stats"
    }

    fn description(&self) -> &str {
        "Count visitors, pageviews and more, split by source, page, country, device, day and so on. Returns a table."
    }

    fn extra_description(&self) -> &str {
        r#"Choose what to count (METRICS), how to split it (--by), which visits to include
(--where) and the period (--range).

RESULT: a table with one column per --by name, then one per metric. The highest
counts come first, or the oldest first when split by time. Periods with no
visitors are left out rather than shown as 0.

METRICS (default: visitors)
  visitors, visits, pageviews
  events           pageviews plus actions
  bounce_rate      percent of visits that saw one page and left
  visit_duration   average length in seconds
  views_per_visit  pages per visit (whole site or by time only)
  percentage       share of all visitors (needs --by)
  time_on_page     average seconds; scroll_depth: percent of the page seen
                   (both need page in --by or --where)
  conversion_rate  percent of visitors who did it (needs goal in --by or --where)

NAMES for --by and --where
  page, goal, entry_page, exit_page
  source, referrer, channel, utm_source, utm_medium, utm_campaign
  country_name, region_name, city_name
  device (Desktop, Laptop, Tablet, Mobile), os, browser
  props:url        the address, for the goal 'Outbound Link: Click'
  hour, day, week, month   for --by only

--where is a record; every entry must match:
  {page: /pack-orders}           exactly this
  {device: [Mobile Tablet]}      any of these
  {source: ~Google}              contains this text

Plausible refuses some combinations, such as bounce_rate by goal. The error says
which two do not go together; ask for them separately."#
    }

    fn signature(&self) -> Signature {
        signature(self.name(), Type::table())
            .rest(
                "metrics",
                SyntaxShape::String,
                "What to count, e.g. visitors bounce_rate. See METRICS above.",
            )
            .named(
                "by",
                SyntaxShape::List(Box::new(SyntaxShape::String)),
                "Split the counts by these names, e.g. [source device].",
                Some('b'),
            )
            .named(
                "where",
                SyntaxShape::record(),
                "Count only matching visits, e.g. {page: /pack-orders, device: [Mobile Tablet]}.",
                Some('f'),
            )
            .named(
                "range",
                SyntaxShape::String,
                format!("Period to count: {RANGE_HELP}"),
                Some('r'),
            )
            .named(
                "limit",
                SyntaxShape::Int,
                "Most rows to return, 1 to 10000. Default 100.",
                Some('n'),
            )
    }

    fn examples(&self) -> Vec<Example<'_>> {
        vec![
            Example {
                example: "plausible stats visitors bounce_rate --by [source] --range 30d",
                description: "Where visitors came from in the last 30 days, and how many left at once",
                result: None,
            },
            Example {
                example: "plausible stats --by [goal] --where {source: ~Google} --range 91d",
                description: "What visitors from Google did in the last 91 days",
                result: None,
            },
            Example {
                example: "plausible stats --by [day] --range 2026-03-01..2026-03-31",
                description: "Visitors on each day of a month",
                result: None,
            },
            Example {
                example: "plausible stats --by [source] --where {goal: 'Contact Submit'} --range 12mo",
                description: "Where people who sent the contact form came from",
                result: None,
            },
        ]
    }

    fn run(
        &self,
        _plugin: &PlausiblePlugin,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _input: &Value,
    ) -> Result<Value, LabeledError> {
        let span = call.head;
        let mut metrics: Vec<String> = call.rest(0)?;
        if metrics.is_empty() {
            metrics.push("visitors".into());
        }
        let by: Vec<String> = call.get_flag("by")?.unwrap_or_default();
        let limit: i64 = call.get_flag("limit")?.unwrap_or(100);
        if !(1..=api::MAX_ROWS as i64).contains(&limit) {
            return Err(api::err(
                format!("--limit must be 1 to {}, got {limit}", api::MAX_ROWS),
                span,
            ));
        }
        let query = api::Query {
            metrics,
            dimensions: by.iter().map(|d| dimension(d)).collect(),
            range: range(call)?,
            filters: call
                .get_flag::<Record>("where")?
                .map_or(Ok(vec![]), |r| filters(&r))?,
            limit: limit as usize,
        };
        let rows = client(engine, call)?.run(&query)?;
        let table = rows
            .iter()
            .map(|row| {
                let mut record = Record::new();
                for (name, v) in by.iter().zip(&row.dimensions) {
                    record.push(name.clone(), Value::string(v, span));
                }
                for (name, v) in query.metrics.iter().zip(&row.metrics) {
                    record.push(name.clone(), number(v, span));
                }
                Value::record(record, span)
            })
            .collect();
        Ok(Value::list(table, span))
    }
}

/// A nu date, or text with a UTC offset: an email's Date header or ISO 8601.
/// Text without an offset is refused rather than guessed at.
fn moment_of(value: &Value) -> Result<DateTime<FixedOffset>, LabeledError> {
    match value {
        Value::Date { val, .. } => Ok(*val),
        Value::String { val, .. } => DateTime::parse_from_rfc2822(val.trim())
            .or_else(|_| DateTime::parse_from_rfc3339(val.trim()))
            .map_err(|_| {
                api::err("cannot read this as a time with a UTC offset", value.span()).with_help(
                    "e.g. 'Wed, 4 Mar 2026 10:31:07 +1300' or '2026-03-04T10:31:07+13:00'",
                )
            }),
        v => Err(api::err("--around takes a date or text", v.span())),
    }
}

/// `page` -> `event:page`, `day` -> `time:day`, `source` -> `visit:source`.
/// Full API names pass through.
fn dimension(name: &str) -> String {
    match name {
        "page" | "goal" => format!("event:{name}"),
        "hour" | "day" | "week" | "month" => format!("time:{name}"),
        n if n.starts_with("props:") => format!("event:{n}"),
        n if n.contains(':') => n.into(),
        n => format!("visit:{n}"),
    }
}

/// `{page: /x, source: [A B], city_name: ~Dun}` -> API filters, all required.
fn filters(record: &Record) -> Result<Vec<Json>, LabeledError> {
    record
        .iter()
        .map(|(name, value)| {
            let values: Vec<String> = match value {
                Value::List { vals, .. } => vals
                    .iter()
                    .map(|v| v.coerce_string().map_err(LabeledError::from))
                    .collect::<Result<_, _>>()?,
                v => vec![v.coerce_string()?],
            };
            let contains = values.iter().filter(|v| v.starts_with('~')).count();
            let operator = match contains {
                0 => "is",
                n if n == values.len() => "contains",
                _ => {
                    return Err(api::err(
                        format!("{name}: mix of exact and ~contains values"),
                        value.span(),
                    ));
                }
            };
            let values: Vec<&str> = values.iter().map(|v| v.trim_start_matches('~')).collect();
            Ok(json!([operator, dimension(name), values]))
        })
        .collect()
}

fn number(v: &Json, span: Span) -> Value {
    match (v.as_i64(), v.as_f64()) {
        (Some(i), _) => Value::int(i, span),
        (_, Some(f)) => Value::float(f, span),
        _ => Value::nothing(span),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nu_protocol::record;

    #[test]
    fn dimension_names() {
        assert_eq!(dimension("page"), "event:page");
        assert_eq!(dimension("day"), "time:day");
        assert_eq!(dimension("source"), "visit:source");
        assert_eq!(dimension("props:url"), "event:props:url");
        assert_eq!(dimension("visit:os"), "visit:os");
    }

    #[test]
    fn moments_need_an_offset() {
        let at = |s: &str| moment_of(&Value::test_string(s)).map(|d| d.timestamp());
        let expected = at("2026-03-04T10:31:07+13:00").unwrap();
        assert_eq!(at("Wed, 4 Mar 2026 10:31:07 +1300").unwrap(), expected);
        assert_eq!(at("Tue, 3 Mar 2026 21:31:07 +0000").unwrap(), expected);
        assert!(at("2026-03-04T10:31:07").is_err());
        assert!(at("yesterday").is_err());
    }

    #[test]
    fn filter_forms() {
        let v = Value::test_string;
        let f = filters(&record! {
            "page" => v("/pack-orders"),
            "city_name" => v("~Dun"),
            "device" => Value::test_list(vec![v("Mobile"), v("Tablet")]),
        })
        .unwrap();
        assert_eq!(f[0], json!(["is", "event:page", ["/pack-orders"]]));
        assert_eq!(f[1], json!(["contains", "visit:city_name", ["Dun"]]));
        assert_eq!(f[2], json!(["is", "visit:device", ["Mobile", "Tablet"]]));
        let mixed = record! { "os" => Value::test_list(vec![v("~i"), v("Mac")]) };
        assert!(filters(&mixed).is_err());
    }
}
