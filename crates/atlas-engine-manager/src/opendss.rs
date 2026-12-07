//! Real OpenDSS benchmark adapter, driven through the OpenDSSDirect bindings.
//!
//! OpenDSS is EPRI's distribution-system solver, exposed as a C library with a Python binding. This
//! adapter builds a three-phase two-bus feeder, solves it with the same tolerance-shrunk Newton
//! settings the reference needs, and compares the simulated per-phase voltage with the exact
//! solution of the same circuit: writing `|V_s|² = |V_l|² + 2(R P + X Q) + (R² + X²)|S|²/|V_l|²`
//! for one phase and solving the resulting quadratic in `|V_l|²` gives the load voltage without
//! iterating, so the comparison is independent of the solver's own iteration. Line losses are
//! checked the same way, from `3 I² R` with `I = P/|V_l|`.
//!
//! The source is set to a very high short-circuit level so its internal impedance is negligible;
//! the reference therefore takes the sending-end voltage as exactly 1 pu, which the adapter reports
//! and the recorded deviation covers.
//!
//! The interpreter is discovered by [`crate::python`]; `opendssdirect` must be importable from it.
//!
//! A job submits a `.dss` script: OpenDSS's own command language is the engine's data entry point,
//! so the submitted text is compiled and solved exactly as written and the reported node voltages,
//! losses and source power are the circuit's own results.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Feeder and load of the test case: 1 km of 0.1 + j0.1 Ω line at 12.47 kV feeding 1 MW at unity
/// power factor.
const BASE_KV: f64 = 12.47;
const LINE_R_OHM: f64 = 0.1;
const LINE_X_OHM: f64 = 0.1;
const LOAD_MW: f64 = 1.0;
const LOAD_PF: f64 = 1.0;

/// Verified result of one real OpenDSS run.
#[derive(Debug, Clone, Serialize)]
pub struct OpendssBenchmark {
    pub solver_version: String,
    pub executable: String,
    pub base_kv: f64,
    pub line_r_ohm: f64,
    pub line_x_ohm: f64,
    pub load_mw: f64,
    pub load_pf: f64,
    /// Per-phase load voltage the solver reported, in per unit.
    pub measured_vm_pu: f64,
    /// Root of the single-phase quadratic for the same circuit, in per unit.
    pub analytic_vm_pu: f64,
    /// Sending-end voltage the solver held, in per unit.
    pub source_vm_pu: f64,
    /// Total three-phase line losses the solver reported, in kW.
    pub measured_losses_kw: f64,
    /// `3 I² R` with `I = P / |V_l|` from the closed form, in kW.
    pub analytic_losses_kw: f64,
    pub loss_error_percent: f64,
    pub error_percent: f64,
    pub iterations: u64,
    pub converged: bool,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// Verified result of one submitted circuit.
#[derive(Debug, Clone, Serialize)]
pub struct OpendssJob {
    pub solver_version: String,
    pub executable: String,
    pub circuit_bytes: usize,
    pub converged: bool,
    pub iterations: u64,
    pub buses: Vec<String>,
    /// Every node's per-unit voltage magnitude, in the order OpenDSS lists its nodes.
    pub nodes: Vec<OpendssNode>,
    /// Total circuit losses, in kW and kvar.
    pub losses_kw: f64,
    pub losses_kvar: f64,
    /// Power the circuit draws at its source, in kW and kvar.
    pub total_power_kw: f64,
    pub total_power_kvar: f64,
    pub log: String,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted circuit and the solver's stdout.
    pub provenance_hash: String,
}

/// One node of a solved circuit.
#[derive(Debug, Clone, Serialize)]
pub struct OpendssNode {
    pub name: String,
    pub vm_pu: f64,
}

/// The circuit the benchmark solves, as the `.dss` file OpenDSS reads.
#[must_use]
pub fn example_circuit() -> &'static str {
    "Clear\n\
     New Circuit.atlas basekv=12.47 pu=1 phases=3 MVAsc3=1e9 MVAsc1=1e9\n\
     New Linecode.atlasline nphases=3 r1=0.1 x1=0.1 units=km\n\
     New Line.atlasline bus1=sourcebus bus2=load length=1 units=km linecode=atlasline\n\
     New Load.atlasload bus1=load phases=3 conn=delta kv=12.47 kw=1000 pf=1\n\
     Set voltagebases=[12.47]\n\
     Calcvoltagebases\n\
     Solve\n"
}

/// Whether `text` looks like an OpenDSS script: it must define a circuit.
#[must_use]
pub fn is_circuit(text: &str) -> bool {
    text.to_lowercase().contains("new circuit")
}

/// Compile and solve a submitted `.dss` circuit, then report what OpenDSS computed.
///
/// The script is written to a private file and compiled by the library's own command processor,
/// so the circuit is exactly the commands a caller would type at the OpenDSS prompt.
pub fn run_circuit(text: &str, timeout: Duration) -> Result<OpendssJob, String> {
    let (executable, version) = available().ok_or(
        "opendssdirect is not importable: set ATLAS_PYTHON to an interpreter with opendssdirect installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json_with_input(job_script(), "circuit.dss", text, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let converged = python::boolean(&result, "converged")?;
    if !converged {
        return Err(format!(
            "OpenDSS did not converge on the submitted circuit after {} iteration(s)",
            python::number(&result, "iterations")? as u64
        ));
    }
    let buses: Vec<String> = result
        .get("buses")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver output has no bus list")?
        .iter()
        .filter_map(|bus| bus.as_str().map(str::to_string))
        .collect();
    let nodes = result
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver output has no node voltages")?
        .iter()
        .map(|node| {
            Ok(OpendssNode {
                name: node
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("a node has no name")?
                    .to_string(),
                vm_pu: python::number(node, "vm_pu")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if nodes.is_empty() {
        return Err("OpenDSS listed no node voltages for the submitted circuit".to_string());
    }

    let provenance_hash = provenance(&[text.as_bytes(), stdout.as_bytes()]);
    Ok(OpendssJob {
        solver_version: version,
        executable: executable.display().to_string(),
        circuit_bytes: text.len(),
        converged,
        iterations: python::number(&result, "iterations")? as u64,
        buses,
        nodes,
        losses_kw: python::number(&result, "losses_kw")?,
        losses_kvar: python::number(&result, "losses_kvar")?,
        total_power_kw: python::number(&result, "total_power_kw")?,
        total_power_kvar: python::number(&result, "total_power_kvar")?,
        log: stdout,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    })
}

/// Compile the submitted script, solve it and print the circuit's own results.
fn job_script() -> &'static str {
    r#"import json
import os
import opendssdirect as dss

dss.Text.Command("Clear")
dss.Text.Command("Compile " + os.environ["ATLAS_JOB_INPUT"])
dss.Text.Command("Solve")

names = dss.Circuit.AllNodeNames()
values = dss.Circuit.AllBusMagPu()
losses = dss.Circuit.Losses()
power = dss.Circuit.TotalPower()
print(json.dumps({
    "converged": bool(dss.Solution.Converged()),
    "iterations": int(dss.Solution.Iterations()),
    "buses": [str(name) for name in dss.Circuit.AllBusNames()],
    "nodes": [
        {"name": str(name), "vm_pu": float(value)} for name, value in zip(names, values)
    ],
    "losses_kw": float(losses[0]) / 1000.0,
    "losses_kvar": float(losses[1]) / 1000.0,
    "total_power_kw": float(power[0]),
    "total_power_kvar": float(power[1]),
}))
"#
}

/// The interpreter and the OpenDSSDirect version, when the module is importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    let version = python::module_version("opendssdirect", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected OpenDSSDirect version, or an error when it cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version("opendssdirect", Duration::from_secs(60))
}

/// Solve the feeder and compare the load voltage and the losses with the closed form.
pub fn run_feeder_voltage_benchmark(timeout: Duration) -> Result<OpendssBenchmark, String> {
    let (executable, version) = available().ok_or(
        "opendssdirect is not importable: set ATLAS_PYTHON to an interpreter with opendssdirect installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let converged = python::boolean(&result, "converged")?;
    if !converged {
        return Err("OpenDSS did not converge on the two-bus feeder".to_string());
    }
    let measured_vm_pu = python::number(&result, "load_vm_pu")?;
    let source_vm_pu = python::number(&result, "source_vm_pu")?;
    let measured_losses_kw = python::number(&result, "losses_kw")?;
    let iterations = python::number(&result, "iterations")? as u64;
    if !(0.0..=2.0).contains(&measured_vm_pu) {
        return Err(format!(
            "OpenDSS reported a per-unit voltage of {measured_vm_pu}, which cannot be a load bus"
        ));
    }
    let analytic_vm_pu = analytic_vm_pu();
    let analytic_losses_kw = analytic_losses_kw(analytic_vm_pu);
    let error_percent = (measured_vm_pu - analytic_vm_pu).abs() / analytic_vm_pu * 100.0;
    let loss_error_percent = if measured_losses_kw.abs() < f64::MIN_POSITIVE {
        100.0
    } else {
        (measured_losses_kw - analytic_losses_kw).abs() / analytic_losses_kw * 100.0
    };

    Ok(OpendssBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        base_kv: BASE_KV,
        line_r_ohm: LINE_R_OHM,
        line_x_ohm: LINE_X_OHM,
        load_mw: LOAD_MW,
        load_pf: LOAD_PF,
        measured_vm_pu,
        analytic_vm_pu,
        source_vm_pu,
        measured_losses_kw,
        analytic_losses_kw,
        loss_error_percent,
        error_percent,
        iterations,
        converged,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[benchmark_script().as_bytes(), stdout.as_bytes()]),
    })
}

/// Sending-end phase voltage of the feeder, in volts.
fn sending_end_volts() -> f64 {
    BASE_KV * 1000.0 / 3.0_f64.sqrt()
}

/// Per-phase active load, in watts.
fn phase_load_watts() -> f64 {
    LOAD_MW * 1e6 / 3.0
}

/// Per-phase reactive load, in vars (zero at unity power factor).
fn phase_load_vars() -> f64 {
    let reactive_ratio = (1.0 / (LOAD_PF * LOAD_PF) - 1.0).max(0.0).sqrt();
    phase_load_watts() * reactive_ratio
}

/// Positive root of `|V_s|² = v² + 2(R P + X Q) + (R² + X²)|S|²/v²`, in per unit.
fn analytic_vm_pu() -> f64 {
    let source = sending_end_volts();
    let p = phase_load_watts();
    let q = phase_load_vars();
    let k = source * source - 2.0 * (LINE_R_OHM * p + LINE_X_OHM * q);
    let c = (LINE_R_OHM * LINE_R_OHM + LINE_X_OHM * LINE_X_OHM) * (p * p + q * q);
    let discriminant = k * k - 4.0 * c;
    if discriminant < 0.0 {
        return 0.0;
    }
    let voltage_squared = (k + discriminant.sqrt()) / 2.0;
    voltage_squared.sqrt() / source
}

/// `3 I² R` with `I = P / |V_l|`, in kW.
fn analytic_losses_kw(vm_pu: f64) -> f64 {
    let load_volts = vm_pu * sending_end_volts();
    let current = phase_load_watts() / load_volts;
    3.0 * current * current * LINE_R_OHM / 1000.0
}

fn benchmark_script() -> &'static str {
    r#"import json
import math

import opendssdirect as dss

dss.Text.Command("Clear")
# The default source impedance is close to 1 % on this base, which is not negligible against a
# 0.064 % line drop; a very high short-circuit level makes the sending end an ideal 1 pu source.
dss.Text.Command("New Circuit.atlas basekv=12.47 pu=1 phases=3 MVAsc3=1e9 MVAsc1=1e9")
dss.Text.Command("New Linecode.atlasline nphases=3 r1=0.1 x1=0.1 units=km")
dss.Text.Command(
    "New Line.atlasline bus1=sourcebus bus2=load length=1 units=km linecode=atlasline"
)
dss.Text.Command("New Load.atlasload bus1=load phases=3 kv=12.47 kw=1000 pf=1")
dss.Text.Command("Set tolerance=1e-10 maxiterations=200")
dss.Solution.Solve()

dss.Circuit.SetActiveBus("sourcebus")
source_vm = dss.Bus.puVmagAngle()[0] / (12470.0 / math.sqrt(3.0))
dss.Circuit.SetActiveBus("load")
load_vm = dss.Bus.puVmagAngle()[0] / (12470.0 / math.sqrt(3.0))
losses_w, _losses_var = dss.Circuit.Losses()

print(json.dumps({
    "converged": bool(dss.Solution.Converged()),
    "iterations": int(dss.Solution.Iterations()),
    "source_vm_pu": source_vm,
    "load_vm_pu": load_vm,
    "losses_kw": losses_w / 1000.0,
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closed_form_matches_the_hand_calculation() {
        let vm = analytic_vm_pu();
        // One per cent of the line drop is 0.064 % of the sending voltage; the root is therefore
        // just below 1 pu and must stay above the load's 0.9 pu limit.
        assert!((0.999..1.0).contains(&vm), "closed-form voltage {vm} pu");
        let losses = analytic_losses_kw(vm);
        assert!(
            losses > 0.6 && losses < 0.7,
            "closed-form losses {losses} kW"
        );
    }

    #[test]
    fn benchmark_runs_when_opendssdirect_is_importable() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: opendssdirect is not importable in this environment");
            return Ok(());
        }
        let result = run_feeder_voltage_benchmark(Duration::from_secs(120))
            .map_err(std::io::Error::other)?;
        assert!(result.converged);
        // OpenDSS stops on a normalised mismatch of 1e-10 pu, so its answer and the closed form
        // agree to about 1e-7 relative rather than to round-off.
        assert!(
            result.error_percent < 1e-4,
            "OpenDSS load voltage {} pu differs from the quadratic root {} pu by {:.3e}%",
            result.measured_vm_pu,
            result.analytic_vm_pu,
            result.error_percent
        );
        assert!(
            result.loss_error_percent < 1e-4,
            "OpenDSS losses {} kW differ from 3 I² R {} kW by {:.3e}%",
            result.measured_losses_kw,
            result.analytic_losses_kw,
            result.loss_error_percent
        );
        assert!(
            (result.source_vm_pu - 1.0).abs() < 1e-6,
            "the source held {} pu, not 1 pu",
            result.source_vm_pu
        );
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_circuit_script_is_what_defines_a_circuit() {
        assert!(is_circuit(example_circuit()));
        assert!(is_circuit("new circuit.x basekv=12.47"));
        assert!(!is_circuit("New Linecode.x nphases=3 r1=0.1 x1=0.1"));
    }

    /// The submitted circuit is the benchmark's own feeder written as commands, so its load bus
    /// must land on the same quadratic root the benchmark checks.
    #[test]
    fn a_submitted_circuit_solves_to_the_reference_root() -> Result<(), Box<dyn std::error::Error>>
    {
        if available().is_none() {
            eprintln!("SKIP: opendssdirect is not importable in this environment");
            return Ok(());
        }
        let job = run_circuit(example_circuit(), Duration::from_secs(120))
            .map_err(std::io::Error::other)?;
        assert!(job.converged);
        assert!(job.iterations >= 1);
        assert_eq!(job.buses, vec!["sourcebus".to_string(), "load".to_string()]);
        let load = job
            .nodes
            .iter()
            .filter(|node| node.name.starts_with("load"))
            .map(|node| node.vm_pu)
            .collect::<Vec<_>>();
        assert_eq!(
            load.len(),
            3,
            "a three-phase load bus has one node per phase"
        );
        let analytic = analytic_vm_pu();
        for voltage in load {
            assert!(
                (voltage - analytic).abs() / analytic < 1e-4,
                "submitted circuit's load bus {voltage} pu differs from {analytic} pu"
            );
        }
        assert!(
            (job.losses_kw - analytic_losses_kw(analytic)).abs() / job.losses_kw < 1e-4,
            "submitted circuit's losses {} kW differ from 3 I² R",
            job.losses_kw
        );
        assert!(job.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
