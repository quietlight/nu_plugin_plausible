//! The one HTTP call this plugin can make: a read-only Stats API query about
//! one site.
//!
//! The constraints are the point of the plugin, so they live here as
//! constants rather than flags: one endpoint, one site, capped rows and a
//! timeout. No command takes a site or a URL.

use std::time::Duration;

use chrono::{DateTime, Days, NaiveDate, Utc};
use chrono_tz::Tz;
use nu_protocol::{LabeledError, Span, Value};
use serde_json::{Value as Json, json};

const ENDPOINT: &str = "https://plausible.io/api/v2/query";

/// The only site the plugin asks about.
const SITE: &str = "fiordlandpacks.nz";

/// The site's reporting timezone in Plausible. Fixed here so "today" is right
/// whatever the clock of the sandbox this runs in is set to.
pub const TIMEZONE: Tz = chrono_tz::Pacific::Auckland;

/// Plausible's default page size; reaching it means rows were cut off.
pub const MAX_ROWS: usize = 10_000;

const TIMEOUT: Duration = Duration::from_secs(45);

/// Queries in flight at once.
const PARALLEL: usize = 6;

/// Where the key is read from, relative to `$HOME`. A file rather than an
/// environment variable, so an agent's nu script never sees the key in
/// `$env`.
const KEY_FILE: &str = ".config/plausible/api_key";

/// Fallback for interactive use when there is no key file.
pub const KEY_ENV: &str = "PLAUSIBLE_API_KEY";

const PRESETS: [&str; 11] = [
    "day", "24h", "7d", "28d", "30d", "91d", "month", "6mo", "12mo", "year", "all",
];

pub fn err(msg: impl Into<String>, span: Span) -> LabeledError {
    let msg = msg.into();
    LabeledError::new(msg.clone()).with_label(msg, span)
}

/// The API key: `~/.config/plausible/api_key`, else `$env.PLAUSIBLE_API_KEY`
/// as nu sees it.
pub fn api_key(env_value: Option<Value>, span: Span) -> Result<String, LabeledError> {
    if let Some(home) = std::env::var_os("HOME") {
        let path = std::path::Path::new(&home).join(KEY_FILE);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let key = text.trim();
            if !key.is_empty() {
                return Ok(key.to_string());
            }
        }
    }
    match env_value {
        Some(Value::String { val, .. }) if !val.trim().is_empty() => Ok(val.trim().to_string()),
        _ => Err(err("no Plausible API key", span).with_help(format!(
            "put a Stats API key in ~/{KEY_FILE} (preferred) or set ${KEY_ENV}"
        ))),
    }
}

// ── dates ───────────────────────────────────────────────────────────────────

pub fn now() -> DateTime<Tz> {
    Utc::now().with_timezone(&TIMEZONE)
}

/// The last complete day, NZ time.
pub fn yesterday() -> NaiveDate {
    now().date_naive() - Days::new(1)
}

/// Inclusive dates, as the API takes them.
pub fn dates(start: NaiveDate, end: NaiveDate) -> Json {
    json!([start.to_string(), end.to_string()])
}

pub fn times(start: DateTime<Tz>, end: DateTime<Tz>) -> Json {
    json!([start.to_rfc3339(), end.to_rfc3339()])
}

/// `7d` and friends, `2026-03-04`, or `2026-03-01..2026-03-04`.
pub fn parse_range(text: &str, span: Span) -> Result<Json, LabeledError> {
    if PRESETS.contains(&text) {
        return Ok(json!(text));
    }
    let (a, b) = text.split_once("..").unwrap_or((text, text));
    match (a.trim().parse::<NaiveDate>(), b.trim().parse::<NaiveDate>()) {
        (Ok(a), Ok(b)) if a <= b => Ok(dates(a, b)),
        _ => Err(
            err(format!("cannot read {text:?} as a range"), span).with_help(format!(
                "one of {}, a date (2026-03-04) or two (2026-03-01..2026-03-04)",
                PRESETS.join(", ")
            )),
        ),
    }
}

// ── queries ─────────────────────────────────────────────────────────────────

pub struct Query {
    pub metrics: Vec<String>,
    pub dimensions: Vec<String>,
    pub range: Json,
    pub filters: Vec<Json>,
    pub limit: usize,
}

impl Query {
    pub fn new(metrics: &[&str], dimensions: &[&str], range: &Json) -> Self {
        let own = |s: &[&str]| s.iter().map(|s| s.to_string()).collect();
        Query {
            metrics: own(metrics),
            dimensions: own(dimensions),
            range: range.clone(),
            filters: vec![],
            limit: MAX_ROWS,
        }
    }

    fn body(&self) -> Json {
        json!({
            "site_id": SITE,
            "metrics": self.metrics,
            "dimensions": self.dimensions,
            "date_range": self.range,
            "filters": self.filters,
            "pagination": { "limit": self.limit, "offset": 0 },
        })
    }
}

/// One result row, in the order the query asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub dimensions: Vec<String>,
    pub metrics: Vec<Json>,
}

impl Row {
    /// Metric `i` as a count; null (no data) is 0.
    pub fn count(&self, i: usize) -> i64 {
        self.metrics.get(i).and_then(Json::as_f64).unwrap_or(0.0) as i64
    }
}

pub struct Client {
    agent: ureq::Agent,
    key: String,
    span: Span,
}

impl Client {
    pub fn new(key: String, span: Span) -> Self {
        // Status codes come back as responses, not errors, so a 400 can
        // surface the API's own explanation.
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            // The OS trust store, as in nu_plugin_jev: sandbox proxies that
            // inject the key present their own CA, installed system-wide.
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        Client { agent, key, span }
    }

    pub fn run(&self, query: &Query) -> Result<Vec<Row>, LabeledError> {
        let span = self.span;
        let mut response = self
            .agent
            .post(ENDPOINT)
            .header("Authorization", &format!("Bearer {}", self.key))
            .send_json(query.body())
            .map_err(|e| err(format!("request to Plausible failed: {e}"), span))?;
        let status = response.status();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| err(format!("reading Plausible's reply failed: {e}"), span))?;
        let json: Option<Json> = serde_json::from_str(&text).ok();
        if !status.is_success() {
            let why = json
                .as_ref()
                .and_then(|j| j.get("error"))
                .and_then(Json::as_str)
                .unwrap_or(&text);
            return Err(err(format!("Plausible returned {status}"), span).with_help(why));
        }
        json.as_ref()
            .and_then(parse_rows)
            .ok_or_else(|| err("Plausible's reply is not in the expected shape", span))
    }

    /// Several queries, a few at a time; results in the order asked.
    pub fn run_all(&self, queries: &[Query]) -> Result<Vec<Vec<Row>>, LabeledError> {
        let mut out = Vec::with_capacity(queries.len());
        for chunk in queries.chunks(PARALLEL) {
            let results: Vec<_> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk.iter().map(|q| s.spawn(|| self.run(q))).collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join()
                            .unwrap_or_else(|_| Err(err("a query thread panicked", self.span)))
                    })
                    .collect()
            });
            for r in results {
                out.push(r?);
            }
        }
        Ok(out)
    }
}

fn parse_rows(reply: &Json) -> Option<Vec<Row>> {
    reply
        .get("results")?
        .as_array()?
        .iter()
        .map(|row| {
            Some(Row {
                dimensions: row
                    .get("dimensions")?
                    .as_array()?
                    .iter()
                    .map(|d| d.as_str().map_or_else(|| d.to_string(), String::from))
                    .collect(),
                metrics: row.get("metrics")?.as_array()?.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPAN: Span = Span::test_data();

    #[test]
    fn ranges() {
        assert_eq!(parse_range("7d", SPAN).unwrap(), json!("7d"));
        assert_eq!(
            parse_range("2026-03-04", SPAN).unwrap(),
            json!(["2026-03-04", "2026-03-04"])
        );
        assert_eq!(
            parse_range("2026-03-01..2026-03-04", SPAN).unwrap(),
            json!(["2026-03-01", "2026-03-04"])
        );
        for bad in ["", "8d", "2026-03-04..2026-03-01", "2026-13-01", "a..b"] {
            assert!(parse_range(bad, SPAN).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_query_is_about_the_one_site() {
        let body = Query::new(&["visitors"], &[], &json!("7d")).body();
        assert_eq!(body["site_id"], "fiordlandpacks.nz");
    }

    #[test]
    fn rows_parse_and_null_counts_as_zero() {
        let reply = json!({ "results": [{ "metrics": [3, null], "dimensions": ["NZ"] }] });
        let rows = parse_rows(&reply).unwrap();
        assert_eq!((rows[0].count(0), rows[0].count(1)), (3, 0));
        assert!(parse_rows(&json!({ "nope": 1 })).is_none());
    }
}
