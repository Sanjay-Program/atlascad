# AtlasCAD Engineering Engine Benchmarks

This page records **only** benchmarks that were actually run on the development host against an
installed solver. Every row names the case, the measured value, the closed-form reference and the
command that produced it. The previous version of this page listed timings, memory figures and
"verified" results for kernels, CAM and engines that were never executed; those rows were removed
rather than reworded, because no measurement backed them.

## How a benchmark is produced

Every adapted engine is exercised through the same HTTP endpoint:

```bash
# point at the installed binaries and interpreter (or put them on PATH)
export ATLAS_CCX=/path/to/ccx
export ATLAS_NGSPICE=/path/to/ngspice
export ATLAS_GMSH=/path/to/gmsh
export ATLAS_PYTHON=/path/to/python # with pandapower and cantera installed
cargo run -p cad-studio -- --new /tmp/bench.zcad --listen 127.0.0.1:7781

curl -s -X POST http://127.0.0.1:7781/api/engines/benchmark \
  -H 'content-type: application/json' -H 'Origin: http://127.0.0.1:7781' \
  -d '{"engine_id":"ngspice"}'
```

The adapter writes the deck/netlist/script into a temporary directory, runs the real solver with a
timeout, parses the solver's own output and compares it with the closed-form answer. CalculiX,
ngspice, Gmsh, OpenFOAM, SU2, EnergyPlus, OpenVSP and KiCad are run as processes, and DWSIM runs inside a separate
.NET process; pandapower, Cantera, OpenSees, RDKit, MuJoCo, EPANET,
IfcOpenShell, OCCT, MODFLOW, OpenDSS, SWMM and JSBSim are libraries, so their adapters run a fixed
script in the separate interpreter named by `ATLAS_PYTHON` and parse the JSON it prints. MODFLOW additionally needs the
`mf6` executable, found from `ATLAS_MF6`, `MF6_EXE`, the interpreter's own `bin` directory or
`PATH`.
When the solver or module is absent the endpoint returns `501` with "no solver was run"; it never
synthesises a score.

## Measured 2026-11-27 (OCCT, MODFLOW, OpenDSS, SWMM, JSBSim and OpenFOAM rows: 2026-11-29; SU2: 2026-12-02; EnergyPlus, OpenVSP and KiCad: 2026-12-04; DWSIM: 2026-12-04)

| Engine | Version | Case | Measured | Closed-form reference | Deviation | Wall time | Provenance |
| --- | --- | --- | --- | --- | --- | --- | --- |
| CalculiX `ccx` | 2.23 | Uniaxial tension bar, 100 × 10 × 10 mm, E = 210 GPa, ν = 0.3, 100 N; 45 nodes, 16 C3D8 | Axial extension 0.0004742666 mm | `F L / (A E)` = 0.0004761905 mm | 0.404 % | 40–60 ms | `fnv1a64-6221fbfc274608d5` |
| ngspice | 41 | RC low-pass step, R = 1 kΩ, C = 1 µF, 1 V step; 526 timepoints, probes at 0.1/0.5/1/2/3/5 ms | 0.095153 V at 0.1 ms … 0.993262 V at 5 ms | `1 − exp(−t/RC)`, τ = 1 ms | 0.0101 % max | 20 ms | `fnv1a64-0e0692edd2cc5a45` |
| Gmsh | 4.15.2 | 10 × 10 × 10 mm cube, element size 2–4 mm, one thread, MSH 2.2 | 234 nodes, 1,190 elements, 726 tetrahedra summing to 999.9999999999983 mm³ | Cube volume 1,000 mm³ | 1.7 × 10⁻¹³ % | 100 ms | `fnv1a64-31b1646a103d6bad` |
| Gmsh | 4.15.2 | Active document meshed through `/api/engines/mesh-document`: 40 × 30 × 10 mm block, 3,072 subdivided surface triangles, target 3.33 mm | 1,875 nodes, 9,441 elements, 6,369 tetrahedra summing to 12,000.000000000004 mm³ | Document volume 12,000 mm³ | 3.0 × 10⁻¹⁴ % | 502 ms | `fnv1a64-d6cb0adcaf63b24e` |
| CalculiX `ccx` | 2.23 | Active document solved through `/api/engines/solve-document`: the 6,369-tetrahedron mesh above, 2 MPa on its 1,200 mm² top face, base clamped | 2,400.000018 N clamped reaction for 2,400.0 N applied (7.5 × 10⁻⁷ % residual), maximum axial displacement 1.0793 × 10⁻⁴ mm | Uniaxial `P L / E` for the free bar = 9.5238 × 10⁻⁵ mm | 13.3 % (see note) | 181 ms | `fnv1a64-240e2a2746434c89` |
| CalculiX `ccx` | 2.23 | Active document solved for steady conduction through `/api/engines/thermal-document`: the 6,369-tetrahedron mesh, 0 °C on the lowest face and 100 °C on the 1,200 mm² highest face | 600.0 W conducted at the cold face, linear profile residual 4.98 × 10⁻⁶ % | `k A ΔT / L` with k = 0.05 W/(mm·K) = 600.0 W | 0.0 % | 120 ms | `fnv1a64-0aa77a6deda2c315` |
| pandapower | 3.2.1 | Two-bus network: 1 pu slack, 1 km line 0.1 + j0.1 Ω/km, 1 MW constant-power load on a 1 MVA / 1 kV base | Receiving bus 0.8798668869081245 pu in 5 Newton iterations, 0.1292 MW line loss | High-voltage root of `|V|² = Re(V) − R P`, `Im(V) = −X P`: 0.8798668869081243 pu | 2.5 × 10⁻¹⁴ % | 985 ms | `fnv1a64-6001a60b63b81aa2` |
| Cantera | 3.2.0 | GRI-Mech 3.0: CH₄ + 2 O₂ → CO₂ + 2 H₂O(g) at 298.15 K; stoichiometric CH₄/air equilibrium at 1 atm | LHV 802.557 kJ/mol CH₄; flame temperature 2,224.6 K; `|cp − cv − R| / R` and `|ρ − pM/(RT)| / ρ` both 0.0 | Standard LHV of methane 802.3 kJ/mol | 0.032 % | 261 ms | `fnv1a64-b59124b2db7db41d` |
| OpenSeesPy | 3.8.0.0 | Cantilever, 1,000 mm × 10 × 10 mm, E = 210 GPa, 10 elasticBeamColumn elements, 1 N tip load | Tip displacement 1.9047619047612312 mm | `P L³ / (3 E I)` = 1.9047619047619047 mm | 3.5 × 10⁻¹³ relative | 161 ms | `fnv1a64-02f7c5625f8f5cba` |
| RDKit | 2026.9.2 | Benzene from SMILES `c1ccccc1`: formula, monoisotopic mass and average molecular weight | C₆H₆, 78.046950192 Da, 78.114 g/mol | Exact masses of ¹²C and ¹H (78.0469501914 Da); standard atomic weights (78.114 g/mol) | 7.7 × 10⁻¹⁰ % and 1.8 × 10⁻¹⁴ % | 261 ms | `fnv1a64-362c3084ea8bf05f` |
| MuJoCo | 4.0.1 | 1 kg point mass dropped from 10 m, 100,000 steps at 10 µs | Height after 1 s: 5.094950949999747 m | `z₀ − ½ g t²` = 5.095 m | 9.6 × 10⁻⁴ % (the integrator's truncation error) | 424 ms | `fnv1a64-77cd23226526a177` |
| EPANET via WNTR | 1.5.0 | 1 km × 300 mm pipe at C = 100 between a 100 m reservoir and a 0.05 m³/s junction demand | Junction head 97.10618591308594 m, flow 0.05000000074505806 m³/s | Hazen-Williams head loss with EPANET's SI coefficient (10.667, exponents 1.852/4.871): 97.10614270189 m | 4.4 × 10⁻⁵ % | 1,145 ms | `fnv1a64-f110245f506efa0f` |
| IfcOpenShell | 0.9.0.post1 | IFC4 wall 2 × 3 × 0.2 m built through the API, re-read through `ifcopenshell.geom` | 1.2000000000000002 m³ from 8 vertices and 12 triangles | `length × height × thickness` = 1.2 m³ | 0.0 % (identical float) | 423 ms | `fnv1a64-f896a20ed70abaad` |
| OCCT via pythonocc-core | 8.0.1.2 | 40 × 30 × 20 mm box cut by a 6 mm-radius through-bore with `BRepAlgoAPI_Cut`, then `brepgprop.VolumeProperties` / `SurfaceProperties` | Volume 21,738.05328941535 mm³, area 5,727.787565803084 mm², centroid (20, 15, 10), `BRepCheck_Analyzer` valid | `a·b·c − πr²h` = 21,738.053289415348 mm³; box faces − 2 circles + bore wall = 5,727.787565803085 mm² | 1.7 × 10⁻¹⁴ % (volume) and 1.6 × 10⁻¹⁴ % (area) | 927 ms | `fnv1a64-254f15e74b24bff6` |
| OpenDSS via OpenDSSDirect | 0.9.4 | Three-phase 12.47 kV feeder, 1 km of 0.1 + j0.1 Ω line, 1 MW at unity power factor, source at a 1 GVA short-circuit level | Load bus 0.999356359442962 pu in 3 iterations, losses 0.6439117296954501 kW | Positive root of `|V_s|² = v² + 2(R P + X Q) + (R²+X²)|S|²/v²`: 0.9993562956388551 pu; `3 I² R` = 0.643911805562509 kW | 6.4 × 10⁻⁶ % (voltage), 1.2 × 10⁻⁵ % (losses) | 484 ms | `fnv1a64-565981e6e948296b` |
| MODFLOW 6 via FloPy | 3.12.0 (engine `mf6` 6.8.1) | Ten-cell single-layer confined aquifer, 100 m cells, 10 m thick, 100 m wide, K = 10 m/day, constant heads 100 m and 90 m at the two end cells | Heads 100.0 … 90.0 m matching the linear profile to 1.4 × 10⁻¹⁴ m; boundary inflow 111.11111111111144 m³/day | `h₀ + (hₙ − h₀) i/(n−1)` and Darcy `K b w Δh / L` = 111.11111111111111 m³/day | 1.4 × 10⁻¹³ % (heads), 2.9 × 10⁻¹³ % (flow) | 1,616 ms | `fnv1a64-f60ec06c748fea9a` |
| EPA SWMM via PySWMM | 2.0.1 (engine 5.2.4) | One 100 m × 0.5 m circular conduit on a 0.5 % grade, n = 0.013, free outfall, constant 0.1 m³/s dry-weather inflow, dynamic-wave routing for six simulated hours | Steady depth 0.21197301723800868 m (42.4 % of the diameter) after 359 reporting steps, flow 0.09999999999999978 m³/s | Manning's normal depth for the same discharge, by bisecting the partly-full central angle: 0.211986104203291 m | 6.2 × 10⁻³ % (depth), 2.2 × 10⁻¹³ % (flow) | 121 ms | `fnv1a64-575f7d4cb48e4b0e` |
| JSBSim (Python bindings) | 1.3.3 | Standard atmosphere sampled at 0, 5,000, 10,000, 15,000, 25,000, 36,089 and 45,000 ft through `atmosphere/T-R`, `P-psf`, `rho-slugs_ft3` and `a-fps` | Sea level 288.15 K, 101,325.54 Pa, 1.22501 kg/m³, 340.294 m/s; 45,000 ft 216.65 K, 14,816.5 Pa, 0.238246 kg/m³ | 1976 ISA: `T₀ − L h` and `p₀ (T/T₀)^(g/RL)` below 11 km, 216.65 K and `22 632.06 · exp(−g Δh/(R T))` above; density and sound speed from the ideal-gas law | 0.47 % (pressure and density), 0.057 % (temperature), 0.028 % (sound speed) | 141 ms | `fnv1a64-cc30642d2927221b` |
| SU2 `SU2_CFD` | 8.5.0 | Mach 2 Euler flow over a 10° compression ramp in a 1.2 m duct, 11,041 nodes / 21,600 triangles, 4,000 Roe iterations at CFL 10, `REF_DIMENSIONALIZATION= DIMENSIONAL` | Ramp-face pressure 172,728.88 Pa, `p₂/p₁` = 1.704702, uniform over the sampled stretch | Oblique shock: θ–β–M gives β = 39.3139° and the normal-shock jump `1 + 2γ/(γ+1)(M sin β)² − 1)` gives `p₂/p₁` = 1.706579 | 0.110 % | 145,000–167,000 ms | `fnv1a64-e97f4dcc22daa653` |
| EnergyPlus `energyplus` | 26.2.0-4bd7a1f26f | Five-metre-cube-adjacent box, 5 × 5 × 3 m, one 50 mm layer at 0.05 W/(m·K), fixed inside film 3 W/(m²·K) and outside film 25 W/(m²·K) at a constant 35 °C, 500 W internal gain, hold 24 °C, four timesteps per hour for 24 h | Last-hour ideal-loads cooling rate 1,381.067961 W, zone air 24.0 °C | Air balance `G + A·U·(T_out − T_set)` with `U = 1/(1/h_in + R + 1/h_out)` = 0.728155 W/(m²·K) over 110 m²: 1,381.067961 W | 2.6 × 10⁻¹³ % | 221–322 ms | `fnv1a64-bda2ac155e46901a` |
| OpenVSP `vspscript` | 3.57.1 | Sphere of radius 1 m built as an ellipsoid with three equal bounding-box lengths, tessellated 128 × 128, computed-component geometry read back from the results CSV | Wetted area 12.565032 m², volume 4.187657 m³ | `4πr²` = 12.566371 m² and `4/3πr³` = 4.188790 m³ | 0.011 % (area), 0.027 % (volume) | 321–423 ms | `fnv1a64-96a2987052e5f540` |
| KiCad `kicad-cli pcb drc` | 10.0.8 | Two boards, three track pairs on separate nets each, 0.25 mm wide: gaps 0.10/0.15/0.05 mm on the first, 0.75/2.00/0.30 mm on the second, default 0.20 mm clearance | 3 clearance violations on the first board, 0 on the second | One violation per gap below the 0.20 mm rule: 3 and 0 by construction | 0.0 % (count error) | 1,773–2,075 ms | `fnv1a64-4f964d1a34b73103` |
| DWSIM `Automation3` | 9.0.5 (on .NET 8.0.34) | A flowsheet created by `Automation3.CreateFlowsheet`, with Water, the Steam Tables (IAPWS-IF97) package and one material stream at 393.15 K, 101 325 Pa and 1 kg/s; then the same stream at 293.15 K | Mass enthalpy 2716.4707 kJ/kg at 120 °C and 84.0131 kJ/kg at 20 °C | IAPWS-IF97 tables at 0.1 MPa: 2716.6 kJ/kg superheated steam at 120 °C, 83.9 kJ/kg saturated liquid at 20 °C | 0.0048 % (steam), 0.13 % (liquid) | 4.5–10.8 s | `fnv1a64-d9eba6e59146f8f2` |
| OpenFOAM `icoFoam` | v2412 | Planar Couette flow: 100 mm × 10 mm channel, 40 × 40 × 1 cells, cyclic inlet/outlet, top wall moving at 10 mm/s, bottom at rest, ν = 1e-5 m²/s (Re = 10), 2,000 steps of 0.01 s | Mid-channel profile after 20 s in 1,600 cells; worst departure from the exact profile 6.2 × 10⁻¹¹ m/s | Fully developed Couette flow is exactly `u(y) = U_wall · y / h`, independent of the viscosity | 6.2 × 10⁻⁷ % of the wall speed | 33,614 ms | `fnv1a64-e44fce9f506deb60` |

Notes:

- The DWSIM case is built through the vendor's own automation API rather than from a file: the
  compound, the property package, the stream specification and the solve are all API calls, and
  every number the adapter compares was reported by the solver. The helper program is C#, compiled
  once into a cache directory by the .NET SDK and then executed, because DWSIM's assemblies are
  .NET-only. The first run pays the compile (about 6 s of the 10.8 s); later runs take 4.5 s and
  return byte-identical states.
- DWSIM's COM-facing `Automation` class needs the Windows forms assembly, and an *empty* flowsheet
  built by hand used to fail inside `Flowsheet2.Init()`. `Automation3` builds the same class with
  no UI and solves headless on Linux, which is what this adapter uses; the earlier refusal is
  recorded in `PR-008` rather than deleted.
- The EnergyPlus case fixes both film coefficients as inputs and uses one construction on all six
  faces, so the steady-state answer follows from the layer resistance rather than from EnergyPlus's
  convection correlations; the last hour of a 24 h constant design day is sampled, where the
  1.1 MJ/K envelope has settled. The solver is driven through an epJSON case because the IDD's
  positional field order changed between releases.
- The OpenVSP case measures a tessellated sphere, so its residual is tessellation, not physics: at
  128 × 128 the computed surface is inside the analytic sphere and the area and volume approach
  `4πr²` and `4/3πr³` from below. The vendor `.deb` is built for Ubuntu 24.04 and is linked against
  `libcminpack.so.1`, which Fedora does not ship; `ATLAS_OPENVSP_LIBS` points at a directory holding
  it.
- The KiCad case is a count, not a physical field: the expected numbers come from the gaps written
  into the boards and the clearance rule, so the check covers the board parser, the rule engine and
  the JSON report. `unconnected_items` are reported by the DRC but not counted, because the tracks
  intentionally end in mid-air.
- The CalculiX case is a patch test: a uniform axial stress state is captured exactly, so the
  deviation measures the process, units and parser rather than mesh convergence. The deck is small
  on purpose; it is not a structural certification case.
- The ngspice case is linear, so the deviation is transient-integrator error at the default
  trapezoidal settings with a 10 µs maximum step. It is not an AC or distortion analysis.
- The document solve clamps every degree of freedom on the lowest face, which suppresses Poisson
  contraction there. Its maximum axial displacement is therefore 13.3 % above the free-bar
  `P L / E` reference; the exact check for that run is equilibrium, where the clamped reactions
  match the applied force to 7.5 × 10⁻⁷ %. The prismatic patch case in the HTTP test reproduces
  `P L / E` within 5 %.
- The pandapower reference is solved independently in Rust from the same network constants; the
  solver is compared with it, not with its own previous output.
- The Cantera reference is the standard enthalpy of combustion of methane, not a Cantera run. The
  flame temperature is reported as computed and carries no accuracy claim.
- The OpenSees case is a linear-elastic beam under a tip point load, which the element formulation
  represents exactly; the deviation is solver round-off, not a discretisation study.
- The OpenFOAM case is a planar Couette profile, which the exact solution gives without a
  boundary layer or pressure gradient; it checks the mesh, the cyclic patches, the moving-wall
  condition and the solver loop, not turbulence modelling. The adapter runs `blockMesh` and
  `icoFoam` from an installation prefix (`ATLAS_OPENFOAM` or `icoFoam` on `PATH`) and sets
  `WM_PROJECT_DIR` for them. Its output is written to `log.*` files because icoFoam's per-step
  residual block overflows an stdout pipe.
- The JSBSim row covers its standard-atmosphere model only. JSBSim's trim solver rejects the bundled
  `c172x` and `A4` models in 1.3.3 ("udot does not appear to be trimmable"), so no trimmed flight
  path is claimed. The 0.47 % in the stratosphere is the 5,000 ft atmosphere table being
  interpolated instead of the exponential evaluated, not solver error.
- Wall times are single runs on a shared 8-core host and are indicative only.
- A provenance digest covers the adapter's own inputs and the parsed result. The JSBSim and
  OpenFOAM digests deliberately exclude the solver's verbose output, which carries scratch
  directory names and wall-clock times and would change on every run; both were re-run twice and
  produced the same digest each time.
- `provenance_hash` is FNV-1a over the deck/netlist plus the solver's output file. It is a content
  digest for reproducing a run, not a signature or a certification.

## Job execution through `/api/engines/run`

Benchmarks answer "can the engine run the case AtlasCAD ships with it"; `/api/engines/run` answers
"run this job". Nineteen engines have a general job adapter, six through the batch entry point their own
solver provides: `ngspice` with `job_type: "spice_netlist"` carrying a SPICE deck in
`parameters.netlist`, `calculix` with `job_type: "calculix_input_deck"` carrying an `*INP` deck in
`parameters.input_deck`, `gmsh` with `job_type: "gmsh_geo_mesh"` carrying a `.geo` script in
`parameters.geo`, and `su2` with `job_type: "su2_config"` carrying a `.cfg` in `parameters.config`
plus the mesh it names in `parameters.mesh`, `energyplus` with `job_type: "energyplus_case"`
carrying an `epJSON` case and an optional weather file, and `openvsp` with
`job_type: "openvsp_script"` carrying an AngelScript. Each is written to a private work directory and
run as `ngspice -b`, `ccx`, `gmsh -nt 1 -3 -format msh2`, `SU2_CFD`, `energyplus` or `vspscript`. The
response carries the solver's own exit code, its log and the files the run wrote.

Thirteen engines take their own data format rather than program text: `pandapower` with
`job_type: "pandapower_network"` carrying a JSON network of buses, external grids, lines and loads;
`epanet` with `job_type: "epanet_inp"` and `swmm` with `job_type: "swmm_inp"` carrying those
engines' own `.inp` models; `rdkit` with `job_type: "rdkit_smiles"` carrying a SMILES string;
`openfoam` with `job_type: "openfoam_case"` carrying a whole case directory as a JSON object of
case-relative path to file text; `mujoco` with `job_type: "mujoco_model"` carrying an MJCF model;
`cantera` with `job_type: "cantera_mixture"` carrying a mechanism name, a composition and the state
to hold fixed, `ifcopenshell` with `job_type: "ifc_file"` carrying an IFC STEP file, `kicad` with
`job_type: "kicad_pcb"` carrying a board, which its binary checks directly, and `opendss` with
`job_type: "opendss_circuit"` carrying a `.dss` script, and `modflow` with `job_type:
"modflow_model"` carrying a MODFLOW 6 file set, and `jsbsim` with `job_type: "jsbsim_aircraft"`
carrying an aircraft configuration file, and `occt` with `job_type: "occt_step"` carrying a STEP
exchange file. Each is written to
a private file (or, for OpenFOAM, a private directory) and handed to the engine, so the job carries
a network, a case, a model, a board or a molecule and never code.

Measured 2026-12-05 on ngspice 41:

| Job | Result |
| --- | --- |
| 1 kΩ/1 kΩ divider across 10 V, `.op` + `.print op v(out)` | `out` 5.000000e+00 V, `in` 1.000000e+01 V, `v1#branch` −5.00000e-03 A, exit 0, 20 ms, `fnv1a64-2372c9cf95273b50` |
| The same deck again | Same digest and same solved values |
| Unknown subcircuit (`X1 out 0 nope`) | `422`, `solver_failed`, exit code 1, `Error: unknown subckt: x1 out 0 nope` |
| Deck absent or over 256 KiB | `400`, `bad_request`, before any solver starts |
| `opensees` (no job adapter) | `501`, `unavailable`, `no execution adapter is installed for \`opensees\`` |

Measured 2026-12-05 on CalculiX 2.23:

| Job | Result |
| --- | --- |
| One C3D8 element, clamped bottom face, 25 N per tip node in x, `*NODE PRINT U` | `status: completed`, exit 0, 40 ms, six files (`.dat`, `.frd`, `.cvg`, `.sta`, `.12d`, `spooles.out`), `job.dat` 581 bytes, `fnv1a64-b53772cd1c39a885` |
| The same deck again | Same digest, same files |
| Element referencing undefined nodes | `422`, `solver_failed`, exit code 201, `*ERROR reading *ELEMENT: node 2 of element 1 is not defined` |
| Deck absent, empty, over 256 KiB, or not opening with `*` | `400`, `bad_request`, before any solver starts |
| `job_type: "static_fea"` on `calculix` | `501`, `unavailable`, message names `calculix_input_deck` |

Measured 2026-12-05 on Gmsh 4.15.2:

| Job | Result |
| --- | --- |
| `Box(1) = {0,0,0,10,10,10}`, `Mesh.CharacteristicLengthMax = 4`, `Mesh 3` | `status: completed`, exit 0, 100 ms, 337 nodes, 1,728 elements, 1,108 tetrahedra, `job.msh` 58,757 bytes, `fnv1a64-a694c830ca254a7a` |
| The same script again | Same digest, same mesh file |
| `Surface(1) = {1}` over an undefined curve loop | `422`, `solver_failed`, exit code 1, `Error : Unknown curve loop 1` |
| Script absent, empty, over 256 KiB, or containing no `;` statement | `400`, `bad_request`, before the mesher starts |

Gmsh writes its mesh deterministically: the same script produced a byte-identical `job.msh` on two
runs, which is what makes the digest stable. Its console log is excluded because it records the
start and stop wall-clock times and each meshing stage's duration.

Measured 2026-12-05 on SU2 8.5.0:

| Job | Result |
| --- | --- |
| Euler, Mach 0.5, `ITER= 5` on a 6-node / 4-triangle square with inlet, outlet, wall and far markers | `status: completed`, exit 0, 1.7 s, 5 history rows, `history.csv`/`restart.csv`/`surface.csv`, `fnv1a64-` digest stable across two runs |
| The same config and mesh again | Byte-identical CSV outputs and the same digest |
| `MARKER_HEATFLUX` on a wall with an Euler solver | `422`, `solver_failed`, exit code 1, `Euler solvers are only compatible with slip walls` |
| `config` or `mesh` absent, or a configuration with no `MESH_FILENAME` | `400`, `bad_request`, before the solver starts |
| `MESH_FILENAME= ../escape.su2` | `400`, `bad_request`: the mesh name must stay inside the job directory |

SU2 writes its CSV output deterministically — the same case produced byte-identical
`history.csv`, `restart.csv` and `surface.csv` on two runs — so the digest covers the configuration,
the mesh and `history.csv`. Its log prints a wall-clock time per iteration and is excluded.

Measured 2026-12-05 on EnergyPlus 26.2.0:

| Job | Result |
| --- | --- |
| The adapter's own design-day case (`design_day_case()`, 12,235 bytes), submitted as `energyplus_case` with no weather file | `status: completed`, exit 0, 301 ms, 24 report rows, `eplusout.csv` 1,282 B / `.end` 97 B / `.err` 1,563 B / `.shd` 1,377 B, 4 solver warnings, 0 severe, `fnv1a64-c21796d4a69113e6` |
| The same case again | Same digest; `eplusout.csv` is byte-identical |
| An `epJSON` object EnergyPlus does not know (`Bogus:Object`) | `422`, `solver_failed`, `EnergyPlus did not finish the case: ** Severe  ** <root> - Missing required property 'Building'.` |
| `epjson` absent, empty, over 256 KiB, or not a JSON object | `400`, `bad_request`, before the simulator starts |
| `epw` given and not starting with a `LOCATION` header | `400`, `bad_request`: the weather file is checked before it is written |

EnergyPlus writes `eplusout.csv` deterministically for the same case, so the digest covers the
submitted case, an optional weather file and that CSV. Its `.end` and `.err` files record the
elapsed time and wall-clock timestamps and are listed as artifacts but excluded.

Measured 2026-12-05 on OpenVSP 3.57.1:

| Job | Result |
| --- | --- |
| A 351-byte AngelScript building a 2 m ellipsoid, computing its component geometry and writing `comp.csv`, submitted as `openvsp_script` | `status: completed`, exit 0, 50 ms, one artifact (`comp.csv`, 836 B), no warnings, `fnv1a64-fecd1798d6961e0c` |
| The same script again | Same digest and same artifact size |
| `void main() { NoSuchFunction(); }` | `422`, `solver_failed`, exit code 1, `ReadExecute (1, 15) : ERR  : No matching symbol 'NoSuchFunction'` |
| `script` absent, empty, over 256 KiB, or defining no `void main` | `400`, `bad_request`, before the interpreter starts |

The script's *bytes* are not in the digest: OpenVSP stamps a geometry id that changes on every run
into `comp.csv`, so three runs of the same script wrote the same 836 bytes with three different
md5 sums. The digest covers the submitted script and the sizes of the files it wrote, and the
adapter's test asserts that size list is stable across runs.

Measured 2026-12-06 on pandapower 3.2.1:

| Job | Result |
| --- | --- |
| The adapter's own two-bus network, submitted as `pandapower_network` | `status: completed`, 1,515 ms, converged in 5 iterations, slack 1.0 pu, loaded bus 0.8798668869081245 pu (the exact quadratic root), 1.0 MW load, line losses 0.12917130661302922 MW, `fnv1a64-32221d9396dd96c2` |
| The same network again | Same digest and same voltages |
| A network with no external grid (`{"buses": [{"name": "a", "vn_kv": 1.0}], "loads": [{"bus": "a", "p_mw": 1.0}]}`) | `422`, `solver_failed`: pandapower cannot solve a network with no source |
| `network` absent, empty, over 256 KiB, not JSON, or declaring no buses | `400`, `bad_request`, before an interpreter starts |

Measured 2026-12-06 on EPANET/WNTR 1.5.0:

| Job | Result |
| --- | --- |
| The adapter's one-pipe `.inp` network, submitted as `epanet_inp` | `status: completed`, 1,146 ms, junction `J1` head 97.1062240600586 m and the same pressure, pipe `P1` flow 0.05000000074505806 m³/s at 0.7073515057563782 m/s, `fnv1a64-adca9110b58d3ff1` |
| The same model again | Same digest and same heads |
| A model with a junction and no reservoir or pipe | `422`, `solver_failed`: EPANET has no source to solve from |
| `network` absent, empty, over 256 KiB, or carrying no `[JUNCTIONS]` section | `400`, `bad_request`, before an interpreter starts |

Measured 2026-12-06 on EPA SWMM 5.2.4 (PySWMM 2.0.1):

| Job | Result |
| --- | --- |
| The adapter's single-conduit `.inp` model, submitted as `swmm_inp` | `status: completed`, 120 ms, 21,600 routing steps, junction `J1` depth 0.21193229003133884 m, outfall `O1` 0.2120137444446792 m, conduit `C1` flow 0.09999999999999978 m³/s, engine version 5.2.4, `fnv1a64-ab48d469b0ccc154` |
| The same model again | Same digest and same depths |
| `network` absent, empty, over 256 KiB, or carrying no `[JUNCTIONS]`/`[CONDUITS]` section | `400`, `bad_request`, before an interpreter starts |

Measured 2026-12-06 on RDKit 2026.9.2:

| Job | Result |
| --- | --- |
| Benzene `c1ccccc1`, submitted as `rdkit_smiles` | `status: completed`, 202 ms, formula C6H6, canonical SMILES `c1ccccc1`, exact mass 78.046950192 Da, average mass 78.11399999999999 g/mol, 6 heavy atoms, 1 ring, `fnv1a64-80a6c046f84b6076` |
| Ethanol `CCO` | `status: completed`, C2H6O, exact mass 46.0418647 Da, 3 heavy atoms, 0 rings |
| A string RDKit cannot parse (`not a molecule`) | `422`, `solver_failed`, `RDKit could not parse 'not a molecule' as SMILES` |
| `smiles` absent, empty, over 256 KiB, or spanning more than one line | `400`, `bad_request`, before an interpreter starts |

Measured 2026-12-06 on OpenFOAM 2412 (the Couette case run to 2 s, so the run is short):

| Job | Result |
| --- | --- |
| The adapter's own Couette case (8 files, 3,009 bytes), submitted as `openfoam_case` with `endTime 2` and `writeInterval 200` | `status: completed`, 3,660 ms, `blockMesh` then `icoFoam` both exit 0, 1,600 cells, 14 files written (`2/U` 57,943 B, `2/p` 26,910 B, `2/phi` 53,136 B, the mesh and the `2/uniform` bookkeeping), `fnv1a64-2994d55f4353e84e` |
| The same case again | Same digest and the same file list with the same sizes |
| `application noSuchSolver;` | `422`, `solver_failed`, `the installation has no \`noSuchSolver\` in …/bin` |
| A case with a `../x` key | `400`, `bad_request`: the key is not a relative path inside the case directory |
| A case with no `system/controlDict` | `400`, `bad_request`, before an interpreter starts |

The case is written to a private directory, `blockMesh` runs first only when the case carries a
`system/blockMeshDict`, and the solver is the `application` its `system/controlDict` names. The
digest covers the submitted dictionaries, each tool's exit code and the names and sizes of the files
written; the tool logs are excluded because `icoFoam` prints a per-step residual block with
wall-clock timings.

Measured 2026-12-06 on MuJoCo 4.0.1:

| Job | Result |
| --- | --- |
| The adapter's free-fall model, submitted as `mujoco_model` | `status: completed`, 899 ms, `nbody` 2, `nq` 7, `nv` 6, 100,000 steps at 1e-5 s, simulated time 0.9999999999980838 s, `qpos[2]` 5.094950949999747 m against `z₀ − ½ g t²` 5.095 m, `fnv1a64-f2734ffc85717c79` |
| The same model again | Same digest and same `qpos` |
| `<mujoco><worldbody></mujoco>` | `422`, `solver_failed`, MuJoCo's own `ValueError: XML parse error 14` |
| A string that is not MJCF | `400`, `bad_request`: the model must carry a `<mujoco>` element and its close |

The model is stepped for one simulated second at its own `timestep`, capped at 200,000 steps, so a
model with a coarse timestep runs fewer steps rather than for longer.

Measured 2026-12-06 on Cantera 3.2.0:

| Job | Result |
| --- | --- |
| The adapter's mixture (`gri30.yaml`, `CH4:1, O2:2, N2:7.52`, 298.15 K, 1 atm, `HP`), submitted as `cantera_mixture` | `status: completed`, 362 ms, equilibrium temperature 2,224.6173595315595 K at 101,325 Pa, density 0.1502599834960151 kg/m³, mean molar mass 27.429395166565197 g/mol, products N₂ 0.708609, H₂O 0.183493, CO₂ 0.085402, CO 0.008953, O₂ 0.004605, H₂ 0.003592, `fnv1a64-64d42265d5dabed0` |
| The same mixture again | Same digest and same temperature |
| A composition the mechanism does not contain (`XX:1`) | `422`, `solver_failed`, Cantera's own error text |
| `../../etc/passwd` as the mechanism | `400`, `bad_request`: a mechanism is a name in Cantera's data directory, not a path |
| No `composition`, or a non-positive `temperature_k` | `400`, `bad_request`, before an interpreter starts |

Measured 2026-12-06 on KiCad 10.0.8 (the Flatpak build):

| Job | Result |
| --- | --- |
| The adapter's 988-byte board (three track pairs under the 0.20 mm clearance), submitted as `kicad_pcb` | `status: completed`, 825 ms, exit 0, 3 `clearance` errors at 0.05 / 0.10 / 0.15 mm actual gap, 6 `track_dangling` warnings for its floating ends, `fnv1a64-857208843ec8fedd` |
| The same board three times | Same digest and byte-identical violation list |
| The compliant board | No `clearance` finding at all |
| A `.kicad_sch` file, or a board whose parentheses do not balance | `400`, `bad_request`, before the checker starts |

The checker runs its rules in parallel, so the report's order changes between identical runs; the
findings are sorted by type, severity and description before they are returned and digested, which
is why the digest is stable without any finding being dropped. Only the reported findings are
covered — a finding's coordinates and item ids carry session-specific uuids.

Measured 2026-12-06 on IfcOpenShell 0.9.0.post1:

| Job | Result |
| --- | --- |
| The adapter's IFC4 wall (1,334 bytes), submitted as `ifc_file` | `status: completed`, 406 ms, 23 entities, `IfcWall` once, 1 product meshed, 12 triangles, volume 1.2000000000000002 m³, bounds 2.0 × 0.2 × 3.0 m, `fnv1a64-55a123b05155f03d` |
| The same model again | Same digest and same counts |
| `#1=NOTANENTITY('x');` | `422`, `solver_failed`, IfcOpenShell's own parser error |
| A file that is not a STEP physical file | `400`, `bad_request`, before the library reads it |

The file is passed to IfcOpenShell exactly as submitted, so the library's reader decides what is a
model; the volume is the mesher's triangles, not a formula. A model with more than 200 products
meshes the first 200 and says so in its warnings.

Measured 2026-12-07 on JSBSim 1.3.3:

| Job | Result |
| --- | --- |
| The adapter's 2,000 lb aircraft with no lift and no drag, submitted as `jsbsim_aircraft` | `status: completed`, 101 ms, aircraft loaded by name, 121 steps of 1/120 s to 1.0083 s, final altitude 983.6895 ft (fall 16.3105 ft against ½ g t² = 16.3563 ft, 0.28 %), 32.3518 ft/s against g t = 32.4421 ft/s (0.28 %), Mach 0.0291, `fnv1a64-912018ace948786a` |
| The same aircraft again | Same digest and same state |
| Text that is not an `<fdm_config>` file | `400`, `bad_request`: there is no aircraft to load |
| A configuration whose `<fdm_config>` has no usable `name` | `400`, `bad_request`: JSBSim loads an aircraft by name |
| A configuration with empty `<metrics>` and `<mass_balance>` | `422`, `solver_failed`: the engine rejects it |

The gap against free fall is the engine's own first-order integration at its 1/120 s step, not a
missing force: the run's speed and its fall are both 0.28 % below the continuous solution.

Measured 2026-12-07 on MODFLOW 6 6.8.1 (FloPy 3.12.0):

| Job | Result |
| --- | --- |
| The benchmark's confined aquifer, written by FloPy into nine files (2,138 bytes) and submitted as `modflow_model` | `status: completed`, 747 ms, normal termination, no convergence failures, 10 heads from 100 m to 90 m along the linear profile, `atlas.hds` and `atlas.cbc` written, `fnv1a64-54e52fb72e233993` |
| The same file set again | Same digest and same heads |
| A file set with no `mfsim.nam` | `400`, `bad_request`: `mf6` is run on the simulation name file |
| A `mfsim.nam` whose `EXCHANGES` block is missing | `422`, `solver_failed`, quoting MODFLOW's own `ERROR REPORT` |

The submitted files are exactly the text `mf6` reads from disk, and the heads come back from the
head file the solver wrote, not from a recomputation.

Measured 2026-12-07 on OCCT 8.0.1.2 (pythonocc-core):

| Job | Result |
| --- | --- |
| The adapter's holed box exported to AP214 STEP by OCCT's own writer (19,028 bytes, 434 entities), submitted as `occt_step` | `status: completed`, 323–464 ms, 1 root transferred, 1 solid, `BRepCheck_Analyzer` valid, volume 21,738.05328941527 mm³ against `a·b·c − πr²h` = 21,738.053289415348 mm³ (3.5 × 10⁻¹³ %), area 5,727.7875658031335 mm² against 5,727.787565803085 mm² (8.4 × 10⁻¹³ %), centroid (19.99999999999998, 14.999999999999996, 10.0) mm, bounds the 40 × 30 × 20 mm envelope OCCT's `Bnd_Box` reports, `fnv1a64-11772fd6ff1b59cb` |
| The same file again | Same digest and same properties |
| Text without the `ISO-10303-21;` … `END-ISO-10303-21;` envelope | `400`, `bad_request`: there is no exchange file to read |
| A file whose data section holds `#1 = ;` | `422`, `solver_failed`, OCCT's reader reporting a failure status |

The file is written to a private directory and read by OCCT's own `STEPControl_Reader`, so the
kernel's reader decides what is a model; the volume, area and centroid are its geometric-properties
results on the transferred shape, not a recomputation. `Bnd_Box` returns its bounds with a
1 × 10⁻⁷ mm gap, which is the box's own convention for a shape's envelope.

Measured 2026-12-06 on OpenDSSDirect 0.9.4:

| Job | Result |
| --- | --- |
| The adapter's feeder as `.dss` commands (329 bytes), submitted as `opendss_circuit` | `status: completed`, 507 ms, converged after 2 iterations, buses `sourcebus` and `load`, load nodes `load.1`–`load.3` at 0.999356359 pu, losses 0.6439117296929471 kW and 0.4447236187126856 kvar, source draw −1000.6439107870726 kW, `fnv1a64-45d0083be21ab356` |
| The same script again | Same digest and same node voltages |
| A script with `New Linecode` but no `New Circuit` | `400`, `bad_request`: there is nothing to solve |
| `NoSuchCommand foo` | `422`, `solver_failed`, OpenDSSDirect's own command-processor error |

The script is compiled by OpenDSS's own command processor from a private file, so it is exactly
what a caller would type at the prompt; the node voltages, losses and source power are the
circuit's results, not a recomputation.

The digest covers the submitted input and its data files. For ngspice that is every file the deck
wrote except the log; for CalculiX it is `job.dat` and `job.frd`; for Gmsh it is the `.msh` it wrote;
for SU2 it is the configuration, the mesh and `history.csv`; for EnergyPlus it is the case, the
weather file and `eplusout.csv`; for OpenVSP it is the script and the sizes of the files it wrote.
The records that change on every otherwise identical run are excluded — ngspice's log carries
wall-clock timestamps and free-memory figures, CalculiX's `.frd` header carries the date, time, host
and directory, Gmsh's log carries start/stop times and stage durations, and SU2's log carries
per-iteration timings. A deck that writes a
`wrdata` file therefore gets a digest over both the deck and that waveform, and a deck that only
prints to the log gets a digest over the deck alone.

## Generated status

[`ENGINE_STATUS.md`](ENGINE_STATUS.md) is produced by `scripts/engine-status.py` against a running
server: it calls `/api/engines/health` and `/api/engines/benchmark` for all 24 registered engines
and records what came back, including refusals. It is a snapshot of one host, and it is the table to
trust when this page and it disagree.

## Not measured

Every registry entry has a benchmark adapter, so there is no engine without a measured row. What is
still unmeasured: memory ceilings and hardware-GPU frame times (the headless frame-time figure on
SwiftShader is recorded in PR-009 of the remediation backlog), a second independent reference for
the CalculiX document solve, and job execution for OpenSees and DWSIM, whose only entry
point is an API call: a job would have to be code run inside the process that owns the session, not
a file the solver reads, so those two refuse with `501` and name no job type they cannot honour.
