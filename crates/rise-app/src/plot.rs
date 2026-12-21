//! A small line-plot widget drawn with the egui painter.
//!
//! - **M4 decimation:** each pixel column keeps only the first, last, min and
//!   max sample that falls in it, so a 20 001-sample transient draws as at
//!   most 4 × width points, and looks identical to drawing every sample.
//! - **Hover readout:** a vertical line at the mouse with every series' value
//!   interpolated there.
//! - **Cursor:** the playback time as a vertical line.
//! - **Reference lines:** horizontal lines (limits, ambient pressure).

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};

pub struct Series<'a> {
    pub name: &'a str,
    pub x: &'a [f64],
    pub y: &'a [f64],
    pub color: Color32,
}

pub struct HLine<'a> {
    pub y: f64,
    pub label: &'a str,
    pub color: Color32,
}

pub struct Plot<'a> {
    pub title: &'a str,
    pub x_label: &'a str,
    pub y_label: &'a str,
    /// Displayed value = SI value × scale (e.g. 1e-6 for MPa).
    pub x_scale: f64,
    pub y_scale: f64,
    pub cursor_x: Option<f64>,
    pub hlines: &'a [HLine<'a>],
    pub height: f32,
    /// Start the y axis at zero when all values are positive.
    pub y_from_zero: bool,
    /// Same metres per pixel on both axes (contours).
    pub equal_aspect: bool,
    /// Clip the y range to this (display ignores larger spikes).
    pub y_max: Option<f64>,
}

impl<'a> Plot<'a> {
    pub fn new(title: &'a str, x_label: &'a str, y_label: &'a str) -> Self {
        Self {
            title,
            x_label,
            y_label,
            x_scale: 1.0,
            y_scale: 1.0,
            cursor_x: None,
            hlines: &[],
            height: 220.0,
            y_from_zero: false,
            equal_aspect: false,
            y_max: None,
        }
    }
}

/// 1-2-5 tick spacing with about `target` ticks between lo and hi.
pub fn nice_ticks(lo: f64, hi: f64, target: usize) -> Vec<f64> {
    if !(hi > lo) || !lo.is_finite() || !hi.is_finite() {
        return vec![lo];
    }
    let raw = (hi - lo) / target.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * mag);
    let first = (lo / step).ceil() * step;
    let mut v = Vec::new();
    let mut t = first;
    while t <= hi + step * 1e-9 && v.len() < 50 {
        v.push(if t.abs() < step * 1e-9 { 0.0 } else { t });
        t += step;
    }
    v
}

/// Tick label with as many decimals as the tick step needs.
pub fn fmt_step(v: f64, step: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e6).contains(&a) {
        return format!("{v:.2e}");
    }
    let d = (-(step.abs().max(1e-12)).log10().floor()).clamp(0.0, 8.0) as usize;
    format!("{v:.d$}")
}

pub fn fmt_tick(v: f64) -> String {
    let a = v.abs();
    if a == 0.0 {
        "0".into()
    } else if !(1e-3..1e5).contains(&a) {
        format!("{v:.1e}")
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

/// Value of a sorted-x series at x by linear interpolation.
pub fn sample(x: &[f64], y: &[f64], at: f64) -> Option<f64> {
    if x.is_empty() || at < x[0] || at > x[x.len() - 1] {
        return None;
    }
    let i = x.partition_point(|v| *v < at);
    if i == 0 {
        return Some(y[0]);
    }
    let (x0, x1) = (x[i - 1], x[i.min(x.len() - 1)]);
    let (y0, y1) = (y[i - 1], y[i.min(y.len() - 1)]);
    Some(if x1 > x0 {
        y0 + (y1 - y0) * (at - x0) / (x1 - x0)
    } else {
        y1
    })
}

/// M4 decimation into `columns` pixel columns over [x0, x1].
pub fn m4(x: &[f64], y: &[f64], x0: f64, x1: f64, columns: usize) -> Vec<(f64, f64)> {
    let n = x.len().min(y.len());
    if n <= columns * 4 || x1 <= x0 {
        return (0..n).map(|i| (x[i], y[i])).collect();
    }
    let mut out = Vec::with_capacity(columns * 4);
    let w = (x1 - x0) / columns as f64;
    let mut i = 0;
    while i < n {
        let col = ((x[i] - x0) / w).floor();
        let mut j = i;
        let (mut lo, mut hi) = (i, i);
        while j < n && ((x[j] - x0) / w).floor() == col {
            if y[j] < y[lo] {
                lo = j;
            }
            if y[j] > y[hi] {
                hi = j;
            }
            j += 1;
        }
        let last = j - 1;
        let mut keep = [i, lo, hi, last];
        keep.sort_unstable();
        let mut prev = usize::MAX;
        for k in keep {
            if k != prev {
                out.push((x[k], y[k]));
                prev = k;
            }
        }
        i = j;
    }
    out
}

/// Draw the plot; returns the hovered x (SI units) if any.
pub fn show(ui: &mut egui::Ui, p: &Plot<'_>, series: &[Series<'_>]) -> Option<f64> {
    let width = ui.available_width().max(200.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, p.height), Sense::hover());
    let painter = ui.painter_at(rect);
    let vis = ui.visuals();
    let text = vis.text_color();
    let weak = vis.weak_text_color();
    let grid = vis
        .widgets
        .noninteractive
        .bg_stroke
        .color
        .gamma_multiply(0.6);
    let font = FontId::proportional(11.0);

    // bounds in display units
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for s in series {
        for (&x, &y) in s.x.iter().zip(s.y) {
            if x.is_finite() && y.is_finite() {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
    }
    for h in p.hlines {
        y0 = y0.min(h.y);
        y1 = y1.max(h.y);
    }
    let title = if p.y_label.is_empty() {
        p.title.to_owned()
    } else {
        format!("{}   [{}]", p.title, p.y_label)
    };
    painter.text(
        rect.left_top() + Vec2::new(4.0, 2.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(13.0),
        text,
    );
    if let Some(m) = p.y_max {
        y1 = y1.min(m);
    }
    if x0 > x1 {
        painter.text(rect.center(), Align2::CENTER_CENTER, "no data", font, weak);
        return None;
    }
    if p.y_from_zero && y0 > 0.0 {
        y0 = 0.0;
    }
    if y1 - y0 < 1e-12 * y1.abs().max(1e-30) {
        let d = y1.abs().max(1.0) * 0.05;
        y0 -= d;
        y1 += d;
    }
    let pad = (y1 - y0) * 0.06;
    y0 -= if p.y_from_zero && y0 == 0.0 { 0.0 } else { pad };
    y1 += pad;
    if x1 <= x0 {
        x1 = x0 + 1.0;
    }

    let plot = Rect::from_min_max(
        rect.min + Vec2::new(56.0, 22.0),
        rect.max - Vec2::new(10.0, 30.0),
    );
    if p.equal_aspect {
        // widen whichever range is too small so one metre is the same length on both axes
        let sx = (x1 - x0) / f64::from(plot.width());
        let sy = (y1 - y0) / f64::from(plot.height());
        if sx > sy {
            let c = 0.5 * (y0 + y1);
            let h = 0.5 * sx * f64::from(plot.height());
            (y0, y1) = (c - h, c + h);
        } else {
            let c = 0.5 * (x0 + x1);
            let h = 0.5 * sy * f64::from(plot.width());
            (x0, x1) = (c - h, c + h);
        }
    }
    let to_screen = |x: f64, y: f64| {
        Pos2::new(
            plot.left() + ((x - x0) / (x1 - x0)) as f32 * plot.width(),
            plot.bottom() - ((y - y0) / (y1 - y0)) as f32 * plot.height(),
        )
    };
    painter.rect_stroke(plot, 0.0, Stroke::new(1.0, grid), egui::StrokeKind::Inside);
    let xt = nice_ticks(
        x0 * p.x_scale,
        x1 * p.x_scale,
        (plot.width() / 90.0) as usize,
    );
    let xs = if xt.len() > 1 { xt[1] - xt[0] } else { 1.0 };
    for &t in &xt {
        let px = to_screen(t / p.x_scale, y0).x;
        painter.line_segment(
            [Pos2::new(px, plot.top()), Pos2::new(px, plot.bottom())],
            Stroke::new(0.5, grid),
        );
        painter.text(
            Pos2::new(px, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            fmt_step(t, xs),
            font.clone(),
            weak,
        );
    }
    let yt = nice_ticks(
        y0 * p.y_scale,
        y1 * p.y_scale,
        (plot.height() / 40.0) as usize,
    );
    let ys = if yt.len() > 1 { yt[1] - yt[0] } else { 1.0 };
    for &t in &yt {
        let py = to_screen(x0, t / p.y_scale).y;
        painter.line_segment(
            [Pos2::new(plot.left(), py), Pos2::new(plot.right(), py)],
            Stroke::new(0.5, grid),
        );
        painter.text(
            Pos2::new(plot.left() - 4.0, py),
            Align2::RIGHT_CENTER,
            fmt_step(t, ys),
            font.clone(),
            weak,
        );
    }
    painter.text(
        Pos2::new(plot.center().x, rect.bottom() - 2.0),
        Align2::CENTER_BOTTOM,
        p.x_label,
        font.clone(),
        weak,
    );

    for h in p.hlines {
        let py = to_screen(x0, h.y).y;
        painter.line_segment(
            [Pos2::new(plot.left(), py), Pos2::new(plot.right(), py)],
            Stroke::new(1.0, h.color),
        );
        painter.text(
            Pos2::new(plot.right() - 2.0, py - 2.0),
            Align2::RIGHT_BOTTOM,
            h.label,
            font.clone(),
            h.color,
        );
    }

    let painter_clip = painter.with_clip_rect(plot.expand(1.0));
    for s in series {
        let pts: Vec<Pos2> = m4(s.x, s.y, x0, x1, plot.width() as usize)
            .into_iter()
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .map(|(x, y)| to_screen(x, y))
            .collect();
        if pts.len() >= 2 {
            painter_clip.add(Shape::line(pts, Stroke::new(1.6, s.color)));
        }
    }
    // legend
    if series.iter().filter(|s| !s.name.is_empty()).count() > 1 {
        let mut lx = plot.left() + 8.0;
        for s in series.iter().filter(|s| !s.name.is_empty()) {
            painter.line_segment(
                [
                    Pos2::new(lx, plot.top() + 9.0),
                    Pos2::new(lx + 14.0, plot.top() + 9.0),
                ],
                Stroke::new(2.0, s.color),
            );
            let r = painter.text(
                Pos2::new(lx + 18.0, plot.top() + 9.0),
                Align2::LEFT_CENTER,
                s.name,
                font.clone(),
                text,
            );
            lx = r.right() + 12.0;
        }
    }

    if let Some(c) = p.cursor_x {
        if c >= x0 && c <= x1 {
            let px = to_screen(c, y0).x;
            painter.line_segment(
                [Pos2::new(px, plot.top()), Pos2::new(px, plot.bottom())],
                Stroke::new(1.5, Color32::from_rgb(255, 196, 0)),
            );
        }
    }

    let hover = resp.hover_pos().filter(|h| plot.contains(*h))?;
    let hx = x0 + ((hover.x - plot.left()) / plot.width()) as f64 * (x1 - x0);
    painter.line_segment(
        [
            Pos2::new(hover.x, plot.top()),
            Pos2::new(hover.x, plot.bottom()),
        ],
        Stroke::new(1.0, weak),
    );
    let mut lines = vec![format!("{} = {}", p.x_label, fmt_tick(hx * p.x_scale))];
    for s in series.iter().filter(|s| !s.name.is_empty()) {
        if let Some(v) = sample(s.x, s.y, hx) {
            painter.circle_filled(to_screen(hx, v), 3.0, s.color);
            lines.push(format!("{}: {}", s.name, fmt_tick(v * p.y_scale)));
        }
    }
    let label = lines.join("\n");
    let galley = painter.layout_no_wrap(label, font, text);
    let mut at = hover + Vec2::new(12.0, 8.0);
    if at.x + galley.size().x > plot.right() {
        at.x = hover.x - 12.0 - galley.size().x;
    }
    let bg = Rect::from_min_size(at, galley.size()).expand(4.0);
    painter.rect_filled(bg, 3.0, vis.extreme_bg_color.gamma_multiply(0.92));
    painter.galley(at, galley, text);
    Some(hx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m4_keeps_extremes_and_bounds_the_size() {
        let x: Vec<f64> = (0..20_001).map(|i| i as f64 * 5e-4).collect();
        let mut y: Vec<f64> = x.iter().map(|t| (t * 40.0).sin()).collect();
        y[6000] = 5.0; // a one-sample spike
        let d = m4(&x, &y, 0.0, 10.0, 500);
        assert!(d.len() <= 2000);
        let max = d.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        assert_eq!(max, 5.0, "the spike survives decimation");
        assert_eq!(d.first().unwrap().0, 0.0);
        assert_eq!(d.last().unwrap().0, 10.0);
    }

    #[test]
    fn ticks_and_sampling() {
        assert_eq!(
            nice_ticks(0.0, 10.0, 5),
            vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0]
        );
        assert_eq!(sample(&[0.0, 1.0, 2.0], &[0.0, 10.0, 0.0], 1.5), Some(5.0));
        assert_eq!(sample(&[0.0, 1.0], &[0.0, 1.0], 2.0), None);
        assert_eq!(fmt_step(30.05, 0.01), "30.05");
        assert_eq!(fmt_step(200.0, 50.0), "200");
    }
}
