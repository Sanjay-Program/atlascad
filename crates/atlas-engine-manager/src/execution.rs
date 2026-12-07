//! Job execution for `/api/engines/run`.
//!
//! Benchmarks answer "can this engine run the case AtlasCAD ships with it". This module answers the
//! separate question "run *this* job": a request carries a job type and its parameters, the module
//! hands them to an adapter that knows how to drive the real solver, and the result carries the
//! solver's own output and a digest over what was submitted and what came back.
//!
//! Only adapters with a genuinely general entry point are wired here. Today those are ngspice, whose
//! batch mode takes a whole SPICE deck, CalculiX, whose batch mode takes a whole `*INP` deck, Gmsh,
//! whose batch mode takes a whole `.geo` script, SU2, whose batch mode takes a configuration plus
//! the mesh it names, EnergyPlus, whose batch mode takes a whole `epJSON` case and an optional
//! weather file, and OpenVSP, whose batch interpreter takes a whole AngelScript; all six take
//! program text for the solver, so this endpoint executes what the caller writes, exactly like
//! running `ngspice`, `ccx`, `gmsh`, `SU2_CFD`, `energyplus` or `vspscript` on the same files by
//! hand.
//!
//! Eleven library engines have a general *data* entry point instead of a program: pandapower takes
//! a JSON network, EPANET and SWMM take their own `.inp` model files, RDKit takes a SMILES string,
//! OpenFOAM takes a whole case directory (a map of relative path to file text), MuJoCo takes an
//! MJCF model, Cantera a mixture specification, IfcOpenShell an IFC file, OpenDSS a `.dss` script,
//! MODFLOW 6 a file set and OCCT a STEP exchange file; KiCad is a binary whose input is the board
//! file itself. Those jobs carry a network, a case, a model, a board, a circuit, an exchange file
//! or a molecule, never code, and the engine's own parser decides whether the input describes
//! one. It is behind the same defences as
//! every other studio endpoint (a same-origin check, plus a token when the studio is not on
//! loopback). Every other engine answers with an explicit refusal naming the supported job types,
//! never with a synthesized result.

use crate::{
    calculix, cantera, energyplus, epanet, gmsh, ifcopenshell, jsbsim, kicad, modflow, mujoco,
    ngspice, occt, opendss, openfoam, openvsp, pandapower, rdkit, su2, swmm,
};
use cad_engineering::engine::{EngineJobRequest, EngineJobResult};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

/// Job type that submits a SPICE deck to `ngspice`.
pub const NGSPICE_JOB_TYPE: &str = "spice_netlist";
/// Job type that submits a CalculiX `*INP` deck to `ccx`.
pub const CALCULIX_JOB_TYPE: &str = "calculix_input_deck";
/// Job type that submits a Gmsh `.geo` script to `gmsh`.
pub const GMSH_JOB_TYPE: &str = "gmsh_geo_mesh";
/// Job type that submits an SU2 configuration and its mesh to `SU2_CFD`.
pub const SU2_JOB_TYPE: &str = "su2_config";
/// Job type that submits an EnergyPlus `epJSON` case, with an optional weather file.
pub const ENERGYPLUS_JOB_TYPE: &str = "energyplus_case";
/// Job type that submits an OpenVSP AngelScript to `vspscript`.
pub const OPENVSP_JOB_TYPE: &str = "openvsp_script";
/// Job type that submits a pandapower network (JSON) and runs its power flow.
pub const PANDAPOWER_JOB_TYPE: &str = "pandapower_network";
/// Job type that submits an EPANET `.inp` network and runs it through EPANET.
pub const EPANET_JOB_TYPE: &str = "epanet_inp";
/// Job type that submits an EPA SWMM `.inp` model and routes it.
pub const SWMM_JOB_TYPE: &str = "swmm_inp";
/// Job type that submits a SMILES string and reads RDKit's descriptors for the molecule.
pub const RDKIT_JOB_TYPE: &str = "rdkit_smiles";
/// Job type that submits an OpenFOAM case (a map of case-relative path to file text) and runs it.
pub const OPENFOAM_JOB_TYPE: &str = "openfoam_case";
/// Job type that submits an MJCF model and steps it for one simulated second.
pub const MUJOCO_JOB_TYPE: &str = "mujoco_model";
/// Job type that submits a mixture specification and equilibrates it with Cantera.
pub const CANTERA_JOB_TYPE: &str = "cantera_mixture";
/// Job type that submits a KiCad board and runs the design-rule check over it.
pub const KICAD_JOB_TYPE: &str = "kicad_pcb";
/// Job type that submits an IFC model and reads its entities, geometry and volume.
pub const IFC_JOB_TYPE: &str = "ifc_file";
/// Job type that submits an OpenDSS circuit and solves it.
pub const OPENDSS_JOB_TYPE: &str = "opendss_circuit";
/// Job type that submits a MODFLOW 6 model as files and runs it.
pub const MODFLOW_JOB_TYPE: &str = "modflow_model";
/// Job type that submits a JSBSim aircraft and integrates it.
pub const JSBSIM_JOB_TYPE: &str = "jsbsim_aircraft";
/// Job type that submits a STEP exchange file and reads it with OCCT.
pub const OCCT_JOB_TYPE: &str = "occt_step";
/// Largest deck accepted; a deck is solved in one batch run, so a runaway file is refused early.
pub const MAX_NETLIST_BYTES: usize = 256 * 1024;
/// Largest STEP file accepted: an exchange file carries the B-rep itself, not a reference to it.
pub const MAX_STEP_BYTES: usize = 4 * 1024 * 1024;
/// Longest solver log echoed back; the whole log of a large sweep is not useful over HTTP.
pub const MAX_LOG_BYTES: usize = 64 * 1024;

/// Why a job did not produce a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionError {
    /// No adapter can run this engine (or this job type): nothing was executed.
    Unsupported(String),
    /// The request itself is unusable (missing or oversized deck).
    Invalid(String),
    /// The solver ran and rejected the job; the message carries the solver's own log.
    SolverFailed(String),
}

impl std::fmt::Display for ExecutionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecutionError::Unsupported(message)
            | ExecutionError::Invalid(message)
            | ExecutionError::SolverFailed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ExecutionError {}

/// One parameter a job type requires from the caller, with the name it is submitted under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct JobParameter {
    /// Key inside the request's `parameters` object.
    pub name: &'static str,
    /// What the parameter carries, for a client building a submission form.
    pub label: &'static str,
    /// Whether the job cannot run without it; a form may leave an optional one empty.
    pub required: bool,
}

/// What an engine's adapter accepts: the job type and the parameters that carry the input text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct JobContract {
    pub job_type: &'static str,
    pub parameters: &'static [JobParameter],
}

const SPICE_DECK_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "netlist",
    label: "SPICE deck",
    required: true,
}];
const CALCULIX_DECK_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "input_deck",
    label: "CalculiX input deck",
    required: true,
}];
const GMSH_SCRIPT_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "geo",
    label: "Gmsh `.geo` script",
    required: true,
}];
const SU2_CASE_PARAMETERS: &[JobParameter] = &[
    JobParameter {
        name: "config",
        label: "SU2 `.cfg` configuration",
        required: true,
    },
    JobParameter {
        name: "mesh",
        label: "Mesh the configuration names, in SU2 ASCII format",
        required: true,
    },
];
const OPENVSP_SCRIPT_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "script",
    label: "OpenVSP AngelScript",
    required: true,
}];
const ENERGYPLUS_CASE_PARAMETERS: &[JobParameter] = &[
    JobParameter {
        name: "epjson",
        label: "EnergyPlus `epJSON` case",
        required: true,
    },
    JobParameter {
        name: "epw",
        label: "Weather file, for a case with a run period (optional)",
        required: false,
    },
];

const PANDAPOWER_NETWORK_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "network",
    label: "pandapower network as JSON: buses, ext_grids, lines and loads",
    required: true,
}];
const EPANET_NETWORK_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "network",
    label: "EPANET `.inp` network",
    required: true,
}];
const SWMM_MODEL_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "network",
    label: "EPA SWMM `.inp` model",
    required: true,
}];
const RDKIT_SMILES_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "smiles",
    label: "A molecule in SMILES notation",
    required: true,
}];
const OPENFOAM_CASE_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "case",
    label: "An OpenFOAM case as JSON: case-relative file path to file text",
    required: true,
}];
const MUJOCO_MODEL_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "model",
    label: "An MJCF model, in MuJoCo's XML format",
    required: true,
}];
const CANTERA_MIXTURE_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "mixture",
    label: "A mixture as JSON: mechanism, temperature_k, pressure_atm, composition, equilibrium",
    required: true,
}];
const KICAD_BOARD_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "board",
    label: "A KiCad board (`.kicad_pcb`) to run the design-rule check over",
    required: true,
}];
const IFC_MODEL_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "model",
    label: "An IFC model (a STEP physical file, `.ifc`)",
    required: true,
}];
const OPENDSS_CIRCUIT_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "circuit",
    label: "An OpenDSS script (`.dss`) defining and solving a circuit",
    required: true,
}];
const MODFLOW_MODEL_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "model",
    label: "A MODFLOW 6 model as JSON: relative file path to file text, including `mfsim.nam`",
    required: true,
}];
const JSBSIM_AIRCRAFT_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "aircraft",
    label: "A JSBSim aircraft configuration file (`<fdm_config name=\"…\">`)",
    required: true,
}];
const STEP_FILE_PARAMETER: &[JobParameter] = &[JobParameter {
    name: "step",
    label: "A STEP exchange file (ISO-10303-21, `.step`)",
    required: true,
}];

/// The job an engine's adapter accepts, `None` when it has no job adapter.
#[must_use]
pub fn contract(engine_id: &str) -> Option<JobContract> {
    match engine_id {
        "ngspice" => Some(JobContract {
            job_type: NGSPICE_JOB_TYPE,
            parameters: SPICE_DECK_PARAMETER,
        }),
        "calculix" => Some(JobContract {
            job_type: CALCULIX_JOB_TYPE,
            parameters: CALCULIX_DECK_PARAMETER,
        }),
        "gmsh" => Some(JobContract {
            job_type: GMSH_JOB_TYPE,
            parameters: GMSH_SCRIPT_PARAMETER,
        }),
        "su2" => Some(JobContract {
            job_type: SU2_JOB_TYPE,
            parameters: SU2_CASE_PARAMETERS,
        }),
        "energyplus" => Some(JobContract {
            job_type: ENERGYPLUS_JOB_TYPE,
            parameters: ENERGYPLUS_CASE_PARAMETERS,
        }),
        "openvsp" => Some(JobContract {
            job_type: OPENVSP_JOB_TYPE,
            parameters: OPENVSP_SCRIPT_PARAMETER,
        }),
        "pandapower" => Some(JobContract {
            job_type: PANDAPOWER_JOB_TYPE,
            parameters: PANDAPOWER_NETWORK_PARAMETER,
        }),
        "epanet" => Some(JobContract {
            job_type: EPANET_JOB_TYPE,
            parameters: EPANET_NETWORK_PARAMETER,
        }),
        "swmm" => Some(JobContract {
            job_type: SWMM_JOB_TYPE,
            parameters: SWMM_MODEL_PARAMETER,
        }),
        "rdkit" => Some(JobContract {
            job_type: RDKIT_JOB_TYPE,
            parameters: RDKIT_SMILES_PARAMETER,
        }),
        "openfoam" => Some(JobContract {
            job_type: OPENFOAM_JOB_TYPE,
            parameters: OPENFOAM_CASE_PARAMETER,
        }),
        "mujoco" => Some(JobContract {
            job_type: MUJOCO_JOB_TYPE,
            parameters: MUJOCO_MODEL_PARAMETER,
        }),
        "cantera" => Some(JobContract {
            job_type: CANTERA_JOB_TYPE,
            parameters: CANTERA_MIXTURE_PARAMETER,
        }),
        "kicad" => Some(JobContract {
            job_type: KICAD_JOB_TYPE,
            parameters: KICAD_BOARD_PARAMETER,
        }),
        "ifcopenshell" => Some(JobContract {
            job_type: IFC_JOB_TYPE,
            parameters: IFC_MODEL_PARAMETER,
        }),
        "opendss" => Some(JobContract {
            job_type: OPENDSS_JOB_TYPE,
            parameters: OPENDSS_CIRCUIT_PARAMETER,
        }),
        "modflow" => Some(JobContract {
            job_type: MODFLOW_JOB_TYPE,
            parameters: MODFLOW_MODEL_PARAMETER,
        }),
        "jsbsim" => Some(JobContract {
            job_type: JSBSIM_JOB_TYPE,
            parameters: JSBSIM_AIRCRAFT_PARAMETER,
        }),
        "occt" => Some(JobContract {
            job_type: OCCT_JOB_TYPE,
            parameters: STEP_FILE_PARAMETER,
        }),
        _ => None,
    }
}

/// Job types an engine can run through this module, empty when it has no job adapter.
#[must_use]
pub fn supported_job_types(engine_id: &str) -> &'static [&'static str] {
    match engine_id {
        "ngspice" => &[NGSPICE_JOB_TYPE],
        "calculix" => &[CALCULIX_JOB_TYPE],
        "gmsh" => &[GMSH_JOB_TYPE],
        "su2" => &[SU2_JOB_TYPE],
        "energyplus" => &[ENERGYPLUS_JOB_TYPE],
        "openvsp" => &[OPENVSP_JOB_TYPE],
        "pandapower" => &[PANDAPOWER_JOB_TYPE],
        "epanet" => &[EPANET_JOB_TYPE],
        "swmm" => &[SWMM_JOB_TYPE],
        "rdkit" => &[RDKIT_JOB_TYPE],
        "openfoam" => &[OPENFOAM_JOB_TYPE],
        "mujoco" => &[MUJOCO_JOB_TYPE],
        "cantera" => &[CANTERA_JOB_TYPE],
        "kicad" => &[KICAD_JOB_TYPE],
        "ifcopenshell" => &[IFC_JOB_TYPE],
        "opendss" => &[OPENDSS_JOB_TYPE],
        "modflow" => &[MODFLOW_JOB_TYPE],
        "jsbsim" => &[JSBSIM_JOB_TYPE],
        "occt" => &[OCCT_JOB_TYPE],
        _ => &[],
    }
}

/// Execute `req` through the adapter that owns its engine.
///
/// # Errors
/// `Unsupported` when no adapter accepts the engine or job type, `Invalid` when the parameters are
/// unusable, and `SolverFailed` when the solver ran but rejected the job.
pub fn execute(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.engine_id.as_str() {
        "ngspice" => execute_ngspice(req),
        "calculix" => execute_calculix(req),
        "gmsh" => execute_gmsh(req),
        "su2" => execute_su2(req),
        "energyplus" => execute_energyplus(req),
        "openvsp" => execute_openvsp(req),
        "pandapower" => execute_pandapower(req),
        "epanet" => execute_epanet(req),
        "swmm" => execute_swmm(req),
        "rdkit" => execute_rdkit(req),
        "openfoam" => execute_openfoam(req),
        "mujoco" => execute_mujoco(req),
        "cantera" => execute_cantera(req),
        "kicad" => execute_kicad(req),
        "ifcopenshell" => execute_ifcopenshell(req),
        "opendss" => execute_opendss(req),
        "modflow" => execute_modflow(req),
        "jsbsim" => execute_jsbsim(req),
        "occt" => execute_occt(req),
        other => {
            let supported = supported_job_types(other);
            let detail = if supported.is_empty() {
                String::new()
            } else {
                format!("; supported job types: {}", supported.join(", "))
            };
            Err(ExecutionError::Unsupported(format!(
                "no execution adapter is installed for `{other}`: no solver was run and no result is reported{detail}"
            )))
        }
    }
}

/// Refuse a job whose engine has no installed binary.
///
/// An adapter's run function reports "not installed" and "the solver failed" with the same error
/// type, so the split is made here, before anything is started: without the binary the engine is
/// unavailable (`501`), and once it is installed a failure to start, finish or read the solver is a
/// failed computation (`422`) rather than a missing engine.
fn require_installed(
    engine_id: &str,
    executable: Option<PathBuf>,
    hint: &str,
) -> Result<(), ExecutionError> {
    if executable.is_some() {
        return Ok(());
    }
    Err(ExecutionError::Unsupported(format!(
        "{engine_id} is not installed ({hint}); no solver was run"
    )))
}

fn execute_ngspice(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.job_type.as_deref() {
        None | Some(NGSPICE_JOB_TYPE) => {}
        Some(other) => {
            return Err(ExecutionError::Unsupported(format!(
                "`ngspice` has no job adapter for `{other}`: no solver was run; supported job types: {NGSPICE_JOB_TYPE}"
            )));
        }
    }
    let netlist = req
        .parameters
        .get("netlist")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.netlist is required: the SPICE deck to run, as a string".to_string(),
            )
        })?;
    if netlist.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.netlist is empty: there is no deck to run".to_string(),
        ));
    }
    if netlist.len() > MAX_NETLIST_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.netlist is {} bytes; the limit is {MAX_NETLIST_BYTES}",
            netlist.len()
        )));
    }

    require_installed(
        "ngspice",
        ngspice::discover_executable(),
        "put ngspice on PATH or set ATLAS_NGSPICE",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = ngspice::run_netlist(netlist, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);
    if run.exit_code != Some(0) {
        return Err(ExecutionError::SolverFailed(format!(
            "ngspice rejected the job with exit code {}: {}",
            run.exit_code
                .map_or_else(|| "signal".to_string(), |code| code.to_string()),
            log.trim()
        )));
    }

    let artifacts: Vec<Value> = run
        .artifacts
        .iter()
        .map(|artifact| json!({ "name": artifact.name, "bytes": artifact.bytes }))
        .collect();
    let mut warnings = Vec::new();
    if run.log.len() > MAX_LOG_BYTES {
        warnings.push(format!(
            "the solver log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            run.log.len()
        ));
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": NGSPICE_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "exit_code": run.exit_code,
            "netlist_bytes": netlist.len(),
            "log": log,
            "artifacts": artifacts,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_calculix(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.job_type.as_deref() {
        None | Some(CALCULIX_JOB_TYPE) => {}
        Some(other) => {
            return Err(ExecutionError::Unsupported(format!(
                "`calculix` has no job adapter for `{other}`: no solver was run; supported job types: {CALCULIX_JOB_TYPE}"
            )));
        }
    }
    let deck = req
        .parameters
        .get("input_deck")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.input_deck is required: the CalculiX `*INP` deck to run, as a string"
                    .to_string(),
            )
        })?;
    if deck.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.input_deck is empty: there is no deck to run".to_string(),
        ));
    }
    if deck.len() > MAX_NETLIST_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.input_deck is {} bytes; the limit is {MAX_NETLIST_BYTES}",
            deck.len()
        )));
    }
    // A CalculiX deck always opens with a keyword card. Refusing here keeps an unrelated file from
    // being handed to the solver and reported back as a confusing input error.
    if !deck.trim_start().starts_with('*') {
        return Err(ExecutionError::Invalid(
            "parameters.input_deck is not a CalculiX deck: it must open with a `*` keyword card"
                .to_string(),
        ));
    }

    require_installed(
        "calculix",
        calculix::discover_executable(),
        "put ccx on PATH or set ATLAS_CCX",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = calculix::run_input_deck(deck, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);
    // CalculiX reports input errors with a non-zero exit code; a `*ERROR` line in a zero-exit run
    // is still the solver rejecting part of the deck, so neither case is reported as success.
    let rejected = run.exit_code != Some(0) || log.contains("*ERROR");
    if rejected {
        return Err(ExecutionError::SolverFailed(format!(
            "ccx rejected the job with exit code {}: {}",
            run.exit_code
                .map_or_else(|| "signal".to_string(), |code| code.to_string()),
            log.trim()
        )));
    }

    let artifacts: Vec<Value> = run
        .artifacts
        .iter()
        .map(|artifact| json!({ "name": artifact.name, "bytes": artifact.bytes }))
        .collect();
    let mut warnings = Vec::new();
    if run.log.len() > MAX_LOG_BYTES {
        warnings.push(format!(
            "the solver log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            run.log.len()
        ));
    }
    let dat = run
        .artifacts
        .iter()
        .find(|artifact| artifact.name == "job.dat")
        .map(|artifact| artifact.bytes)
        .unwrap_or(0);
    if dat == 0 {
        warnings.push(
            "the run produced no job.dat: the deck asked CalculiX for no printed results"
                .to_string(),
        );
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": CALCULIX_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "exit_code": run.exit_code,
            "deck_bytes": deck.len(),
            "log": log,
            "artifacts": artifacts,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_gmsh(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.job_type.as_deref() {
        None | Some(GMSH_JOB_TYPE) => {}
        Some(other) => {
            return Err(ExecutionError::Unsupported(format!(
                "`gmsh` has no job adapter for `{other}`: no solver was run; supported job types: {GMSH_JOB_TYPE}"
            )));
        }
    }
    let geo = req
        .parameters
        .get("geo")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.geo is required: the Gmsh `.geo` script to mesh, as a string"
                    .to_string(),
            )
        })?;
    if geo.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.geo is empty: there is no geometry to mesh".to_string(),
        ));
    }
    if geo.len() > MAX_NETLIST_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.geo is {} bytes; the limit is {MAX_NETLIST_BYTES}",
            geo.len()
        )));
    }
    // Every Gmsh script statement ends with a semicolon, so text without one is not a script. The
    // check runs before the solver so an unrelated file is refused instead of meshed into nothing.
    if !geo.contains(';') {
        return Err(ExecutionError::Invalid(
            "parameters.geo is not a Gmsh script: no statement ends with a `;`".to_string(),
        ));
    }

    require_installed(
        "gmsh",
        gmsh::discover_executable(),
        "put gmsh on PATH or set ATLAS_GMSH",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = gmsh::run_geo_script(geo, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);
    if run.exit_code != Some(0) {
        return Err(ExecutionError::SolverFailed(format!(
            "gmsh rejected the job with exit code {}: {}",
            run.exit_code
                .map_or_else(|| "signal".to_string(), |code| code.to_string()),
            log.trim()
        )));
    }

    let mut warnings = Vec::new();
    if run.log.len() > MAX_LOG_BYTES {
        warnings.push(format!(
            "the solver log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            run.log.len()
        ));
    }
    if run.mesh_bytes == 0 {
        // Gmsh exits zero for a script that meshes nothing (for example one that only defines
        // geometry without asking for a mesh); that is a completed run with no mesh to report.
        warnings.push("the run wrote no mesh file: the script asked Gmsh for no mesh".to_string());
    } else if run.counts.is_none() {
        warnings.push(
            "the mesh was written in a format other than MSH 2.2, so its node and element counts are \
             not reported"
                .to_string(),
        );
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": GMSH_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "exit_code": run.exit_code,
            "geo_bytes": geo.len(),
            "mesh_bytes": run.mesh_bytes,
            "nodes": run.counts.map(|counts| counts.nodes),
            "elements": run.counts.map(|counts| counts.elements),
            "tetrahedra": run.counts.map(|counts| counts.tetrahedra),
            "log": log,
            "artifacts": if run.mesh_bytes == 0 {
                Vec::new()
            } else {
                vec![json!({ "name": "job.msh", "bytes": run.mesh_bytes })]
            },
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

/// Largest mesh accepted for a CFD job; a volume mesh is legitimately larger than a deck.
pub const MAX_MESH_BYTES: usize = 4 * 1024 * 1024;
/// Largest weather file accepted; a TMY3 `.epw` is a little under two megabytes.
pub const MAX_WEATHER_BYTES: usize = 4 * 1024 * 1024;

fn execute_su2(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.job_type.as_deref() {
        None | Some(SU2_JOB_TYPE) => {}
        Some(other) => {
            return Err(ExecutionError::Unsupported(format!(
                "`su2` has no job adapter for `{other}`: no solver was run; supported job types: {SU2_JOB_TYPE}"
            )));
        }
    }
    let config = req
        .parameters
        .get("config")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.config is required: the SU2 `.cfg` configuration to run, as a string"
                    .to_string(),
            )
        })?;
    if config.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.config is empty: there is no configuration to run".to_string(),
        ));
    }
    if config.len() > MAX_NETLIST_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.config is {} bytes; the limit is {MAX_NETLIST_BYTES}",
            config.len()
        )));
    }
    let mesh = req
        .parameters
        .get("mesh")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.mesh is required: the mesh text the configuration names, in SU2 ASCII \
                 format"
                    .to_string(),
            )
        })?;
    if mesh.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.mesh is empty: there is no mesh to solve on".to_string(),
        ));
    }
    if mesh.len() > MAX_MESH_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.mesh is {} bytes; the limit is {MAX_MESH_BYTES}",
            mesh.len()
        )));
    }
    // SU2 finds its mesh by the name the configuration gives, so the configuration has to name one
    // and that name has to stay inside the job directory. Reaching for a path here would let a
    // request write outside its own workdir.
    let mesh_filename = su2::mesh_filename(config).ok_or_else(|| {
        ExecutionError::Invalid(
            "the configuration must set MESH_FILENAME to the submitted mesh's file name, for example \
             `MESH_FILENAME= mesh.su2`"
                .to_string(),
        )
    })?;
    if !su2::is_local_filename(&mesh_filename) {
        return Err(ExecutionError::Invalid(format!(
            "the configuration's MESH_FILENAME `{mesh_filename}` is not a bare file name; it must \
             stay inside the job directory"
        )));
    }

    require_installed(
        "su2",
        su2::discover_executable(),
        "put SU2_CFD on PATH or set ATLAS_SU2",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = su2::run_config(config, mesh, &mesh_filename, timeout)
        .map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);
    if run.exit_code != Some(0) {
        return Err(ExecutionError::SolverFailed(format!(
            "SU2_CFD rejected the job with exit code {}: {}",
            run.exit_code
                .map_or_else(|| "signal".to_string(), |code| code.to_string()),
            log.trim()
        )));
    }

    let artifacts: Vec<Value> = run
        .artifacts
        .iter()
        .map(|artifact| json!({ "name": artifact.name, "bytes": artifact.bytes }))
        .collect();
    let mut warnings = Vec::new();
    if run.log.len() > MAX_LOG_BYTES {
        warnings.push(format!(
            "the solver log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            run.log.len()
        ));
    }
    if run.history_rows == 0 {
        warnings.push(
            "the run wrote no history.csv: the configuration asked SU2 for no convergence history"
                .to_string(),
        );
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": SU2_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "exit_code": run.exit_code,
            "config_bytes": config.len(),
            "mesh_bytes": mesh.len(),
            "mesh_filename": run.mesh_filename,
            "history_rows": run.history_rows,
            "log": log,
            "artifacts": artifacts,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_openvsp(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.job_type.as_deref() {
        None | Some(OPENVSP_JOB_TYPE) => {}
        Some(other) => {
            return Err(ExecutionError::Unsupported(format!(
                "`openvsp` has no job adapter for `{other}`: no solver was run; supported job types: {OPENVSP_JOB_TYPE}"
            )));
        }
    }
    let script = req
        .parameters
        .get("script")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.script is required: the AngelScript to run, as a string".to_string(),
            )
        })?;
    if script.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.script is empty: there is no script to run".to_string(),
        ));
    }
    if script.len() > MAX_NETLIST_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.script is {} bytes; the limit is {MAX_NETLIST_BYTES}",
            script.len()
        )));
    }
    // `vspscript` runs the file's `main`, so a file without one cannot do anything. The check runs
    // before the interpreter so an unrelated file is refused rather than reported as a compile
    // error that names AngelScript's grammar.
    if !script.contains("void main") {
        return Err(ExecutionError::Invalid(
            "parameters.script is not an OpenVSP script: it must define `void main()`".to_string(),
        ));
    }

    require_installed(
        "openvsp",
        openvsp::discover_executable(),
        "put vspscript on PATH or set ATLAS_OPENVSP",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = openvsp::run_script(script, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);

    let artifacts: Vec<Value> = run
        .artifacts
        .iter()
        .map(|artifact| json!({ "name": artifact.name, "bytes": artifact.bytes }))
        .collect();
    let mut warnings = Vec::new();
    if run.log.len() > MAX_LOG_BYTES {
        warnings.push(format!(
            "the interpreter log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            run.log.len()
        ));
    }
    if run.artifacts.is_empty() {
        warnings.push(
            "the script wrote no files: its results exist only in what it printed to the log"
                .to_string(),
        );
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": OPENVSP_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "exit_code": run.exit_code,
            "script_bytes": script.len(),
            "log": log,
            "artifacts": artifacts,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

/// Optional weather file submitted with an EnergyPlus case: empty means none was given.
fn optional_weather(req: &EngineJobRequest) -> Result<Option<&str>, ExecutionError> {
    match req.parameters.get("epw").and_then(Value::as_str) {
        None => Ok(None),
        Some(text) if text.trim().is_empty() => Ok(None),
        Some(text) if text.len() > MAX_WEATHER_BYTES => Err(ExecutionError::Invalid(format!(
            "parameters.epw is {} bytes; the limit is {MAX_WEATHER_BYTES}",
            text.len()
        ))),
        // An EPW opens with a `LOCATION` header line. Refusing anything else keeps an unrelated
        // file from being handed to the simulator, which would report a parser error instead.
        Some(text) if !text.trim_start().starts_with("LOCATION") => Err(ExecutionError::Invalid(
            "parameters.epw is not an EPW weather file: its first line must begin with `LOCATION`"
                .to_string(),
        )),
        Some(text) => Ok(Some(text)),
    }
}

fn execute_energyplus(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    match req.job_type.as_deref() {
        None | Some(ENERGYPLUS_JOB_TYPE) => {}
        Some(other) => {
            return Err(ExecutionError::Unsupported(format!(
                "`energyplus` has no job adapter for `{other}`: no solver was run; supported job types: {ENERGYPLUS_JOB_TYPE}"
            )));
        }
    }
    let case = req
        .parameters
        .get("epjson")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.epjson is required: the EnergyPlus case to run, as a string"
                    .to_string(),
            )
        })?;
    if case.trim().is_empty() {
        return Err(ExecutionError::Invalid(
            "parameters.epjson is empty: there is no case to run".to_string(),
        ));
    }
    if case.len() > MAX_NETLIST_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.epjson is {} bytes; the limit is {MAX_NETLIST_BYTES}",
            case.len()
        )));
    }
    // An epJSON case is a JSON object of named objects, so text that does not open with one is not
    // a case. The check runs before the simulator so an unrelated file is refused rather than
    // reported back as a confusing parse error.
    if !case.trim_start().starts_with('{') {
        return Err(ExecutionError::Invalid(
            "parameters.epjson is not an EnergyPlus case: it must be a JSON object".to_string(),
        ));
    }
    let weather = optional_weather(req)?;

    require_installed(
        "energyplus",
        energyplus::discover_executable(),
        "put energyplus on PATH or set ATLAS_ENERGYPLUS",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = energyplus::run_case(case, weather, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);

    let artifacts: Vec<Value> = run
        .artifacts
        .iter()
        .map(|artifact| json!({ "name": artifact.name, "bytes": artifact.bytes }))
        .collect();
    let mut warnings = Vec::new();
    if run.log.len() > MAX_LOG_BYTES {
        warnings.push(format!(
            "the solver log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            run.log.len()
        ));
    }
    if run.report_rows == 0 {
        warnings.push(
            "the run wrote no CSV report: the case asked for no hourly output variable".to_string(),
        );
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": ENERGYPLUS_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "exit_code": run.exit_code,
            "case_bytes": case.len(),
            "weather_bytes": weather.map_or(0, str::len),
            // The simulator's own error counts, distinct from this response's `warnings`.
            "solver_warning_count": run.warnings,
            "solver_severe_error_count": run.severe_errors,
            "report_rows": run.report_rows,
            "log": log,
            "artifacts": artifacts,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

/// Refuse a request whose job type is not the one `engine_id`'s adapter runs.
fn expect_job_type(
    req: &EngineJobRequest,
    engine_id: &str,
    job_type: &str,
) -> Result<(), ExecutionError> {
    match req.job_type.as_deref() {
        Some(other) if other != job_type => Err(ExecutionError::Unsupported(format!(
            "`{engine_id}` has no job adapter for `{other}`: no solver was run; supported job types: {job_type}"
        ))),
        _ => Ok(()),
    }
}

/// The submitted text under `name`, refused when it is missing, empty or beyond the deck limit.
fn submitted_text<'a>(
    req: &'a EngineJobRequest,
    name: &str,
    what: &str,
) -> Result<&'a str, ExecutionError> {
    submitted_text_with_limit(req, name, what, MAX_NETLIST_BYTES)
}

/// The submitted text under `name`, refused when it is missing, empty or beyond `limit` bytes.
fn submitted_text_with_limit<'a>(
    req: &'a EngineJobRequest,
    name: &str,
    what: &str,
    limit: usize,
) -> Result<&'a str, ExecutionError> {
    let text = req
        .parameters
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(format!(
                "parameters.{name} is required: {what}, as a string"
            ))
        })?;
    if text.trim().is_empty() {
        return Err(ExecutionError::Invalid(format!(
            "parameters.{name} is empty: there is nothing to run"
        )));
    }
    if text.len() > limit {
        return Err(ExecutionError::Invalid(format!(
            "parameters.{name} is {} bytes; the limit is {limit}",
            text.len()
        )));
    }
    Ok(text)
}

fn execute_pandapower(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "pandapower", PANDAPOWER_JOB_TYPE)?;
    let network = submitted_text(
        req,
        "network",
        "the pandapower network to solve, in the JSON format `pandapower::example_network` shows",
    )?;
    // A network is a JSON object of bus, grid, line and load lists; text that is not one is
    // refused before an interpreter is started.
    let parsed: Value = serde_json::from_str(network).map_err(|error| {
        ExecutionError::Invalid(format!(
            "parameters.network is not JSON: {error}; see pandapower::example_network for the format"
        ))
    })?;
    let buses = parsed.get("buses").and_then(Value::as_array);
    if buses.is_none_or(|buses| buses.is_empty()) {
        return Err(ExecutionError::Invalid(
            "parameters.network declares no buses: a network needs at least one bus".to_string(),
        ));
    }

    require_installed(
        "pandapower",
        pandapower::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with pandapower installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = pandapower::run_network(network, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": PANDAPOWER_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "network_bytes": network.len(),
            "converged": run.converged,
            "iterations": run.iterations,
            "buses": run.buses,
            "total_load_mw": run.total_load_mw,
            "total_line_loss_mw": run.total_line_loss_mw,
            "log": log,
            "artifacts": Vec::<Value>::new(),
        }),
        error_message: None,
        warnings: log_warnings(&run.log),
        provenance_hash: run.provenance_hash,
    })
}

fn execute_epanet(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "epanet", EPANET_JOB_TYPE)?;
    let network = submitted_text(req, "network", "the EPANET `.inp` network to run")?;
    require_inp_section(network, "EPANET", &["[JUNCTIONS]"])?;

    require_installed(
        "epanet",
        epanet::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with wntr and EPANET installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = epanet::run_network(network, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": EPANET_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "network_bytes": network.len(),
            "junctions": run.junctions,
            "links": run.links,
            "total_demand_m3_s": run.total_demand_m3_s,
            "log": log,
            "artifacts": Vec::<Value>::new(),
        }),
        error_message: None,
        warnings: log_warnings(&run.log),
        provenance_hash: run.provenance_hash,
    })
}

fn execute_swmm(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "swmm", SWMM_JOB_TYPE)?;
    let model = submitted_text(req, "network", "the EPA SWMM `.inp` model to route")?;
    require_inp_section(model, "SWMM", &["[JUNCTIONS]", "[CONDUITS]"])?;

    require_installed(
        "swmm",
        swmm::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with PySWMM installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = swmm::run_network(model, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": SWMM_JOB_TYPE,
            "solver_version": run.solver_version,
            "engine_version": run.engine_version,
            "executable": run.executable,
            "model_bytes": model.len(),
            "steps": run.steps,
            "nodes": run.nodes,
            "links": run.links,
            "log": log,
            "artifacts": Vec::<Value>::new(),
        }),
        error_message: None,
        warnings: log_warnings(&run.log),
        provenance_hash: run.provenance_hash,
    })
}

fn execute_rdkit(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "rdkit", RDKIT_JOB_TYPE)?;
    let smiles = submitted_text(req, "smiles", "the molecule, as a SMILES string")?;
    if smiles.trim().contains('\n') {
        return Err(ExecutionError::Invalid(
            "parameters.smiles must be a single SMILES string, not several lines".to_string(),
        ));
    }

    require_installed(
        "rdkit",
        rdkit::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with rdkit installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = rdkit::run_smiles(smiles, timeout).map_err(ExecutionError::SolverFailed)?;
    let log = tail(&run.log, MAX_LOG_BYTES);

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": RDKIT_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "smiles": run.smiles,
            "canonical_smiles": run.canonical_smiles,
            "formula": run.formula,
            "heavy_atoms": run.heavy_atoms,
            "rings": run.rings,
            "exact_mass": run.exact_mass,
            "average_mass": run.average_mass,
            "log": log,
            "artifacts": Vec::<Value>::new(),
        }),
        error_message: None,
        warnings: log_warnings(&run.log),
        provenance_hash: run.provenance_hash,
    })
}

/// Largest submitted OpenFOAM case accepted, across all its files.
pub const MAX_CASE_BYTES: usize = 1024 * 1024;
/// Most files a submitted OpenFOAM case may carry.
pub const MAX_CASE_FILES: usize = 64;
/// Largest submitted MODFLOW 6 model accepted, across all its files.
pub const MAX_MODEL_BYTES: usize = 1024 * 1024;
/// Largest submitted JSBSim aircraft accepted.
pub const MAX_AIRCRAFT_BYTES: usize = 256 * 1024;
/// Most files a submitted MODFLOW 6 model may carry.
pub const MAX_MODEL_FILES: usize = 64;

/// A submitted model directory: a JSON object mapping each relative file path to its text.
///
/// The paths are the engine's own file names inside one directory, so they are checked as relative
/// paths before anything is written.
fn submitted_files(
    req: &EngineJobRequest,
    parameter: &str,
    what: &str,
    max_files: usize,
    max_bytes: usize,
) -> Result<Vec<(String, String)>, ExecutionError> {
    let text = submitted_text(req, parameter, what)?;
    let parsed: Value = serde_json::from_str(text).map_err(|error| {
        ExecutionError::Invalid(format!(
            "parameters.{parameter} is not JSON: {error}; it must map each file's path to its text"
        ))
    })?;
    let object = parsed.as_object().ok_or_else(|| {
        ExecutionError::Invalid(format!(
            "parameters.{parameter} must be a JSON object of relative paths to file text"
        ))
    })?;
    if object.len() > max_files {
        return Err(ExecutionError::Invalid(format!(
            "parameters.{parameter} carries {} files; the limit is {max_files}",
            object.len()
        )));
    }
    let mut files: Vec<(String, String)> = Vec::with_capacity(object.len());
    let mut total = 0_usize;
    for (path, value) in object {
        let text = value.as_str().ok_or_else(|| {
            ExecutionError::Invalid(format!(
                "parameters.{parameter}.{path} must be the file's text, as a string"
            ))
        })?;
        if !openfoam::is_case_path(path) {
            return Err(ExecutionError::Invalid(format!(
                "parameters.{parameter} names `{path}`, which is not a relative path inside the \
                 model directory"
            )));
        }
        if text.len() > MAX_NETLIST_BYTES {
            return Err(ExecutionError::Invalid(format!(
                "parameters.{parameter}.{path} is {} bytes; the limit is {MAX_NETLIST_BYTES}",
                text.len()
            )));
        }
        total += text.len();
        files.push((path.clone(), text.to_string()));
    }
    if total > max_bytes {
        return Err(ExecutionError::Invalid(format!(
            "parameters.{parameter} is {total} bytes across its files; the limit is {max_bytes}"
        )));
    }
    Ok(files)
}

fn execute_openfoam(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "openfoam", OPENFOAM_JOB_TYPE)?;
    let files = submitted_files(
        req,
        "case",
        "the case files, as a JSON object of case-relative path to file text",
        MAX_CASE_FILES,
        MAX_CASE_BYTES,
    )?;
    let total = files.iter().map(|(_, text)| text.len()).sum::<usize>();
    if !files.iter().any(|(path, _)| path == "system/controlDict") {
        return Err(ExecutionError::Invalid(
            "parameters.case has no system/controlDict: an OpenFOAM case is run by its controlDict"
                .to_string(),
        ));
    }

    require_installed(
        "openfoam",
        openfoam::available().map(|(executable, _)| executable),
        "set ATLAS_OPENFOAM to the installation prefix",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = openfoam::run_case(&files, timeout).map_err(ExecutionError::SolverFailed)?;

    let tools: Vec<Value> = run
        .tools
        .iter()
        .map(|tool| {
            json!({
                "tool": tool.tool,
                "exit_code": tool.exit_code,
                "log_bytes": tool.log.len(),
            })
        })
        .collect();
    let log = run
        .tools
        .last()
        .map(|tool| tail(&tool.log, MAX_LOG_BYTES))
        .unwrap_or_default();
    let mut warnings = Vec::new();
    if run.files.is_empty() {
        warnings.push("the case wrote no files: its solver only printed to the log".to_string());
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": OPENFOAM_JOB_TYPE,
            "solver_version": run.solver_version,
            "prefix": run.prefix,
            "application": run.application,
            "tool_runs": tools,
            "cells": run.cells,
            "files": run.files,
            "case_bytes": total,
            "case_files": files.len(),
            "log": log,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_mujoco(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "mujoco", MUJOCO_JOB_TYPE)?;
    let model = submitted_text(req, "model", "the MJCF model to simulate")?;
    if !model.contains("<mujoco") || !model.contains("</mujoco>") {
        return Err(ExecutionError::Invalid(
            "parameters.model is not an MJCF model: it must carry a `<mujoco>` element with its \
             `</mujoco>` close"
                .to_string(),
        ));
    }

    require_installed(
        "mujoco",
        mujoco::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with mujoco installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = mujoco::run_model(model, timeout).map_err(ExecutionError::SolverFailed)?;

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": MUJOCO_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "model_bytes": model.len(),
            "nbody": run.nbody,
            "nq": run.nq,
            "nv": run.nv,
            "timestep_s": run.timestep_s,
            "steps": run.steps,
            "simulation_time_s": run.simulation_time_s,
            "qpos": run.qpos,
            "qvel": run.qvel,
            "log": tail(&run.log, MAX_LOG_BYTES),
        }),
        error_message: None,
        warnings: log_warnings(&run.log),
        provenance_hash: run.provenance_hash,
    })
}

fn execute_cantera(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "cantera", CANTERA_JOB_TYPE)?;
    let mixture = submitted_text(
        req,
        "mixture",
        "the mixture, as JSON with a mechanism, temperature, composition and equilibrium mode",
    )?;
    let parsed: Value = serde_json::from_str(mixture).map_err(|error| {
        ExecutionError::Invalid(format!(
            "parameters.mixture is not JSON: {error}; see cantera::example_mixture for the format"
        ))
    })?;
    let mechanism = parsed
        .get("mechanism")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ExecutionError::Invalid(
                "parameters.mixture.mechanism is required: a mechanism file the installation ships, \
                 for example `gri30.yaml`"
                    .to_string(),
            )
        })?;
    // A mechanism is a name in Cantera's own data directory, never a path: a caller cannot point
    // the library at a file outside it.
    if mechanism.contains('/') || mechanism.contains("..") || !mechanism.contains('.') {
        return Err(ExecutionError::Invalid(format!(
            "parameters.mixture.mechanism `{mechanism}` is not a mechanism file name"
        )));
    }
    if parsed
        .get("composition")
        .and_then(Value::as_str)
        .is_none_or(|composition| composition.trim().is_empty())
    {
        return Err(ExecutionError::Invalid(
            "parameters.mixture.composition is required, in Cantera's notation (`CH4:1, O2:2`)"
                .to_string(),
        ));
    }
    let temperature = parsed.get("temperature_k").and_then(Value::as_f64);
    if !temperature.is_some_and(|value| value > 0.0) {
        return Err(ExecutionError::Invalid(
            "parameters.mixture.temperature_k is required and must be positive".to_string(),
        ));
    }
    if parsed
        .get("pressure_atm")
        .and_then(Value::as_f64)
        .is_some_and(|value| value <= 0.0)
    {
        return Err(ExecutionError::Invalid(
            "parameters.mixture.pressure_atm must be positive".to_string(),
        ));
    }
    if let Some(mode) = parsed.get("equilibrium").and_then(Value::as_str)
        && !["TP", "HP", "SP", "TV"].contains(&mode.to_uppercase().as_str())
    {
        return Err(ExecutionError::Invalid(format!(
            "parameters.mixture.equilibrium `{mode}` is not one of TP, HP, SP or TV"
        )));
    }

    require_installed(
        "cantera",
        cantera::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with cantera installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = cantera::run_mixture(mixture, timeout).map_err(ExecutionError::SolverFailed)?;

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": CANTERA_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "mixture_bytes": mixture.len(),
            "mechanism": run.mechanism,
            "equilibrium": run.equilibrium,
            "temperature_k": run.temperature_k,
            "pressure_pa": run.pressure_pa,
            "final_temperature_k": run.final_temperature_k,
            "final_pressure_pa": run.final_pressure_pa,
            "density_kg_m3": run.density_kg_m3,
            "mean_molecular_weight": run.mean_molecular_weight,
            "mole_fractions": run.mole_fractions,
            "log": tail(&run.log, MAX_LOG_BYTES),
        }),
        error_message: None,
        warnings: log_warnings(&run.log),
        provenance_hash: run.provenance_hash,
    })
}

/// Largest submitted board accepted; a real board carries every footprint and zone.
pub const MAX_BOARD_BYTES: usize = 4 * 1024 * 1024;
/// Largest submitted IFC file accepted; a building model is far larger than a deck.
pub const MAX_IFC_BYTES: usize = 8 * 1024 * 1024;

fn execute_kicad(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "kicad", KICAD_JOB_TYPE)?;
    let board = submitted_text(req, "board", "the KiCad board to check")?;
    if !kicad::is_board(board) {
        return Err(ExecutionError::Invalid(
            "parameters.board is not a KiCad board: it must open with `(kicad_pcb` and close with `)`"
                .to_string(),
        ));
    }
    if board.len() > MAX_BOARD_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.board is {} bytes; the limit is {MAX_BOARD_BYTES}",
            board.len()
        )));
    }

    require_installed(
        "kicad",
        kicad::available().map(|(executable, _)| executable),
        "put kicad-cli on PATH, set ATLAS_KICAD, or install the org.kicad.KiCad Flatpak",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = kicad::run_drc(board, timeout).map_err(ExecutionError::SolverFailed)?;

    let mut warnings = Vec::new();
    if run.unconnected_items > 0 {
        warnings.push(format!(
            "{} unconnected item(s) reported: the board is not fully routed",
            run.unconnected_items
        ));
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": KICAD_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "board_bytes": run.board_bytes,
            "exit_code": run.exit_code,
            "violations": run.violations,
            "by_type": run.by_type,
            "unconnected_items": run.unconnected_items,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_ifcopenshell(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "ifcopenshell", IFC_JOB_TYPE)?;
    let model = submitted_text(req, "model", "the IFC model to read")?;
    if !ifcopenshell::is_ifc(model) {
        return Err(ExecutionError::Invalid(
            "parameters.model is not an IFC file: it must open with `ISO-10303-21;` and close with \
             `END-ISO-10303-21;`"
                .to_string(),
        ));
    }
    if model.len() > MAX_IFC_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.model is {} bytes; the limit is {MAX_IFC_BYTES}",
            model.len()
        )));
    }

    require_installed(
        "ifcopenshell",
        ifcopenshell::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with ifcopenshell installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = ifcopenshell::run_model(model, timeout).map_err(ExecutionError::SolverFailed)?;

    let mut warnings = Vec::new();
    if run.triangles == 0 {
        warnings
            .push("the model has no geometry: it holds entities but no meshed product".to_string());
    }
    if run.products >= ifcopenshell::MAX_MESHED_PRODUCTS {
        warnings.push(format!(
            "the mesher stopped at {} products, so the volume and bounds cover those only",
            run.products
        ));
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": IFC_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "model_bytes": model.len(),
            "schema": run.schema,
            "entity_count": run.entity_count,
            "by_type": run.by_type,
            "products": run.products,
            "triangles": run.triangles,
            "volume_m3": run.volume_m3,
            "bounds_m": run.bounds_m,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_jsbsim(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "jsbsim", JSBSIM_JOB_TYPE)?;
    let aircraft = submitted_text(req, "aircraft", "the JSBSim aircraft configuration file")?;
    if !jsbsim::is_aircraft(aircraft) {
        return Err(ExecutionError::Invalid(
            "parameters.aircraft is not a JSBSim aircraft: it must be an `<fdm_config>` \
             configuration file"
                .to_string(),
        ));
    }
    jsbsim::aircraft_name(aircraft).ok_or_else(|| {
        ExecutionError::Invalid(
            "parameters.aircraft declares no usable `name` on its `<fdm_config>` element, and \
             JSBSim loads an aircraft by name"
                .to_string(),
        )
    })?;
    if aircraft.len() > MAX_AIRCRAFT_BYTES {
        return Err(ExecutionError::Invalid(format!(
            "parameters.aircraft is {} bytes; the limit is {MAX_AIRCRAFT_BYTES}",
            aircraft.len()
        )));
    }

    require_installed(
        "jsbsim",
        jsbsim::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with jsbsim installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = jsbsim::run_aircraft(aircraft, timeout).map_err(ExecutionError::SolverFailed)?;

    let mut warnings = Vec::new();
    if run.steps as f64 * run.delta_t_s + 1e-9 < jsbsim::JOB_SECONDS {
        warnings.push(format!(
            "the model reached {:.3} s, not the {} s the job asks for: it ran out of steps",
            run.simulated_seconds,
            jsbsim::JOB_SECONDS
        ));
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": JSBSIM_JOB_TYPE,
            "solver_version": run.solver_version,
            "engine_version": run.engine_version,
            "aircraft": run.aircraft,
            "aircraft_bytes": run.aircraft_bytes,
            "delta_t_s": run.delta_t_s,
            "simulated_seconds": run.simulated_seconds,
            "steps": run.steps,
            "initial_altitude_ft": run.initial_altitude_ft,
            "final_altitude_ft": run.final_altitude_ft,
            "velocities_fps": run.velocities_fps,
            "attitude_deg": run.attitude_deg,
            "mach": run.mach,
            "free_fall_drop_ft": run.free_fall_drop_ft,
            "free_fall_speed_fps": run.free_fall_speed_fps,
            "fall_error_percent": run.fall_error_percent,
            "speed_error_percent": run.speed_error_percent,
            "log": tail(&run.log, MAX_LOG_BYTES),
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_modflow(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "modflow", MODFLOW_JOB_TYPE)?;
    let files = submitted_files(
        req,
        "model",
        "the model files, as a JSON object of relative path to file text",
        MAX_MODEL_FILES,
        MAX_MODEL_BYTES,
    )?;
    if !modflow::is_model(&files) {
        return Err(ExecutionError::Invalid(
            "parameters.model has no mfsim.nam: `mf6` is run on the simulation name file, so a \
             model without one has nothing to run"
                .to_string(),
        ));
    }

    require_installed(
        "modflow",
        modflow::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with flopy installed and put `mf6` on PATH",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = modflow::run_model(&files, timeout).map_err(ExecutionError::SolverFailed)?;

    let mut warnings = Vec::new();
    if run.convergence_failures > 0 {
        warnings.push(format!(
            "the solver reported {} failure(s) to converge before it terminated normally: the \
             heads are the ones it ended with",
            run.convergence_failures
        ));
    }
    if run.head_cells > modflow::MAX_REPORTED_HEADS {
        warnings.push(format!(
            "the model has {} cells, so only their bounds are reported",
            run.head_cells
        ));
    } else if run.head_cells == 0 {
        warnings
            .push("the model wrote no heads: its output control package asks for none".to_string());
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": MODFLOW_JOB_TYPE,
            "engine_version": run.engine_version,
            "engine_executable": run.engine_executable,
            "model_files": run.model_files,
            "model_bytes": run.model_bytes,
            "normal_termination": run.normal_termination,
            "convergence_failures": run.convergence_failures,
            "head_cells": run.head_cells,
            "heads_m": run.heads_m,
            "min_head_m": run.min_head_m,
            "max_head_m": run.max_head_m,
            "output_files": run.output_files,
            "log": tail(&run.log, MAX_LOG_BYTES),
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_opendss(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "opendss", OPENDSS_JOB_TYPE)?;
    let circuit = submitted_text(req, "circuit", "the OpenDSS script to solve")?;
    if !opendss::is_circuit(circuit) {
        return Err(ExecutionError::Invalid(
            "parameters.circuit is not an OpenDSS circuit: the script must define one with `New \
             Circuit`, or it has nothing to solve"
                .to_string(),
        ));
    }

    require_installed(
        "opendss",
        opendss::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with opendssdirect installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = opendss::run_circuit(circuit, timeout).map_err(ExecutionError::SolverFailed)?;

    let mut warnings = Vec::new();
    if run
        .nodes
        .iter()
        .any(|node| node.vm_pu < 0.9 || node.vm_pu > 1.1)
    {
        warnings.push(
            "a node solved outside 0.9–1.1 pu: the voltages are the solver's, not a compliance check"
                .to_string(),
        );
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": OPENDSS_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "circuit_bytes": run.circuit_bytes,
            "converged": run.converged,
            "iterations": run.iterations,
            "buses": run.buses,
            "nodes": run.nodes,
            "losses_kw": run.losses_kw,
            "losses_kvar": run.losses_kvar,
            "total_power_kw": run.total_power_kw,
            "total_power_kvar": run.total_power_kvar,
            "log": tail(&run.log, MAX_LOG_BYTES),
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

fn execute_occt(req: &EngineJobRequest) -> Result<EngineJobResult, ExecutionError> {
    expect_job_type(req, "occt", OCCT_JOB_TYPE)?;
    let step = submitted_text_with_limit(
        req,
        "step",
        "the STEP exchange file to read",
        MAX_STEP_BYTES,
    )?;
    if !occt::is_step(step) {
        return Err(ExecutionError::Invalid(
            "parameters.step is not a STEP exchange file: it must start with `ISO-10303-21;` and \
             end with `END-ISO-10303-21;`"
                .to_string(),
        ));
    }

    require_installed(
        "occt",
        occt::available().map(|(python, _)| python),
        "set ATLAS_PYTHON to an interpreter with pythonocc-core installed",
    )?;
    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = occt::run_step_model(step, timeout).map_err(ExecutionError::SolverFailed)?;

    let mut warnings = Vec::new();
    if run.solids > 1 {
        warnings.push(format!(
            "the file holds {} solids: their properties are summed rather than reported per body",
            run.solids
        ));
    }

    Ok(EngineJobResult {
        job_id: req.job_id.clone(),
        engine_id: req.engine_id.clone(),
        success: true,
        elapsed_ms: run.elapsed_ms,
        output: json!({
            "job_type": OCCT_JOB_TYPE,
            "solver_version": run.solver_version,
            "executable": run.executable,
            "file_bytes": run.file_bytes,
            "roots": run.roots,
            "solids": run.solids,
            "valid_solid": run.valid_solid,
            "volume_mm3": run.volume_mm3,
            "area_mm2": run.area_mm2,
            "centroid_mm": run.centroid_mm,
            "bounds_mm": run.bounds_mm,
        }),
        error_message: None,
        warnings,
        provenance_hash: run.provenance_hash,
    })
}

/// Warnings a library engine's own stdout raised: truncated, or silent when nothing came back.
fn log_warnings(log: &str) -> Vec<String> {
    if log.len() > MAX_LOG_BYTES {
        return vec![format!(
            "the solver log was {} bytes; only the last {MAX_LOG_BYTES} are returned",
            log.len()
        )];
    }
    Vec::new()
}

/// Refuse text that is not an `.inp` model carrying the sections `sections`.
fn require_inp_section(text: &str, engine: &str, sections: &[&str]) -> Result<(), ExecutionError> {
    let found = sections.iter().all(|section| {
        text.lines()
            .any(|line| line.trim().eq_ignore_ascii_case(section))
    });
    if found {
        return Ok(());
    }
    Err(ExecutionError::Invalid(format!(
        "parameters.network is not an {engine} `.inp` model: it needs the {} section{}",
        sections.join(" and "),
        if sections.len() == 1 { "" } else { "s" }
    )))
}

/// Last `limit` bytes of `text`, cut on a character boundary and marked when shortened.
fn tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…[truncated] {}", &text[start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_engineering::engine::EngineId;

    fn request(engine_id: &str, job_type: Option<&str>, parameters: Value) -> EngineJobRequest {
        EngineJobRequest {
            job_id: "job-test".to_string(),
            engine_id: EngineId::new(engine_id),
            job_type: job_type.map(str::to_string),
            model_revision: 1,
            parameters,
            timeout_seconds: 60,
        }
    }

    /// A script is run by the interpreter as written, and the digest is stable across runs even
    /// though OpenVSP writes a per-run geometry id into its results.
    #[test]
    fn an_openvsp_script_runs_and_hashes_the_same_twice() -> Result<(), String> {
        if openvsp::discover_executable().is_none() {
            eprintln!("SKIP: vspscript is not installed in this environment");
            return Ok(());
        }
        let script = r#"void main()
{
    string eid = AddGeom( "ELLIPSOID", "" );
    SetParmVal( eid, "X_Len", "BBox", 2.0 );
    SetParmVal( eid, "Y_Len", "BBox", 2.0 );
    SetParmVal( eid, "Z_Len", "BBox", 2.0 );
    Update();
    ComputeCompGeom( SET_ALL, false, 0 );
    string comp = FindLatestResultsID( "Comp_Geom" );
    WriteResultsCSVFile( comp, "comp.csv" );
}
"#;
        let result = execute(&request(
            "openvsp",
            Some(OPENVSP_JOB_TYPE),
            json!({ "script": script }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["exit_code"], 0);
        assert_eq!(result.output["script_bytes"], script.len());
        assert!(
            result.warnings.is_empty(),
            "a script that wrote a file needs no warning: {:?}",
            result.warnings
        );
        let artifacts = result.output["artifacts"]
            .as_array()
            .ok_or("artifacts")?
            .clone();
        assert_eq!(artifacts.len(), 1, "artifacts: {artifacts:?}");
        assert_eq!(artifacts[0]["name"], "comp.csv");
        assert!(artifacts[0]["bytes"].as_u64().unwrap_or(0) > 0);

        let again = execute(&request(
            "openvsp",
            Some(OPENVSP_JOB_TYPE),
            json!({ "script": script }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_script_that_is_not_one_is_refused_before_the_interpreter_runs() -> Result<(), String> {
        match execute(&request("openvsp", Some(OPENVSP_JOB_TYPE), json!({}))) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.script"), "{message}");
            }
            other => return Err(format!("expected a missing script refusal, got {other:?}")),
        }
        match execute(&request(
            "openvsp",
            Some(OPENVSP_JOB_TYPE),
            json!({ "script": "CreateGeom()" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("void main"), "{message}");
            }
            other => return Err(format!("expected a non-script refusal, got {other:?}")),
        }
        Ok(())
    }

    #[test]
    fn an_openvsp_script_the_interpreter_rejects_is_a_solver_failure() -> Result<(), String> {
        if openvsp::discover_executable().is_none() {
            eprintln!("SKIP: vspscript is not installed in this environment");
            return Ok(());
        }
        match execute(&request(
            "openvsp",
            Some(OPENVSP_JOB_TYPE),
            json!({ "script": "void main() { NoSuchFunction(); }" }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("NoSuchFunction"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }

    #[test]
    fn a_missing_binary_is_unavailable_while_a_started_solver_is_a_failure() -> Result<(), String> {
        // No binary: the engine is unavailable and nothing was started.
        match require_installed("ngspice", None, "put ngspice on PATH or set ATLAS_NGSPICE") {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains("not installed"), "{message}");
                assert!(message.contains("no solver was run"), "{message}");
                assert!(message.contains("ATLAS_NGSPICE"), "{message}");
            }
            other => return Err(format!("expected an unavailable engine, got {other:?}")),
        }
        // The binary is there, so the job proceeds and any later error is the solver's failure.
        let found = PathBuf::from("/usr/bin/true");
        assert_eq!(require_installed("ngspice", Some(found), "hint"), Ok(()));
        Ok(())
    }

    #[test]
    fn every_adapter_states_one_job_type_and_the_parameters_it_needs() -> Result<(), String> {
        for engine_id in [
            "ngspice",
            "calculix",
            "gmsh",
            "su2",
            "energyplus",
            "openvsp",
            "pandapower",
            "epanet",
            "swmm",
            "rdkit",
            "openfoam",
            "mujoco",
            "cantera",
            "kicad",
            "ifcopenshell",
            "opendss",
            "modflow",
            "jsbsim",
        ] {
            let contract = contract(engine_id)
                .ok_or_else(|| format!("{engine_id} has an adapter but states no contract"))?;
            assert_eq!(
                supported_job_types(engine_id),
                [contract.job_type],
                "{engine_id}: the contract and the supported list must name the same job type"
            );
            assert!(
                !contract.parameters.is_empty(),
                "{engine_id}: a job that takes no input cannot be submitted"
            );
            for parameter in contract.parameters {
                assert!(
                    !parameter.name.is_empty() && !parameter.label.is_empty(),
                    "{engine_id}: a parameter must name and describe itself"
                );
            }
        }
        // The two decks and the script are single-file jobs; SU2 names a second file, and
        // EnergyPlus's weather file is optional because a design-day case does not read one.
        assert_eq!(contract("ngspice").map(|c| c.parameters.len()), Some(1));
        assert_eq!(contract("calculix").map(|c| c.parameters.len()), Some(1));
        assert_eq!(contract("gmsh").map(|c| c.parameters.len()), Some(1));
        assert_eq!(contract("su2").map(|c| c.parameters.len()), Some(2));
        let energyplus = contract("energyplus").ok_or("energyplus states no contract")?;
        assert_eq!(energyplus.parameters.len(), 2);
        assert!(
            energyplus
                .parameters
                .iter()
                .all(|parameter| parameter.name != "epw" || !parameter.required),
            "a design-day case runs without a weather file, so `epw` must be optional"
        );
        assert!(
            energyplus
                .parameters
                .iter()
                .any(|parameter| parameter.name == "epjson" && parameter.required),
            "the case itself is required"
        );
        assert_eq!(
            contract("openvsp").map(|c| c.parameters.len()),
            Some(1),
            "a script is a single file"
        );
        assert!(
            contract("openvsp").is_some_and(|c| c.parameters[0].required),
            "the script is required"
        );
        assert_eq!(
            contract("occt").map(|c| c.parameters.len()),
            Some(1),
            "an exchange file is a single file"
        );
        assert!(
            contract("occt")
                .is_some_and(|c| c.parameters[0].name == "step" && c.parameters[0].required),
            "the STEP file is required"
        );
        // OpenSees' only entry point is an API call, so it has no job adapter to advertise.
        assert!(contract("opensees").is_none());
        assert!(
            supported_job_types("opensees").is_empty(),
            "an engine without a job adapter must not advertise a job type"
        );
        Ok(())
    }

    #[test]
    fn an_engine_without_a_job_adapter_refuses() -> Result<(), String> {
        match execute(&request("opensees", Some("steady_state"), json!({}))) {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains("no execution adapter"), "{message}");
                assert!(message.contains("opensees"), "{message}");
            }
            other => return Err(format!("expected an explicit refusal, got {other:?}")),
        }
        // OCCT now has an adapter for exchange files; another job type must name what it does
        // support rather than running something else.
        match execute(&request("occt", Some("boolean_volume"), json!({}))) {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains(OCCT_JOB_TYPE), "{message}");
            }
            other => return Err(format!("expected an unsupported job type, got {other:?}")),
        }
        // CalculiX now has an adapter, but only for whole input decks; another job type must
        // still name what it does support rather than running something else.
        match execute(&request("calculix", Some("static_fea"), json!({}))) {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains(CALCULIX_JOB_TYPE), "{message}");
                Ok(())
            }
            other => Err(format!("expected an unsupported job type, got {other:?}")),
        }
    }

    #[test]
    fn a_calculix_deck_that_is_not_one_is_refused_before_the_solver_runs() -> Result<(), String> {
        match execute(&request(
            "calculix",
            Some(CALCULIX_JOB_TYPE),
            json!({ "input_deck": "just some words" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("keyword card"), "{message}");
            }
            other => return Err(format!("expected an invalid request, got {other:?}")),
        }
        match execute(&request("calculix", Some(CALCULIX_JOB_TYPE), json!({}))) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.input_deck"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a missing deck refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_cube_deck_runs_on_ccx_and_hashes_the_same_twice() -> Result<(), String> {
        if calculix::discover_executable().is_none() {
            eprintln!("SKIP: ccx is not installed in this environment");
            return Ok(());
        }
        // A single C3D8 element pulled along x: CalculiX prints the tip displacement it solved.
        let deck = "*HEADING\nAtlasCAD cube job\n*NODE, NSET=NALL\n\
                    1,0,0,0\n2,10,0,0\n3,10,10,0\n4,0,10,0\n\
                    5,0,0,10\n6,10,0,10\n7,10,10,10\n8,0,10,10\n\
                    *ELEMENT, TYPE=C3D8, ELSET=EALL\n1,1,2,3,4,5,6,7,8\n\
                    *NSET, NSET=FIXED\n1,2,3,4\n*NSET, NSET=TIP\n5,6,7,8\n\
                    *BOUNDARY\nFIXED,1,3,0.0\n\
                    *MATERIAL, NAME=STEEL\n*ELASTIC\n210000.,0.3\n\
                    *SOLID SECTION, ELSET=EALL, MATERIAL=STEEL\n1.0\n\
                    *STEP\n*STATIC\n*CLOAD\nTIP,1,25.0\n\
                    *NODE PRINT, NSET=NALL\nU\n*END STEP\n";
        let result = execute(&request(
            "calculix",
            Some(CALCULIX_JOB_TYPE),
            json!({ "input_deck": deck }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["exit_code"].as_u64(), Some(0));
        assert_eq!(
            result.output["deck_bytes"].as_u64(),
            Some(deck.len() as u64)
        );
        let names: Vec<&str> = result.output["artifacts"]
            .as_array()
            .map(|artifacts| {
                artifacts
                    .iter()
                    .filter_map(|artifact| artifact["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(names.contains(&"job.dat"), "artifacts: {names:?}");
        assert!(names.contains(&"job.frd"), "artifacts: {names:?}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));

        let again = execute(&request(
            "calculix",
            Some(CALCULIX_JOB_TYPE),
            json!({ "input_deck": deck }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_rejected_calculix_deck_reports_the_solver_exit_and_error() -> Result<(), String> {
        if calculix::discover_executable().is_none() {
            eprintln!("SKIP: ccx is not installed in this environment");
            return Ok(());
        }
        // Element 1 references nodes that were never defined, which ccx reports and exits on.
        let deck = "*HEADING\nbroken\n*NODE, NSET=NALL\n1,0,0,0\n\
                    *ELEMENT, TYPE=C3D8, ELSET=EALL\n1,1,2,3,4,5,6,7,8\n\
                    *STEP\n*STATIC\n*END STEP\n";
        match execute(&request(
            "calculix",
            Some(CALCULIX_JOB_TYPE),
            json!({ "input_deck": deck }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("ccx rejected"), "{message}");
                assert!(message.contains("*ERROR"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }

    #[test]
    fn a_text_that_is_not_a_gmsh_script_is_refused_before_the_mesher_runs() -> Result<(), String> {
        match execute(&request(
            "gmsh",
            Some(GMSH_JOB_TYPE),
            json!({ "geo": "this is prose, not a script" }),
        )) {
            Err(ExecutionError::Invalid(message)) => assert!(message.contains("`;`"), "{message}"),
            other => return Err(format!("expected an invalid request, got {other:?}")),
        }
        match execute(&request("gmsh", Some(GMSH_JOB_TYPE), json!({}))) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.geo"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a missing script refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_cube_script_meshes_on_gmsh_and_hashes_the_same_twice() -> Result<(), String> {
        if gmsh::discover_executable().is_none() {
            eprintln!("SKIP: gmsh is not installed in this environment");
            return Ok(());
        }
        let geo = "SetFactory(\"OpenCASCADE\");\nBox(1) = {0, 0, 0, 10, 10, 10};\n\
                   Mesh.CharacteristicLengthMax = 4;\nMesh 3;\n";
        let result = execute(&request("gmsh", Some(GMSH_JOB_TYPE), json!({ "geo": geo })))
            .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["exit_code"].as_u64(), Some(0));
        assert_eq!(result.output["geo_bytes"].as_u64(), Some(geo.len() as u64));
        assert!(result.output["nodes"].as_u64().unwrap_or(0) > 0);
        assert!(result.output["tetrahedra"].as_u64().unwrap_or(0) > 0);
        assert!(result.output["mesh_bytes"].as_u64().unwrap_or(0) > 0);
        assert_eq!(
            result.output["artifacts"][0]["name"].as_str(),
            Some("job.msh")
        );
        assert!(result.provenance_hash.starts_with("fnv1a64-"));

        let again = execute(&request("gmsh", Some(GMSH_JOB_TYPE), json!({ "geo": geo })))
            .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_rejected_gmsh_script_reports_the_mesher_exit_and_error() -> Result<(), String> {
        if gmsh::discover_executable().is_none() {
            eprintln!("SKIP: gmsh is not installed in this environment");
            return Ok(());
        }
        // A surface over a curve loop that was never defined: Gmsh reports it and exits 1.
        let geo = "Point(1) = {0, 0, 0, 1};\nSurface(1) = {1};\n";
        match execute(&request("gmsh", Some(GMSH_JOB_TYPE), json!({ "geo": geo }))) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("gmsh rejected"), "{message}");
                assert!(message.contains("Unknown curve loop"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }

    /// The smallest SU2 case: a unit square split into four triangles, ten iterations.
    const SU2_MESH: &str = "NDIME= 2\n\
        NPOIN= 6\n\
        0.0 0.0 0\n1.0 0.0 1\n1.0 1.0 2\n0.0 1.0 3\n0.5 0.5 4\n0.5 0.0 5\n\
        NELEM= 4\n\
        5 0 5 1 0\n5 5 2 1 1\n5 2 3 4 2\n5 0 4 3 3\n\
        NMARK= 4\n\
        MARKER_TAG= inlet\nMARKER_ELEM= 1\n3 0 3\n\
        MARKER_TAG= outlet\nMARKER_ELEM= 1\n3 1 2\n\
        MARKER_TAG= wall\nMARKER_ELEM= 2\n3 0 1\n3 2 3\n\
        MARKER_TAG= far\nMARKER_ELEM= 1\n3 4 2\n";

    fn su2_config() -> &'static str {
        "SOLVER= EULER\n\
         MATH_PROBLEM= DIRECT\n\
         KIND_TURB_MODEL= NONE\n\
         RESTART_SOL= NO\n\
         REF_DIMENSIONALIZATION= DIMENSIONAL\n\
         GAMMA_VALUE= 1.4\n\
         GAS_CONSTANT= 287.058\n\
         MACH_NUMBER= 0.5\n\
         AOA= 0.0\n\
         SIDESLIP_ANGLE= 0.0\n\
         FREESTREAM_PRESSURE= 101325.0\n\
         FREESTREAM_TEMPERATURE= 288.15\n\
         FREESTREAM_TEMPERATURE_VE= 288.15\n\
         MARKER_EULER= ( wall )\n\
         MARKER_FAR= ( far, inlet, outlet )\n\
         MARKER_MONITORING= ( wall )\n\
         CONV_NUM_METHOD_FLOW= ROE\n\
         CFL_NUMBER= 5.0\n\
         ITER= 5\n\
         MESH_FILENAME= mesh.su2\n\
         MESH_FORMAT= SU2\n\
         CONV_FILENAME= history\n\
         OUTPUT_FILES= (RESTART_ASCII, SURFACE_CSV)\n"
    }

    #[test]
    fn a_su2_request_without_a_configuration_or_mesh_is_refused() -> Result<(), String> {
        // No configuration at all.
        match execute(&request("su2", Some(SU2_JOB_TYPE), json!({}))) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.config"), "{message}");
            }
            other => return Err(format!("expected a missing config refusal, got {other:?}")),
        }
        // A configuration with no mesh to solve on.
        match execute(&request(
            "su2",
            Some(SU2_JOB_TYPE),
            json!({ "config": su2_config() }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.mesh"), "{message}");
            }
            other => return Err(format!("expected a missing mesh refusal, got {other:?}")),
        }
        // A configuration that never names its mesh.
        match execute(&request(
            "su2",
            Some(SU2_JOB_TYPE),
            json!({ "config": "SOLVER= EULER\n", "mesh": SU2_MESH }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("MESH_FILENAME"), "{message}");
                Ok(())
            }
            other => Err(format!(
                "expected a missing MESH_FILENAME refusal, got {other:?}"
            )),
        }
    }

    #[test]
    fn a_su2_mesh_name_may_not_leave_the_job_directory() -> Result<(), String> {
        let config =
            su2_config().replace("MESH_FILENAME= mesh.su2", "MESH_FILENAME= ../escape.su2");
        match execute(&request(
            "su2",
            Some(SU2_JOB_TYPE),
            json!({ "config": config, "mesh": SU2_MESH }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("bare file name"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a path refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_su2_configuration_runs_and_hashes_the_same_twice() -> Result<(), String> {
        if su2::discover_executable().is_none() {
            eprintln!("SKIP: SU2_CFD is not installed in this environment");
            return Ok(());
        }
        let parameters = json!({ "config": su2_config(), "mesh": SU2_MESH });
        let result = execute(&request("su2", Some(SU2_JOB_TYPE), parameters.clone()))
            .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["exit_code"].as_u64(), Some(0));
        assert_eq!(result.output["mesh_filename"], "mesh.su2");
        assert!(
            result.output["history_rows"].as_u64().unwrap_or(0) >= 5,
            "history rows: {}",
            result.output["history_rows"]
        );
        let names: Vec<&str> = result.output["artifacts"]
            .as_array()
            .map(|artifacts| {
                artifacts
                    .iter()
                    .filter_map(|artifact| artifact["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(names.contains(&"history.csv"), "artifacts: {names:?}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));

        let again = execute(&request("su2", Some(SU2_JOB_TYPE), parameters))
            .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_su2_configuration_the_solver_rejects_reports_its_exit_code() -> Result<(), String> {
        if su2::discover_executable().is_none() {
            eprintln!("SKIP: SU2_CFD is not installed in this environment");
            return Ok(());
        }
        // Euler solvers only accept slip walls, which SU2 refuses before the first iteration.
        let config = su2_config().replace("MARKER_EULER= ( wall )", "MARKER_HEATFLUX= ( wall )");
        match execute(&request(
            "su2",
            Some(SU2_JOB_TYPE),
            json!({ "config": config, "mesh": SU2_MESH }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("SU2_CFD rejected"), "{message}");
                assert!(message.contains("slip walls"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }

    #[test]
    fn an_energyplus_case_that_is_not_one_is_refused_before_the_simulator_runs()
    -> Result<(), String> {
        match execute(&request("energyplus", Some(ENERGYPLUS_JOB_TYPE), json!({}))) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.epjson"), "{message}");
            }
            other => return Err(format!("expected a missing case refusal, got {other:?}")),
        }
        match execute(&request(
            "energyplus",
            Some(ENERGYPLUS_JOB_TYPE),
            json!({ "epjson": "Version,26.2;" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("JSON object"), "{message}");
            }
            other => return Err(format!("expected a non-JSON refusal, got {other:?}")),
        }
        // A weather file that is not an EPW is refused by its header before anything runs.
        let case = energyplus::design_day_case();
        match execute(&request(
            "energyplus",
            Some(ENERGYPLUS_JOB_TYPE),
            json!({ "epjson": case, "epw": "not a weather file" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("LOCATION"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a weather-file refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_design_day_case_runs_on_energyplus_and_hashes_the_same_twice() -> Result<(), String> {
        if energyplus::discover_executable().is_none() {
            eprintln!("SKIP: energyplus is not installed in this environment");
            return Ok(());
        }
        let case = energyplus::design_day_case();
        let parameters = json!({ "epjson": case });
        let result = execute(&request(
            "energyplus",
            Some(ENERGYPLUS_JOB_TYPE),
            parameters.clone(),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["exit_code"].as_u64(), Some(0));
        assert_eq!(result.output["weather_bytes"].as_u64(), Some(0));
        assert_eq!(result.output["solver_severe_error_count"].as_u64(), Some(0));
        assert!(
            result.output["report_rows"].as_u64().unwrap_or(0) > 0,
            "the case asks for an hourly report: {}",
            result.output
        );
        let names: Vec<&str> = result.output["artifacts"]
            .as_array()
            .map(|artifacts| {
                artifacts
                    .iter()
                    .filter_map(|artifact| artifact["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(names.contains(&"eplusout.csv"), "artifacts: {names:?}");
        assert!(names.contains(&"eplusout.end"), "artifacts: {names:?}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));

        let again = execute(&request(
            "energyplus",
            Some(ENERGYPLUS_JOB_TYPE),
            parameters,
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_case_energyplus_rejects_is_reported_as_a_solver_failure() -> Result<(), String> {
        if energyplus::discover_executable().is_none() {
            eprintln!("SKIP: energyplus is not installed in this environment");
            return Ok(());
        }
        let case = r#"{"Version": {"Version 1": {"version_identifier": "26.2"}},
            "Bogus:Object": {"Only": {"field": 1}}}"#;
        match execute(&request(
            "energyplus",
            Some(ENERGYPLUS_JOB_TYPE),
            json!({ "epjson": case }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("did not finish the case"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }

    #[test]
    fn a_library_job_that_is_not_the_format_is_refused_before_an_interpreter_runs()
    -> Result<(), String> {
        // A pandapower job takes a JSON object of buses, grids, lines and loads.
        match execute(&request(
            "pandapower",
            Some(PANDAPOWER_JOB_TYPE),
            json!({ "network": "not json" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("not JSON"), "{message}")
            }
            other => return Err(format!("expected an invalid network, got {other:?}")),
        }
        match execute(&request(
            "pandapower",
            Some(PANDAPOWER_JOB_TYPE),
            json!({ "network": "{\"lines\": []}" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("no buses"), "{message}")
            }
            other => return Err(format!("expected a busless network refusal, got {other:?}")),
        }
        // An EPANET or SWMM job takes that engine's own `.inp` model.
        for (engine_id, job_type) in [("epanet", EPANET_JOB_TYPE), ("swmm", SWMM_JOB_TYPE)] {
            match execute(&request(
                engine_id,
                Some(job_type),
                json!({ "network": "prose, not a model" }),
            )) {
                Err(ExecutionError::Invalid(message)) => {
                    assert!(message.contains("`.inp` model"), "{engine_id}: {message}");
                }
                other => {
                    return Err(format!(
                        "{engine_id}: expected an invalid model, got {other:?}"
                    ));
                }
            }
        }
        // A molecule is one SMILES string, not a file of them.
        match execute(&request(
            "rdkit",
            Some(RDKIT_JOB_TYPE),
            json!({ "smiles": "CCO\nc1ccccc1" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("single SMILES"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a multi-line refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_submitted_pandapower_network_solves_and_hashes_the_same_twice() -> Result<(), String> {
        if pandapower::available().is_none() {
            eprintln!("SKIP: pandapower is not importable in this environment");
            return Ok(());
        }
        let parameters = json!({ "network": pandapower::example_network() });
        let result = execute(&request(
            "pandapower",
            Some(PANDAPOWER_JOB_TYPE),
            parameters.clone(),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["converged"], true);
        assert_eq!(result.output["job_type"], PANDAPOWER_JOB_TYPE);
        assert_eq!(
            result.output["buses"].as_array().map(Vec::len),
            Some(2),
            "{}",
            result.output
        );
        assert_eq!(result.output["buses"][0]["name"], "slack");
        // 10 V... no: 1 pu slack, 0.8799 pu at the loaded bus, the same root the benchmark checks.
        let vm = result.output["buses"][1]["vm_pu"]
            .as_f64()
            .unwrap_or_default();
        assert!((vm - 0.879_866_886_908).abs() < 1e-6, "{vm}");
        assert!(result.output["total_load_mw"].as_f64().unwrap_or(0.0) > 0.0);
        assert!(result.output["log"].as_str().is_some());
        assert!(result.provenance_hash.starts_with("fnv1a64-"));

        let again = execute(&request(
            "pandapower",
            Some(PANDAPOWER_JOB_TYPE),
            parameters,
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_submitted_epanet_network_runs_through_the_engine() -> Result<(), String> {
        if epanet::available().is_none() {
            eprintln!("SKIP: wntr is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "epanet",
            Some(EPANET_JOB_TYPE),
            json!({ "network": epanet::example_network() }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["job_type"], EPANET_JOB_TYPE);
        assert_eq!(result.output["junctions"].as_array().map(Vec::len), Some(1));
        assert_eq!(result.output["junctions"][0]["name"], "J1");
        // 100 m reservoir head less the 2.894 m Hazen-Williams loss the benchmark derives.
        let head = result.output["junctions"][0]["head_m"]
            .as_f64()
            .unwrap_or_default();
        assert!((head - 97.106_2).abs() < 1e-2, "{head}");
        assert_eq!(result.output["links"][0]["name"], "P1");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_submitted_swmm_model_routes_through_the_engine() -> Result<(), String> {
        if swmm::available().is_none() {
            eprintln!("SKIP: pyswmm is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "swmm",
            Some(SWMM_JOB_TYPE),
            json!({ "network": swmm::example_network() }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["job_type"], SWMM_JOB_TYPE);
        assert!(result.output["steps"].as_u64().unwrap_or(0) > 300);
        assert_eq!(result.output["nodes"].as_array().map(Vec::len), Some(2));
        assert_eq!(result.output["links"].as_array().map(Vec::len), Some(1));
        let flow = result.output["links"][0]["flow_m3_s"]
            .as_f64()
            .unwrap_or_default();
        assert!((flow - 0.1).abs() < 1e-6, "{flow}");
        // SWMM reports its own version, decoded from the toolkit's packed integer.
        let version = result.output["engine_version"].as_str().unwrap_or_default();
        assert!(version.starts_with("5."), "{version}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_submitted_molecule_returns_its_descriptors() -> Result<(), String> {
        if rdkit::available().is_none() {
            eprintln!("SKIP: rdkit is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "rdkit",
            Some(RDKIT_JOB_TYPE),
            json!({ "smiles": "CCO" }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["job_type"], RDKIT_JOB_TYPE);
        assert_eq!(result.output["smiles"], "CCO");
        assert_eq!(result.output["formula"], "C2H6O");
        assert_eq!(result.output["heavy_atoms"], 3);
        assert_eq!(result.output["rings"], 0);
        // Ethanol's monoisotopic mass is 46.041865 Da from 2 × 12 + 6 × 1.007825 + 15.994915.
        let mass = result.output["exact_mass"].as_f64().unwrap_or_default();
        assert!((mass - 46.041_864_7).abs() < 1e-5, "{mass}");
        Ok(())
    }

    #[test]
    fn a_molecule_the_toolkit_cannot_parse_is_a_solver_failure() -> Result<(), String> {
        if rdkit::available().is_none() {
            eprintln!("SKIP: rdkit is not importable in this environment");
            return Ok(());
        }
        match execute(&request(
            "rdkit",
            Some(RDKIT_JOB_TYPE),
            json!({ "smiles": "this is not a molecule" }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(
                    message.contains("could not parse")
                        || message.contains("not a molecule")
                        || message.contains("RDKit"),
                    "{message}"
                );
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }

    /// The benchmark's Couette case, run to 2 s: the same dictionaries, a shorter job.
    fn short_openfoam_case() -> Value {
        let files: serde_json::Map<String, Value> = openfoam::example_case()
            .into_iter()
            .map(|(path, text)| {
                let text = if path == "system/controlDict" {
                    text.replace("endTime         20;", "endTime         2;")
                        .replace("writeInterval   1000;", "writeInterval   200;")
                } else {
                    text
                };
                (path, Value::String(text))
            })
            .collect();
        Value::Object(files)
    }

    #[test]
    fn a_case_or_model_or_mixture_that_is_not_one_is_refused_before_a_solver_runs()
    -> Result<(), String> {
        // A case is a JSON object of case-relative paths, and it must carry its controlDict.
        match execute(&request(
            "openfoam",
            Some(OPENFOAM_JOB_TYPE),
            json!({ "case": "system/controlDict" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("not JSON"), "{message}")
            }
            other => return Err(format!("expected an invalid case, got {other:?}")),
        }
        match execute(&request(
            "openfoam",
            Some(OPENFOAM_JOB_TYPE),
            json!({ "case": "[\"system/controlDict\"]" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("JSON object"), "{message}");
            }
            other => return Err(format!("expected a non-object case, got {other:?}")),
        }
        match execute(&request(
            "openfoam",
            Some(OPENFOAM_JOB_TYPE),
            json!({ "case": "{\"0/U\": \"internalField uniform (0 0 0);\"}" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("controlDict"), "{message}");
            }
            other => return Err(format!("expected a controlDict refusal, got {other:?}")),
        }
        // A case path may not leave the job directory.
        let mut escaped: serde_json::Map<String, Value> = serde_json::Map::new();
        escaped.insert(
            "system/controlDict".to_string(),
            Value::String("application icoFoam;".to_string()),
        );
        escaped.insert("../escape".to_string(), Value::String("".to_string()));
        match execute(&request(
            "openfoam",
            Some(OPENFOAM_JOB_TYPE),
            json!({ "case": Value::Object(escaped).to_string() }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("not a relative path"), "{message}");
            }
            other => return Err(format!("expected a path refusal, got {other:?}")),
        }
        // A model is MJCF, and a mixture names a mechanism and a composition.
        match execute(&request(
            "mujoco",
            Some(MUJOCO_JOB_TYPE),
            json!({ "model": "<robot/>" }),
        )) {
            Err(ExecutionError::Invalid(message)) => assert!(message.contains("MJCF"), "{message}"),
            other => return Err(format!("expected a non-MJCF refusal, got {other:?}")),
        }
        match execute(&request(
            "cantera",
            Some(CANTERA_JOB_TYPE),
            json!({ "mixture": "{\"mechanism\": \"../../etc/passwd\", \"composition\": \"CH4:1\", \"temperature_k\": 300}" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("mechanism file name"), "{message}");
            }
            other => return Err(format!("expected a mechanism refusal, got {other:?}")),
        }
        match execute(&request(
            "cantera",
            Some(CANTERA_JOB_TYPE),
            json!({ "mixture": "{\"mechanism\": \"gri30.yaml\", \"temperature_k\": 300}" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("composition"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a composition refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_submitted_openfoam_case_meshes_and_solves() -> Result<(), String> {
        if openfoam::available().is_none() {
            eprintln!("SKIP: OpenFOAM is not installed in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "openfoam",
            Some(OPENFOAM_JOB_TYPE),
            json!({ "case": short_openfoam_case().to_string() }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["job_type"], OPENFOAM_JOB_TYPE);
        assert_eq!(result.output["application"], "icoFoam");
        assert_eq!(result.output["cells"].as_u64(), Some(1600));
        let tools = result.output["tool_runs"].as_array().ok_or("tool_runs")?;
        assert_eq!(tools.len(), 2, "blockMesh then icoFoam: {tools:?}");
        assert!(
            tools
                .iter()
                .all(|tool| tool["exit_code"].as_i64() == Some(0)),
            "both tools must finish cleanly: {tools:?}"
        );
        let names: Vec<&str> = result.output["files"]
            .as_array()
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| file["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(names.contains(&"2/U"), "written: {names:?}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_submitted_mjcf_model_steps_for_one_second() -> Result<(), String> {
        if mujoco::available().is_none() {
            eprintln!("SKIP: mujoco is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "mujoco",
            Some(MUJOCO_JOB_TYPE),
            json!({ "model": mujoco::example_model() }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(result.output["job_type"], MUJOCO_JOB_TYPE);
        assert_eq!(result.output["nq"].as_u64(), Some(7));
        let qpos = result.output["qpos"].as_array().ok_or("qpos")?;
        let height = qpos.get(2).and_then(Value::as_f64).ok_or("height")?;
        assert!((height - 5.095).abs() < 0.05, "{height}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_submitted_mixture_equilibrates() -> Result<(), String> {
        if cantera::available().is_none() {
            eprintln!("SKIP: cantera is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "cantera",
            Some(CANTERA_JOB_TYPE),
            json!({ "mixture": cantera::example_mixture() }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(result.output["job_type"], CANTERA_JOB_TYPE);
        let temperature = result.output["final_temperature_k"]
            .as_f64()
            .ok_or("temperature")?;
        assert!((2000.0..2600.0).contains(&temperature), "{temperature}");
        let species: Vec<&str> = result.output["mole_fractions"]
            .as_array()
            .map(|species| {
                species
                    .iter()
                    .filter_map(|species| species["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(species.contains(&"CO2"), "products: {species:?}");
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_board_or_ifc_file_that_is_not_one_is_refused_before_a_solver_runs() -> Result<(), String> {
        match execute(&request(
            "kicad",
            Some(KICAD_JOB_TYPE),
            json!({ "board": "(kicad_sch (version 20241229))" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("kicad_pcb"), "{message}");
            }
            other => return Err(format!("expected a non-board refusal, got {other:?}")),
        }
        match execute(&request(
            "kicad",
            Some(KICAD_JOB_TYPE),
            json!({ "board": "(kicad_pcb (version 20241229)" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("kicad_pcb"), "{message}");
            }
            other => return Err(format!("expected a truncated board refusal, got {other:?}")),
        }
        match execute(&request(
            "ifcopenshell",
            Some(IFC_JOB_TYPE),
            json!({ "model": "<?xml version=\"1.0\"?><ifc/>" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("ISO-10303-21"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a non-IFC refusal, got {other:?}")),
        }
    }

    #[test]
    fn a_submitted_circuit_solves_and_a_script_without_one_is_refused() -> Result<(), String> {
        match execute(&request(
            "opendss",
            Some(OPENDSS_JOB_TYPE),
            json!({ "circuit": "New Linecode.x nphases=3 r1=0.1 x1=0.1" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("New Circuit"), "{message}");
            }
            other => return Err(format!("expected a circuit refusal, got {other:?}")),
        }
        if opendss::available().is_none() {
            eprintln!("SKIP: opendssdirect is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "opendss",
            Some(OPENDSS_JOB_TYPE),
            json!({ "circuit": opendss::example_circuit() }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(result.output["job_type"], OPENDSS_JOB_TYPE);
        assert_eq!(result.output["converged"], true);
        assert_eq!(result.output["buses"].as_array().map(Vec::len), Some(2));
        let load = result.output["nodes"]
            .as_array()
            .ok_or("nodes")?
            .iter()
            .filter(|node| {
                node["name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("load"))
            })
            .map(|node| node["vm_pu"].as_f64().unwrap_or(f64::NAN))
            .collect::<Vec<_>>();
        assert_eq!(load.len(), 3, "three phases, three load nodes");
        for voltage in load {
            assert!((0.99..=1.0).contains(&voltage), "{voltage}");
        }
        Ok(())
    }

    #[test]
    fn a_submitted_aircraft_is_integrated_and_anything_else_is_refused() -> Result<(), String> {
        // Not an aircraft at all: refused before anything is looked for.
        match execute(&request(
            "jsbsim",
            Some(JSBSIM_JOB_TYPE),
            json!({ "aircraft": "<aircraft/>" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("fdm_config"), "{message}")
            }
            other => return Err(format!("expected an aircraft refusal, got {other:?}")),
        }
        // A configuration without a name cannot be loaded, because JSBSim loads by name.
        match execute(&request(
            "jsbsim",
            Some(JSBSIM_JOB_TYPE),
            json!({ "aircraft": "<fdm_config version=\"2.0\"></fdm_config>" }),
        )) {
            Err(ExecutionError::Invalid(message)) => assert!(message.contains("name"), "{message}"),
            other => return Err(format!("expected a name refusal, got {other:?}")),
        }
        if jsbsim::available().is_none() {
            eprintln!("SKIP: jsbsim is not importable in this environment");
            return Ok(());
        }
        let run = execute(&request(
            "jsbsim",
            Some(JSBSIM_JOB_TYPE),
            json!({ "aircraft": jsbsim::example_aircraft() }),
        )) //
        .map_err(|error| error.to_string())?;
        assert_eq!(run.output["job_type"], JSBSIM_JOB_TYPE);
        assert_eq!(run.output["aircraft"], "atlas-free-fall");
        assert!(
            run.output["fall_error_percent"]
                .as_f64()
                .ok_or("fall_error_percent")?
                < 1.0
        );
        assert!(
            run.output["final_altitude_ft"].as_f64().ok_or("altitude")? < jsbsim::JOB_ALTITUDE_FT
        );
        Ok(())
    }

    #[test]
    fn a_submitted_step_file_is_read_and_anything_else_is_refused() -> Result<(), String> {
        // Not an exchange file at all: refused before anything is looked for.
        match execute(&request(
            "occt",
            Some(OCCT_JOB_TYPE),
            json!({ "step": "{\"model\": 1}" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("ISO-10303-21"), "{message}")
            }
            other => return Err(format!("expected a STEP refusal, got {other:?}")),
        }
        if occt::available().is_none() {
            eprintln!("SKIP: pythonocc-core is not importable in this environment");
            return Ok(());
        }
        // An exchange file whose entity is not STEP syntax is the reader's own rejection.
        match execute(&request(
            "occt",
            Some(OCCT_JOB_TYPE),
            json!({ "step": "ISO-10303-21;\nHEADER;\nDATA;\n#1 = ;\nENDSEC;\nEND-ISO-10303-21;\n" }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("rejected"), "{message}")
            }
            other => return Err(format!("expected a reader rejection, got {other:?}")),
        }

        let run = execute(&request(
            "occt",
            Some(OCCT_JOB_TYPE),
            json!({ "step": occt::STEP_FIXTURE }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(run.output["job_type"], OCCT_JOB_TYPE);
        assert_eq!(run.output["solids"], 1);
        assert_eq!(run.output["valid_solid"], true);
        let volume = run.output["volume_mm3"].as_f64().ok_or("volume")?;
        let expected = 40.0 * 30.0 * 20.0 - std::f64::consts::PI * 36.0 * 20.0;
        let error_percent = (volume - expected).abs() / expected * 100.0;
        assert!(error_percent < 1e-9, "{volume} mm³ against {expected} mm³");
        let again = execute(&request(
            "occt",
            Some(OCCT_JOB_TYPE),
            json!({ "step": occt::STEP_FIXTURE }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(run.provenance_hash, again.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_submitted_model_runs_and_files_without_a_name_file_are_refused() -> Result<(), String> {
        let model = serde_json::Value::Object(
            modflow::example_model()
                .into_iter()
                .map(|(path, text)| (path, serde_json::Value::from(text)))
                .collect(),
        );
        // A model without the simulation name file has nothing `mf6` could be run on, which is
        // refused before anything is looked for.
        match execute(&request(
            "modflow",
            Some(MODFLOW_JOB_TYPE),
            json!({ "model": "{\"atlas.dis\":\"BEGIN dimensions\\nEND dimensions\\n\"}" }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("mfsim.nam"), "{message}")
            }
            other => return Err(format!("expected a model refusal, got {other:?}")),
        }
        if modflow::available().is_none() {
            eprintln!("SKIP: flopy is not importable in this environment");
            return Ok(());
        }
        let run = match execute(&request(
            "modflow",
            Some(MODFLOW_JOB_TYPE),
            json!({ "model": model.to_string() }),
        )) {
            Ok(run) => run,
            Err(ExecutionError::SolverFailed(message)) if message.contains("not executable") => {
                eprintln!("SKIP: mf6 is not installed in this environment: {message}");
                return Ok(());
            }
            Err(error) => return Err(error.to_string()),
        };
        assert_eq!(run.output["job_type"], MODFLOW_JOB_TYPE);
        assert_eq!(run.output["normal_termination"], true);
        assert_eq!(run.output["convergence_failures"], 0);
        assert_eq!(run.output["head_cells"], 10);
        let heads = run.output["heads_m"].as_array().ok_or("heads")?;
        assert_eq!(heads[0].as_f64().map(f64::round), Some(100.0));
        assert_eq!(heads[9].as_f64().map(f64::round), Some(90.0));
        Ok(())
    }

    #[test]
    fn a_submitted_board_and_ifc_model_are_read() -> Result<(), String> {
        if kicad::available().is_none() {
            eprintln!("SKIP: KiCad is not installed in this environment");
        } else {
            let result = execute(&request(
                "kicad",
                Some(KICAD_JOB_TYPE),
                json!({ "board": kicad::example_board() }),
            ))
            .map_err(|error| error.to_string())?;
            assert_eq!(result.output["job_type"], KICAD_JOB_TYPE);
            assert_eq!(
                result.output["by_type"]["clearance"].as_u64(),
                Some(3),
                "{}",
                result.output
            );
            assert!(result.provenance_hash.starts_with("fnv1a64-"));
        }

        if ifcopenshell::available().is_none() {
            eprintln!("SKIP: ifcopenshell is not importable in this environment");
            return Ok(());
        }
        let result = execute(&request(
            "ifcopenshell",
            Some(IFC_JOB_TYPE),
            json!({ "model": ifcopenshell::example_model() }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(result.output["job_type"], IFC_JOB_TYPE);
        assert_eq!(result.output["schema"], "IFC4");
        assert_eq!(result.output["by_type"]["IfcWall"].as_u64(), Some(1));
        assert_eq!(result.output["triangles"].as_u64(), Some(12));
        let volume = result.output["volume_m3"].as_f64().ok_or("volume")?;
        assert!((volume - 1.2).abs() < 1e-9, "{volume}");
        Ok(())
    }

    #[test]
    fn a_missing_or_oversized_deck_is_refused_before_any_solver_runs() -> Result<(), String> {
        match execute(&request("ngspice", Some(NGSPICE_JOB_TYPE), json!({}))) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("parameters.netlist"), "{message}");
            }
            other => return Err(format!("expected an invalid request, got {other:?}")),
        }
        let huge = "x".repeat(MAX_NETLIST_BYTES + 1);
        match execute(&request(
            "ngspice",
            Some(NGSPICE_JOB_TYPE),
            json!({ "netlist": huge }),
        )) {
            Err(ExecutionError::Invalid(message)) => {
                assert!(message.contains("limit"), "{message}");
                Ok(())
            }
            other => Err(format!("expected an oversized deck refusal, got {other:?}")),
        }
    }

    #[test]
    fn an_unsupported_job_type_lists_what_is_supported() -> Result<(), String> {
        match execute(&request(
            "ngspice",
            Some("transient_analysis"),
            json!({ "netlist": "* no deck" }),
        )) {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains(NGSPICE_JOB_TYPE), "{message}");
                Ok(())
            }
            other => Err(format!("expected an unsupported job type, got {other:?}")),
        }
    }

    #[test]
    fn a_divider_deck_runs_on_ngspice_and_returns_its_own_log() -> Result<(), String> {
        if ngspice::discover_executable().is_none() {
            eprintln!("SKIP: ngspice is not installed in this environment");
            return Ok(());
        }
        let deck = "* AtlasCAD divider\nV1 in 0 DC 10\nR1 in out 1k\nR2 out 0 1k\n.op\n.print op v(out)\n.end\n";
        let result = execute(&request(
            "ngspice",
            Some(NGSPICE_JOB_TYPE),
            json!({ "netlist": deck }),
        ))
        .map_err(|error| error.to_string())?;
        assert!(result.success);
        assert_eq!(result.output["exit_code"].as_u64(), Some(0));
        assert_eq!(
            result.output["netlist_bytes"].as_u64(),
            Some(deck.len() as u64)
        );
        let log = result.output["log"].as_str().unwrap_or_default();
        // ngspice prints the operating point it solved; 10 V across a 1k/1k divider is 5 V.
        assert!(
            log.contains("5.000000e+00") || log.contains("5.00000e+00"),
            "the solver log should carry the solved node voltage:\n{log}"
        );
        assert!(result.provenance_hash.starts_with("fnv1a64-"));

        // The digest must identify the deck and its data, not the solver's timestamped log: the same
        // job run again has to hash the same, or provenance would change on every run.
        let again = execute(&request(
            "ngspice",
            Some(NGSPICE_JOB_TYPE),
            json!({ "netlist": deck }),
        ))
        .map_err(|error| error.to_string())?;
        assert_eq!(again.provenance_hash, result.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_rejected_deck_reports_the_solver_exit_and_log() -> Result<(), String> {
        if ngspice::discover_executable().is_none() {
            eprintln!("SKIP: ngspice is not installed in this environment");
            return Ok(());
        }
        let deck = "* broken divider: no subcircuit named nope\nV1 in 0 DC 10\nR1 in out 1k\nX1 out 0 nope\n.op\n.end\n";
        match execute(&request(
            "ngspice",
            Some(NGSPICE_JOB_TYPE),
            json!({ "netlist": deck }),
        )) {
            Err(ExecutionError::SolverFailed(message)) => {
                assert!(message.contains("exit code 1"), "{message}");
                assert!(message.to_lowercase().contains("error"), "{message}");
                Ok(())
            }
            other => Err(format!("expected a solver failure, got {other:?}")),
        }
    }
}
