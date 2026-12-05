//! Job execution for `/api/engines/run`.
//!
//! Benchmarks answer "can this engine run the case AtlasCAD ships with it". This module answers the
//! separate question "run *this* job": a request carries a job type and its parameters, the module
//! hands them to an adapter that knows how to drive the real solver, and the result carries the
//! solver's own output and a digest over what was submitted and what came back.
//!
//! Only adapters with a genuinely general entry point are wired here. Today those are ngspice, whose
//! batch mode takes a whole SPICE deck, CalculiX, whose batch mode takes a whole `*INP` deck, and
//! Gmsh, whose batch mode takes a whole `.geo` script; all three take program text for the solver,
//! so this endpoint executes what the caller writes, exactly like running `ngspice`, `ccx` or
//! `gmsh` on the same file by hand. It is behind the same defences as
//! every other studio endpoint (a same-origin check, plus a token when the studio is not on
//! loopback). Every other engine answers with an explicit refusal naming the supported job types,
//! never with a synthesized result.

use crate::{calculix, gmsh, ngspice};
use cad_engineering::engine::{EngineJobRequest, EngineJobResult};
use serde_json::{Value, json};
use std::time::Duration;

/// Job type that submits a SPICE deck to `ngspice`.
pub const NGSPICE_JOB_TYPE: &str = "spice_netlist";
/// Job type that submits a CalculiX `*INP` deck to `ccx`.
pub const CALCULIX_JOB_TYPE: &str = "calculix_input_deck";
/// Job type that submits a Gmsh `.geo` script to `gmsh`.
pub const GMSH_JOB_TYPE: &str = "gmsh_geo_mesh";
/// Largest deck accepted; a deck is solved in one batch run, so a runaway file is refused early.
pub const MAX_NETLIST_BYTES: usize = 256 * 1024;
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

/// Job types an engine can run through this module, empty when it has no job adapter.
#[must_use]
pub fn supported_job_types(engine_id: &str) -> &'static [&'static str] {
    match engine_id {
        "ngspice" => &[NGSPICE_JOB_TYPE],
        "calculix" => &[CALCULIX_JOB_TYPE],
        "gmsh" => &[GMSH_JOB_TYPE],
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

    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = ngspice::run_netlist(netlist, timeout).map_err(ExecutionError::Unsupported)?;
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

    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = calculix::run_input_deck(deck, timeout).map_err(ExecutionError::Unsupported)?;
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

    let timeout = Duration::from_secs(req.timeout_seconds.clamp(5, 600));
    let run = gmsh::run_geo_script(geo, timeout).map_err(ExecutionError::Unsupported)?;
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

    #[test]
    fn an_engine_without_a_job_adapter_refuses() -> Result<(), String> {
        match execute(&request("openfoam", Some("steady_state"), json!({}))) {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains("no execution adapter"), "{message}");
                assert!(message.contains("openfoam"), "{message}");
            }
            other => return Err(format!("expected an explicit refusal, got {other:?}")),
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
