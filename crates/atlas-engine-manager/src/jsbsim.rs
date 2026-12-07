//! Real JSBSim benchmark adapter, driven through the Python bindings.
//!
//! JSBSim is an open-source six-degree-of-freedom flight-dynamics model. This adapter runs its
//! standard-atmosphere model at seven altitudes through the property tree — temperature,
//! static pressure, density and speed of sound — and compares every value with the 1976
//! International Standard Atmosphere computed here from the defining equations.
//!
//! The reference is not read back from JSBSim: the troposphere uses `T = T₀ − L h` and
//! `p = p₀ (T/T₀)^(g/RL)`, the lower stratosphere `T = 216.65 K` and
//! `p = 22 632.06 Pa · exp(−g (h − 11 km)/(R T))`; density and sound speed follow from the ideal
//! gas law. Agreement is 0.47 % at worst because JSBSim interpolates a 5,000 ft table rather than
//! evaluating the exponential, so the check is a bound rather than a bit-for-bit reproduction.
//!
//! What this does *not* cover: trim or the integrated flight path. JSBSim's trim solver rejects
//! the bundled `c172x` and `A4` models in 1.3.3 ("udot does not appear to be trimmable"), so no
//! trimmed-flight result is claimed.
//!
//! The interpreter is discovered by [`crate::python`]; `jsbsim` must be importable from it.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Altitudes sampled by the benchmark, in feet: sea level through the lower stratosphere, with
/// the tropopause itself (36,089 ft) in the set.
const ALTITUDES_FT: [f64; 7] = [
    0.0, 5_000.0, 10_000.0, 15_000.0, 25_000.0, 36_089.0, 45_000.0,
];

/// Feet per metre, exactly 0.3048 by definition.
const FEET_PER_METRE: f64 = 0.304_8;
/// ISA sea-level constants and lapse rate.
const SEA_LEVEL_TEMPERATURE_K: f64 = 288.15;
const SEA_LEVEL_PRESSURE_PA: f64 = 101_325.0;
const TEMPERATURE_LAPSE_K_PER_M: f64 = 0.006_5;
const TROPOPAUSE_ALTITUDE_M: f64 = 11_000.0;
const TROPOPAUSE_TEMPERATURE_K: f64 = 216.65;
const TROPOPAUSE_PRESSURE_PA: f64 = 22_632.06;
const GRAVITY_M_S2: f64 = 9.806_65;
/// Specific gas constant of dry air and the ratio of specific heats.
const AIR_GAS_CONSTANT_J_KG_K: f64 = 287.052_87;
const AIR_HEAT_RATIO: f64 = 1.4;

/// Verified result of one real JSBSim atmosphere run.
#[derive(Debug, Clone, Serialize)]
pub struct JsbsimBenchmark {
    /// JSBSim Python package version.
    pub solver_version: String,
    /// Version string the engine itself reports.
    pub engine_version: String,
    /// Python interpreter used.
    pub executable: String,
    /// Model the engine loaded to obtain an atmosphere instance.
    pub model: String,
    pub altitudes_ft: Vec<f64>,
    /// Temperature, pressure, density and sound speed JSBSim reported, in K, Pa, kg/m³ and m/s.
    pub temperatures_k: Vec<f64>,
    pub pressures_pa: Vec<f64>,
    pub densities_kg_m3: Vec<f64>,
    pub sound_speeds_m_s: Vec<f64>,
    /// The same quantities from the 1976 ISA equations.
    pub analytic_temperatures_k: Vec<f64>,
    pub analytic_pressures_pa: Vec<f64>,
    pub analytic_densities_kg_m3: Vec<f64>,
    pub analytic_sound_speeds_m_s: Vec<f64>,
    /// Largest relative deviation of each quantity, in percent.
    pub max_temperature_error_percent: f64,
    pub max_pressure_error_percent: f64,
    pub max_density_error_percent: f64,
    pub max_sound_speed_error_percent: f64,
    /// The largest of the four, which is the headline deviation.
    pub error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// Simulated time a submitted aircraft is integrated for, in seconds.
pub const JOB_SECONDS: f64 = 1.0;
/// Altitude a submitted aircraft starts at, in feet: high enough that its gear never touches the
/// ground during the run.
pub const JOB_ALTITUDE_FT: f64 = 1_000.0;
/// Standard gravity JSBSim uses, in ft/s² (9.80665 m/s² over 0.3048 m/ft).
pub const GRAVITY_FT_S2: f64 = 9.806_65 / FEET_PER_METRE;

/// Verified result of one submitted aircraft.
#[derive(Debug, Clone, Serialize)]
pub struct JsbsimJob {
    /// JSBSim Python package version, and the version the engine itself reports.
    pub solver_version: String,
    pub engine_version: String,
    /// The aircraft name the model declares, which is the directory JSBSim loads it from.
    pub aircraft: String,
    pub aircraft_bytes: usize,
    /// The model's own integration step, in seconds.
    pub delta_t_s: f64,
    pub simulated_seconds: f64,
    pub steps: u64,
    pub initial_altitude_ft: f64,
    /// State at the end of the run.
    pub final_altitude_ft: f64,
    pub velocities_fps: [f64; 3],
    pub attitude_deg: [f64; 3],
    pub mach: f64,
    /// The fall and the speed a point mass released from rest would reach in `simulated_seconds`.
    pub free_fall_drop_ft: f64,
    pub free_fall_speed_fps: f64,
    /// How far the run's own fall and speed are from that, in percent of the reference.
    pub fall_error_percent: f64,
    pub speed_error_percent: f64,
    pub log: String,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted aircraft and the solver's stdout.
    pub provenance_hash: String,
}

/// The aircraft the benchmark and the job template use: a mass with no lift and no drag.
#[must_use]
pub fn example_aircraft() -> &'static str {
    include_str!("jsbsim_free_fall.xml")
}

/// Whether `text` is an aircraft configuration file JSBSim can load.
#[must_use]
pub fn is_aircraft(text: &str) -> bool {
    text.contains("<fdm_config") && text.contains("</fdm_config>")
}

/// The `name` attribute of the submitted model's `<fdm_config>` element.
///
/// JSBSim loads an aircraft by name from `aircraft/<name>/<name>.xml`, so the name has to be a
/// plain file-name component before anything is written.
#[must_use]
pub fn aircraft_name(text: &str) -> Option<String> {
    let start = text.find("<fdm_config")?;
    let end = text[start..].find('>')? + start;
    let opening = &text[start..end];
    let name_start = opening.find("name=")? + "name=".len();
    let quote = opening[name_start..].chars().next()?;
    let rest = &opening[name_start + quote.len_utf8()..];
    let name = &rest[..rest.find(quote)?];
    if name.is_empty()
        || !name.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return None;
    }
    Some(name.to_string())
}

/// Load a submitted aircraft, integrate it for [`JOB_SECONDS`] and report where it ended up.
pub fn run_aircraft(text: &str, timeout: Duration) -> Result<JsbsimJob, String> {
    let (_, version) = available().ok_or(
        "jsbsim is not importable: set ATLAS_PYTHON to an interpreter with jsbsim installed",
    )?;
    let name = aircraft_name(text).ok_or_else(|| {
        "the submitted model declares no usable `name` on its <fdm_config> element: JSBSim loads \
         an aircraft by name"
            .to_string()
    })?;
    let path = format!("aircraft/{name}/{name}.xml");
    let files = vec![(path, text.to_string())];
    let started = Instant::now();
    let (result, stdout) = python::run_json_with_files(job_script(), &files, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if !python::boolean(&result, "loaded")? {
        return Err(format!(
            "JSBSim could not load the submitted aircraft `{name}`: {}",
            result
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("the engine gave no reason")
        ));
    }
    let numbers = |key: &str| -> Result<Vec<f64>, String> {
        result
            .get(key)
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| format!("the solver output has no {key}"))?
            .iter()
            .map(|value| {
                value
                    .as_f64()
                    .ok_or_else(|| format!("the solver output's {key} holds a non-number"))
            })
            .collect()
    };
    let velocities = numbers("velocities_fps")?;
    let attitude = numbers("attitude_deg")?;
    if velocities.len() != 3 || attitude.len() != 3 {
        return Err("the solver reported an incomplete state".to_string());
    }
    let simulated_seconds = python::number(&result, "simulated_seconds")?;
    let free_fall_drop_ft = 0.5 * GRAVITY_FT_S2 * simulated_seconds * simulated_seconds;
    let free_fall_speed_fps = GRAVITY_FT_S2 * simulated_seconds;
    let final_altitude_ft = python::number(&result, "final_altitude_ft")?;
    let fall = (JOB_ALTITUDE_FT - final_altitude_ft).abs();
    let speed = velocities[2].abs();

    Ok(JsbsimJob {
        solver_version: version,
        engine_version: result
            .get("engine_version")
            .and_then(serde_json::Value::as_str)
            .ok_or("the solver output has no engine_version")?
            .to_string(),
        aircraft: name,
        aircraft_bytes: text.len(),
        delta_t_s: python::number(&result, "delta_t_s")?,
        simulated_seconds,
        steps: python::number(&result, "steps")? as u64,
        initial_altitude_ft: JOB_ALTITUDE_FT,
        final_altitude_ft,
        velocities_fps: [velocities[0], velocities[1], velocities[2]],
        attitude_deg: [attitude[0], attitude[1], attitude[2]],
        mach: python::number(&result, "mach")?,
        free_fall_drop_ft,
        free_fall_speed_fps,
        fall_error_percent: (fall - free_fall_drop_ft).abs() / free_fall_drop_ft * 100.0,
        speed_error_percent: (speed - free_fall_speed_fps).abs() / free_fall_speed_fps * 100.0,
        log: stdout.clone(),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[text.as_bytes(), stdout.as_bytes()]),
    })
}

/// Load the submitted aircraft from the scratch directory and step it for one simulated second.
fn job_script() -> &'static str {
    r#"import json
import os
import sys

import jsbsim

root = os.environ["ATLAS_JOB_INPUT"]
execution = jsbsim.FGFDMExec(root)
execution.set_debug_level(0)
execution.set_output_path(root)
name = os.path.basename(sorted(os.listdir(os.path.join(root, "aircraft")))[0])
try:
    loaded = bool(execution.load_model(name))
except Exception as error:  # noqa: BLE001 - the reason is the result
    print(json.dumps({
        "loaded": False,
        "error": str(error).strip(),
        "engine_version": execution.get_version(),
    }))
    raise SystemExit(0)

if not loaded:
    print(json.dumps({
        "loaded": False,
        "error": "the engine rejected the configuration file",
        "engine_version": execution.get_version(),
    }))
    raise SystemExit(0)

execution.set_property_value("ic/h-sl-ft", 1000.0)
execution.set_property_value("ic/vc-kts", 0.0)
if not execution.run_ic():
    print(json.dumps({
        "loaded": False,
        "error": "the engine could not trim the submitted model at rest",
        "engine_version": execution.get_version(),
    }))
    raise SystemExit(0)

steps = 0
while execution.get_property_value("simulation/sim-time-sec") < 1.0 and steps < 200000:
    execution.run()
    steps += 1

state = {
    "loaded": True,
    "engine_version": execution.get_version(),
    "delta_t_s": float(execution.get_delta_t()),
    "simulated_seconds": float(execution.get_property_value("simulation/sim-time-sec")),
    "steps": steps,
    "final_altitude_ft": float(execution.get_property_value("position/h-sl-ft")),
    "velocities_fps": [
        float(execution.get_property_value("velocities/u-fps")),
        float(execution.get_property_value("velocities/v-fps")),
        float(execution.get_property_value("velocities/w-fps")),
    ],
    "attitude_deg": [
        float(execution.get_property_value("attitude/roll-deg")),
        float(execution.get_property_value("attitude/pitch-deg")),
        float(execution.get_property_value("attitude/heading-true-deg")),
    ],
    "mach": float(execution.get_property_value("velocities/mach")),
}
print(json.dumps(state))
"#
}

/// The interpreter and the JSBSim version, when the module is importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    let version = python::module_version("jsbsim", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected JSBSim version, or an error when it cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version("jsbsim", Duration::from_secs(60))
}

/// Sample the atmosphere at each altitude and compare it with the ISA closed form.
pub fn run_atmosphere_benchmark(timeout: Duration) -> Result<JsbsimBenchmark, String> {
    let (executable, version) = available().ok_or(
        "jsbsim is not importable: set ATLAS_PYTHON to an interpreter with the JSBSim bindings",
    )?;
    let started = Instant::now();
    let (result, _stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let temperatures_k = numbers(&result, "temperatures_k")?;
    let pressures_pa = numbers(&result, "pressures_pa")?;
    let densities_kg_m3 = numbers(&result, "densities_kg_m3")?;
    let sound_speeds_m_s = numbers(&result, "sound_speeds_m_s")?;
    for values in [
        &temperatures_k,
        &pressures_pa,
        &densities_kg_m3,
        &sound_speeds_m_s,
    ] {
        if values.len() != ALTITUDES_FT.len() {
            return Err(format!(
                "JSBSim returned {} values for {} altitudes",
                values.len(),
                ALTITUDES_FT.len()
            ));
        }
    }
    let engine_version = result
        .get("engine_version")
        .and_then(serde_json::Value::as_str)
        .ok_or("JSBSim reported no engine version")?
        .to_string();
    let model = result
        .get("model")
        .and_then(serde_json::Value::as_str)
        .ok_or("JSBSim reported no model name")?
        .to_string();

    let analytic: Vec<(f64, f64, f64, f64)> = ALTITUDES_FT
        .iter()
        .map(|feet| isa_at(feet * FEET_PER_METRE))
        .collect();

    let max_temperature_error_percent = max_error(&temperatures_k, analytic.iter().map(|v| v.0));
    let max_pressure_error_percent = max_error(&pressures_pa, analytic.iter().map(|v| v.1));
    let max_density_error_percent = max_error(&densities_kg_m3, analytic.iter().map(|v| v.2));
    let max_sound_speed_error_percent = max_error(&sound_speeds_m_s, analytic.iter().map(|v| v.3));
    let error_percent = max_temperature_error_percent
        .max(max_pressure_error_percent)
        .max(max_density_error_percent)
        .max(max_sound_speed_error_percent);

    Ok(JsbsimBenchmark {
        solver_version: version,
        engine_version,
        executable: executable.display().to_string(),
        model,
        altitudes_ft: ALTITUDES_FT.to_vec(),
        temperatures_k,
        pressures_pa,
        densities_kg_m3,
        sound_speeds_m_s,
        analytic_temperatures_k: analytic.iter().map(|v| v.0).collect(),
        analytic_pressures_pa: analytic.iter().map(|v| v.1).collect(),
        analytic_densities_kg_m3: analytic.iter().map(|v| v.2).collect(),
        analytic_sound_speeds_m_s: analytic.iter().map(|v| v.3).collect(),
        max_temperature_error_percent,
        max_pressure_error_percent,
        max_density_error_percent,
        max_sound_speed_error_percent,
        error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        // Digest the parsed result rather than the raw stdout: JSBSim prints its banner and the
        // scratch directory on every run, so stdout alone is not reproducible.
        provenance_hash: provenance(&[
            benchmark_script().as_bytes(),
            serde_json::to_string(&result)
                .unwrap_or_default()
                .as_bytes(),
        ]),
    })
}

/// Read a required array of numbers from the solver's JSON object.
fn numbers(value: &serde_json::Value, key: &str) -> Result<Vec<f64>, String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(serde_json::Value::as_f64)
                .collect()
        })
        .ok_or_else(|| format!("the solver output has no `{key}` array"))
}

/// Largest `|measured − analytic| / analytic`, in percent.
fn max_error(measured: &[f64], analytic: impl Iterator<Item = f64>) -> f64 {
    measured
        .iter()
        .zip(analytic)
        .map(|(measured, analytic)| (measured - analytic).abs() / analytic * 100.0)
        .fold(0.0_f64, f64::max)
}

/// Temperature, pressure, density and sound speed of the 1976 ISA at `altitude_m`.
fn isa_at(altitude_m: f64) -> (f64, f64, f64, f64) {
    let (temperature, pressure) = if altitude_m < TROPOPAUSE_ALTITUDE_M {
        let temperature = SEA_LEVEL_TEMPERATURE_K - TEMPERATURE_LAPSE_K_PER_M * altitude_m;
        let exponent = GRAVITY_M_S2 / (AIR_GAS_CONSTANT_J_KG_K * TEMPERATURE_LAPSE_K_PER_M);
        let pressure =
            SEA_LEVEL_PRESSURE_PA * (temperature / SEA_LEVEL_TEMPERATURE_K).powf(exponent);
        (temperature, pressure)
    } else {
        let exponent = -GRAVITY_M_S2 * (altitude_m - TROPOPAUSE_ALTITUDE_M)
            / (AIR_GAS_CONSTANT_J_KG_K * TROPOPAUSE_TEMPERATURE_K);
        (
            TROPOPAUSE_TEMPERATURE_K,
            TROPOPAUSE_PRESSURE_PA * exponent.exp(),
        )
    };
    let density = pressure / (AIR_GAS_CONSTANT_J_KG_K * temperature);
    let sound_speed = (AIR_HEAT_RATIO * AIR_GAS_CONSTANT_J_KG_K * temperature).sqrt();
    (temperature, pressure, density, sound_speed)
}

fn benchmark_script() -> &'static str {
    r#"import json
import tempfile

import jsbsim

# Exact unit definitions: one foot is 0.3048 m, one psf is 47.88025898033584 Pa and one
# slug/ft³ is 515.3788183931961 kg/m³.
FEET = 0.3048
PSF = 47.88025898033584
SLUG_PER_FT3 = 515.3788183931961
ALTITUDES_FT = [0.0, 5000.0, 10000.0, 15000.0, 25000.0, 36089.0, 45000.0]

samples = []
with tempfile.TemporaryDirectory() as workspace:
    # The output path keeps JSBSim's CSV writer inside the scratch directory instead of the
    # caller's working directory.
    execution = jsbsim.FGFDMExec(None)
    execution.set_debug_level(0)
    execution.set_output_path(workspace)
    if not execution.load_model("c172x"):
        raise SystemExit("JSBSim could not load its bundled c172x model")
    engine_version = execution.get_version()
    for altitude in ALTITUDES_FT:
        execution.set_property_value("ic/h-sl-ft", altitude)
        if not execution.run_ic():
            raise SystemExit("JSBSim failed to initialise at %s ft" % altitude)
        samples.append({
            "temperature_k": execution.get_property_value("atmosphere/T-R") * 5.0 / 9.0,
            "pressure_pa": execution.get_property_value("atmosphere/P-psf") * PSF,
            "density_kg_m3": execution.get_property_value("atmosphere/rho-slugs_ft3") * SLUG_PER_FT3,
            "sound_speed_m_s": execution.get_property_value("atmosphere/a-fps") * FEET,
        })

print(json.dumps({
    "engine_version": engine_version,
    "model": "c172x",
    "temperatures_k": [s["temperature_k"] for s in samples],
    "pressures_pa": [s["pressure_pa"] for s in samples],
    "densities_kg_m3": [s["density_kg_m3"] for s in samples],
    "sound_speeds_m_s": [s["sound_speed_m_s"] for s in samples],
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closed_form_is_the_standard_atmosphere() {
        let (temperature, pressure, density, sound_speed) = isa_at(0.0);
        assert!((temperature - 288.15).abs() < 1e-12);
        assert!((pressure - 101_325.0).abs() < 1e-9);
        // ISA sea-level density is 1.225 kg/m³ to the digits the standard quotes.
        assert!((density - 1.225).abs() < 2e-3, "{density}");
        assert!((sound_speed - 340.294).abs() < 0.01, "{sound_speed}");

        // The tropopause is a corner: temperature stops falling and the exponent changes.
        let (tropopause_temperature, tropopause_pressure, _, _) = isa_at(TROPOPAUSE_ALTITUDE_M);
        assert!((tropopause_temperature - 216.65).abs() < 1e-9);
        assert!((tropopause_pressure - 22_632.06).abs() < 1e-6);
        let (above, above_pressure, _, _) = isa_at(15_000.0);
        assert!((above - 216.65).abs() < 1e-12);
        assert!(above_pressure < tropopause_pressure);
        // Pressure halves roughly every 5.5 km in the lower atmosphere.
        assert!(isa_at(5_500.0).1 < 0.5 * 101_325.0);
        assert!(isa_at(5_500.0).1 > 0.49 * 101_325.0);
    }

    #[test]
    fn benchmark_runs_when_jsbsim_is_importable() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: jsbsim is not importable in this environment");
            return Ok(());
        }
        let result =
            run_atmosphere_benchmark(Duration::from_secs(180)).map_err(std::io::Error::other)?;
        assert_eq!(result.temperatures_k.len(), ALTITUDES_FT.len());
        // JSBSim interpolates a 5,000 ft atmosphere table, so 0.47 % is the observed bound.
        assert!(
            result.error_percent < 1.0,
            "JSBSim atmosphere deviates from the ISA by {:.3e}%",
            result.error_percent
        );
        assert!(
            result.max_temperature_error_percent < 0.1,
            "temperature deviates by {:.3e}%",
            result.max_temperature_error_percent
        );
        assert!(
            result.engine_version.starts_with("1."),
            "{}",
            result.engine_version
        );
        assert_eq!(result.model, "c172x");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn an_aircraft_is_an_fdm_config_with_a_usable_name() {
        assert!(is_aircraft(example_aircraft()));
        assert_eq!(
            aircraft_name(example_aircraft()).as_deref(),
            Some("atlas-free-fall")
        );
        assert!(!is_aircraft("<aircraft/>"));
        // A name is a file-name component, never a path.
        assert_eq!(
            aircraft_name(r#"<fdm_config name="../escape" version="2.0">"#),
            None
        );
        assert_eq!(aircraft_name(r#"<fdm_config version="2.0">"#), None);
    }

    /// The checked-in aircraft has no lift and no drag, so JSBSim must integrate it as a point mass:
    /// one simulated second of free fall from rest.
    #[test]
    fn a_submitted_aircraft_falls_like_a_point_mass() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: jsbsim is not importable in this environment");
            return Ok(());
        }
        let job = run_aircraft(example_aircraft(), Duration::from_secs(120))
            .map_err(std::io::Error::other)?;
        assert_eq!(job.aircraft, "atlas-free-fall");
        assert!(job.steps > 100, "{} steps", job.steps);
        assert!((job.simulated_seconds - JOB_SECONDS).abs() < 0.02);
        // JSBSim's own integration leaves a sub-percent gap with the continuous solution.
        assert!(
            job.fall_error_percent < 1.0,
            "aircraft fell {} ft, free fall is {} ft ({:.3}% apart)",
            JOB_ALTITUDE_FT - job.final_altitude_ft,
            job.free_fall_drop_ft,
            job.fall_error_percent
        );
        assert!(
            job.speed_error_percent < 1.0,
            "aircraft reached {} ft/s, free fall is {} ft/s ({:.3}% apart)",
            job.velocities_fps[2],
            job.free_fall_speed_fps,
            job.speed_error_percent
        );
        assert!(job.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
