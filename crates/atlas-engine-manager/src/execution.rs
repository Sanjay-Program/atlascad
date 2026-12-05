//! Job execution for `/api/engines/run`.
//!
//! Benchmarks answer "can this engine run the case AtlasCAD ships with it". This module answers the
//! separate question "run *this* job": a request carries a job type and its parameters, the module
//! hands them to an adapter that knows how to drive the real solver, and the result carries the
//! solver's own output and a digest over what was submitted and what came back.
//!
//! Only adapters with a genuinely general entry point are wired here. Today that is ngspice, whose
//! batch mode takes a whole SPICE deck; the deck is program text for the solver, so this endpoint
//! executes what the caller writes, exactly like running `ngspice` on the same file by hand. It is
//! behind the same defences as every other studio endpoint (a same-origin check, plus a token when
//! the studio is not on loopback). Every other engine answers with an explicit refusal naming the
//! supported job types, never with a synthesized result.

use crate::ngspice;
use cad_engineering::engine::{EngineJobRequest, EngineJobResult};
use serde_json::{Value, json};
use std::time::Duration;

/// Job type that submits a SPICE deck to `ngspice`.
pub const NGSPICE_JOB_TYPE: &str = "spice_netlist";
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
        match execute(&request("calculix", Some("static_fea"), json!({}))) {
            Err(ExecutionError::Unsupported(message)) => {
                assert!(message.contains("no execution adapter"), "{message}");
                assert!(message.contains("calculix"), "{message}");
                Ok(())
            }
            other => Err(format!("expected an explicit refusal, got {other:?}")),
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
