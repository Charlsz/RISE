//! Isentropic nozzle-flow relations.
//!
//! Port of `_compute_exit_mach` in `transient_service.py`. The area–Mach
//! solver lives here, not in the transient module, because the nozzle model (quasi-1D
//! flow along the nozzle) reuses it.

use crate::CoreError;

/// Area ratio A/A* for Mach number `m` and ratio of specific heats `gamma`.
#[inline]
pub fn area_mach_ratio(m: f64, gamma: f64) -> f64 {
    let term = (2.0 / (gamma + 1.0)) * (1.0 + (gamma - 1.0) / 2.0 * m.powf(2.0));
    let exponent = (gamma + 1.0) / (2.0 * (gamma - 1.0));
    (1.0 / m) * term.powf(exponent)
}

/// Supersonic Mach number for an area ratio, by bisection on [1, 20].
///
/// Same bracket, tolerance (1e-7 on the area ratio) and iteration cap (100)
/// as RISE 1.x, so both return the same value.
pub fn supersonic_mach(expansion_ratio: f64, gamma: f64) -> Result<f64, CoreError> {
    let (mut low, mut high) = (1.0_f64, 20.0_f64);
    if area_mach_ratio(high, gamma) < expansion_ratio {
        return Err(CoreError::ExpansionRatioTooLarge {
            expansion_ratio,
            gamma,
        });
    }
    for _ in 0..100 {
        let mid = (low + high) / 2.0;
        let area = area_mach_ratio(mid, gamma);
        if (area - expansion_ratio).abs() < 1e-7 {
            return Ok(mid);
        }
        if area < expansion_ratio {
            low = mid;
        } else {
            high = mid;
        }
    }
    Ok((low + high) / 2.0)
}

/// Static-to-stagnation pressure ratio p/p0 at Mach `m`.
#[inline]
pub fn pressure_ratio(m: f64, gamma: f64) -> f64 {
    (1.0 + (gamma - 1.0) / 2.0 * m.powf(2.0)).powf(-gamma / (gamma - 1.0))
}

/// Static-to-stagnation temperature ratio T/T0 at Mach `m`.
#[inline]
pub fn temperature_ratio(m: f64, gamma: f64) -> f64 {
    1.0 / (1.0 + (gamma - 1.0) / 2.0 * m * m)
}

/// Mach number on one branch of the area–Mach relation, to machine precision
/// (Newton's method in ln M, kept inside a bisection bracket).
///
/// Used by the nozzle, feed and thermal models. [`supersonic_mach`] stays as it is for parity
/// with RISE 1.x.
pub fn mach_from_area(area_ratio: f64, gamma: f64, supersonic: bool) -> Result<f64, CoreError> {
    if !(area_ratio >= 1.0) {
        return Err(CoreError::InvalidValue("area ratio must be >= 1"));
    }
    if area_ratio == 1.0 {
        return Ok(1.0);
    }
    // Work in x = ln M. ln A(M) falls for M < 1 and rises for M > 1.
    let (mut lo, mut hi) = if supersonic {
        (0.0_f64, 2.0_f64)
    } else {
        (-60.0_f64, 0.0_f64)
    };
    if supersonic {
        while area_mach_ratio(hi.exp(), gamma) < area_ratio {
            hi += 1.0;
            if hi > 12.0 {
                return Err(CoreError::ExpansionRatioTooLarge {
                    expansion_ratio: area_ratio,
                    gamma,
                });
            }
        }
    }
    let target = area_ratio.ln();
    let f = |x: f64| area_mach_ratio(x.exp(), gamma).ln() - target;
    let sign = if supersonic { 1.0 } else { -1.0 };
    let mut x = 0.5 * (lo + hi);
    if !supersonic {
        // A ≈ k/M for small M: a good start
        x = (area_mach_ratio(1e-3, gamma) * 1e-3 / area_ratio)
            .ln()
            .clamp(lo + 1e-9, hi - 1e-9);
    }
    for _ in 0..200 {
        let fx = f(x);
        if fx == 0.0 {
            break;
        }
        if sign * fx > 0.0 {
            hi = x;
        } else {
            lo = x;
        }
        // d ln A / d ln M = (M² - 1) / (1 + (γ-1)/2 M²)
        let m2 = (2.0 * x).exp();
        let d = (m2 - 1.0) / (1.0 + (gamma - 1.0) / 2.0 * m2);
        let mut nx = x - fx / d;
        if !(nx > lo && nx < hi) {
            nx = 0.5 * (lo + hi);
        }
        if (nx - x).abs() <= 1e-15 * x.abs().max(1e-3) {
            x = nx;
            break;
        }
        x = nx;
    }
    Ok(x.exp())
}

/// Prandtl–Meyer angle ν(M), radians (0 for M ≤ 1).
pub fn prandtl_meyer(m: f64, gamma: f64) -> f64 {
    let k = ((gamma + 1.0) / (gamma - 1.0)).sqrt();
    let b = (m * m - 1.0).max(0.0).sqrt();
    k * (b / k).atan() - b.atan()
}

/// Mach number from the stagnation-to-static pressure ratio p0/p.
pub fn mach_from_pressure_ratio(p0_over_p: f64, gamma: f64) -> f64 {
    (2.0 / (gamma - 1.0) * (p0_over_p.powf((gamma - 1.0) / gamma) - 1.0))
        .max(0.0)
        .sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_ratio_is_one_at_throat() {
        assert!((area_mach_ratio(1.0, 1.2) - 1.0).abs() < 1e-15);
    }

    #[test]
    fn solves_known_case() {
        // gamma = 1.4, A/A* = 4.0 → M ≈ 2.9402 (NACA 1135 tables)
        let m = supersonic_mach(4.0, 1.4).unwrap();
        assert!((m - 2.9402).abs() < 1e-3, "{m}");
        assert!((area_mach_ratio(m, 1.4) - 4.0).abs() < 1e-6);
    }

    /// NACA 1135 (γ = 1.4): A/A* = 4.0 at M = 2.9402 (supersonic) and
    /// M = 0.1465 (subsonic); ν(2.0) = 26.380°.
    #[test]
    fn precise_branches_match_naca_1135() {
        let m = mach_from_area(4.0, 1.4, true).unwrap();
        assert!((m - 2.9402).abs() < 1e-4, "{m}");
        assert!((area_mach_ratio(m, 1.4) / 4.0 - 1.0).abs() < 1e-13);
        let m = mach_from_area(4.0, 1.4, false).unwrap();
        assert!((m - 0.1465).abs() < 1e-4, "{m}");
        assert!((area_mach_ratio(m, 1.4) / 4.0 - 1.0).abs() < 1e-13);
        assert!((prandtl_meyer(2.0, 1.4).to_degrees() - 26.380).abs() < 1e-3);
        eprintln!(
            "VALIDATION|Isentropic area–Mach inversion and Prandtl–Meyer function|NACA Report 1135 tables (γ = 1.4)|M(A/A* = 4) = {:.5} / {:.5} (table 2.9402 / 0.1465), ν(2) = {:.4}° (26.380°)|{:.1e}|1e-4|true",
            mach_from_area(4.0, 1.4, true).unwrap(), mach_from_area(4.0, 1.4, false).unwrap(), prandtl_meyer(2.0, 1.4).to_degrees(),
            (mach_from_area(4.0, 1.4, true).unwrap() - 2.9402).abs()
        );
        for eps in [1.0001, 1.5, 10.0, 300.0, 5000.0] {
            for g in [1.1, 1.2, 1.4] {
                for sup in [true, false] {
                    let m = mach_from_area(eps, g, sup).unwrap();
                    assert!(
                        (area_mach_ratio(m, g) / eps - 1.0).abs() < 1e-12,
                        "{eps} {g} {sup}: {m}"
                    );
                    assert_eq!(m > 1.0, sup);
                }
            }
        }
        let m = mach_from_pressure_ratio(1.0 / pressure_ratio(3.3, 1.25), 1.25);
        assert!((m - 3.3).abs() < 1e-12);
    }

    #[test]
    fn rejects_huge_ratio() {
        assert!(matches!(
            supersonic_mach(1e9, 1.2),
            Err(CoreError::ExpansionRatioTooLarge { .. })
        ));
    }
}
