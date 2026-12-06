//! Real Cantera benchmark adapter.
//!
//! Cantera is a Python/C++ thermochemistry library, so this adapter runs a short script in a
//! separate interpreter, reads the JSON it prints, and checks the numbers against closed-form or
//! standard references: Mayer's relation, the ideal-gas law, and the standard enthalpy of
//! combustion of methane. The adiabatic flame temperature is reported as the value the library
//! computed; no accuracy claim is attached to it.
//!
//! The interpreter is discovered by [`crate::python`]; `cantera` must be importable from it.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Standard lower heating value of methane at 298.15 K with gaseous water, in kJ/mol.
const METHANE_LHV_KJ_PER_MOL: f64 = 802.3;

/// Verified result of one real Cantera run.
#[derive(Debug, Clone, Serialize)]
pub struct CanteraBenchmark {
    pub solver_version: String,
    pub executable: String,
    /// Lower heating value computed from the mechanism's species enthalpies, in kJ/mol CH4.
    pub lhv_kj_per_mol: f64,
    /// Standard reference the value above is compared with, in kJ/mol.
    pub lhv_reference_kj_per_mol: f64,
    pub lhv_error_percent: f64,
    /// Adiabatic (constant-pressure) flame temperature of stoichiometric methane/air, in K.
    pub flame_temperature_k: f64,
    /// `|cp − cv − R| / R`; zero to machine precision for an ideal gas.
    pub mayer_residual_relative: f64,
    /// `|ρ − pM/(RT)| / ρ`; zero to machine precision for an ideal gas.
    pub density_residual_relative: f64,
    /// `1 - lhv_error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// Verified result of one submitted mixture.
#[derive(Debug, Clone, Serialize)]
pub struct CanteraJob {
    pub solver_version: String,
    pub executable: String,
    pub mechanism: String,
    pub equilibrium: String,
    /// State the caller specified.
    pub temperature_k: f64,
    pub pressure_pa: f64,
    /// State after `equilibrate`.
    pub final_temperature_k: f64,
    pub final_pressure_pa: f64,
    pub density_kg_m3: f64,
    pub mean_molecular_weight: f64,
    /// Species present at more than 1e-6 mole fraction, largest first.
    pub mole_fractions: Vec<CanteraSpecies>,
    pub log: String,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted mixture and the solver's stdout.
    pub provenance_hash: String,
}

/// One species of a submitted mixture, as `equilibrate` left it.
#[derive(Debug, Clone, Serialize)]
pub struct CanteraSpecies {
    pub name: String,
    pub mole_fraction: f64,
}

/// The mixture the benchmark equilibrates: stoichiometric methane in air at 298.15 K.
///
/// Cantera's own mechanism files are the data entry point, so a submitted job names a mechanism
/// the installation ships plus a composition and the state to hold fixed.
#[must_use]
pub fn example_mixture() -> &'static str {
    r#"{
  "mechanism": "gri30.yaml",
  "temperature_k": 298.15,
  "pressure_atm": 1.0,
  "composition": "CH4:1, O2:2, N2:7.52",
  "equilibrium": "HP"
}
"#
}

/// The interpreter and the Cantera version, when the module is importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    let version = python::module_version("cantera", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected Cantera version, or an error when it cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version("cantera", Duration::from_secs(60))
}

/// Compute the methane energy balance and equilibrium flame temperature with Cantera.
pub fn run_thermochemistry_benchmark(timeout: Duration) -> Result<CanteraBenchmark, String> {
    let (executable, version) = available().ok_or(
        "cantera is not importable: set ATLAS_PYTHON to an interpreter with cantera installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let lhv_kj_per_mol = python::number(&result, "lhv_kj_per_mol")?;
    let flame_temperature_k = python::number(&result, "flame_temperature_k")?;
    let mayer_residual_relative = python::number(&result, "mayer_residual_relative")?;
    let density_residual_relative = python::number(&result, "density_residual_relative")?;
    let lhv_error_percent =
        (lhv_kj_per_mol - METHANE_LHV_KJ_PER_MOL).abs() / METHANE_LHV_KJ_PER_MOL * 100.0;

    Ok(CanteraBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        lhv_kj_per_mol,
        lhv_reference_kj_per_mol: METHANE_LHV_KJ_PER_MOL,
        lhv_error_percent,
        flame_temperature_k,
        mayer_residual_relative,
        density_residual_relative,
        accuracy_score: (1.0 - lhv_error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[benchmark_script().as_bytes(), stdout.as_bytes()]),
    })
}

/// Equilibrate a submitted mixture and report the state Cantera computed.
///
/// The submitted text is the JSON documented in [`example_mixture`]: a mechanism the installation
/// ships, the composition in Cantera's own notation and the state to hold fixed. The library's
/// parser decides whether the mechanism and the composition are real.
pub fn run_mixture(text: &str, timeout: Duration) -> Result<CanteraJob, String> {
    let (executable, version) = available().ok_or(
        "cantera is not importable: set ATLAS_PYTHON to an interpreter with cantera installed",
    )?;
    let started = Instant::now();
    let (result, stdout) =
        python::run_json_with_input(job_script(), "mixture.json", text, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let mole_fractions = result
        .get("mole_fractions")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver output has no mole fractions")?
        .iter()
        .map(|species| {
            Ok(CanteraSpecies {
                name: species
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("a species result has no name")?
                    .to_string(),
                mole_fraction: python::number(species, "x")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mechanism = result
        .get("mechanism")
        .and_then(serde_json::Value::as_str)
        .ok_or("the solver output has no mechanism name")?
        .to_string();
    let equilibrium = result
        .get("equilibrium")
        .and_then(serde_json::Value::as_str)
        .ok_or("the solver output has no equilibrium mode")?
        .to_string();

    let provenance_hash = provenance(&[text.as_bytes(), stdout.as_bytes()]);
    Ok(CanteraJob {
        solver_version: version,
        executable: executable.display().to_string(),
        mechanism,
        equilibrium,
        temperature_k: python::number(&result, "temperature_k")?,
        pressure_pa: python::number(&result, "pressure_pa")?,
        final_temperature_k: python::number(&result, "final_temperature_k")?,
        final_pressure_pa: python::number(&result, "final_pressure_pa")?,
        density_kg_m3: python::number(&result, "density_kg_m3")?,
        mean_molecular_weight: python::number(&result, "mean_molecular_weight")?,
        mole_fractions,
        log: stdout,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    })
}

/// Build the mixture from the submitted JSON, equilibrate it and print the resulting state.
fn job_script() -> &'static str {
    r#"import json
import os
import cantera as ct

with open(os.environ["ATLAS_JOB_INPUT"]) as handle:
    spec = json.load(handle)

mechanism = str(spec["mechanism"])
temperature = float(spec["temperature_k"])
pressure = float(spec.get("pressure_atm", 1.0)) * ct.one_atm
composition = spec["composition"]
mode = str(spec.get("equilibrium", "HP")).upper()

gas = ct.Solution(mechanism)
gas.TPX = temperature, pressure, composition
gas.equilibrate(mode)

print(json.dumps({
    "mechanism": mechanism,
    "equilibrium": mode,
    "temperature_k": temperature,
    "pressure_pa": pressure,
    "final_temperature_k": float(gas.T),
    "final_pressure_pa": float(gas.P),
    "density_kg_m3": float(gas.density),
    "mean_molecular_weight": float(gas.mean_molecular_weight),
    "mole_fractions": [
        {"name": str(name), "x": float(x)}
        for name, x in sorted(
            gas.mole_fraction_dict().items(), key=lambda item: -item[1]
        )
        if x > 1e-6
    ][:16],
}))
"#
}

fn benchmark_script() -> &'static str {
    r#"import json
import cantera as ct

gas = ct.Solution("gri30.yaml")
T0 = 298.15

def h(name):
    return gas.species(name).thermo.h(T0)

# CH4 + 2 O2 -> CO2 + 2 H2O(g), per mole of methane.
lhv = (h("CH4") + 2 * h("O2") - h("CO2") - 2 * h("H2O")) / 1e6

gas.TPX = T0, ct.one_atm, "CH4:1, O2:2, N2:7.52"
gas.equilibrate("HP")
flame = gas.T

gas.TPX = T0, ct.one_atm, "CH4:1, O2:2, N2:7.52"
specific_gas_constant = ct.gas_constant / gas.mean_molecular_weight
mayer = abs(gas.cp_mass - gas.cv_mass - specific_gas_constant) / specific_gas_constant
ideal_density = ct.one_atm * gas.mean_molecular_weight / (ct.gas_constant * T0)
density = abs(gas.density - ideal_density) / gas.density

print(json.dumps({
    "version": ct.__version__,
    "lhv_kj_per_mol": lhv,
    "flame_temperature_k": flame,
    "mayer_residual_relative": mayer,
    "density_residual_relative": density,
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submitted_mixture_reaches_the_flame_temperature() -> Result<(), Box<dyn std::error::Error>>
    {
        if available().is_none() {
            eprintln!("SKIP: cantera is not importable in this environment");
            return Ok(());
        }
        let job = run_mixture(example_mixture(), Duration::from_secs(120))
            .map_err(std::io::Error::other)?;
        assert_eq!(job.mechanism, "gri30.yaml");
        assert_eq!(job.equilibrium, "HP");
        // Constant-pressure equilibrium of a stoichiometric methane flame lands in the same band
        // the benchmark checks, and the products are the ones combustion produces.
        assert!(
            (2000.0..2600.0).contains(&job.final_temperature_k),
            "submitted mixture equilibrated at {} K",
            job.final_temperature_k
        );
        assert!((job.final_pressure_pa - 101_325.0).abs() < 1.0);
        let names: Vec<&str> = job
            .mole_fractions
            .iter()
            .map(|species| species.name.as_str())
            .collect();
        assert!(names.contains(&"CO2"), "products: {names:?}");
        assert!(names.contains(&"H2O"), "products: {names:?}");
        assert!(job.density_kg_m3 > 0.0);
        assert!(job.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_mechanism_or_composition_cantera_cannot_read_is_an_error() {
        if available().is_none() {
            eprintln!("SKIP: cantera is not importable in this environment");
            return;
        }
        let unknown = r#"{"mechanism": "no-such-mechanism.yaml", "temperature_k": 300, "composition": "CH4:1"}"#;
        assert!(run_mixture(unknown, Duration::from_secs(60)).is_err());
        let unknown_species =
            r#"{"mechanism": "gri30.yaml", "temperature_k": 300, "composition": "XX:1"}"#;
        assert!(run_mixture(unknown_species, Duration::from_secs(60)).is_err());
    }

    #[test]
    fn benchmark_runs_when_cantera_is_importable() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: cantera is not importable in this environment");
            return Ok(());
        }
        let result = run_thermochemistry_benchmark(Duration::from_secs(120))
            .map_err(std::io::Error::other)?;
        assert!(
            result.lhv_error_percent < 0.2,
            "mechanism LHV {} kJ/mol differs from the standard {} kJ/mol by {:.4}%",
            result.lhv_kj_per_mol,
            result.lhv_reference_kj_per_mol,
            result.lhv_error_percent
        );
        assert!(
            (2000.0..2600.0).contains(&result.flame_temperature_k),
            "flame temperature {} K is not physical for methane/air",
            result.flame_temperature_k
        );
        assert!(result.mayer_residual_relative < 1e-9);
        assert!(result.density_residual_relative < 1e-9);
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
