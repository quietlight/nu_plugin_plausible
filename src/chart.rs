//! `plausible chart`: unique visitors, 7-day moving average, this year over
//! last, as a PNG for an email. Drawn as SVG, rasterised by resvg with an
//! embedded font, so it looks the same on a machine with no fonts.

use std::fmt::Write;

use chrono::{Days, NaiveDate};
use resvg::{tiny_skia, usvg};

const REGULAR: &[u8] = include_bytes!("../fonts/LiberationSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../fonts/LiberationSans-Bold.ttf");

pub const WINDOW: usize = 7;

const W: f64 = 760.0;
const H: f64 = 440.0;
const LEFT: f64 = 48.0;
const RIGHT: f64 = 24.0;
const TOP: f64 = 84.0;
const BOTTOM: f64 = 40.0;
/// Pixels per unit: sharp on a phone, still a small file.
const SCALE: f32 = 2.0;

const INK: &str = "#191919";
const MUTED: &str = "#666666";
const GRID: &str = "#e6e6e6";
// A colour-blind-safe pair; also the colours of the original weekly graph.
const NOW: &str = "#257de0";
const THEN: &str = "#f47230";

/// Trailing means over `WINDOW` days; `WINDOW - 1` shorter than the input.
pub fn moving_average(days: &[f64]) -> Vec<f64> {
    days.windows(WINDOW)
        .map(|w| w.iter().sum::<f64>() / WINDOW as f64)
        .collect()
}

/// A round step giving at most six gridlines, and the axis top.
fn axis(max: f64) -> (f64, f64) {
    let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0]
        .into_iter()
        .find(|s| max / s <= 6.0)
        .unwrap_or_else(|| (max / 6.0).ceil().max(1.0));
    (step, (max / step).ceil().max(1.0) * step)
}

/// Both series run day by day to `end` (last year's, 52 weeks earlier).
pub fn svg(now: &[f64], then: &[f64], end: NaiveDate) -> String {
    let n = now.len();
    let start = end - Days::new(n as u64 - 1);
    let max = now.iter().chain(then).copied().fold(0.0, f64::max);
    let (step, top) = axis(max);
    let x = |i: usize| LEFT + (W - LEFT - RIGHT) * i as f64 / (n - 1).max(1) as f64;
    let y = |v: f64| H - BOTTOM - (H - TOP - BOTTOM) * v / top;

    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" font-family="Liberation Sans" font-size="12">
<rect width="{W}" height="{H}" fill="#ffffff"/>
<text x="{LEFT}" y="28" font-size="17" font-weight="bold" fill="{INK}">Unique visitors, 7-day average</text>
"##
    );
    // Legend, with where each line ends.
    let last = |v: &[f64]| v.last().copied().unwrap_or(0.0);
    let mut lx = LEFT;
    for (colour, label) in [
        (NOW, format!("Last {n} days (now {:.1})", last(now))),
        (
            THEN,
            format!("Same days last year (then {:.1})", last(then)),
        ),
    ] {
        let _ = writeln!(
            s,
            r#"<line x1="{lx}" y1="51" x2="{}" y2="51" stroke="{colour}" stroke-width="3" stroke-linecap="round"/><text x="{}" y="55" font-size="13" fill="{INK}">{label}</text>"#,
            lx + 18.0,
            lx + 26.0,
        );
        lx += 230.0;
    }
    let mut v = 0.0;
    while v <= top {
        let gy = y(v);
        let _ = writeln!(
            s,
            r#"<line x1="{LEFT}" y1="{gy}" x2="{}" y2="{gy}" stroke="{GRID}"/><text x="{}" y="{}" text-anchor="end" fill="{MUTED}">{v}</text>"#,
            W - RIGHT,
            LEFT - 8.0,
            gy + 4.0,
        );
        v += step;
    }
    // Date labels, counted back from the last day: weekly, or daily if few.
    let every = if n <= 10 {
        1
    } else {
        WINDOW * n.div_ceil(WINDOW * 8)
    };
    for i in (0..n).rev().step_by(every) {
        let anchor = if i == n - 1 { "end" } else { "middle" };
        let day = (start + Days::new(i as u64)).format("%-d %b");
        let _ = writeln!(
            s,
            r#"<text x="{}" y="{}" text-anchor="{anchor}" fill="{MUTED}">{day}</text>"#,
            x(i),
            H - BOTTOM + 20.0,
        );
    }
    for (series, colour) in [(then, THEN), (now, NOW)] {
        let points: Vec<String> = series
            .iter()
            .enumerate()
            .map(|(i, v)| format!("{:.1},{:.1}", x(i), y(*v)))
            .collect();
        let _ = writeln!(
            s,
            r#"<polyline points="{}" fill="none" stroke="{colour}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>"#,
            points.join(" ")
        );
    }
    s.push_str("</svg>");
    s
}

pub fn png(svg: &str) -> Result<Vec<u8>, String> {
    let fonts = usvg::FontdbResolver::new(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_font_data(REGULAR.to_vec());
        db.load_font_data(BOLD.to_vec());
        db
    });
    let resolvers = usvg::Resolvers {
        font: &fonts,
        ..usvg::Resolvers::default()
    };
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)
        .map_err(|e| e.to_string())?;
    let mut pixmap = tiny_skia::Pixmap::new((W as f32 * SCALE) as u32, (H as f32 * SCALE) as u32)
        .ok_or("cannot allocate the image")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(SCALE, SCALE),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages() {
        assert_eq!(moving_average(&[7.0; 8]), [7.0, 7.0]);
        assert_eq!(moving_average(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), [3.0]);
    }

    #[test]
    fn axis_is_round_and_covers_the_data() {
        assert_eq!(axis(45.3), (10.0, 50.0));
        assert_eq!(axis(18.0), (5.0, 20.0));
        assert_eq!(axis(0.0), (1.0, 1.0));
        let (step, top) = axis(9999.0);
        assert!(top >= 9999.0 && top / step <= 7.0);
    }

    #[test]
    fn draws_a_png() {
        let end = "2026-12-22".parse().unwrap();
        let png = png(&svg(&[20.0; 30], &[25.0; 30], end)).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }
}
