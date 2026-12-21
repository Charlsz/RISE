//! Minimal SVG line plots.
//!
//! Replaces Plotly + kaleido. kaleido started a hidden Chromium to make PNGs
//! (750 MB, 13 processes, ~12 s on the reference laptop). An SVG is plain
//! text: it opens in any browser, scales without blurring, and imports into
//! Inkscape, LaTeX or Word.
//!
//! Long series are reduced per pixel column with the M4 method (first, min,
//! max, last of each column), so the drawn line looks the same as with every
//! point, including the peaks, while a 20,000-step transient becomes at most
//! about 3,000 points.

use rise_core::transient::TransientSeries;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

const W: f64 = 900.0;
const H: f64 = 500.0;
const LEFT: f64 = 90.0;
const RIGHT: f64 = 30.0;
const TOP: f64 = 60.0;
const BOTTOM: f64 = 60.0;

/// One line plot.
pub struct LinePlot<'a> {
    pub title: &'a str,
    pub x_label: &'a str,
    pub y_label: &'a str,
    pub x: &'a [f64],
    pub y: &'a [f64],
    /// Values are divided by this before drawing (e.g. 1e6 for Pa → MPa).
    pub y_scale: f64,
}

/// "Nice" tick positions (steps of 1, 2 or 5 × 10ⁿ) covering [lo, hi].
fn ticks(lo: f64, hi: f64, target: usize) -> (f64, f64, f64) {
    let span = (hi - lo).max(f64::MIN_POSITIVE);
    let raw = span / target as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * mag)
        .find(|s| span / s <= target as f64)
        .unwrap_or(10.0 * mag);
    ((lo / step).floor() * step, (hi / step).ceil() * step, step)
}

fn label(v: f64, step: f64) -> String {
    let decimals = if step >= 1.0 {
        0
    } else {
        (-step.log10().floor()) as usize
    };
    format!("{v:.decimals$}")
}

/// M4 reduction: per pixel column keep first, min, max, last (in x order).
fn reduce(x: &[f64], y: &[f64], x0: f64, x1: f64, columns: usize) -> Vec<(f64, f64)> {
    if x.len() <= columns * 4 {
        return x.iter().copied().zip(y.iter().copied()).collect();
    }
    let mut out = Vec::with_capacity(columns * 4);
    let mut start = 0;
    while start < x.len() {
        let col = (((x[start] - x0) / (x1 - x0)) * columns as f64).floor();
        let mut end = start + 1;
        while end < x.len() && (((x[end] - x0) / (x1 - x0)) * columns as f64).floor() == col {
            end += 1;
        }
        let (mut imin, mut imax) = (start, start);
        for i in start..end {
            if y[i] < y[imin] {
                imin = i;
            }
            if y[i] > y[imax] {
                imax = i;
            }
        }
        let mut idx = [start, imin, imax, end - 1];
        idx.sort_unstable();
        let mut last = usize::MAX;
        for i in idx {
            if i != last {
                out.push((x[i], y[i]));
                last = i;
            }
        }
        start = end;
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Render a plot to an SVG string.
pub fn render_svg(p: &LinePlot<'_>) -> String {
    let n = p.x.len().min(p.y.len());
    let (xs, ys) = (&p.x[..n], &p.y[..n]);
    let (x0, x1) = match (xs.first(), xs.last()) {
        (Some(&a), Some(&b)) if b > a => (a, b),
        (Some(&a), _) => (a, a + 1.0),
        _ => (0.0, 1.0),
    };
    let (mut y0, mut y1) = ys
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            let v = v / p.y_scale;
            (lo.min(v), hi.max(v))
        });
    if !y0.is_finite() {
        (y0, y1) = (0.0, 1.0);
    }
    if y1 - y0 < 1e-12 * y1.abs().max(1.0) {
        let pad = if y0 == 0.0 { 1.0 } else { y0.abs() * 0.05 };
        (y0, y1) = (y0 - pad, y1 + pad);
    }
    let (ty0, ty1, ystep) = ticks(y0, y1, 6);
    let (tx0, tx1, xstep) = ticks(x0, x1, 8);
    let (pw, ph) = (W - LEFT - RIGHT, H - TOP - BOTTOM);
    let sx = |v: f64| LEFT + (v - tx0) / (tx1 - tx0) * pw;
    let sy = |v: f64| TOP + ph - (v - ty0) / (ty1 - ty0) * ph;

    let mut s = String::with_capacity(64 * 1024);
    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" font-family="Segoe UI, Helvetica, Arial, sans-serif" font-size="13">
<rect width="100%" height="100%" fill="#ffffff"/>
<text x="{cx}" y="32" text-anchor="middle" font-size="18" fill="#1a1a1a">{title}</text>
"##,
        cx = W / 2.0,
        title = escape(p.title)
    );

    // Grid and tick labels.
    let mut v = ty0;
    while v <= ty1 + ystep * 0.5 {
        let y = sy(v);
        let _ = writeln!(
            s,
            r##"<line x1="{LEFT}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="#e3e3e3"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="#444">{}</text>"##,
            LEFT + pw,
            LEFT - 8.0,
            y + 4.0,
            label(v, ystep)
        );
        v += ystep;
    }
    let mut v = tx0;
    while v <= tx1 + xstep * 0.5 {
        let x = sx(v);
        let _ = writeln!(
            s,
            r##"<line x1="{x:.1}" y1="{TOP}" x2="{x:.1}" y2="{:.1}" stroke="#e3e3e3"/><text x="{x:.1}" y="{:.1}" text-anchor="middle" fill="#444">{}</text>"##,
            TOP + ph,
            TOP + ph + 20.0,
            label(v, xstep)
        );
        v += xstep;
    }
    let _ = writeln!(
        s,
        r##"<rect x="{LEFT}" y="{TOP}" width="{pw}" height="{ph}" fill="none" stroke="#9a9a9a"/>"##
    );

    // The series.
    let pts = reduce(xs, ys, x0, x1, pw as usize);
    s.push_str(r##"<polyline fill="none" stroke="#1f5fbf" stroke-width="2" stroke-linejoin="round" points=""##);
    for (x, y) in pts {
        let _ = write!(s, "{:.1},{:.1} ", sx(x), sy(y / p.y_scale));
    }
    s.push_str("\"/>\n");

    // Axis labels.
    let _ = write!(
        s,
        r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" fill="#1a1a1a">{}</text>
<text transform="translate(22 {:.1}) rotate(-90)" text-anchor="middle" fill="#1a1a1a">{}</text>
</svg>
"##,
        LEFT + pw / 2.0,
        H - 16.0,
        escape(p.x_label),
        TOP + ph / 2.0,
        escape(p.y_label)
    );
    s
}

/// Write the three standard transient plots; returns the files written.
pub fn write_transient_plots(series: &TransientSeries, dir: &Path) -> io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let plots = [
        (
            "chamber_pressure.svg",
            "Chamber Pressure vs Time",
            "Chamber Pressure (MPa)",
            &series.chamber_pressure_pa,
            1e6,
        ),
        (
            "thrust.svg",
            "Thrust vs Time",
            "Thrust (N)",
            &series.thrust_n,
            1.0,
        ),
        (
            "mass_flow.svg",
            "Mass Flow vs Time",
            "Mass Flow (kg/s)",
            &series.mass_flow_kg_s,
            1.0,
        ),
    ];
    let mut written = Vec::with_capacity(plots.len());
    for (file, title, y_label, y, y_scale) in plots {
        let svg = render_svg(&LinePlot {
            title,
            x_label: "Time (s)",
            y_label,
            x: &series.time_s,
            y,
            y_scale,
        });
        let path = dir.join(file);
        std::fs::write(&path, svg)?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_nice() {
        assert_eq!(ticks(0.0, 10.0, 8), (0.0, 10.0, 2.0));
        let (lo, hi, step) = ticks(2.0, 5.43, 6);
        assert_eq!((lo, hi, step), (2.0, 6.0, 1.0));
    }

    #[test]
    fn reduction_keeps_extremes() {
        let x: Vec<f64> = (0..100_000).map(|i| i as f64).collect();
        let mut y = vec![0.0; x.len()];
        y[54_321] = 7.0; // a one-sample spike must survive
        let pts = reduce(&x, &y, 0.0, 99_999.0, 780);
        assert!(pts.len() <= 780 * 4 + 4, "{}", pts.len());
        assert!(pts.iter().any(|&(_, v)| v == 7.0));
        assert_eq!(pts.first().unwrap().0, 0.0);
        assert_eq!(pts.last().unwrap().0, 99_999.0);
    }

    #[test]
    fn svg_is_well_formed_for_flat_and_empty_series() {
        for (x, y) in [(vec![0.0, 1.0], vec![5.0, 5.0]), (vec![], vec![])] {
            let svg = render_svg(&LinePlot {
                title: "a<b",
                x_label: "t",
                y_label: "y",
                x: &x,
                y: &y,
                y_scale: 1.0,
            });
            assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
            assert!(svg.contains("a&lt;b"));
            assert!(!svg.contains("NaN") && !svg.contains("inf"));
        }
    }
}
