//! Real EPA SWMM benchmark adapter, driven through PySWMM.
//!
//! SWMM is EPA's public-domain storm-sewer and urban-drainage engine. PySWMM opens a `.inp`
//! model, steps the solver and exposes the routed link results. This adapter builds a single
//! 100 m circular conduit on a 0.5 % grade with a constant 0.1 m³/s dry-weather inflow, runs the
//! dynamic-wave router until the depth stops changing, and compares the steady depth with the
//! normal depth Manning's equation predicts for the same discharge.
//!
//! The reference is solved here by bisecting the central angle of a partially full circle, using
//! Manning's equation directly, not read back from SWMM, so the routed depth is checked
//! independently of the engine's own bookkeeping. The pipe is chosen so the answer is a partly
//! full conduit (about 42 % of the diameter), where the wetted-perimeter geometry actually
//! matters.
//!
//! The interpreter is discovered by [`crate::python`]; `pyswmm` must be importable from it.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Conduit and inflow of the test case: 100 m of 0.5 m circular pipe at a 0.5 % grade, n = 0.013,
/// carrying a constant 0.1 m³/s.
const PIPE_LENGTH_M: f64 = 100.0;
const PIPE_DIAMETER_M: f64 = 0.5;
const MANNING_N: f64 = 0.013;
const BED_SLOPE: f64 = 0.005;
const INFLOW_M3_S: f64 = 0.1;
const UPSTREAM_INVERT_M: f64 = 10.0;
/// The downstream invert is `UPSTREAM_INVERT_M − BED_SLOPE · PIPE_LENGTH_M`.
const DOWNSTREAM_INVERT_M: f64 = 9.5;

/// Verified result of one real SWMM run.
#[derive(Debug, Clone, Serialize)]
pub struct SwmmBenchmark {
    /// PySWMM version that drove the engine.
    pub solver_version: String,
    /// SWMM engine version reported by its own toolkit.
    pub engine_version: String,
    /// Python interpreter used.
    pub executable: String,
    pub pipe_length_m: f64,
    pub pipe_diameter_m: f64,
    pub manning_n: f64,
    pub bed_slope: f64,
    /// Constant inflow imposed on the upstream junction, in m³/s.
    pub inflow_m3_s: f64,
    pub upstream_invert_m: f64,
    pub downstream_invert_m: f64,
    /// Steady depth SWMM routed in the conduit, in metres.
    pub depth_m: f64,
    /// Normal depth from Manning's equation for the same discharge, in metres.
    pub analytic_normal_depth_m: f64,
    /// `depth / diameter`, which locates the flow on the partly-full curve.
    pub relative_depth: f64,
    /// `|routed − analytic| / analytic`, in percent.
    pub error_percent: f64,
    /// Flow SWMM routed through the conduit, in m³/s.
    pub flow_m3_s: f64,
    /// `|routed flow − inflow| / inflow`, in percent.
    pub flow_error_percent: f64,
    /// Whether the last ten reporting steps agreed to 1e-9 m, i.e. the run reached steady state.
    pub steady: bool,
    pub steps: u64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// Verified result of one submitted SWMM model.
#[derive(Debug, Clone, Serialize)]
pub struct SwmmJob {
    /// PySWMM version that drove the engine.
    pub solver_version: String,
    /// SWMM engine version reported by its own toolkit.
    pub engine_version: String,
    pub executable: String,
    /// Reporting steps the router advanced through.
    pub steps: u64,
    /// Node depths at the end of the run, in metres.
    pub nodes: Vec<SwmmNodeResult>,
    /// Link flows at the end of the run, in m³/s.
    pub links: Vec<SwmmLinkResult>,
    pub log: String,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted model and the solver's stdout.
    pub provenance_hash: String,
}

/// One node of a submitted SWMM model, as the router left it.
#[derive(Debug, Clone, Serialize)]
pub struct SwmmNodeResult {
    pub name: String,
    pub depth_m: f64,
}

/// One link of a submitted SWMM model, as the router left it.
#[derive(Debug, Clone, Serialize)]
pub struct SwmmLinkResult {
    pub name: String,
    pub flow_m3_s: f64,
}

/// The single-conduit model the benchmark routes, written as an EPA SWMM `.inp` file.
///
/// SWMM's own input format is the general entry point: the file a modeller would hand to `swmm5`
/// is the job input, and PySWMM drives the same engine from it.
#[must_use]
pub fn example_network() -> &'static str {
    r#"[TITLE]
AtlasCAD single-conduit network

[OPTIONS]
FLOW_UNITS CMS
INFILTRATION HORTON
FLOW_ROUTING DYNWAVE
START_DATE 01/01/2020
START_TIME 00:00:00
REPORT_START_DATE 01/01/2020
REPORT_START_TIME 00:00:00
END_DATE 01/01/2020
END_TIME 06:00:00
SWEEP_START 01/01
SWEEP_END 12/31
DRY_DAYS 0
REPORT_STEP 00:01:00
WET_STEP 00:05:00
DRY_STEP 01:00:00
ROUTING_STEP 0:00:01
ALLOW_PONDING NO
INERTIAL_DAMPING PARTIAL
VARIABLE_STEP 0.75
LENGTHENING_STEP 0
MIN_SURFAREA 12.557
NORMAL_FLOW_LIMITED BOTH
SKIP_STEADY_STATE NO
FORCE_MAIN_EQUATION H-W
LINK_OFFSETS DEPTH
MIN_SLOPE 0
IGNORE_RAINFALL NO
MAX_TRIALS 8
HEAD_TOLERANCE 0.0015
SYS_FLOW_TOL 5
LAT_FLOW_TOL 5
MINIMUM_STEP 0.5
THREADS 1

[EVAPORATION]
CONSTANT 0.0
DRY_ONLY NO

[JUNCTIONS]
J1 10.0 3.0 0.0 0.0 0.0

[OUTFALLS]
O1 9.5 FREE NO

[CONDUITS]
C1 J1 O1 100 0.013 0 0 0 0

[XSECTIONS]
C1 CIRCULAR 0.5 0 0 0 1

[DWF]
J1 FLOW 0.1

[REPORT]
INPUT NO
CONTROLS NO
AVERAGES NO
NODES ALL
LINKS ALL
"#
}

/// The interpreter and the PySWMM version, when the module is importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    let version = python::module_version("pyswmm", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected PySWMM version, or an error when it cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version("pyswmm", Duration::from_secs(60))
}

/// Run the conduit to steady state and compare the routed depth with Manning's normal depth.
pub fn run_normal_depth_benchmark(timeout: Duration) -> Result<SwmmBenchmark, String> {
    let (executable, version) = available().ok_or(
        "pyswmm is not importable: set ATLAS_PYTHON to an interpreter with PySWMM installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let steady = python::boolean(&result, "steady")?;
    if !steady {
        return Err(
            "SWMM had not reached a steady depth after six hours of simulated routing".to_string(),
        );
    }
    let depth_m = python::number(&result, "depth_m")?;
    let flow_m3_s = python::number(&result, "flow_m3_s")?;
    let steps = python::number(&result, "steps")? as u64;
    let engine_version = result
        .get("engine_version")
        .and_then(serde_json::Value::as_str)
        .ok_or("SWMM reported no engine version")?
        .to_string();

    let analytic_normal_depth_m = analytic_normal_depth_m();
    let error_percent = (depth_m - analytic_normal_depth_m).abs() / analytic_normal_depth_m * 100.0;
    let flow_error_percent = (flow_m3_s - INFLOW_M3_S).abs() / INFLOW_M3_S * 100.0;

    Ok(SwmmBenchmark {
        solver_version: version,
        engine_version,
        executable: executable.display().to_string(),
        pipe_length_m: PIPE_LENGTH_M,
        pipe_diameter_m: PIPE_DIAMETER_M,
        manning_n: MANNING_N,
        bed_slope: BED_SLOPE,
        inflow_m3_s: INFLOW_M3_S,
        upstream_invert_m: UPSTREAM_INVERT_M,
        downstream_invert_m: DOWNSTREAM_INVERT_M,
        depth_m,
        analytic_normal_depth_m,
        relative_depth: depth_m / PIPE_DIAMETER_M,
        error_percent,
        flow_m3_s,
        flow_error_percent,
        steady,
        steps,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[benchmark_script().as_bytes(), stdout.as_bytes()]),
    })
}

/// Route a submitted SWMM `.inp` model and report the depths and flows the engine wrote.
pub fn run_network(text: &str, timeout: Duration) -> Result<SwmmJob, String> {
    let (executable, version) = available().ok_or(
        "pyswmm is not importable: set ATLAS_PYTHON to an interpreter with PySWMM installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json_with_input(job_script(), "model.inp", text, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let nodes = result
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver output has no node results")?
        .iter()
        .map(|node| {
            Ok(SwmmNodeResult {
                name: node
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("a node result has no name")?
                    .to_string(),
                depth_m: python::number(node, "depth_m")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let links = result
        .get("links")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver output has no link results")?
        .iter()
        .map(|link| {
            Ok(SwmmLinkResult {
                name: link
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("a link result has no name")?
                    .to_string(),
                flow_m3_s: python::number(link, "flow_m3_s")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let engine_version = result
        .get("engine_version")
        .and_then(serde_json::Value::as_str)
        .ok_or("SWMM reported no engine version")?
        .to_string();
    let steps = python::number(&result, "steps")? as u64;
    if steps == 0 {
        return Err("SWMM advanced through no reporting steps".to_string());
    }

    let provenance_hash = provenance(&[text.as_bytes(), stdout.as_bytes()]);
    Ok(SwmmJob {
        solver_version: version,
        engine_version,
        executable: executable.display().to_string(),
        steps,
        nodes,
        links,
        log: stdout,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    })
}

/// Open the submitted model with PySWMM, route it and print the final depths and flows.
fn job_script() -> &'static str {
    r#"import json
import os

from pyswmm import Links, Nodes, Simulation
from swmm.toolkit import solver

path = os.environ["ATLAS_JOB_INPUT"]
steps = 0
with Simulation(path) as simulation:
    nodes = Nodes(simulation)
    links = Links(simulation)
    version = int(solver.swmm_get_version())
    for _ in simulation:
        steps += 1
    node_ids = [node.nodeid for node in Nodes(simulation)]
    link_ids = [link.linkid for link in Links(simulation)]
    node_results = [
        {"name": str(node_id), "depth_m": float(nodes[node_id].depth)} for node_id in node_ids
    ]
    link_results = [
        {"name": str(link_id), "flow_m3_s": float(links[link_id].flow)} for link_id in link_ids
    ]

# SWMM packs its version as major·10000 + minor·1000 + patch, so 52004 is 5.2.4.
print(json.dumps({
    "engine_version": "%d.%d.%d" % (version // 10000, version // 1000 % 10, version % 1000),
    "steps": steps,
    "nodes": node_results,
    "links": link_results,
}))
"#
}

/// Discharge of a partly full circular conduit at central angle `theta`, in m³/s.
///
/// With `A = D²/8 · (θ − sin θ)` and `P = Dθ/2`, Manning's equation reads
/// `Q = (1/n) · A · (A/P)^(2/3) · √S`.
fn circular_flow_m3_s(theta: f64) -> f64 {
    let area = PIPE_DIAMETER_M * PIPE_DIAMETER_M / 8.0 * (theta - theta.sin());
    let wetted_perimeter = PIPE_DIAMETER_M * theta / 2.0;
    let hydraulic_radius = area / wetted_perimeter;
    (1.0 / MANNING_N) * area * hydraulic_radius.powf(2.0 / 3.0) * BED_SLOPE.sqrt()
}

/// Normal depth for [`INFLOW_M3_S`], by bisecting the central angle to 200 halvings.
///
/// The flow grows monotonically with `theta` over `(0, 2π)`, so a bisection is exact to machine
/// precision. The depth then follows from the half-angle relation
/// `y = D/2 · (1 − cos(θ/2))`.
fn analytic_normal_depth_m() -> f64 {
    let mut low = 1e-12;
    let mut high = std::f64::consts::TAU;
    for _ in 0..200 {
        let middle = 0.5 * (low + high);
        if circular_flow_m3_s(middle) < INFLOW_M3_S {
            low = middle;
        } else {
            high = middle;
        }
    }
    let theta = 0.5 * (low + high);
    PIPE_DIAMETER_M / 2.0 * (1.0 - (theta / 2.0).cos())
}

fn benchmark_script() -> &'static str {
    r#"import json
import os
import tempfile

from pyswmm import Links, Simulation
from swmm.toolkit import solver

# A single conduit from J1 down to the free outfall O1. SWMM's [INFLOWS] section needs a baseline
# column before it accepts a line, so the constant inflow is declared as dry-weather flow, which
# is the section that carries a base value on its own.
MODEL = """[TITLE]
AtlasCAD Manning normal-depth benchmark

[OPTIONS]
FLOW_UNITS CMS
INFILTRATION HORTON
FLOW_ROUTING DYNWAVE
START_DATE 01/01/2020
START_TIME 00:00:00
REPORT_START_DATE 01/01/2020
REPORT_START_TIME 00:00:00
END_DATE 01/01/2020
END_TIME 06:00:00
SWEEP_START 01/01
SWEEP_END 12/31
DRY_DAYS 0
REPORT_STEP 00:01:00
WET_STEP 00:05:00
DRY_STEP 01:00:00
ROUTING_STEP 0:00:01
ALLOW_PONDING NO
INERTIAL_DAMPING PARTIAL
VARIABLE_STEP 0.75
LENGTHENING_STEP 0
MIN_SURFAREA 12.557
NORMAL_FLOW_LIMITED BOTH
SKIP_STEADY_STATE NO
FORCE_MAIN_EQUATION H-W
LINK_OFFSETS DEPTH
MIN_SLOPE 0
IGNORE_RAINFALL NO
MAX_TRIALS 8
HEAD_TOLERANCE 0.0015
SYS_FLOW_TOL 5
LAT_FLOW_TOL 5
MINIMUM_STEP 0.5
THREADS 1

[EVAPORATION]
CONSTANT 0.0
DRY_ONLY NO

[JUNCTIONS]
J1 10.0 3.0 0.0 0.0 0.0

[OUTFALLS]
O1 9.5 FREE NO

[CONDUITS]
C1 J1 O1 100 0.013 0 0 0 0

[XSECTIONS]
C1 CIRCULAR 0.5 0 0 0 1

[DWF]
J1 FLOW 0.1

[REPORT]
INPUT NO
CONTROLS NO
AVERAGES NO
NODES ALL
LINKS ALL
"""

with tempfile.TemporaryDirectory() as workspace:
    path = os.path.join(workspace, "atlas.inp")
    with open(path, "w") as handle:
        handle.write(MODEL)
    results = []
    with Simulation(path) as simulation:
        simulation.step_advance(60)
        conduit = Links(simulation)["C1"]
        version = int(solver.swmm_get_version())
        for _ in simulation:
            results.append((conduit.depth, conduit.flow))
    depth, flow = results[-1]
    steady = max(abs(entry[0] - depth) for entry in results[-10:]) < 1e-9

# SWMM packs its version as major·10000 + minor·1000 + patch, so 52004 is 5.2.4.
print(json.dumps({
    "engine_version": "%d.%d.%d" % (version // 10000, version // 1000 % 10, version % 1000),
    "depth_m": depth,
    "flow_m3_s": flow,
    "steady": bool(steady),
    "steps": len(results),
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mannings_equation_reproduces_the_normal_depth() {
        // θ = 2π is a full pipe: A = πD²/4, R = D/4, so Q = (1/n) · A · (D/4)^(2/3) · √S.
        let full_pipe = circular_flow_m3_s(std::f64::consts::TAU);
        let area = std::f64::consts::PI * PIPE_DIAMETER_M * PIPE_DIAMETER_M / 4.0;
        let expected =
            (1.0 / MANNING_N) * area * (PIPE_DIAMETER_M / 4.0).powf(2.0 / 3.0) * BED_SLOPE.sqrt();
        assert!(
            (full_pipe - expected).abs() / expected < 1e-12,
            "full-pipe flow {full_pipe} vs Manning {expected}"
        );
        // 0.1 m³/s in this conduit sits about 42 % deep.
        let depth = analytic_normal_depth_m();
        assert!((depth - 0.211_986).abs() < 1e-5, "{depth}");
        assert!((depth / PIPE_DIAMETER_M - 0.423_972).abs() < 1e-5);
        // The bisection must land on the discharge it was solved for.
        let theta = 2.0 * (1.0 - 2.0 * depth / PIPE_DIAMETER_M).acos();
        assert!((circular_flow_m3_s(theta) - INFLOW_M3_S).abs() < 1e-12);
        // The test case must stay partly full, where the wetted geometry actually matters.
        assert!(depth < PIPE_DIAMETER_M);
    }

    #[test]
    fn a_submitted_inp_model_routes_to_the_normal_depth() -> Result<(), Box<dyn std::error::Error>>
    {
        if available().is_none() {
            eprintln!("SKIP: pyswmm is not importable in this environment");
            return Ok(());
        }
        let run = run_network(example_network(), Duration::from_secs(300))
            .map_err(std::io::Error::other)?;
        assert!(run.steps > 300, "steps: {}", run.steps);
        assert_eq!(run.nodes.len(), 2);
        assert_eq!(run.links.len(), 1);
        let junction = run
            .nodes
            .iter()
            .find(|node| node.name == "J1")
            .ok_or("the submitted model defines junction J1")?;
        let analytic = analytic_normal_depth_m();
        assert!(
            (junction.depth_m - analytic).abs() / analytic < 0.05,
            "submitted model routed {} m against Manning normal depth {analytic} m",
            junction.depth_m
        );
        assert!(
            (run.links[0].flow_m3_s - INFLOW_M3_S).abs() / INFLOW_M3_S < 1e-6,
            "the conduit carries {} m³/s against the {} m³/s inflow",
            run.links[0].flow_m3_s,
            INFLOW_M3_S
        );
        assert!(run.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn benchmark_runs_when_pyswmm_is_importable() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: pyswmm is not importable in this environment");
            return Ok(());
        }
        let result =
            run_normal_depth_benchmark(Duration::from_secs(300)).map_err(std::io::Error::other)?;
        assert!(result.steady);
        assert!(
            result.error_percent < 0.05,
            "SWMM routed {} m against the Manning normal depth {} m, {:.3e}% apart",
            result.depth_m,
            result.analytic_normal_depth_m,
            result.error_percent
        );
        assert!(
            result.flow_error_percent < 1e-6,
            "SWMM routed {} m³/s against the {} m³/s inflow",
            result.flow_m3_s,
            result.inflow_m3_s
        );
        // SWMM packs its version into one integer; the decoder must yield `major.minor.patch`.
        let parts: Vec<&str> = result.engine_version.split('.').collect();
        assert_eq!(parts.len(), 3, "{}", result.engine_version);
        assert_eq!(parts[0], "5", "{}", result.engine_version);
        assert!(
            parts[1].parse::<u32>().is_ok() && parts[2].parse::<u32>().is_ok(),
            "{}",
            result.engine_version
        );
        assert!(result.steps > 300);
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
