//! Engine config loading and validation.
//!
//! Port of `EngineConfigSchema` (Pydantic) and `load_engine_config`. Like
//! Pydantic, it collects **every** field error before reporting, checks the
//! cross-field rule (exit area ≥ throat area) only when all fields are valid,
//! and ignores unknown keys. Messages use Pydantic's wording.
//!
//! Known differences from RISE 1.x, all deliberate:
//! - YAML 1.2 (saphyr) instead of PyYAML's YAML 1.1. For these flat files the
//!   only visible effect is that `1e6` is read as a number directly (Python
//!   read it as a string, which Pydantic then converted to the same number).
//! - `inf` / `nan` are rejected ("Input should be a finite number").
//! - Booleans are rejected for numeric fields.

use rise_core::simulation::SimulationInput;
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use std::fmt;
use std::path::Path;

/// One validation problem, located at a field (or the whole config).
#[derive(Debug, Clone, PartialEq)]
pub struct FieldError {
    /// Field name, or `None` for a whole-config (cross-field) error.
    pub field: Option<&'static str>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConfigError {
    Io {
        path: String,
        message: String,
    },
    Yaml {
        path: String,
        message: String,
    },
    Invalid {
        path: String,
        errors: Vec<FieldError>,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(f, "Cannot read engine config ({path}): {message}")
            }
            Self::Yaml { path, message } => {
                write!(f, "Invalid YAML in engine config ({path}): {message}")
            }
            Self::Invalid { path, errors } => {
                write!(f, "Invalid engine config ({path}):")?;
                for e in errors {
                    match e.field {
                        Some(name) => write!(f, "\n  - {name}: {}", e.message)?,
                        None => write!(f, "\n  - {}", e.message)?,
                    }
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Clone, Copy)]
enum Rule {
    Gt0,
    Ge0,
}

/// Collects values and errors in schema order.
struct Reader<'a> {
    map: Vec<(String, &'a Yaml<'a>)>,
    errors: Vec<FieldError>,
}

impl<'a> Reader<'a> {
    fn get(&self, key: &str) -> Option<&'a Yaml<'a>> {
        self.map.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }

    fn err(&mut self, field: &'static str, message: &str) {
        self.errors.push(FieldError {
            field: Some(field),
            message: message.to_owned(),
        });
    }

    fn number(&mut self, field: &'static str, v: &Yaml<'_>, rule: Rule) -> Option<f64> {
        let x = match v {
            Yaml::Value(Scalar::FloatingPoint(x)) => x.into_inner(),
            Yaml::Value(Scalar::Integer(i)) => *i as f64,
            Yaml::Value(Scalar::String(s)) => match s.trim().parse::<f64>() {
                Ok(x) => x,
                Err(_) => {
                    self.err(
                        field,
                        "Input should be a valid number, unable to parse string as a number",
                    );
                    return None;
                }
            },
            _ => {
                self.err(field, "Input should be a valid number");
                return None;
            }
        };
        if !x.is_finite() {
            self.err(field, "Input should be a finite number");
            return None;
        }
        match rule {
            Rule::Gt0 if x <= 0.0 => {
                self.err(field, "Input should be greater than 0");
                None
            }
            Rule::Ge0 if x < 0.0 => {
                self.err(field, "Input should be greater than or equal to 0");
                None
            }
            _ => Some(x),
        }
    }

    fn string(&mut self, field: &'static str, v: &Yaml<'_>) -> Option<String> {
        match v {
            Yaml::Value(Scalar::String(s)) => Some(s.to_string()),
            _ => {
                self.err(field, "Input should be a valid string");
                None
            }
        }
    }

    fn is_null(v: &Yaml<'_>) -> bool {
        matches!(v, Yaml::Value(Scalar::Null))
    }

    fn req_num(&mut self, field: &'static str, rule: Rule) -> f64 {
        match self.get(field) {
            None => {
                self.err(field, "Field required");
                0.0
            }
            Some(v) => self.number(field, v, rule).unwrap_or(0.0),
        }
    }

    fn req_str(&mut self, field: &'static str) -> String {
        match self.get(field) {
            None => {
                self.err(field, "Field required");
                String::new()
            }
            Some(v) => self.string(field, v).unwrap_or_default(),
        }
    }

    fn opt_num(&mut self, field: &'static str, rule: Rule) -> Option<f64> {
        match self.get(field) {
            None => None,
            Some(v) if Self::is_null(v) => None,
            Some(v) => self.number(field, v, rule),
        }
    }

    fn opt_str(&mut self, field: &'static str) -> Option<String> {
        match self.get(field) {
            None => None,
            Some(v) if Self::is_null(v) => None,
            Some(v) => self.string(field, v),
        }
    }
}

/// Parse and validate engine config text. `path` is only used in messages.
pub fn parse_engine_config(text: &str, path: &str) -> Result<SimulationInput, ConfigError> {
    let docs = Yaml::load_from_str(text).map_err(|e| ConfigError::Yaml {
        path: path.to_owned(),
        message: e.to_string(),
    })?;
    let not_a_mapping = || ConfigError::Invalid {
        path: path.to_owned(),
        errors: vec![FieldError {
            field: None,
            message: "Input should be a valid dictionary".into(),
        }],
    };
    let Some(Yaml::Mapping(mapping)) = docs.first() else {
        return Err(not_a_mapping());
    };
    let map = mapping
        .iter()
        .filter_map(|(k, v)| match k {
            Yaml::Value(Scalar::String(s)) => Some((s.to_string(), v)),
            _ => None,
        })
        .collect();
    let mut r = Reader {
        map,
        errors: Vec::new(),
    };

    let input = SimulationInput {
        engine_name: r.req_str("name"),
        throat_area_m2: r.req_num("throat_area_m2", Rule::Gt0),
        exit_area_m2: r.req_num("exit_area_m2", Rule::Gt0),
        chamber_pressure_pa: r.req_num("chamber_pressure_pa", Rule::Gt0),
        ambient_pressure_pa: r.req_num("ambient_pressure_pa", Rule::Ge0),
        mass_flow_kg_s: r.req_num("mass_flow_kg_s", Rule::Gt0),
        characteristic_length_m: r.req_num("characteristic_length_m", Rule::Gt0),
        contraction_ratio: r.req_num("contraction_ratio", Rule::Gt0),
        convergent_half_angle_deg: r.req_num("convergent_half_angle_deg", Rule::Gt0),
        divergent_half_angle_deg: r.req_num("divergent_half_angle_deg", Rule::Gt0),
        nozzle_length_method: r.req_str("nozzle_length_method"),
        oxidizer: r.opt_str("oxidizer"),
        fuel: r.opt_str("fuel"),
        mixture_ratio: r.opt_num("mixture_ratio", Rule::Gt0),
        gamma: r.opt_num("gamma", Rule::Gt0),
        molecular_weight_kg_per_kmol: r.opt_num("molecular_weight_kg_per_kmol", Rule::Gt0),
        chamber_temperature_k: r.opt_num("chamber_temperature_k", Rule::Gt0),
        exit_velocity_m_s: r.opt_num("exit_velocity_m_s", Rule::Gt0),
        exit_pressure_pa: r.opt_num("exit_pressure_pa", Rule::Ge0),
        initial_chamber_pressure_pa: r.opt_num("initial_chamber_pressure_pa", Rule::Gt0),
        burn_time_s: r.opt_num("burn_time_s", Rule::Gt0),
        time_step_s: r.opt_num("time_step_s", Rule::Gt0),
        propellant_mass_kg: r.opt_num("propellant_mass_kg", Rule::Ge0),
        min_chamber_pressure_pa: r.opt_num("min_chamber_pressure_pa", Rule::Ge0),
        mass_flow_decay_model: r.opt_str("mass_flow_decay_model"),
    };

    // Cross-field rule, only once every field is valid (Pydantic "after" validator).
    if r.errors.is_empty() && input.exit_area_m2 < input.throat_area_m2 {
        r.errors.push(FieldError {
            field: None,
            message: "Value error, exit_area_m2 must be >= throat_area_m2".into(),
        });
    }

    if r.errors.is_empty() {
        Ok(input)
    } else {
        Err(ConfigError::Invalid {
            path: path.to_owned(),
            errors: r.errors,
        })
    }
}

fn yaml_str(v: &str) -> String {
    let mut s = String::with_capacity(v.len() + 2);
    s.push('"');
    for ch in v.chars() {
        match ch {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

/// Write a request back as engine YAML (same field names as the schema;
/// unset optional fields are left out). `parse_engine_config(to_yaml(x))`
/// returns `x` again: the app validates edits this way, so it reports
/// exactly the CLI's messages.
pub fn to_yaml(i: &SimulationInput) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let mut num = |k: &str, v: f64| {
        let _ = writeln!(s, "{k}: {v:?}");
    };
    num("throat_area_m2", i.throat_area_m2);
    num("exit_area_m2", i.exit_area_m2);
    num("chamber_pressure_pa", i.chamber_pressure_pa);
    num("ambient_pressure_pa", i.ambient_pressure_pa);
    num("mass_flow_kg_s", i.mass_flow_kg_s);
    num("characteristic_length_m", i.characteristic_length_m);
    num("contraction_ratio", i.contraction_ratio);
    num("convergent_half_angle_deg", i.convergent_half_angle_deg);
    num("divergent_half_angle_deg", i.divergent_half_angle_deg);
    let opts = [
        ("mixture_ratio", i.mixture_ratio),
        ("gamma", i.gamma),
        (
            "molecular_weight_kg_per_kmol",
            i.molecular_weight_kg_per_kmol,
        ),
        ("chamber_temperature_k", i.chamber_temperature_k),
        ("exit_velocity_m_s", i.exit_velocity_m_s),
        ("exit_pressure_pa", i.exit_pressure_pa),
        ("initial_chamber_pressure_pa", i.initial_chamber_pressure_pa),
        ("burn_time_s", i.burn_time_s),
        ("time_step_s", i.time_step_s),
        ("propellant_mass_kg", i.propellant_mass_kg),
        ("min_chamber_pressure_pa", i.min_chamber_pressure_pa),
    ];
    for (k, v) in opts {
        if let Some(v) = v {
            num(k, v);
        }
    }
    let mut head = String::new();
    let _ = writeln!(head, "name: {}", yaml_str(&i.engine_name));
    if let Some(v) = &i.oxidizer {
        let _ = writeln!(head, "oxidizer: {}", yaml_str(v));
    }
    if let Some(v) = &i.fuel {
        let _ = writeln!(head, "fuel: {}", yaml_str(v));
    }
    let _ = writeln!(
        head,
        "nozzle_length_method: {}",
        yaml_str(&i.nozzle_length_method)
    );
    if let Some(v) = &i.mass_flow_decay_model {
        let _ = writeln!(head, "mass_flow_decay_model: {}", yaml_str(v));
    }
    head + &s
}

/// Read, parse and validate an engine config file.
pub fn load_engine_config(path: &Path) -> Result<SimulationInput, ConfigError> {
    let shown = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Io {
        path: shown.clone(),
        message: e.to_string(),
    })?;
    parse_engine_config(&text, &shown)
}

#[cfg(test)]
mod yaml_tests {
    use super::*;

    #[test]
    fn to_yaml_round_trips_every_shipped_config() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../configs/engines");
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "yaml") {
                let a = load_engine_config(&p).unwrap();
                let b = parse_engine_config(&to_yaml(&a), "roundtrip").unwrap();
                assert_eq!(a, b, "{}", p.display());
                n += 1;
            }
        }
        assert!(n >= 1);
        let odd = SimulationInput {
            engine_name: "a \"q\" \\ b".into(),
            time_step_s: Some(1e-5),
            ..parse_engine_config(
                &std::fs::read_to_string(format!("{dir}/pressure_fed_test.yaml")).unwrap(),
                "x",
            )
            .unwrap()
        };
        assert_eq!(parse_engine_config(&to_yaml(&odd), "x").unwrap(), odd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "
name: t
throat_area_m2: 0.001
exit_area_m2: 0.005
chamber_pressure_pa: 2e6
ambient_pressure_pa: 0
mass_flow_kg_s: '1.5'
characteristic_length_m: 1
contraction_ratio: 4
convergent_half_angle_deg: 30
divergent_half_angle_deg: 15
nozzle_length_method: conical
gamma: ~
unknown_key: ignored
";

    #[test]
    fn parses_numbers_ints_numeric_strings_and_nulls() {
        let i = parse_engine_config(GOOD, "x").unwrap();
        assert_eq!(i.chamber_pressure_pa, 2e6);
        assert_eq!(i.ambient_pressure_pa, 0.0);
        assert_eq!(i.mass_flow_kg_s, 1.5);
        assert_eq!(i.gamma, None);
    }

    #[test]
    fn collects_all_errors_in_schema_order() {
        let text = GOOD
            .replace("chamber_pressure_pa: 2e6", "chamber_pressure_pa: -1")
            .replace("ambient_pressure_pa: 0", "ambient_pressure_pa: -3")
            .replace("name: t", "name: 12");
        let err = parse_engine_config(&text, "x").unwrap_err().to_string();
        assert_eq!(
            err,
            "Invalid engine config (x):\n  - name: Input should be a valid string\
             \n  - chamber_pressure_pa: Input should be greater than 0\
             \n  - ambient_pressure_pa: Input should be greater than or equal to 0"
        );
    }

    #[test]
    fn rejects_non_mapping_and_non_finite() {
        assert!(parse_engine_config("- a\n- b\n", "x")
            .unwrap_err()
            .to_string()
            .contains("valid dictionary"));
        assert!(parse_engine_config("", "x")
            .unwrap_err()
            .to_string()
            .contains("valid dictionary"));
        let text = GOOD.replace("contraction_ratio: 4", "contraction_ratio: .inf");
        assert!(parse_engine_config(&text, "x")
            .unwrap_err()
            .to_string()
            .contains("finite"));
    }
}
