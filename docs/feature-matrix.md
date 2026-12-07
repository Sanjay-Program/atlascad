# Feature Matrix

> **Current (2026-11-27).** This replaces the historical 2026-10-30 review, which described an older
> tree (`apps/`, `kernels/`) that is not part of the deployable product. Status is claimed only where
> a test, benchmark or script exercises the capability on this host; the evidence column names it.
> The authoritative readiness assessment is
> [`quality/ATLASCAD_PRODUCTION_READINESS_AUDIT.md`](quality/ATLASCAD_PRODUCTION_READINESS_AUDIT.md).

**Status vocabulary — used strictly:**

| Status | Meaning |
|---|---|
| **Verified** | Exercised by a test, benchmark or script in this repository; the evidence path is named. |
| **Partial** | Works for a subset, or works with a measured limitation stated in the note. |
| **Absent** | Not implemented. |
| **Refused** | The endpoint exists but returns `Unavailable` instead of inventing a result. |

No row claims parity with AutoCAD, SolidWorks, Inventor or Onshape. No row claims a certification.

---

## Modelling and exchange

| Capability | Status | Note and evidence |
|---|---|---|
| Parametric solid history | **Verified** | Sketch-based extrude/cut/revolve, per-feature rebuild cache, rollback of a failed edit, undo/redo; workspace tests and `scripts/simulate.sh` assert analytic volumes |
| STEP import | **Verified** | 10,092-triangle STEP imports in 638 ms (`scripts/benchmark-large-model.py`) |
| Export: STEP, STL, 3MF, DXF, PDF | **Verified** | `scripts/live-demo.py` DEMO 2/4 generates and checks each file; release-gate validation re-reads them |
| 2D drafting editor | **Verified** | Entity, layer, constraint, dimension and paper-space routes; DXF/PDF output checked in the live demo |
| Sheet metal, fasteners, gears, springs | **Verified** | Analytical generators behind `/api/cad/*`; covered by workspace tests |
| Assemblies, mates, large-part hierarchy | **Absent** | One document, one body; `PR-014`/audit scope notes |

## Analysis, CAM and simulation

| Capability | Status | Note and evidence |
|---|---|---|
| Linear static, modal, steady thermal | **Verified** | `/api/cae/*`; the live demo reports 384 elements, 5.57 MPa, 8,198 Hz and a thermal solution |
| CAM toolpaths, G-code, multi-axis | **Verified** | Toolpath totals, G-code line count and 4/5-axis moves checked in `scripts/live-demo.py` |
| Analytical simulation library | **Verified** | 30 domains behind `/api/sim/multiphysics_suite`; status is derived from the responses and lists any failed domain |
| Analysis standards | **Partial** | Each formula names its basis (e.g. ASME B31, ICRP-103) but this is a formula reference, not an audit or certification |
| CalculiX (`ccx`) FEA | **Partial / verified** | Real process adapter: writes a tension-bar deck, runs `ccx`, parses displacements and compares with `F L/(A E)` (0.40% error on 2.23). `/api/engines/health` and `/api/engines/benchmark` use it; absent `ccx` returns 501 |
| ngspice circuit transient | **Partial / verified** | Real process adapter: writes an RC step netlist, runs `ngspice -b`, parses the waveform and compares it with `1 - exp(-t/RC)` (0.0101% max deviation on 41, 526 timepoints). `/api/engines/health` and `/api/engines/benchmark` use it; absent `ngspice` returns 501 |
| Engine job execution (`/api/engines/run`) | **Verified for `ngspice`, `calculix`, `gmsh`, `su2`, `energyplus`, `openvsp`, `pandapower`, `epanet`, `swmm`, `rdkit`, `openfoam`, `mujoco`, `cantera`, `kicad`, `ifcopenshell`, `opendss`, `modflow`, `jsbsim` and `occt`; refusal elsewhere** | Whole solver inputs run in batch mode: a `spice_netlist` SPICE deck, a `calculix_input_deck` `*INP` deck, a `gmsh_geo_mesh` `.geo` script, a `su2_config` configuration plus its mesh, an `energyplus_case` `epJSON` case with an optional weather file, and an `openvsp_script` AngelScript. Thirteen engines take their own data format instead of program text: a `pandapower_network` JSON network (buses, external grids, lines, loads), an `epanet_inp` network, a `swmm_inp` model, an `rdkit_smiles` molecule, an `openfoam_case` case directory (a JSON map of case-relative path to file text), a `mujoco_model` MJCF model, a `cantera_mixture` mixture specification, a `kicad_pcb` board checked by `kicad-cli pcb drc`, an `ifc_file` IFC model read and meshed by IfcOpenShell, an `opendss_circuit` `.dss` script solved by OpenDSS, a `modflow_model` file set run by `mf6`, a `jsbsim_aircraft` configuration integrated by JSBSim and an `occt_step` exchange file read by OCCT. A 1k/1k divider returns the solver's solved 5 V operating point, a single C3D8 deck solves in 40 ms, a 10 mm cube meshes to 1,108 tetrahedra in 100 ms, an SU2 Euler case runs 5 iterations in 1.7 s, an EnergyPlus design day writes 24 hourly report rows in ~0.3 s, an OpenVSP script builds an ellipsoid and writes its component results in 50 ms, a submitted two-bus network solves to the exact 0.8798668869 pu root, a submitted one-pipe EPANET `.inp` solves to 97.1062 m against Hazen-Williams 97.1061 m, a submitted SWMM `.inp` routes to its Manning normal depth within 5 %, and a submitted `CCO` returns C2H6O at 46.0418647 Da, a submitted OpenFOAM case meshes to 1,600 cells and solves to 2 s with both tools at exit 0, a submitted MJCF model falls to 5.0949 m against `z₀ − ½ g t²` 5.095 m, a submitted methane/air mixture equilibrates at 2,224.6 K, a submitted board reports exactly its three clearance violations in 825 ms, a submitted IFC wall meshes to 12 triangles and 1.2000000000000002 m³, and a submitted `.dss` circuit solves to 0.999356 pu in 2 iterations, and a submitted STEP file reads back to 21,738.053289 mm³ in one valid solid, each with a run-stable digest; a rejected input returns `422` with the solver's own error, as does a solver that fails to start or exceeds its timeout (an absent binary is the separate `501`), a missing or malformed input returns `400`, and engines or job types with no adapter return `501` naming what is supported. A deck is program text for the solver and the endpoint keeps the studio's origin/token defences. `/api/engines` publishes each adapter's `job_contracts` (job type plus required parameter names), and the studio's engine manager enables **Run Job** only for those nineteen engines: it opens a submission form holding the parameter text, runs it, and prints the solver log, warnings and digest. Run actions for the other five engines are disabled with the reason in their tooltip; a bypassing request still receives `501`. The form is filled from `POST /api/engines/job-template`: a Gmsh `.geo` box over the active document's bounds, an OpenVSP ellipsoid spanning the same bounds, or the adapter's own case labelled `adapter_case` for EnergyPlus, pandapower, EPANET, SWMM, RDKit, OpenFOAM, MuJoCo, Cantera, KiCad, IfcOpenShell, OpenDSS, MODFLOW, JSBSim and OCCT (a solid has no honest mapping to a thermal zone, a bus network, a pipe network, a molecule, a CFD case, a jointed rigid body, a reacting mixture, copper on a board, IFC entities, a distribution circuit, an aquifer, an airframe or an exchange file); job types with no mapping are refused with `400`, and every template is executed as a submitted job by the test suite. The same execution path is headless: `atlas engines` reports the registry with discovery status and each adapter's contract, and `atlas engines run --engine ID --param NAME=VALUE|@FILE` executes a job and prints the solver's own output and digest (exit `0` completed, `2` request or engine unusable, `3` solver rejection). The MCP server exposes the same layer: `atlas_engines_list` returns that registry and `atlas_engine_run` runs a job from its `parameters` object with the same digest; a declared tool with no executor answers `isError: true` and states that nothing ran |
| Universal command execution (`/api/commands/execute`) | **Verified for 165 of 190 registered commands; the other 25 refuse explicitly** | `export.step.cad` and `export.threemf.additive` build the model and serialize it, returning the byte count and an FNV-1a digest over the same bytes `/api/export/step` and `/api/export/3mf` serve (the test compares their lengths). A registered command with no executor returns `501 unavailable` stating that no state was changed, instead of the previous fabricated `"Executed"`; an unregistered id is a `400`. The 25 without executors: `project.create`, `cad.solid.revolve`, `mesh.generate`, `sim.cfd.solve`, `optimization.topology.simp`, `cam.gcode.emit`, `drawing.dxf.export`, `report.certification.generate`, `create.subdiv.apply`, `create.sculpt.stroke`, `create.material.assign`, `realtime.scene.build`, `media.timeline.create`, `media.render.export`, `sim.hypersonic.flutter`, `sim.hypersonic.6dof`, `sim.hypersonic.hts_magnet`, `sim.civil.frame_buckling`, `sim.civil.retaining_wall`, `sim.power.ac_flow`, `sim.chemical.vle_flash`, `sim.robotics.kinematics`, `sim.env.plume_dispersion`, `sim.marine.hydrostatics`, `sim.acoustics.stc`. The Dev Portal now sends `command_id` in a POST body (it previously issued a GET with no body, so it never reached the handler) and reports the response's measured `execution_time_ms` instead of a fixed 12 ms |
| Gmsh meshing | **Partial / verified** | Real process adapter: writes a cube `.geo`, runs `gmsh -nt 1 -3`, parses MSH 2.2 and sums tetrahedron volumes (999.9999999999983 of 1000 mm³ on 4.15.2, 726 tetrahedra). Meshing only; no mesh-quality study |
| Document → volume mesh | **Verified** | `/api/engines/mesh-document` exports the active model's STL, subdivides it and meshes it with Gmsh: a 40×30×10 model gives 6,369 tetrahedra whose volume matches 12,000 mm³ to 3 × 10⁻¹⁴ % in 502 ms |
| Document → mesh → solve | **Verified** | `/api/engines/solve-document` runs the same Gmsh mesh through CalculiX: the 40×30×10 block under 2 MPa shows 2,400.0 N applied over the 1,200 mm² top face and 2,400.000018 N of clamped reaction (7.5 × 10⁻⁷ % residual), 1.0793 × 10⁻⁴ mm maximum axial displacement on 6,369 tetrahedra |
| Document → steady thermal | **Verified** | `/api/engines/thermal-document` holds the lowest face at 0 °C and the highest at 100 °C: the 40×30×10 block conducts 600.0 W against `k A ΔT / L` = 600.0 W, and the through-thickness profile is linear to 5 × 10⁻⁶ % |
| pandapower power flow | **Partial / verified** | Python-library adapter: solves a two-bus network (1 pu slack, 0.1 + j0.1 pu line, 1 pu constant-power load) and matches the exact quadratic root, 0.8798668869081245 vs 0.8798668869081243 pu (2.5 × 10⁻¹⁴ %), 5 iterations on 3.2.1 |
| Cantera thermochemistry | **Partial / verified** | Python-library adapter: computes the methane lower heating value from GRI-Mech 3.0 species enthalpies, 802.557 kJ/mol against the standard 802.3 kJ/mol (0.032 %), Mayer and ideal-gas residuals zero to machine precision, and the adiabatic flame temperature 2,224.6 K on 3.2.0 |
| OpenSees cantilever statics | **Partial / verified** | Python-library adapter: 10 elasticBeamColumn elements, 1 N tip load on a 1,000 × 10 × 10 mm steel cantilever, tip 1.9047619047612312 mm against `P L³/(3 E I)` = 1.9047619047619047 mm (3.5 × 10⁻¹³ relative) on OpenSeesPy 3.8.0.0 |
| RDKit molecular properties | **Partial / verified** | Python-library adapter: benzene from SMILES gives C₆H₆, 78.046950192 Da against 78.0469501914 Da from exact atomic masses (7.7 × 10⁻¹⁰ %) and 78.114 g/mol against the standard atomic weights (1.8 × 10⁻¹⁴ %) on 2026.9.2 |
| MuJoCo free fall | **Partial / verified** | Python-library adapter: a 1 kg mass dropped from 10 m for 100,000 steps at 10 µs reaches 5.094950949999747 m against `z₀ − ½ g t²` = 5.095 m (9.6 × 10⁻⁴ %) on 4.0.1 |
| EPANET pipe hydraulics | **Partial / verified** | Python-library adapter through WNTR: a 1 km × 300 mm pipe at C = 100 gives a 97.10618591308594 m junction head against Hazen-Williams 97.10614270189 m (4.4 × 10⁻⁵ %) on 1.5.0 |
| IfcOpenShell wall geometry | **Partial / verified** | Python-library adapter: an IFC4 wall 2 × 3 × 0.2 m is built through the API, re-read through `ifcopenshell.geom` and its 12 triangles enclose 1.2000000000000002 m³ against the analytic 1.2 m³ on 0.9.0.post1 |
| OCCT B-Rep booleans and mass properties | **Verified** | `/api/engines/benchmark` for `occt` cuts a 6 mm bore through a 40×30×20 mm box in pythonocc-core 8.0.1.2: volume 21,738.05328941535 mm³ against `a·b·c − πr²h` = 21,738.053289415348 mm³ (1.7 × 10⁻¹⁴ %), surface area within 1.6 × 10⁻¹⁴ % and the centroid at the box centre. `/api/engines/run` also reads a submitted STEP file (`occt_step`) with OCCT's own `STEPControl_Reader`: the adapter's holed box exported to AP214 round-trips to 21,738.05328941527 mm³ (3.5 × 10⁻¹³ %) as one valid solid in 323–464 ms |
| OpenDSS distribution power flow | **Verified** | `/api/engines/benchmark` for `opendss` solves a 12.47 kV three-phase feeder through OpenDSSDirect 0.9.4: load bus 0.999356359442962 pu against the quadratic root 0.9993562956388551 pu (6.4 × 10⁻⁶ %), losses 0.6439117296954501 kW against `3 I² R` = 0.643911805562509 kW |
| MODFLOW 6 groundwater flow | **Verified** | `/api/engines/benchmark` for `modflow` runs FloPy 3.12.0 with `mf6` 6.8.1 on a ten-cell confined aquifer: heads reproduce the linear profile to 1.4 × 10⁻¹⁴ m and the 111.11111111111144 m³/day boundary inflow matches Darcy's law (111.11111111111111 m³/day) |
| SWMM stormwater routing | **Verified** | `/api/engines/benchmark` for `swmm` routes a 100 m × 0.5 m conduit on a 0.5 % grade through PySWMM 2.0.1 / SWMM 5.2.4: steady depth 0.21197301723800868 m (42.4 % of the diameter) against Manning's normal depth 0.211986104203291 m (6.2 × 10⁻³ %), flow 0.09999999999999978 m³/s against the 0.1 m³/s inflow |
| JSBSim standard atmosphere | **Partial / verified** | `/api/engines/benchmark` for `jsbsim` samples its atmosphere model at seven altitudes through the Python bindings 1.3.3 and matches the 1976 ISA closed form to 0.47 % at worst (pressure and density, from a 5,000 ft table), 0.057 % in temperature; trim and integrated flight paths are not benchmarked |
| OpenFOAM CFD (Couette flow) | **Verified** | `/api/engines/benchmark` for `openfoam` meshes and solves a planar Couette channel with `blockMesh` and `icoFoam` v2412: 1,600 cells at Re = 10, the mid-channel profile within 6.2 × 10⁻¹¹ m/s (6.2 × 10⁻⁷ % of the 10 mm/s wall speed) of the exact linear solution `u = U_wall y / h` |
| SU2 compressible ramp | **Verified** | `/api/engines/benchmark` for `su2` meshes a 1.2 m duct with a 10° compression ramp and runs `SU2_CFD` 8.5.0 in SI units at Mach 2: 21,600 triangles, ramp pressure ratio 1.704702 against the exact oblique-shock value 1.706579 (0.110 %) |
| EnergyPlus steady-state zone load | **Verified** | `/api/engines/benchmark` for `energyplus` runs a one-zone constant-temperature design day and compares the ideal-loads cooling rate with `G + ΣA·U·ΔT`: 1,381.068 W against 1,381.068 W (2.6 × 10⁻¹³ %) |
| OpenVSP geometry | **Verified** | `/api/engines/benchmark` for `openvsp` builds a sphere in `vspscript`, tessellates it 128 × 128 and compares the computed wetted area and volume with 4πr² and 4/3πr³: 0.011 % and 0.027 % |
| KiCad design rule check | **Verified** | `/api/engines/benchmark` for `kicad` runs `kicad-cli pcb drc` over two constructed boards; the three sub-rule gaps report exactly three clearance violations and the compliant board reports none |
| DWSIM | **Benchmark adapter** | `Automation3` builds and solves a pure-water flowsheet on the .NET runtime; the steam-tables enthalpy matches IAPWS-IF97 to 0.0048 %. `/api/engines/run` refuses for DWSIM with `501`: its only entry point is an in-process API call, so a job would be code inside the automating session rather than data the solver reads. The other nineteen adapted engines do run submitted jobs (see the row above); DWSIM is one of the two that refuse, with OpenSees. See `PR-008` |
| Regulatory certification / sign-off | **Absent** | `/api/report` returns a `DRAFT_NOT_RELEASED` report with measured volume and unassessed mass; no sign-offs are created |

## Agents and automation

| Capability | Status | Note and evidence |
|---|---|---|
| Task graphs, workflow templates, approvals | **Verified** | 16 templates; approval is opt-in and gated commands raise an approval request (`http_api` tests) |
| Honest refusal of unimplemented steps | **Verified** | CAD/CAM/export steps without adapters return `Unavailable`, mark the task failed and derive the workflow status; no fabricated toolpath, media or certificate payloads |
| Workflow provenance | **Verified** | Every task records `document_revision`; inspection reports measured volume, bounds and characteristic length. Solver inputs remain a fixed 38 m reference case (PR-010) |
| Iterative optimisation | **Partial** | Deterministic analytical mass/stress loop; `evidence_verified` is false and no compliance score is claimed |
| Geometry-to-solver binding | **Partial** | Where the body's geometry maps onto the solver's own vocabulary the input is derived from the active document: `POST /api/engines/job-template` builds a Gmsh `.geo` box over the document's axis-aligned bounds and an OpenVSP AngelScript ellipsoid spanning them, and `/api/engines/mesh-document`, `/api/engines/solve-document` and `/api/engines/thermal-document` mesh and solve the document's own exported surface (a 40×30×10 mm block meshes to 6,369 tetrahedra and conducts 600.0 W against `k A ΔT / L`). Every other job type returns the adapter's own case labelled `adapter_case` and says it is not the model, because a solid has no honest mapping to a thermal zone, a pipe network, a circuit or a mixture |

## Platform, security and delivery

| Capability | Status | Note and evidence |
|---|---|---|
| Identity and sessions | **Partial / demo only** | Login switches a local demo identity; `credential_verified` is false, SSO is refused, and shared instances refuse login (PR-004) |
| Token-gated sharing | **Verified** | Share mode binds `0.0.0.0` only with a token; 4 share assertions in `simulate.sh` |
| Audit trail | **Verified** | Double-round FNV-1a tamper-evident chain with integrity verification; exposed as traceability, not compliance |
| Collaboration presence, locks, comments | **Partial** | In-memory optimistic leases and comments; no CRDT merge or durable multi-user history |
| Persistence and recovery | **Verified (local single-user)** | Save/reopen, an autosave recovery snapshot that survives `kill -9`, and named revisions: `POST /api/revision` records the body under a name (blank names and case-insensitive duplicates refused), `POST /api/revision/restore` returns to it and `POST /api/revision/remove` deletes it; `scripts/full-check.py` checks record, duplicate, restore and delete in 12 assertions and recovery in 12 more. No revision diff or merge, and no durable multi-user history |
| Accessibility and contrast | **Verified** | 191/191 controls named; rendered-DOM contrast 0 failures in light and dark (`simulate.sh`) |
| Large-model performance | **Verified** | 10,092 triangles: import 638 ms, `/api/state` 9.3 ms, STL 3.3 ms, RSS 59 MB; headless frame sample 59.4 fps (SwiftShader) |
| Deterministic packaging, SBOM, CI | **Verified** | `scripts/package.sh`, licence policy, SBOM, advisories; CI green on `b4e342d` |
| Licensing, billing, entitlement provider | **Absent** | `cad-entitlements` is local policy only |
| Installer, code signing, update channel | **Absent** | Checksummed tarball only |

---

## What would change a status

1. PR-008: an engine adapter that executes and validates real output (or removal of the run UI).
2. PR-010: a document-geometry adapter that feeds the solvers, with the bound inputs recorded.
3. PR-004: a real identity provider before any hosted multi-user deployment.
4. Assembly support and durable collaboration history.
