//! U.S. Standard Atmosphere 1976, 0–86 km (geometric), for altitude sweeps.
//!
//! The seven layers below 86 km, with the hydrostatic equation integrated in
//! geopotential altitude. Above 86 km the pressure is below 0.4 Pa and the
//! model returns 0 (vacuum), which changes rocket thrust by less than 1e-4 %.

/// Earth radius used by the standard to convert geometric to geopotential altitude, m.
const R0: f64 = 6_356_766.0;
const G0: f64 = 9.80665;
const R_AIR: f64 = 287.052_87; // J/(kg·K), R*/M0 of the standard
/// Layer base geopotential height (m), base temperature (K), lapse rate (K/m), base pressure (Pa).
const LAYERS: [(f64, f64, f64, f64); 7] = [
    (0.0, 288.15, -0.0065, 101_325.0),
    (11_000.0, 216.65, 0.0, 22_632.06),
    (20_000.0, 216.65, 0.001, 5_474.889),
    (32_000.0, 228.65, 0.0028, 868.0187),
    (47_000.0, 270.65, 0.0, 110.9063),
    (51_000.0, 270.65, -0.0028, 66.938_87),
    (71_000.0, 214.65, -0.002, 3.956_420),
];
/// Upper limit of the model, geometric altitude, m.
pub const TOP_M: f64 = 86_000.0;

/// Ambient conditions at one altitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ambient {
    pub pressure_pa: f64,
    pub temperature_k: f64,
    pub density_kg_m3: f64,
}

/// Standard atmosphere at a geometric altitude in metres (negative values are
/// clamped to sea level; above 86 km, vacuum).
pub fn standard_atmosphere(altitude_m: f64) -> Ambient {
    if altitude_m >= TOP_M {
        return Ambient {
            pressure_pa: 0.0,
            temperature_k: 186.87,
            density_kg_m3: 0.0,
        };
    }
    let z = altitude_m.max(0.0);
    let h = R0 * z / (R0 + z);
    let mut i = 0;
    while i + 1 < LAYERS.len() && h >= LAYERS[i + 1].0 {
        i += 1;
    }
    let (hb, tb, l, pb) = LAYERS[i];
    let t = tb + l * (h - hb);
    let p = if l == 0.0 {
        pb * (-G0 * (h - hb) / (R_AIR * tb)).exp()
    } else {
        pb * (tb / t).powf(G0 / (R_AIR * l))
    };
    Ambient {
        pressure_pa: p,
        temperature_k: t,
        density_kg_m3: p / (R_AIR * t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Published table values (NOAA/NASA/USAF 1976, Table I), geometric altitude.
    #[test]
    fn matches_the_published_table() {
        for (z, p, t) in [
            (0.0, 101_325.0, 288.150),
            (5_000.0, 54_048.0, 255.676),
            (11_019.0, 22_632.0, 216.650),
            (20_000.0, 5_529.3, 216.650),
            (32_000.0, 889.06, 228.490),
            (50_000.0, 79.779, 270.650),
            (80_000.0, 1.0524, 198.639),
        ] {
            let a = standard_atmosphere(z);
            eprintln!("VALIDATION|US Standard Atmosphere 1976|NOAA/NASA/USAF 1976, Table I|z = {:.0} m: p {:.5e} Pa vs {p:e}, T {:.3} K vs {t}|{:.1e}|2e-4|{}", z, a.pressure_pa, a.temperature_k, (a.pressure_pa / p - 1.0).abs(), (a.pressure_pa / p - 1.0).abs() < 2e-4);
            assert!(
                (a.pressure_pa / p - 1.0).abs() < 2e-4,
                "{z}: {} vs {p}",
                a.pressure_pa
            );
            assert!(
                (a.temperature_k - t).abs() < 0.01,
                "{z}: {} vs {t}",
                a.temperature_k
            );
        }
        assert_eq!(standard_atmosphere(100_000.0).pressure_pa, 0.0);
    }
}
