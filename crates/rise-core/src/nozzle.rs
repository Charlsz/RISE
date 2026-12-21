//! Nozzle wall contours: Rao thrust-optimized parabolic (TOP) bell
//! and conical, with the chamber and convergent section in front.
//!
//! Coordinates: `x` along the axis with the throat at x = 0, `r` the wall
//! radius. Construction follows the usual TOP approximation (Rao 1958, as
//! presented by Huzel & Huang and Newlands):
//!
//! - chamber cylinder, a tangent fillet (radius Rt), the convergent cone;
//! - convergent throat arc, radius 1.5·Rt, tangent to the convergent cone;
//! - divergent throat arc, radius 0.382·Rt, from the throat to the inflection
//!   angle θn;
//! - a quadratic Bézier from the inflection point N to the exit E, with its
//!   control point where the tangents at N (θn) and E (θe) meet;
//! - bell length = fraction × length of a 15° cone of the same area ratio.
//!
//! θn and θe come from the Rao/Roe design chart, as digitized in
//! ravi4ram/Bell-Nozzle (MIT). See [`rao_angles`].

use crate::CoreError;

/// Which divergent section to build.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NozzleKind {
    /// Rao TOP bell. `fraction` of a 15° cone's length, 0.6–0.9.
    Bell { fraction: f64 },
    /// Straight cone with the given half angle, degrees.
    Conical { half_angle_deg: f64 },
}

/// What a contour needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContourInput {
    pub throat_radius_m: f64,
    pub expansion_ratio: f64,
    pub contraction_ratio: f64,
    /// Total chamber volume up to the throat (L*·At), m³.
    pub chamber_volume_m3: f64,
    pub convergent_half_angle_deg: f64,
    pub kind: NozzleKind,
}

/// A sampled wall contour, from the injector face to the nozzle exit.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contour {
    pub x_m: Vec<f64>,
    pub r_m: Vec<f64>,
    /// Index of the throat station (x = 0).
    pub throat_index: usize,
    /// Wall angle at the start of the parabola (or the cone angle), radians.
    pub theta_n_rad: f64,
    /// Wall angle at the exit, radians.
    pub theta_e_rad: f64,
    /// Throat-to-exit length, m.
    pub divergent_length_m: f64,
    /// Injector-face-to-throat length, m.
    pub chamber_to_throat_length_m: f64,
}

impl Contour {
    pub fn len(&self) -> usize {
        self.x_m.len()
    }
    pub fn is_empty(&self) -> bool {
        self.x_m.is_empty()
    }
    pub fn throat_radius_m(&self) -> f64 {
        self.r_m[self.throat_index]
    }
    pub fn exit_radius_m(&self) -> f64 {
        *self.r_m.last().unwrap_or(&0.0)
    }
}

// Rao/Roe chart, digitized in ravi4ram/Bell-Nozzle (MIT).
// The 60 % θn value at ε = 50 is 35.0 in the source, which breaks the chart's
// monotone trend (37.1 → 35.0 → 40.0); it is replaced by its log-ε
// interpolation between ε = 40 and 100 (37.8). See research-log.md.
const RAO_EPS: [f64; 8] = [4.0, 5.0, 10.0, 20.0, 30.0, 40.0, 50.0, 100.0];
const RAO_FRACTIONS: [f64; 3] = [0.6, 0.8, 0.9];
const RAO_THETA_N: [[f64; 8]; 3] = [
    [26.5, 28.0, 32.0, 35.0, 36.2, 37.1, 37.8, 40.0],
    [21.5, 23.0, 26.3, 28.8, 30.0, 31.0, 31.5, 33.5],
    [20.0, 21.0, 24.0, 27.0, 28.5, 29.5, 30.2, 32.0],
];
const RAO_THETA_E: [[f64; 8]; 3] = [
    [20.5, 20.5, 16.0, 14.5, 14.0, 13.5, 13.0, 11.2],
    [14.0, 13.0, 11.0, 9.0, 8.5, 8.0, 7.5, 7.0],
    [11.5, 10.5, 8.0, 7.0, 6.5, 6.0, 6.0, 6.0],
];

fn interp_row(row: &[f64; 8], eps: f64) -> f64 {
    let le = eps.ln();
    let mut i = 0;
    while i < RAO_EPS.len() - 2 && le > RAO_EPS[i + 1].ln() {
        i += 1;
    }
    let (a, b) = (RAO_EPS[i].ln(), RAO_EPS[i + 1].ln());
    row[i] + (row[i + 1] - row[i]) * (le - a) / (b - a)
}

/// Rao TOP inflection and exit angles (degrees) for an area ratio and a bell
/// length fraction: linear in ln ε along the chart, linear in the fraction
/// between the 60/80/90 % curves.
///
/// Valid for ε in [4, 100] and fraction in [0.6, 0.9]. From ε = 100 to 200 the
/// chart's last values are kept (its curves are nearly flat there), so that
/// upper-stage engines can be modelled; that part is an extrapolation. Outside,
/// an error.
pub fn rao_angles(expansion_ratio: f64, fraction: f64) -> Result<(f64, f64), CoreError> {
    if !(4.0..=200.0).contains(&expansion_ratio) {
        return Err(CoreError::OutOfRange(format!(
            "Rao bell angles are tabulated for area ratios 4–100 (held up to 200), got {expansion_ratio:.3}; use a conical nozzle"
        )));
    }
    if !(0.6..=0.9).contains(&fraction) {
        return Err(CoreError::OutOfRange(format!(
            "bell length fraction must be 0.6–0.9 (Rao chart), got {fraction}"
        )));
    }
    let expansion_ratio = expansion_ratio.min(100.0);
    let j = if fraction <= 0.8 { 0 } else { 1 };
    let w = (fraction - RAO_FRACTIONS[j]) / (RAO_FRACTIONS[j + 1] - RAO_FRACTIONS[j]);
    let lerp = |t: &[[f64; 8]; 3]| {
        let (a, b) = (
            interp_row(&t[j], expansion_ratio),
            interp_row(&t[j + 1], expansion_ratio),
        );
        a + (b - a) * w
    };
    Ok((lerp(&RAO_THETA_N), lerp(&RAO_THETA_E)))
}

/// Length of a 15° cone from the throat to area ratio ε (the bell reference).
pub fn cone15_length(throat_radius_m: f64, expansion_ratio: f64) -> f64 {
    (expansion_ratio.sqrt() - 1.0) * throat_radius_m / 15f64.to_radians().tan()
}

/// One piece of the wall, sampled by a parameter t in [0, 1].
enum Segment {
    Line {
        x0: f64,
        r0: f64,
        x1: f64,
        r1: f64,
    },
    Arc {
        cx: f64,
        cr: f64,
        radius: f64,
        a0: f64,
        a1: f64,
    },
    Bezier {
        p0: (f64, f64),
        q: (f64, f64),
        p2: (f64, f64),
    },
}

impl Segment {
    fn at(&self, t: f64) -> (f64, f64) {
        match *self {
            Segment::Line { x0, r0, x1, r1 } => (x0 + (x1 - x0) * t, r0 + (r1 - r0) * t),
            Segment::Arc {
                cx,
                cr,
                radius,
                a0,
                a1,
            } => {
                let a = a0 + (a1 - a0) * t;
                (cx + radius * a.cos(), cr + radius * a.sin())
            }
            Segment::Bezier { p0, q, p2 } => {
                let u = 1.0 - t;
                (
                    u * u * p0.0 + 2.0 * u * t * q.0 + t * t * p2.0,
                    u * u * p0.1 + 2.0 * u * t * q.1 + t * t * p2.1,
                )
            }
        }
    }
    fn length(&self) -> f64 {
        let mut l = 0.0;
        let mut prev = self.at(0.0);
        for k in 1..=32 {
            let p = self.at(k as f64 / 32.0);
            l += ((p.0 - prev.0).powi(2) + (p.1 - prev.1).powi(2)).sqrt();
            prev = p;
        }
        l
    }
}

/// Volume of revolution of a segment (trapezoid rule on frusta).
fn segment_volume(s: &Segment) -> f64 {
    let mut v = 0.0;
    let mut prev = s.at(0.0);
    for k in 1..=64 {
        let p = s.at(k as f64 / 64.0);
        v += std::f64::consts::PI / 3.0
            * (p.0 - prev.0).abs()
            * (prev.1 * prev.1 + prev.1 * p.1 + p.1 * p.1);
        prev = p;
    }
    v
}

/// Build the wall contour with about `n_points` stations (at least 40),
/// spread by arc length, with one station exactly at the throat.
pub fn build_contour(i: &ContourInput, n_points: usize) -> Result<Contour, CoreError> {
    let rt = i.throat_radius_m;
    let eps = i.expansion_ratio;
    if !(rt > 0.0) || !(eps > 1.0) || !(i.contraction_ratio > 1.0) {
        return Err(CoreError::InvalidValue(
            "contour needs throat radius > 0, expansion ratio > 1 and contraction ratio > 1",
        ));
    }
    let tc = i.convergent_half_angle_deg.to_radians();
    if !(tc > 0.0 && tc < std::f64::consts::FRAC_PI_2) {
        return Err(CoreError::InvalidValue(
            "convergent half angle must be between 0 and 90 degrees",
        ));
    }
    let re = eps.sqrt() * rt;
    let rc = i.contraction_ratio.sqrt() * rt;
    let half_pi = std::f64::consts::FRAC_PI_2;

    // Convergent throat arc (1.5 Rt) from -90°-θc to -90°.
    let conv_arc = Segment::Arc {
        cx: 0.0,
        cr: 2.5 * rt,
        radius: 1.5 * rt,
        a0: -half_pi - tc,
        a1: -half_pi,
    };
    let (xa, ra) = conv_arc.at(0.0);
    if rc <= ra {
        return Err(CoreError::InvalidValue(
            "contraction ratio too small for the throat arc",
        ));
    }
    // Convergent cone from the chamber wall to the throat arc, with a
    // tangent fillet (radius `rf`) where it meets the chamber cylinder.
    let x_corner = xa - (rc - ra) / tc.tan();
    let cone_len = (rc - ra) / tc.sin();
    let rf = (1.0 * rt).min(0.9 * cone_len / (tc / 2.0).tan());
    let d = rf * (tc / 2.0).tan();
    let fillet = Segment::Arc {
        cx: x_corner - d,
        cr: rc - rf,
        radius: rf,
        a0: half_pi,
        a1: half_pi - tc,
    };
    let (xf, rf_end) = fillet.at(1.0);
    let cone = Segment::Line {
        x0: xf,
        r0: rf_end,
        x1: xa,
        r1: ra,
    };
    let x_cone_start = x_corner - d; // where the cylinder ends

    // Divergent section.
    let (theta_n, theta_e, div_len, div): (f64, f64, f64, Vec<Segment>) = match i.kind {
        NozzleKind::Bell { fraction } => {
            let (tn_deg, te_deg) = rao_angles(eps, fraction)?;
            let (tn, te) = (tn_deg.to_radians(), te_deg.to_radians());
            let arc = Segment::Arc {
                cx: 0.0,
                cr: 1.382 * rt,
                radius: 0.382 * rt,
                a0: -half_pi,
                a1: tn - half_pi,
            };
            let n = arc.at(1.0);
            let ln = fraction * cone15_length(rt, eps);
            let e = (ln, re);
            let (m1, m2) = (tn.tan(), te.tan());
            let (c1, c2) = (n.1 - m1 * n.0, e.1 - m2 * e.0);
            let qx = (c2 - c1) / (m1 - m2);
            let q = (qx, m1 * qx + c1);
            if !(q.0 > n.0 && q.0 < e.0) {
                return Err(CoreError::OutOfRange(format!(
                    "bell construction failed for area ratio {eps:.3} (tangents meet outside the nozzle)"
                )));
            }
            (tn, te, ln, vec![arc, Segment::Bezier { p0: n, q, p2: e }])
        }
        NozzleKind::Conical { half_angle_deg } => {
            let a = half_angle_deg.to_radians();
            if !(a > 0.0 && a < 1.2) {
                return Err(CoreError::InvalidValue(
                    "conical half angle must be between 0 and ~69 degrees",
                ));
            }
            let arc = Segment::Arc {
                cx: 0.0,
                cr: 1.382 * rt,
                radius: 0.382 * rt,
                a0: -half_pi,
                a1: a - half_pi,
            };
            let n = arc.at(1.0);
            let xe = n.0 + (re - n.1) / a.tan();
            (
                a,
                a,
                xe,
                vec![
                    arc,
                    Segment::Line {
                        x0: n.0,
                        r0: n.1,
                        x1: xe,
                        r1: re,
                    },
                ],
            )
        }
    };

    // Chamber cylinder: what is left of L*·At after the convergent section.
    let conv_volume = segment_volume(&fillet) + segment_volume(&cone) + segment_volume(&conv_arc);
    let cyl_len = ((i.chamber_volume_m3 - conv_volume) / (std::f64::consts::PI * rc * rc)).max(0.0);
    let x_face = x_cone_start - cyl_len;
    let mut segs = Vec::with_capacity(5);
    if cyl_len > 0.0 {
        segs.push(Segment::Line {
            x0: x_face,
            r0: rc,
            x1: x_cone_start,
            r1: rc,
        });
    }
    segs.push(fillet);
    segs.push(cone);
    segs.push(conv_arc);
    let throat_seg = segs.len(); // first divergent segment starts at the throat
    segs.extend(div);

    let lengths: Vec<f64> = segs.iter().map(Segment::length).collect();
    let total: f64 = lengths.iter().sum();
    let n = n_points.max(40);
    let mut c = Contour {
        x_m: Vec::with_capacity(n + segs.len()),
        r_m: Vec::with_capacity(n + segs.len()),
        throat_index: 0,
        theta_n_rad: theta_n,
        theta_e_rad: theta_e,
        divergent_length_m: div_len,
        chamber_to_throat_length_m: -x_face,
    };
    for (k, (s, l)) in segs.iter().zip(&lengths).enumerate() {
        let m = ((l / total) * n as f64).round().max(4.0) as usize;
        if k == throat_seg {
            // the previous segment (convergent arc) ended at the throat
            c.throat_index = c.x_m.len() - 1;
        }
        // segments share end points: push the first point only for the first segment
        for j in usize::from(k > 0)..=m {
            let (x, r) = s.at(j as f64 / m as f64);
            c.x_m.push(x);
            c.r_m.push(r);
        }
    }
    // exact throat and exit values
    c.x_m[c.throat_index] = 0.0;
    c.r_m[c.throat_index] = rt;
    if let (Some(x), Some(r)) = (c.x_m.last_mut(), c.r_m.last_mut()) {
        *x = div_len;
        *r = re;
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(kind: NozzleKind, eps: f64) -> ContourInput {
        ContourInput {
            throat_radius_m: 0.05,
            expansion_ratio: eps,
            contraction_ratio: 4.0,
            chamber_volume_m3: 1.0 * std::f64::consts::PI * 0.05 * 0.05,
            convergent_half_angle_deg: 30.0,
            kind,
        }
    }

    /// Independent check: Newlands reads θn = 33°, θe = 7° off the Rao chart
    /// for an 80 % bell at ε = 70.
    #[test]
    fn rao_angles_match_an_independent_chart_reading() {
        let (tn, te) = rao_angles(70.0, 0.8).unwrap();
        eprintln!("VALIDATION|Rao thrust-optimized bell angles (digitized chart)|Newlands, Aspire Space TOP note: 80 % bell, ε = 70 → θn 33°, θe 7°|θn {tn:.1}°, θe {te:.1}°|{:.1}|1.0 deg|{}", (tn - 33.0).abs().max((te - 7.0).abs()), (tn - 33.0).abs() <= 1.0 && (te - 7.0).abs() <= 1.0);
        assert!((tn - 33.0).abs() <= 1.0, "{tn}");
        assert!((te - 7.0).abs() <= 1.0, "{te}");
        // tabulated nodes are returned exactly
        let (tn, te) = rao_angles(10.0, 0.8).unwrap();
        assert_eq!((tn, te), (26.3, 11.0));
    }

    #[test]
    fn bell_geometry_invariants() {
        for eps in [4.0, 6.0, 10.0, 25.0, 77.5, 100.0] {
            for f in [0.6, 0.75, 0.8, 0.9] {
                let c = build_contour(&input(NozzleKind::Bell { fraction: f }, eps), 200).unwrap();
                let rt = 0.05;
                assert_eq!(c.r_m[c.throat_index], rt);
                assert!((c.exit_radius_m() - eps.sqrt() * rt).abs() < 1e-12);
                assert!((c.divergent_length_m - f * cone15_length(rt, eps)).abs() < 1e-12);
                // x strictly increasing, throat is the minimum radius
                for k in 1..c.len() {
                    assert!(c.x_m[k] > c.x_m[k - 1], "eps {eps} f {f} k {k}");
                }
                let rmin = c.r_m.iter().cloned().fold(f64::INFINITY, f64::min);
                assert!((rmin - rt).abs() < 1e-12);
                // wall slope is continuous: no kink larger than the sampling step allows
                for k in 2..c.len() {
                    let s1 = (c.r_m[k - 1] - c.r_m[k - 2]).atan2(c.x_m[k - 1] - c.x_m[k - 2]);
                    let s2 = (c.r_m[k] - c.r_m[k - 1]).atan2(c.x_m[k] - c.x_m[k - 1]);
                    assert!((s2 - s1).abs() < 0.25, "kink at {k}: {s1} -> {s2}");
                }
                // exit angle reached
                let n = c.len();
                let se = (c.r_m[n - 1] - c.r_m[n - 2]).atan2(c.x_m[n - 1] - c.x_m[n - 2]);
                assert!(
                    (se - c.theta_e_rad).abs() < 0.03,
                    "exit angle {se} vs {}",
                    c.theta_e_rad
                );
            }
        }
    }

    #[test]
    fn chamber_volume_is_l_star_times_throat_area() {
        let i = input(NozzleKind::Bell { fraction: 0.8 }, 10.0);
        let c = build_contour(&i, 400).unwrap();
        let mut v = 0.0;
        for k in 1..=c.throat_index {
            let (h, a, b) = (c.x_m[k] - c.x_m[k - 1], c.r_m[k - 1], c.r_m[k]);
            v += std::f64::consts::PI / 3.0 * h * (a * a + a * b + b * b);
        }
        assert!(
            (v / i.chamber_volume_m3 - 1.0).abs() < 1e-3,
            "{v} vs {}",
            i.chamber_volume_m3
        );
    }

    #[test]
    fn conical_is_straight_and_bell_is_shorter() {
        let cone = build_contour(
            &input(
                NozzleKind::Conical {
                    half_angle_deg: 15.0,
                },
                25.0,
            ),
            200,
        )
        .unwrap();
        let bell = build_contour(&input(NozzleKind::Bell { fraction: 0.8 }, 25.0), 200).unwrap();
        assert!(bell.divergent_length_m < cone.divergent_length_m);
        // the 15° cone with a throat arc is within 2 % of the reference length
        assert!((cone.divergent_length_m / cone15_length(0.05, 25.0) - 1.0).abs() < 0.02);
    }

    #[test]
    fn out_of_chart_is_an_error() {
        assert!(rao_angles(2.0, 0.8).is_err());
        assert!(rao_angles(201.0, 0.8).is_err());
        assert_eq!(rao_angles(165.0, 0.8), rao_angles(100.0, 0.8));
        assert!(rao_angles(10.0, 1.0).is_err());
    }
}
