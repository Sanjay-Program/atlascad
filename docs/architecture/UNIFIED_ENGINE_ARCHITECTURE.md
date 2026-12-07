# AtlasCAD Unified Engine Integration Architecture

## Overview
AtlasCAD orchestrates external and native engineering engines through a unified Rust runtime contract. The architecture decouples the primary CAD document model and interactive user interface from specialized external computational solvers.

---

## 1. Engine Adapter Trait (`EngineAdapter`)

Every integrated engineering engine implements the standard `EngineAdapter` trait. The definitions
live in `crates/atlas-engine-manager/src/adapters.rs` and `crates/cad-engineering/src/engine.rs`:

```rust
pub trait EngineAdapter: Send + Sync {
    fn engine_info(&self) -> &EngineInfo;
    fn test_health(&self) -> EngineHealthReport;
    fn execute_job(&self, req: &EngineJobRequest) -> Result<EngineJobResult, CoreError>;
}

pub struct EngineJobRequest {
    pub job_id: String,
    pub engine_id: EngineId,
    pub job_type: Option<String>,
    pub model_revision: u64,
    pub parameters: serde_json::Value,
    pub timeout_seconds: u64,
}

pub struct EngineJobResult {
    pub job_id: String,
    pub engine_id: EngineId,
    pub success: bool,
    pub elapsed_ms: u64,
    pub output: serde_json::Value,
    pub error_message: Option<String>,
    pub warnings: Vec<String>,
    pub provenance_hash: String,
}
```

`EngineInfo` carries `id`, `name`, `discipline`, `version`, `license`, `license_tier`,
`execution_model`, `capabilities`, `available`, `binary_path` and `description`. Jobs identify the
work with `job_type` plus arbitrary `parameters`; there is no typed per-engine payload, because each
solver takes its own input format.

### Job execution is a dispatcher, not a trait method

`EngineManager::execute_job` delegates to `atlas_engine_manager::execution::execute`, which owns the
only job semantics the project implements. An engine is wired there only when its solver has a
genuinely general entry point — a whole solver input that the tool reads in batch mode, or the
engine's own data format — so a job always means "run this input", which is exactly what running
the solver by hand would do. Each entry also states its contract (job type and parameter names)
through `execution::contract`, which `GET /api/engines` publishes so a client can build a valid
submission:

| Engine | `job_type` | Parameter | Runs |
| --- | --- | --- | --- |
| `ngspice` | `spice_netlist` | `parameters.netlist` | `ngspice -b` on the submitted deck |
| `openfoam` | `openfoam_case` | `parameters.case` | the submitted case written out, `blockMesh` then its `application` |
| `mujoco` | `mujoco_model` | `parameters.model` | the submitted MJCF compiled and stepped for one second |
| `cantera` | `cantera_mixture` | `parameters.mixture` | the submitted mixture equilibrated in the submitted mode |
| `kicad` | `kicad_pcb` | `parameters.board` | `kicad-cli pcb drc` over the submitted board |
| `ifcopenshell` | `ifc_file` | `parameters.model` | the submitted IFC file read, counted and meshed |
| `occt` | `occt_step` | `parameters.step` | the submitted STEP exchange file read by `STEPControl_Reader`, its solids measured |
| `opendss` | `opendss_circuit` | `parameters.circuit` | the submitted `.dss` script compiled and solved |
| `modflow` | `modflow_model` | `parameters.model` | the submitted MODFLOW 6 file set run by `mf6` |
| `jsbsim` | `jsbsim_aircraft` | `parameters.aircraft` | the submitted aircraft loaded by name and integrated |
| `calculix` | `calculix_input_deck` | `parameters.input_deck` | `ccx` on the submitted `.inp` |
| `gmsh` | `gmsh_geo_mesh` | `parameters.geo` | `gmsh -nt 1 -3 -format msh2` on the submitted `.geo` |
| `su2` | `su2_config` | `parameters.config` + `parameters.mesh` | `SU2_CFD job.cfg`, mesh written under the configuration's `MESH_FILENAME` |
| `energyplus` | `energyplus_case` | `parameters.epjson` (+ optional `parameters.epw`) | `energyplus -d out job.epJSON`, with `-w job.epw` when a weather file is submitted |
| `openvsp` | `openvsp_script` | `parameters.script` | `vspscript -script job.vspscript` on the submitted AngelScript |
| `pandapower` | `pandapower_network` | `parameters.network` | the submitted JSON network built and solved with `pp.runpp` |
| `epanet` | `epanet_inp` | `parameters.network` | `wntr.network.WaterNetworkModel` + `EpanetSimulator` on the submitted `.inp` |
| `swmm` | `swmm_inp` | `parameters.network` | `pyswmm.Simulation` on the submitted `.inp`, stepped to its end time |
| `rdkit` | `rdkit_smiles` | `parameters.smiles` | `Chem.MolFromSmiles` and the molecule's descriptors |

The same execution path is reachable without the studio: `atlas engines` prints the registry with
discovery status and each adapter's job contract, and `atlas engines run --engine ID --param
NAME=VALUE|@FILE` submits a job and prints the solver's own output and digest, exiting `0` when it
completed, `2` when the request or engine is unusable and `3` when the solver rejected the job. The
MCP server exposes the same two facts — `atlas_engines_list` for the registry and
`atlas_engine_run` for a job — and answers any other declared tool with `isError: true` and the
statement that no executor is wired into it.

Every other engine or job type returns `ExecutionError::Unsupported` (HTTP `501`) naming the
supported types; a malformed request returns `Invalid` (`400`); a solver that runs and rejects the
deck, fails to start, or exceeds its timeout returns `SolverFailed` (`422`) carrying the solver's
own log or process error. Availability is checked before the job starts, so only an absent binary (or, for a library engine,
an absent interpreter or module) is reported as an unavailable engine. No path synthesizes a result.

---

## 2. Process Isolation & Execution Sandbox

For Tier C (GPL) and Tier D (AGPL) engines:
1. **Subprocess Isolation**: Solvers are invoked as external child processes via `std::process::Command` with standard IO redirection.
2. **Resource Boundaries**: Solvers run with strict timeout deadlines and maximum memory ceilings.
3. **No In-Process Linkage**: AtlasCAD core Rust binary communicates with external tools exclusively via JSON IPC, standard input/output, or temporary disk files, safeguarding AtlasCAD's intellectual property and license boundaries.

---

## 3. Runtime Engine Registry (`EngineRegistry`)

The `EngineRegistry` maintains an inventory of available solvers:
- Discovers system installations (e.g. `/usr/bin/gmsh`, `/usr/bin/ccx`, `/usr/bin/ngspice`, `/usr/bin/openfoam`).
- Reports real-time engine availability and health status to the UI.
- Directs simulation requests to either the fast built-in Rust solver (e.g. `cad-cae`) or external high-fidelity engines (e.g. CalculiX / OpenFOAM).
