//! Chamber and nozzle sizing. Port of `geometry_service.py`.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometryResult {
    pub throat_diameter_m: f64,
    pub throat_radius_m: f64,
    pub chamber_volume_m3: f64,
    pub chamber_diameter_m: f64,
    pub chamber_length_m: f64,
    pub converging_length_m: f64,
    pub diverging_length_m: f64,
    pub exit_diameter_m: f64,
    pub expansion_ratio: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometryInput {
    pub throat_area_m2: f64,
    pub exit_area_m2: f64,
    pub characteristic_length_m: f64,
    pub contraction_ratio: f64,
    pub convergent_half_angle_deg: f64,
    pub divergent_half_angle_deg: f64,
}

pub fn compute_geometry(i: &GeometryInput) -> GeometryResult {
    let throat_diameter_m = 2.0 * (i.throat_area_m2 / PI).sqrt();
    let throat_radius_m = throat_diameter_m / 2.0;
    let exit_diameter_m = 2.0 * (i.exit_area_m2 / PI).sqrt();
    let chamber_diameter_m = i.contraction_ratio.sqrt() * throat_diameter_m;
    let chamber_volume_m3 = i.characteristic_length_m * i.throat_area_m2;
    let chamber_length_m = chamber_volume_m3 / (PI * (chamber_diameter_m / 2.0).powf(2.0));

    let convergent_half_angle_rad = i.convergent_half_angle_deg.to_radians();
    let divergent_half_angle_rad = i.divergent_half_angle_deg.to_radians();

    let converging_length_m =
        (chamber_diameter_m - throat_diameter_m) / (2.0 * convergent_half_angle_rad.tan());
    let diverging_length_m =
        (exit_diameter_m - throat_diameter_m) / (2.0 * divergent_half_angle_rad.tan());

    GeometryResult {
        throat_diameter_m,
        throat_radius_m,
        chamber_volume_m3,
        chamber_diameter_m,
        chamber_length_m,
        converging_length_m,
        diverging_length_m,
        exit_diameter_m,
        expansion_ratio: i.exit_area_m2 / i.throat_area_m2,
    }
}
