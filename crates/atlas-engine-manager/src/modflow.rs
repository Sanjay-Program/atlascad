//! Real MODFLOW 6 benchmark adapter, driven through FloPy.
//!
//! MODFLOW 6 is a public-domain finite-difference groundwater solver distributed as a Fortran
//! executable; FloPy writes its input files and reads its heads and cell-by-cell budget. This
//! adapter builds a ten-cell, single-layer confined aquifer with a constant head at each end, runs
//! the `mf6` executable, and compares the simulated heads with the closed-form solution of the
//! same one-dimensional problem: with no sources the head is linear between the two fixed nodes,
//! and the discharge is Darcy's law `Q = K A Δh / L`.
//!
//! The constant-head cells are cell centres, so the distance between the fixed nodes is
//! `(ncol − 1) · Δx`, not the model length. Both references are computed here, not read back from
//! MODFLOW, so the heads and the reported boundary inflow are checked independently.
//!
//! The interpreter is discovered by [`crate::python`]; `flopy` must be importable from it and
//! `mf6` must be executable.
//!
//! A job submits a MODFLOW 6 model as files: the simulation name file plus the packages it names,
//! exactly the text `mf6` reads from disk. The submitted tree is written to a private directory,
//! `mf6` is run on `mfsim.nam` there, and the reported termination, convergence failures and heads
//! are read back from the listing and head files the solver wrote.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Most heads a job reports: a larger grid is summarised by its bounds instead.
pub const MAX_REPORTED_HEADS: usize = 5_000;

/// Verified result of one submitted model.
#[derive(Debug, Clone, Serialize)]
pub struct ModflowJob {
    /// The `mf6` executable that ran the model.
    pub engine_executable: String,
    /// The solver's own version line from the listing file.
    pub engine_version: String,
    pub model_files: usize,
    pub model_bytes: usize,
    pub normal_termination: bool,
    /// How many times the solver reported a failure to converge.
    pub convergence_failures: u64,
    /// Cells in the reported time step, and their heads in metres when the grid is small enough.
    pub head_cells: usize,
    pub heads_m: Vec<f64>,
    pub min_head_m: Option<f64>,
    pub max_head_m: Option<f64>,
    /// Head and budget files the model asked the solver to write, relative to the model directory.
    pub output_files: Vec<String>,
    pub log: String,
    pub elapsed_ms: u64,
    /// FNV-1a over the model's files and the solver's listing.
    pub provenance_hash: String,
}

/// The model the benchmark solves, as the files MODFLOW 6 reads.
///
/// The files were written by FloPy for the confined aquifer the adapter constructs and are checked
/// in as the model a caller can submit unchanged.
#[must_use]
pub fn example_model() -> Vec<(String, String)> {
    const FILES: &[(&str, &str)] = &[
        (
            "mfsim.nam",
            include_str!("modflow_linear_aquifer/mfsim.nam"),
        ),
        (
            "atlas.tdis",
            include_str!("modflow_linear_aquifer/atlas.tdis"),
        ),
        (
            "atlas.ims",
            include_str!("modflow_linear_aquifer/atlas.ims"),
        ),
        (
            "atlas.nam",
            include_str!("modflow_linear_aquifer/atlas.nam"),
        ),
        (
            "atlas.dis",
            include_str!("modflow_linear_aquifer/atlas.dis"),
        ),
        ("atlas.ic", include_str!("modflow_linear_aquifer/atlas.ic")),
        (
            "atlas.npf",
            include_str!("modflow_linear_aquifer/atlas.npf"),
        ),
        (
            "atlas.chd",
            include_str!("modflow_linear_aquifer/atlas.chd"),
        ),
        ("atlas.oc", include_str!("modflow_linear_aquifer/atlas.oc")),
    ];
    FILES
        .iter()
        .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
        .collect()
}

/// Whether the files name a MODFLOW 6 simulation: `mf6` is run on `mfsim.nam`.
#[must_use]
pub fn is_model(files: &[(String, String)]) -> bool {
    files.iter().any(|(path, _)| path == "mfsim.nam")
}

/// Run a submitted MODFLOW 6 model and report what the solver wrote.
pub fn run_model(files: &[(String, String)], timeout: Duration) -> Result<ModflowJob, String> {
    let started = Instant::now();
    let (result, stdout) = python::run_json_with_files(job_script(), files, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let engine_executable = text(&result, "engine_executable")?;
    if !python::boolean(&result, "ran")? {
        return Err(format!(
            "mf6 did not run the submitted model: {}",
            result
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("no listing was written")
        ));
    }
    let normal_termination = python::boolean(&result, "normal_termination")?;
    if !normal_termination {
        return Err(format!(
            "mf6 reported an abnormal termination on the submitted model: {}",
            result
                .get("termination")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("the listing carries no termination message")
        ));
    }

    let heads_m: Vec<f64> = result
        .get("heads_m")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver's output has no heads")?
        .iter()
        .filter_map(serde_json::Value::as_f64)
        .collect();
    let head_cells = python::number(&result, "head_cells")? as usize;
    let min_head_m = result.get("min_head_m").and_then(serde_json::Value::as_f64);
    let max_head_m = result.get("max_head_m").and_then(serde_json::Value::as_f64);
    let output_files: Vec<String> = result
        .get("output_files")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver's output has no file list")?
        .iter()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect();

    let mut submitted = Vec::new();
    for (path, text) in files {
        submitted.extend_from_slice(path.as_bytes());
        submitted.extend_from_slice(text.as_bytes());
    }
    Ok(ModflowJob {
        engine_executable,
        engine_version: text(&result, "engine_version")?,
        model_files: files.len(),
        model_bytes: files.iter().map(|(_, text)| text.len()).sum(),
        normal_termination,
        convergence_failures: python::number(&result, "convergence_failures")? as u64,
        head_cells,
        heads_m,
        min_head_m,
        max_head_m,
        output_files,
        log: stdout.clone(),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[&submitted, stdout.as_bytes()]),
    })
}

fn text(value: &serde_json::Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("the solver output has no {key}"))
}

/// Run `mf6` on the submitted model and read its listing and head files.
fn job_script() -> &'static str {
    r#"import glob
import json
import os
import shutil
import subprocess
import sys

workspace = os.environ["ATLAS_JOB_INPUT"]


def find_mf6():
    candidates = [
        os.environ.get("ATLAS_MF6"),
        os.environ.get("MF6_EXE"),
        os.path.join(os.path.dirname(sys.executable), "mf6"),
        "mf6",
    ]
    for candidate in candidates:
        if candidate:
            found = shutil.which(candidate)
            if found:
                return found
    raise SystemExit("mf6 is not executable: set ATLAS_MF6 or install MODFLOW 6")


engine = find_mf6()
completed = subprocess.run(
    [engine, "mfsim.nam"], cwd=workspace, capture_output=True, text=True, timeout=600
)
listing_path = os.path.join(workspace, "mfsim.lst")
listing = ""
if os.path.exists(listing_path):
    with open(listing_path, errors="replace") as handle:
        listing = handle.read()

version = ""
for line in listing.splitlines():
    if line.strip().startswith("MODFLOW 6"):
        version = line.strip()
        break

termination = ""
for line in listing.splitlines():
    if "termination" in line.lower():
        termination = line.strip()

heads = []
head_cells = 0
min_head = None
max_head = None
if listing:
    try:
        import flopy

        for head_file in sorted(glob.glob(os.path.join(workspace, "*.hds"))):
            data = flopy.utils.HeadFile(head_file).get_data()
            last = data[-1].ravel()
            head_cells += int(last.size)
            heads.extend(float(value) for value in last[:5000])
            finite = [float(value) for value in last if value == value]
            if finite:
                low, high = min(finite), max(finite)
                min_head = low if min_head is None else min(min_head, low)
                max_head = high if max_head is None else max(max_head, high)
    except Exception as error:  # noqa: BLE001 - reported, never fatal
        min_head = None
        max_head = None
        heads = []
        head_cells = -1
        sys.stderr.write("heads could not be read: %s\n" % error)

problems = [
    line.strip()
    for line in listing.splitlines()
    if any(
        word in line.lower()
        for word in ("error", "not found", "does not exist", "cannot", "unable to")
    )
]
solver_error = " | ".join(problems[-5:]) or (completed.stderr or "").strip()
if not solver_error and completed.returncode != 0:
    solver_error = listing.strip()[-800:]

outputs = sorted(
    os.path.basename(name)
    for name in glob.glob(os.path.join(workspace, "*"))
    if not os.path.isdir(name)
    and not os.path.basename(name).endswith((".nam", ".tdis", ".ims", ".dis", ".ic",
                                             ".npf", ".chd", ".oc", ".lst", ".grb"))
)
print(json.dumps({
    "ran": completed.returncode == 0 and bool(listing),
    "error": solver_error[-1500:] if completed.returncode != 0 else "",
    "engine_executable": engine,
    "engine_version": version,
    "normal_termination": "normal termination" in listing.lower(),
    "termination": termination,
    "convergence_failures": listing.lower().count("failed to converge"),
    "head_cells": max(head_cells, 0),
    "heads_m": heads,
    "min_head_m": min_head,
    "max_head_m": max_head,
    "output_files": outputs,
}))
"#
}

/// Aquifer and stress of the test case: ten 100 m cells, 10 m thick and 100 m wide, K = 10 m/day,
/// the head falling from 100 m to 90 m.
const COLUMNS: usize = 10;
const CELL_LENGTH_M: f64 = 100.0;
const ROW_WIDTH_M: f64 = 100.0;
const THICKNESS_M: f64 = 10.0;
const CONDUCTIVITY_M_DAY: f64 = 10.0;
const HEAD_LEFT_M: f64 = 100.0;
const HEAD_RIGHT_M: f64 = 90.0;

/// Verified result of one real MODFLOW 6 run.
#[derive(Debug, Clone, Serialize)]
pub struct ModflowBenchmark {
    /// FloPy version that wrote and read the simulation.
    pub solver_version: String,
    /// Python interpreter used.
    pub executable: String,
    /// The `mf6` executable FloPy ran.
    pub engine_executable: String,
    pub columns: u64,
    pub cell_length_m: f64,
    pub thickness_m: f64,
    pub row_width_m: f64,
    pub hydraulic_conductivity_m_day: f64,
    /// Head in each cell, from the solver's head file, in metres.
    pub heads_m: Vec<f64>,
    /// `h₀ + (h_n − h₀) · i / (n − 1)`, in metres.
    pub analytic_heads_m: Vec<f64>,
    /// Largest `|simulated − analytic|`, in metres.
    pub max_head_error_m: f64,
    /// That error as a percentage of the 10 m head drop.
    pub error_percent: f64,
    /// Boundary inflow MODFLOW reported in its cell-by-cell budget, in m³/day.
    pub inflow_m3_day: f64,
    /// `K · b · w · Δh / L`, in m³/day.
    pub darcy_flow_m3_day: f64,
    /// Difference between the simulated inflow and Darcy's law, in percent.
    pub flow_error_percent: f64,
    /// Whether `mf6` reported normal termination.
    pub converged: bool,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// The interpreter and the FloPy version, when the module is importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    let version = python::module_version("flopy", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected FloPy version, or an error when it cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version("flopy", Duration::from_secs(60))
}

/// Run the confined-aquifer model and compare the heads and the inflow with the closed form.
pub fn run_confined_aquifer_benchmark(timeout: Duration) -> Result<ModflowBenchmark, String> {
    let (executable, version) = available().ok_or(
        "flopy is not importable: set ATLAS_PYTHON to an interpreter with flopy installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let converged = python::boolean(&result, "converged")?;
    if !converged {
        return Err("MODFLOW 6 did not report normal termination".to_string());
    }
    let heads_m: Vec<f64> = result
        .get("heads_m")
        .and_then(serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(serde_json::Value::as_f64)
                .collect()
        })
        .ok_or("MODFLOW returned no heads")?;
    if heads_m.len() != COLUMNS {
        return Err(format!(
            "MODFLOW returned {} heads for a {COLUMNS}-cell model",
            heads_m.len()
        ));
    }
    let analytic_heads_m = analytic_heads_m();
    let max_head_error_m = heads_m
        .iter()
        .zip(&analytic_heads_m)
        .map(|(simulated, analytic)| (simulated - analytic).abs())
        .fold(0.0_f64, f64::max);
    // The head drop across the aquifer is the scale that makes the error meaningful.
    let error_percent = max_head_error_m / (HEAD_LEFT_M - HEAD_RIGHT_M) * 100.0;

    let inflow_m3_day = python::number(&result, "inflow_m3_day")?;
    let darcy_flow_m3_day = darcy_flow_m3_day();
    let flow_error_percent = (inflow_m3_day - darcy_flow_m3_day).abs() / darcy_flow_m3_day * 100.0;
    let engine_executable = result
        .get("engine_executable")
        .and_then(serde_json::Value::as_str)
        .ok_or("MODFLOW reported no executable path")?
        .to_string();

    Ok(ModflowBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        engine_executable,
        columns: COLUMNS as u64,
        cell_length_m: CELL_LENGTH_M,
        thickness_m: THICKNESS_M,
        row_width_m: ROW_WIDTH_M,
        hydraulic_conductivity_m_day: CONDUCTIVITY_M_DAY,
        heads_m,
        analytic_heads_m,
        max_head_error_m,
        error_percent,
        inflow_m3_day,
        darcy_flow_m3_day,
        flow_error_percent,
        converged,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[benchmark_script().as_bytes(), stdout.as_bytes()]),
    })
}

/// Distance between the two constant-head nodes, which sit at cell centres.
fn node_spacing_m() -> f64 {
    (COLUMNS - 1) as f64 * CELL_LENGTH_M
}

/// Linear head between the two fixed nodes of a source-free one-dimensional aquifer.
fn analytic_heads_m() -> Vec<f64> {
    (0..COLUMNS)
        .map(|index| {
            HEAD_LEFT_M + (HEAD_RIGHT_M - HEAD_LEFT_M) * index as f64 / (COLUMNS - 1) as f64
        })
        .collect()
}

/// `K · b · w · Δh / L` through the aquifer cross-section, in m³/day.
fn darcy_flow_m3_day() -> f64 {
    CONDUCTIVITY_M_DAY * THICKNESS_M * ROW_WIDTH_M * (HEAD_LEFT_M - HEAD_RIGHT_M) / node_spacing_m()
}

fn benchmark_script() -> &'static str {
    r#"import json
import os
import shutil
import sys
import tempfile

import flopy

COLUMNS = 10
CELL_LENGTH = 100.0
ROW_WIDTH = 100.0
THICKNESS = 10.0
CONDUCTIVITY = 10.0
HEAD_LEFT = 100.0
HEAD_RIGHT = 90.0


def find_mf6():
    candidates = [
        os.environ.get("ATLAS_MF6"),
        os.environ.get("MF6_EXE"),
        os.path.join(os.path.dirname(sys.executable), "mf6"),
        "mf6",
    ]
    for candidate in candidates:
        if candidate:
            found = shutil.which(candidate)
            if found:
                return found
    raise SystemExit("mf6 is not executable: set ATLAS_MF6 or install MODFLOW 6")


engine = find_mf6()
with tempfile.TemporaryDirectory() as workspace:
    simulation = flopy.mf6.MFSimulation(
        sim_name="atlas", sim_ws=workspace, exe_name=engine
    )
    flopy.mf6.ModflowTdis(
        simulation, time_units="DAYS", nper=1, perioddata=[(1.0, 1, 1.0)]
    )
    flopy.mf6.ModflowIms(
        simulation, complexity="SIMPLE", outer_dvclose=1e-12, inner_dvclose=1e-14
    )
    model = flopy.mf6.ModflowGwf(simulation, modelname="atlas", save_flows=True)
    flopy.mf6.ModflowGwfdis(
        model,
        nlay=1,
        nrow=1,
        ncol=COLUMNS,
        delr=CELL_LENGTH,
        delc=ROW_WIDTH,
        top=THICKNESS,
        botm=0.0,
    )
    flopy.mf6.ModflowGwfic(model, strt=0.5 * (HEAD_LEFT + HEAD_RIGHT))
    flopy.mf6.ModflowGwfnpf(model, icelltype=1, k=CONDUCTIVITY, save_flows=True)
    flopy.mf6.ModflowGwfchd(
        model,
        stress_period_data=[
            ((0, 0, 0), HEAD_LEFT),
            ((0, 0, COLUMNS - 1), HEAD_RIGHT),
        ],
    )
    flopy.mf6.ModflowGwfoc(
        model,
        budget_filerecord="atlas.cbc",
        head_filerecord="atlas.hds",
        saverecord=[("HEAD", "ALL"), ("BUDGET", "ALL")],
    )
    simulation.write_simulation(silent=True)
    converged, _report = simulation.run_simulation(silent=True)
    heads = model.output.head().get_data()[0, 0, :].tolist()
    budget = model.output.budget().get_data(text="CHD")[0]
    inflow = float(sum(-record["q"] for record in budget if record["q"] < 0.0))

print(json.dumps({
    "converged": bool(converged),
    "heads_m": heads,
    "inflow_m3_day": inflow,
    "engine_executable": engine,
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closed_form_is_the_linear_profile_and_darcys_law() {
        let heads = analytic_heads_m();
        assert_eq!(heads.len(), COLUMNS);
        assert!((heads[0] - 100.0).abs() < 1e-12);
        assert!((heads[COLUMNS - 1] - 90.0).abs() < 1e-12);
        // Uneven spacing would make the mid-cell head something other than the mean.
        assert!((heads[COLUMNS / 2] - 95.0).abs() > 0.0);
        assert!((heads[COLUMNS / 2 - 1] + heads[COLUMNS / 2] - 190.0).abs() < 1e-12);
        assert!((darcy_flow_m3_day() - 111.111_111_111_111_11).abs() < 1e-9);
    }

    #[test]
    fn benchmark_runs_when_flopy_and_mf6_are_installed() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: flopy is not importable in this environment");
            return Ok(());
        }
        let result = match run_confined_aquifer_benchmark(Duration::from_secs(180)) {
            Ok(result) => result,
            Err(message) if message.contains("not executable") => {
                eprintln!("SKIP: mf6 is not installed in this environment: {message}");
                return Ok(());
            }
            Err(message) => return Err(std::io::Error::other(message).into()),
        };
        assert!(result.converged);
        assert!(
            result.error_percent < 1e-6,
            "MODFLOW heads miss the linear profile by {:.3e}%",
            result.error_percent
        );
        assert!(
            result.flow_error_percent < 1e-6,
            "MODFLOW inflow {} m³/day differs from Darcy's law {} m³/day by {:.3e}%",
            result.inflow_m3_day,
            result.darcy_flow_m3_day,
            result.flow_error_percent
        );
        assert!(result.engine_executable.contains("mf6"));
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_model_is_the_simulation_name_file() {
        assert!(is_model(&example_model()));
        let without = example_model()
            .into_iter()
            .filter(|(path, _)| path != "mfsim.nam")
            .collect::<Vec<_>>();
        assert!(!is_model(&without));
    }

    /// The checked-in model is the benchmark's aquifer written by FloPy, so `mf6` must solve it to
    /// the same linear profile and by the same Darcy flow as the adapter-built model.
    #[test]
    fn a_submitted_model_solves_to_the_linear_profile() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: flopy is not importable in this environment");
            return Ok(());
        }
        let files = example_model();
        let result = match run_model(&files, Duration::from_secs(180)) {
            Ok(result) => result,
            Err(message) if message.contains("not executable") => {
                eprintln!("SKIP: mf6 is not installed in this environment: {message}");
                return Ok(());
            }
            Err(message) => return Err(std::io::Error::other(message).into()),
        };
        assert!(result.normal_termination);
        assert_eq!(result.convergence_failures, 0);
        assert_eq!(result.head_cells, COLUMNS);
        assert_eq!(result.heads_m.len(), COLUMNS);
        assert_eq!(result.model_files, files.len());
        assert!(result.engine_executable.contains("mf6"));
        assert!(
            result.engine_version.contains("MODFLOW 6"),
            "{}",
            result.engine_version
        );
        assert!(result.output_files.iter().any(|name| name == "atlas.hds"));
        for (simulated, analytic) in result.heads_m.iter().zip(analytic_heads_m()) {
            assert!(
                (simulated - analytic).abs() / 10.0 < 1e-6,
                "submitted model's head {simulated} m differs from the linear profile {analytic} m"
            );
        }
        assert_eq!(result.min_head_m, Some(90.0));
        assert_eq!(result.max_head_m, Some(100.0));
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
