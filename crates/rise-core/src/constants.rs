//! Physical constants and unit conversions.

/// Standard gravity, m/s². Defines specific impulse in seconds.
pub const STANDARD_GRAVITY_M_S2: f64 = 9.80665;

/// Universal gas constant, J/(kmol·K).
///
/// RISE 1.x uses the rounded value 8314.0 (CODATA: 8314.462618). It is kept
/// here for parity with the reference implementation; changing it is a
/// physics change and belongs in its own, documented step.
pub const R_UNIVERSAL_J_PER_KMOL_K: f64 = 8314.0;

/// Pascals per psi (absolute).
pub const PSIA_TO_PA: f64 = 6894.757293168;

/// psi (absolute) per pascal. Written as a division, as in RISE 1.x.
pub const PA_TO_PSIA: f64 = 1.0 / 6894.757293168;
