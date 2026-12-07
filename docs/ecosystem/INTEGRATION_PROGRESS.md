# Engine Integration Status Registry

Status is recorded against what was actually executed. The previous version of this registry marked
21 external engines `ADAPTED` with every gate `PASS`; no adapter or solver run backed those rows, so
they have been replaced with the measured state below.

## Status vocabulary

| Status | Meaning |
| --- | --- |
| **VERIFIED (built-in)** | AtlasCAD's own code runs the case and a workspace test or the live demo asserts the result. |
| **BENCHMARK ADAPTER** | A real installed solver is executed for a deterministic benchmark through `/api/engines/benchmark` and `/api/engines/health`; the solver's own output is parsed. That is the binary itself for CalculiX, ngspice, Gmsh, OpenFOAM, SU2, EnergyPlus, OpenVSP and KiCad, and a separate interpreter running the pandapower, Cantera, OpenSees, RDKit, MuJoCo, EPANET, IfcOpenShell, OCCT, MODFLOW, OpenDSS, SWMM or JSBSim library for
those twelve. Job execution through `/api/engines/run` is wired only where an adapter has a general entry point: `ngspice` runs a submitted SPICE deck (`spice_netlist`), `calculix` a submitted `*INP` deck (`calculix_input_deck`), `gmsh` a submitted `.geo` script (`gmsh_geo_mesh`), `su2` a submitted configuration plus the mesh it names (`su2_config`), `energyplus` a submitted `epJSON` case with an optional weather file (`energyplus_case`), and `openvsp` a submitted AngelScript (`openvsp_script`). Thirteen engines take submitted data rather than a program: `pandapower` a JSON network (`pandapower_network`), `epanet` and `swmm` their own `.inp` models (`epanet_inp`, `swmm_inp`), `rdkit` a SMILES string (`rdkit_smiles`), `openfoam` a whole case directory as a map of case-relative path to file text (`openfoam_case`), `mujoco` an MJCF model (`mujoco_model`), `cantera` a mixture specification (`cantera_mixture`), `ifcopenshell` an IFC file (`ifc_file`), `opendss` its own command script (`opendss_circuit`), `modflow` a MODFLOW 6 file set (`modflow_model`), `jsbsim` an aircraft configuration (`jsbsim_aircraft`) and `occt` a STEP exchange file (`occt_step`); `kicad` is a binary whose input is the board file itself (`kicad_pcb`). Every other job type refuses with `501` and names what is supported. |
| **NOT IMPLEMENTED** | Registry entry and installation guide only. No binary is invoked; `/api/engines/run` and `/api/engines/benchmark` return `501` with "no solver was run". |

## Registry (24 engines)

| Engine | Discipline | Execution adapter | `/api/engines/run` | Evidence |
| --- | --- | --- | --- | --- |
| `truck` | Mechanical CAD / geometry kernel | **VERIFIED (built-in)** | n/a (crate API) | Workspace tests; parametric rebuild and export checks |
| Built-in CAE (`cad-cae`) | Linear static, modal, steady thermal | **VERIFIED (built-in)** | n/a (crate API) | Analytic comparisons in `cad-cae` tests and the live demo |
| Built-in CAM (`cad-cam`) | 3-axis toolpaths, G-code | **VERIFIED (built-in)** | n/a (crate API) | `cad-cam` tests; live-demo toolpath and G-code assertions |
| `calculix` | Structural FEA | **BENCHMARK ADAPTER + document solve + job execution** (`atlas-engine-manager::calculix`, `execution`) | `calculix_input_deck` runs the submitted deck | Real `ccx` 2.23 axial-tension run, 0.404% vs `F L/(A E)`; a submitted C3D8 deck runs in 40 ms with a run-stable digest and a rejected deck returns `422` with the solver's `*ERROR`; `/api/engines/solve-document` solves the active model's Gmsh mesh (2,400 N, reactions balanced to 7.5e-7 %) and `/api/engines/thermal-document` conducts 600.0 W against `k A ΔT / L`; see [`ENGINE_BENCHMARKS.md`](../validation/ENGINE_BENCHMARKS.md) |
| `ngspice` | Electronics / SPICE | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::ngspice`, `execution`) | `spice_netlist` runs the submitted deck | Real `ngspice` 41 RC step transient, 0.0101% vs `1 − exp(−t/RC)`; a submitted divider deck returns its solved operating point and a rejected deck returns `422` with the solver's log |
| `gmsh` | Meshing | **BENCHMARK ADAPTER + document meshing + job execution** (`atlas-engine-manager::gmsh`, `execution`) | `gmsh_geo_mesh` meshes the submitted `.geo` script | Real `gmsh` 4.15.2: cube benchmark 726 tetrahedra at 1000 mm³, and `/api/engines/mesh-document` meshes the active model (6,369 tetrahedra, 12,000 mm³ within 3e-14%); the same mesh is handed to CalculiX by `/api/engines/solve-document`. A submitted `.geo` meshes a 10 mm cube in 100 ms (337 nodes, 1,728 elements, 1,108 tetrahedra) with a run-stable digest, and a script Gmsh rejects returns `422` with its own error text |
| `openfoam` | CFD | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::openfoam`, `execution`, through `blockMesh` + the case's own solver) | `openfoam_case` runs the submitted case | Real OpenFOAM v2412 planar Couette flow, 1,600 cells, Re = 10: mid-channel profile within 6.2e-11 m/s (6.2e-7 % of the wall speed) of the exact linear solution. A submitted case is written to a private directory, meshed by `blockMesh` when it carries a `system/blockMeshDict`, then run by the `application` its `system/controlDict` names; the same Couette case run to 2 s reports 1,600 cells, both tools at exit code 0 and the `2/U` field it wrote, while a case naming a solver the installation lacks returns `422` |
| `su2` | Aerodynamics | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::su2`, `execution`, through `SU2_CFD`) | `su2_config` solves the submitted configuration and mesh | Real SU2 8.5.0 Mach 2 Euler flow over a 10° compression ramp, 21,600 triangles: ramp pressure ratio 1.704702 against the oblique-shock relation's 1.706579 (0.110 %). A submitted config plus ASCII mesh solves a 4-triangle square in 1.7 s and reports the 10 iterations SU2 wrote to `history.csv`; a configuration SU2 refuses returns `422` with its own error text |
| `ifcopenshell` | BIM | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::ifcopenshell`, `execution`) | `ifc_file` reads the submitted model | Real IfcOpenShell 0.9.0.post1: IFC4 wall 2 × 3 × 0.2 m re-meshed to 1.2000000000000002 m³ against the analytic 1.2 m³. A submitted `.ifc` file is opened by the library, counted by entity type and meshed product by product (up to 200): the adapter's wall reports 23 entities, `IfcWall` once, 12 triangles, 1.2000000000000002 m³ and the 2 × 0.2 × 3 m bounds, while a file the library cannot read returns `422` |
| `opensees` | Civil / seismic | **BENCHMARK ADAPTER** (`atlas-engine-manager::opensees`) | Refuses (`501`) | Real OpenSeesPy 3.8.0.0 cantilever, tip 1.9047619047612312 mm vs `P L³/(3 E I)` 1.9047619047619047 mm |
| `energyplus` | Building energy | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::energyplus`, through `energyplus`) | `energyplus_case` simulates the submitted case | Real EnergyPlus 26.2.0 constant-temperature design day over a 110 m² box with fixed film coefficients: 1,381.068 W cooling against the closed-form `G + ΣA·U·ΔT` 1,381.068 W (2.6 × 10⁻¹³ %). A submitted design-day case runs in ~1 s and reports its own exit code, warning and severe counts, the 24 report rows it wrote and a digest that is stable across runs; a case the simulator rejects returns `422` with its own error line |
| `kicad` | PCB | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::kicad`, `execution`, through `kicad-cli pcb drc`) | `kicad_pcb` checks the submitted board | Real KiCad 10.0.8 DRC on two constructed boards: three sub-rule gaps report exactly three clearance violations and the compliant board none (0.0 % count error). A submitted `.kicad_pcb` is checked as written and reports every finding with its type, severity and description: the adapter's board reports exactly the three clearance violations its gaps imply (plus `track_dangling` warnings for its floating ends) in 825 ms with a digest stable across runs, and a file that is not a board is refused `400` |
| `pandapower` | Power systems | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::pandapower`, `execution`) | `pandapower_network` solves the submitted JSON network | Real pandapower 3.2.1 two-bus power flow, 2.5e-14 % from the exact voltage root, 5 iterations; a submitted network solves to the same 0.8798668869 pu root and a network with no source returns `422` |
| `opendss` | Distribution | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::opendss`, `execution`, through OpenDSSDirect) | `opendss_circuit` solves the submitted `.dss` script | Real OpenDSSDirect 0.9.4 three-phase feeder: load bus 0.999356359442962 pu vs the quadratic root 0.9993562956388551 pu (6.4e-6 %), losses 0.6439117296954501 kW vs `3 I² R` 0.643911805562509 kW. A submitted `.dss` script is compiled and solved by the engine's own command processor: the adapter's feeder written as commands solves in 507 ms to 0.999356359 pu on all three load nodes, 2 iterations and 0.6439117296929471 kW of losses with a run-stable digest; a script that defines no circuit is refused `400` and a command OpenDSS rejects returns `422` |
| `cantera` | Chemical kinetics | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::cantera`, `execution`) | `cantera_mixture` equilibrates the submitted mixture | Real Cantera 3.2.0 thermochemistry: methane LHV 802.557 kJ/mol vs the standard 802.3 (0.032 %), flame temperature 2,224.6 K. A submitted mixture names a mechanism the installation ships plus its composition and the state to hold fixed; stoichiometric methane in air equilibrates to the same 2,224.6 K with CO₂ and H₂O among the products, and a composition the mechanism does not contain returns `422` |
| `dwsim` | Process flowsheet | **BENCHMARK ADAPTER** (`atlas-engine-manager::dwsim`, through `Automation3` on the .NET runtime) | Refuses (`501`) | Real DWSIM 9.0.5 flowsheet built through `Automation3` on .NET 8.0.34: pure water at 120 °C and 1 atm solves to 2716.4707 kJ/kg against the IAPWS-IF97 table 2716.6 kJ/kg (0.0048 %), and the 20 °C liquid state to 84.013 against 83.9 kJ/kg (0.13 %) |
| `rdkit` | Molecular chemistry | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::rdkit`, `execution`) | `rdkit_smiles` parses the submitted molecule | Real RDKit 2026.9.2 benzene: C₆H₆, 78.046950192 Da vs 78.0469501914 Da from exact atomic masses; a submitted `CCO` returns C2H6O and 46.0418647 Da, and a string RDKit cannot parse returns `422` with its own parser message |
| `openvsp` | Aerospace design | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::openvsp`, through `vspscript`) | `openvsp_script` runs the submitted AngelScript | Real OpenVSP 3.57.1 sphere of radius 1 m as a three-equal-length ellipsoid, tessellated 128 × 128: wetted area 12.5650 m² against 4πr² = 12.5664 m² (0.011 %), volume 4.18766 m³ against 4/3πr³ = 4.18879 m³ (0.027 %). A submitted script that builds the ellipsoid and writes `comp.csv` runs in 50 ms and returns the interpreter's exit code and the file it wrote; a script that does not compile returns `422` with OpenVSP's own `ERR` line |
| `jsbsim` | Flight dynamics | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::jsbsim`, `execution`, through the Python bindings) | `jsbsim_aircraft` loads and integrates the submitted aircraft | Real JSBSim 1.3.3 standard atmosphere at seven altitudes against the 1976 ISA closed form: 0.47 % worst (pressure and density), 0.057 % temperature; no trim result is claimed because its trim solver rejects the bundled models. An aircraft submitted as its `<fdm_config>` file is written to `aircraft/<name>/<name>.xml`, loaded by name and integrated for one simulated second from 1,000 ft at rest in 101 ms: the checked-in 2,000 lb model with no lift and no drag falls 16.3105 ft against ½ g t² = 16.3563 ft (0.28 %) and reaches 32.3518 ft/s against g t = 32.4421 ft/s (0.28 %) in 121 steps of 1/120 s, digest `fnv1a64-912018ace948786a` stable across runs; text that is not an aircraft and a model without a usable name are refused `400`, and a configuration JSBSim rejects returns `422` |
| `mujoco` | Robotics dynamics | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::mujoco`, `execution`) | `mujoco_model` steps the submitted MJCF model | Real MuJoCo 4.0.1 free fall: 5.094950949999747 m vs `z₀ − ½ g t²` 5.095 m (9.6e-4 %). A submitted MJCF model is compiled, reset and stepped for one simulated second at its own timestep (capped at 200,000 steps); the free-fall model returns the same 5.095 m in its `qpos`, and a model the compiler rejects returns `422` |
| `epanet` | Water hydraulics | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::epanet`, through WNTR, `execution`) | `epanet_inp` runs the submitted `.inp` network | Real EPANET/WNTR 1.5.0 one-pipe network: head 97.10618591308594 m vs Hazen-Williams 97.10614270189 m (4.4e-5 %); the submitted `.inp` of the same network solves to 97.1062 m (0.001 %) and a network with no source returns `422` |
| `swmm` | Stormwater | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::swmm`, through PySWMM, `execution`) | `swmm_inp` routes the submitted `.inp` model | Real EPA SWMM 5.2.4 (PySWMM 2.0.1) conduit run: steady depth 0.21197301723800868 m vs Manning normal depth 0.211986104203291 m (6.2e-3 %), flow 0.09999999999999978 m³/s vs the 0.1 m³/s inflow; the submitted `.inp` of the same conduit routes to the same depth within 5 % and reports the engine's own 5.2.4 version |
| `modflow` | Groundwater | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::modflow`, `execution`, through FloPy) | `modflow_model` runs the submitted file set | Real MODFLOW 6 (Flopy 3.12.0, `mf6` 6.8.1) ten-cell confined aquifer: heads match the linear profile to 1.4e-13 %, boundary inflow 111.11111111111144 m³/day vs Darcy's law 111.11111111111111 m³/day. The benchmark's aquifer written by FloPy into nine files is submitted unchanged and run in 747 ms: normal termination, 10 heads from 100 m to 90 m, `atlas.hds` and `atlas.cbc` written, digest `fnv1a64-54e52fb72e233993` stable across runs; files without `mfsim.nam` are refused `400` and a model `mf6` rejects returns `422` with its own error report |
| `occt` | B-Rep kernel | **BENCHMARK ADAPTER + job execution** (`atlas-engine-manager::occt`, `execution`, through pythonocc-core) | `occt_step` reads the submitted exchange file | Real OCCT 8.0.1.2 boolean cut: volume 21,738.05328941535 mm³ vs `a·b·c − πr²h` 21,738.053289415348 mm³ (1.7e-14 %), surface area and centre of mass checked too. A submitted STEP file is read by OCCT's own `STEPControl_Reader`: the adapter's holed box, exported by OCCT's STEP writer (AP214, 19,028 bytes, 434 entities), reads back in 323–464 ms as one valid solid of 21,738.05328941527 mm³ (3.5e-13 % from the closed form), area 5,727.7875658031335 mm² (8.4e-13 %), centroid (20, 15, 10) mm, digest `fnv1a64-11772fd6ff1b59cb` stable across runs; text without the `ISO-10303-21;` envelope is refused `400` and a file OCCT's reader rejects returns `422` |

## Summary

- **3** built-in engines verified by tests.
- **21** external engines with a real, benchmarked adapter (CalculiX, ngspice, Gmsh, pandapower,
  Cantera, OpenSees, RDKit, MuJoCo, EPANET, IfcOpenShell, OCCT, MODFLOW, OpenDSS, SWMM, JSBSim,
  OpenFOAM, SU2, EnergyPlus, OpenVSP, KiCad, DWSIM); twelve are library adapters driven through a
  separate Python interpreter, eight are solver binaries, and one drives a .NET assembly through
  `Automation3`.
- No registry entry is left without an execution adapter. `/api/engines/run` executes a job for
  `ngspice` (a submitted `spice_netlist` deck), `calculix` (a submitted `calculix_input_deck`),
  `gmsh` (a submitted `gmsh_geo_mesh` script), `su2` (a submitted `su2_config` plus its mesh),
  `energyplus` (a submitted `energyplus_case` with an optional weather file), `openvsp` (a
  submitted `openvsp_script`), `pandapower` (a submitted `pandapower_network`), `epanet` and
  `swmm` (their submitted `.inp` models), `rdkit` (a submitted `rdkit_smiles` molecule), `openfoam`
  (a submitted `openfoam_case`), `mujoco` (a submitted `mujoco_model`), `cantera` (a submitted
  `cantera_mixture`), `kicad` (a submitted `kicad_pcb` board), `ifcopenshell` (a submitted
  `ifc_file` model), `opendss` (a submitted `opendss_circuit` script) and `modflow` (a submitted
  `modflow_model` file set), `jsbsim` (a submitted `jsbsim_aircraft`) and `occt` (a submitted
  `occt_step` exchange file); for the other two engines it refuses with `501` and names the job
  types that engine supports, rather than returning a benchmark dressed as a job.

## Job execution contract

`POST /api/engines/run` takes `{ "engine_id", "job_id", "job_type", "parameters", "timeout_seconds" }`.
The request is matched against the engine's job adapter before any solver starts, so an unsupported
job costs nothing. `GET /api/engines` publishes the same match as `job_contracts` — one entry per
engine with an adapter, naming its job type and the `parameters` keys it reads — so a client can
build a valid submission without guessing, and the studio's engine manager uses it to enable
**Run Job** only where a job can actually run:

| Outcome | Status | Body |
| --- | --- | --- |
| The job ran | `200` | `status: completed`, `job_type`, `metrics` with the solver's own output, `solver_log`, `warnings`, `provenance_hash` |
| Unknown engine | `404` | `not_found` |
| No job adapter / job type | `501` | `unavailable`, message names the supported job types |
| Malformed request (missing or oversized deck) | `400` | `bad_request` |
| The solver ran and rejected the job | `422` | `status: failed`, `error.kind: solver_failed`, the solver's own log |
| The solver is installed but failed to start, exceeded its timeout, or could not be read | `422` | `status: failed`, `error.kind: solver_failed`, the process error |
| No installed solver | `501` | `unavailable`, message names the missing binary and says `no solver was run` |

Nineteen engines answer today, six through a batch entry point that takes program text and thirteen
through their own data format:

| Engine | `job_type` | Parameter | What runs |
| --- | --- | --- | --- |
| `ngspice` | `spice_netlist` | `parameters.netlist` | `ngspice -b job.cir` on the submitted deck |
| `calculix` | `calculix_input_deck` | `parameters.input_deck` | `ccx job` on the submitted `job.inp` |
| `gmsh` | `gmsh_geo_mesh` | `parameters.geo` | `gmsh -nt 1 -3 -format msh2 -o job.msh job.geo` on the submitted script |
| `su2` | `su2_config` | `parameters.config` + `parameters.mesh` | `SU2_CFD job.cfg` on the submitted config, with the mesh written under the name its `MESH_FILENAME` entry gives |
| `energyplus` | `energyplus_case` | `parameters.epjson` (+ optional `parameters.epw`) | `energyplus -d out job.epJSON`, with `-w job.epw` when a weather file is submitted |
| `openvsp` | `openvsp_script` | `parameters.script` | `vspscript -script job.vspscript` on the submitted AngelScript |
| `pandapower` | `pandapower_network` | `parameters.network` | `pandapower.from_json`-style building of the submitted JSON network (`buses`, `ext_grids`, `lines`, `loads`) and `pp.runpp` |
| `epanet` | `epanet_inp` | `parameters.network` | `wntr.network.WaterNetworkModel(job.inp)` + `EpanetSimulator(...).run_sim()` on the submitted model |
| `swmm` | `swmm_inp` | `parameters.network` | `pyswmm.Simulation(job.inp)` stepped to the model's end time |
| `rdkit` | `rdkit_smiles` | `parameters.smiles` | `Chem.MolFromSmiles` plus `Descriptors.ExactMolWt`/`MolWt` and the ring and formula descriptors |
| `openfoam` | `openfoam_case` | `parameters.case` | The submitted case directory written out, `blockMesh` when it carries a `system/blockMeshDict`, then the `application` its `system/controlDict` names |
| `mujoco` | `mujoco_model` | `parameters.model` | `mujoco.MjModel.from_xml_string` on the submitted MJCF, stepped for one simulated second at the model's own timestep |
| `cantera` | `cantera_mixture` | `parameters.mixture` | `ct.Solution(mechanism)` with the submitted `TPX`, then `equilibrate` in the submitted mode |
| `kicad` | `kicad_pcb` | `parameters.board` | `kicad-cli pcb drc --format json` on the submitted board |
| `ifcopenshell` | `ifc_file` | `parameters.model` | `ifcopenshell.file.from_string` on the submitted STEP file, then `ifcopenshell.geom` over its products |
| `opendss` | `opendss_circuit` | `parameters.circuit` | OpenDSS compiles the submitted `.dss` script and solves the circuit it defines |
| `modflow` | `modflow_model` | `parameters.model` | `mf6` runs the submitted file set, then its listing and head files are read back |
| `jsbsim` | `jsbsim_aircraft` | `parameters.aircraft` | JSBSim loads the submitted aircraft by name and integrates it for one simulated second |
| `occt` | `occt_step` | `parameters.step` | OCCT's `STEPControl_Reader` reads the submitted exchange file and its geometric-properties algorithm measures the solids it holds |

The same path is available headlessly: `atlas engines` prints the registry with discovery status
and each adapter's job contract, and `atlas engines run --engine ID [--param NAME=VALUE|@FILE …]`
executes a job through `atlas_engine_manager::execution` and prints the solver's own output and
digest (exit `0` completed, `2` request or engine unusable, `3` the solver rejected the job). The
MCP server serves the same two facts: `atlas_engines_list` returns the registry and
`atlas_engine_run` runs a submitted job, while a declared tool with no executor answers
`isError: true` saying nothing ran.
Each deck and case is capped at 256 KiB, an SU2 mesh, a weather file and a STEP exchange file at
4 MiB; each is
written to a private work directory, and run with a timeout clamped to 5–600 s. The response returns the solver's exit code, its log (capped at 64 KiB) and the files
the deck produced. A deck is program text for the solver, exactly as it would be if run by hand; the
endpoint sits behind the same defences as the rest of the studio API (same-origin check, and a token
when the studio is not on loopback). A CalculiX deck must open with a `*` keyword card and a Gmsh
script must contain a `;` terminated statement; either is refused with `400` before the solver
starts. An SU2 configuration must name its mesh (`MESH_FILENAME`) with a bare file name, so a
request cannot write outside its own work directory; a path is refused with `400`. A pandapower
network must parse as a JSON object with at least one bus, an EPANET model must carry a
`[JUNCTIONS]` section, a SWMM model `[JUNCTIONS]` and `[CONDUITS]`, and a molecule must be a
single SMILES line; each is refused with `400` before an interpreter starts. An OpenFOAM case is a
JSON object of case-relative paths (at most 64 files, 256 KiB each and 1 MiB in total) that must
carry `system/controlDict`; a key that is absolute or steps out with `..` is refused with `400`, and
so is an `application` the installation does not have (that one is the solver failing, `422`).
A MuJoCo model must be MJCF, and a Cantera mixture must name a mechanism file the installation
ships — never a path — plus a composition and a positive temperature.

`provenance_hash` digests the submitted input and the data files it wrote: for ngspice every
produced file except the log, for CalculiX `job.dat` plus `job.frd`, for Gmsh the `.msh` it wrote,
for SU2 the configuration, the mesh and `history.csv`, for EnergyPlus the case, the weather file and
`eplusout.csv`, and for OpenVSP the script and the sizes of the files it wrote (its results carry a
per-run geometry id, so their bytes are not run-stable). Records that change on every otherwise
identical run are excluded — the ngspice log (wall-clock timestamps and free memory), the CalculiX
`.frd` header (date, time, host), the Gmsh console log (start/stop times and solve durations), SU2's
log (per-iteration timings) and EnergyPlus's `.end`/`.err` files (elapsed time and timestamps) —
while the CalculiX
`.sta`/`.cvg`/`spooles.out` bookkeeping is listed as an artifact but kept out of the digest.

## Starter inputs for the active document

`POST /api/engines/job-template` takes `{ "job_type" }` and answers with the parameter text a
submission form should start from, plus where that text came from:

| `job_type` | `source` | Parameter text |
| --- | --- | --- |
| `gmsh_geo_mesh` | `active_document` | a `.geo` script meshing a box over the model's axis-aligned bounds, e.g. `Box(1) = {0, 0, 0, 40, 30, 10};` for a 40 × 30 × 10 mm body |
| `openvsp_script` | `active_document` | an AngelScript building an ellipsoid that spans the same bounds, centred on them, and writing `comp.csv` |
| `energyplus_case` | `adapter_case` | the design-day case the EnergyPlus adapter is benchmarked with, because a B-rep body has no honest mapping to thermal surfaces |
| `pandapower_network` | `adapter_case` | the two-bus JSON network the pandapower adapter is benchmarked with |
| `epanet_inp` | `adapter_case` | the one-pipe `.inp` network the EPANET adapter is benchmarked with |
| `swmm_inp` | `adapter_case` | the single-conduit `.inp` model the SWMM adapter is benchmarked with |
| `rdkit_smiles` | `adapter_case` | benzene, the molecule the RDKit adapter is benchmarked with |
| `openfoam_case` | `adapter_case` | the channel case the OpenFOAM adapter is benchmarked with, as a map of relative path to file text |
| `mujoco_model` | `adapter_case` | the pendulum MJCF model the MuJoCo adapter is benchmarked with |
| `cantera_mixture` | `adapter_case` | the methane–air mixture the Cantera adapter is benchmarked with |
| `kicad_pcb` | `adapter_case` | the board the KiCad adapter is benchmarked with, including its clearance violations |
| `ifc_file` | `adapter_case` | the IFC4 wall the IfcOpenShell adapter is benchmarked with |
| `opendss_circuit` | `adapter_case` | the feeder the OpenDSS adapter is benchmarked with, written as `.dss` commands |
| `modflow_model` | `adapter_case` | the confined-aquifer file set the MODFLOW 6 adapter is benchmarked with, nine files `mf6` reads unchanged |
| `jsbsim_aircraft` | `adapter_case` | the aircraft the JSBSim adapter is checked with: 2,000 lb, no lift and no drag, so one simulated second from rest must drop by ½ g t² |
| `occt_step` | `adapter_case` | the holed box the OCCT adapter is checked with, exported to AP214 STEP by OCCT's own writer, so reading it back must return the same 21,738.053 mm³ |
| anything else | — | `400 bad_request`, naming the job types that do have a template |

The response also carries `notes` stating what the template is and is not (a box is only exact for
a box; the library cases from EnergyPlus down do not describe the model). The studio's engine manager asks for the
template when it opens a submission form and fills the parameters with it, leaving text the caller
has already typed untouched; without a template the form keeps the adapter's tested example. Both geometry templates and every library template are executed by the HTTP tests as submitted jobs,
so a template the solver rejects, or whose text drifts from what its adapter's tests run, would fail
the suite.

Adding an engine means implementing a process adapter that runs the real binary and parses its
output, then verifying it against a closed-form or published reference. Registering a row in the
engine list is not integration.
