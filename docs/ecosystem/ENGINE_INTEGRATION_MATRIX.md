# AtlasCAD Engine Integration Matrix

## Overview

> **Status correction (2026-12-05).** Rows below were previously marked `ADAPTED` without an
> execution adapter. Status now reflects what has actually run: `BUILT-IN / TESTED`, `BENCHMARK
> ADAPTER` (CalculiX, ngspice, Gmsh, pandapower, Cantera, OpenSees, RDKit, MuJoCo, EPANET,
> IfcOpenShell, OCCT, MODFLOW, OpenDSS, SWMM, JSBSim, OpenFOAM, SU2, EnergyPlus, OpenVSP,
> KiCad, DWSIM) or `NO ADAPTER`. `ngspice` also executes submitted `spice_netlist` decks,
> `calculix` submitted `calculix_input_deck` decks, `gmsh` submitted `gmsh_geo_mesh` scripts,
> `su2` submitted `su2_config` configurations, `energyplus` submitted `energyplus_case` cases and
> `openvsp` submitted `openvsp_script` scripts through `/api/engines/run`, while `pandapower`
> solves submitted `pandapower_network` JSON networks, `EPANET` and `SWMM` route their submitted
> `epanet_inp`/`swmm_inp` models, `RDKit` parses a submitted `rdkit_smiles` molecule, `OpenFOAM`
> runs a submitted `openfoam_case` directory, `MuJoCo` steps a submitted `mujoco_model`,
> `Cantera` equilibrates a submitted `cantera_mixture`, `KiCad` checks a submitted `kicad_pcb`
> board, `IfcOpenShell` reads a submitted `ifc_file` model, `OpenDSS` solves a submitted `opendss_circuit` script and `MODFLOW 6` runs a submitted `modflow_model` file set `JSBSim` integrates a submitted `jsbsim_aircraft` and `OCCT` reads a submitted `occt_step` exchange file; `OpenSees` and `DWSIM` refuse a job because their only entry point is an in-process API call. See [`INTEGRATION_PROGRESS.md`](INTEGRATION_PROGRESS.md).

This matrix defines the integration status, primary capabilities, execution model, input/output data formats, and resource limits for all open-source engineering engines within AtlasCAD.

---

## Engineering Engine Matrix

| Engine Name | Engineering Discipline | Primary Capabilities | Execution Model | Input Formats | Output Formats | Resource Ceiling | Status |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **truck** | Mechanical CAD | Parametric B-Rep solid modeling, booleans, tessellation | In-Process (Rust) | JSON, Part B-Rep | Triangulated Mesh, STL | Standard RAM | **BUILT-IN / TESTED** |
| **Built-in CAE** | Mechanical CAE | Voxel & tetrahedral FEA, linear static, modal, thermal | In-Process (Rust) | Triangulated Mesh, Material | Stress/Displacement Fields | Multi-threaded | **BUILT-IN / TESTED** |
| **Built-in CAM** | Manufacturing | 3-axis CNC contouring, pocketing, facing, toolpath simulation | In-Process (Rust) | 2D Profile / Mesh, Tool Library | G-code (LinuxCNC, GRBL, Mach3) | Fast stack | **BUILT-IN / TESTED** |
| **Open CASCADE (OCCT)**| Mechanical CAD | STEP AP242, IGES exchange, advanced fillets, curvature | C ABI / CLI worker | STEP, IGES, BREP | STEP, IGES, STL, glTF | Configurable | **BENCHMARK ADAPTER + job execution** (`occt_step`) |
| **Gmsh** | Multiphysics Mesh | 2D/3D Delaunay, frontal tetrahedral mesh generation | Process-Isolated Subprocess | STEP, GEO, STL | MSH, VTK, INP | 4 Cores, 8 GB | **BENCHMARK ADAPTER + JOB EXECUTION** (`gmsh_geo_mesh`) |
| **CalculiX (`ccx`)** | Structural FEA | Non-linear static, dynamic contact, cyclic plasticity | Process-Isolated Subprocess | CalculiX `.inp` | FRD, DAT, VTK | 8 Cores, 16 GB | **BENCHMARK ADAPTER + job execution** (`calculix_input_deck`) |
| **OpenFOAM** | Fluid Dynamics (CFD)| Incompressible/compressible Navier-Stokes, k-epsilon turbulence | Process-Isolated Subprocess | BlockMesh/SnappyHexMesh Case | OpenFOAM field data, VTK | Multi-core MPI | **BENCHMARK ADAPTER + job execution** (`openfoam_case`) |
| **SU2** | Aerodynamics | Transonic airfoil analysis, Euler/RANS, lift/drag polar | Process-Isolated Subprocess | `.su2` mesh, `.cfg` config | Surface CSV, Flow VTU | Multi-core | **BENCHMARK ADAPTER + JOB EXECUTION** (Mach 2 ramp; `su2_config`) |
| **IfcOpenShell** | Architecture & BIM | IFC2x3 / IFC4 OpenBIM parsing, geometric decomposition | Process-Isolated / C ABI | `.ifc`, `.ifcxml` | Wavefront OBJ, glTF, JSON | 4 GB RAM | **BENCHMARK ADAPTER + job execution** (`ifc_file`) |
| **OpenSees** | Civil & Structural | Non-linear frame analysis, seismic response spectra | Process-Isolated CLI | OpenSees Tcl / Python script | Displacement time-history | 2 Cores | **BENCHMARK ADAPTER** |
| **EnergyPlus** | Building Physics | Whole-building annual energy consumption, HVAC thermal | Process-Isolated CLI | EnergyPlus epJSON/IDF | CSV, SQL results | Single-thread | **BENCHMARK ADAPTER + JOB EXECUTION** (steady-state zone load; `energyplus_case`) |
| **ngspice** | Electronics / ECAD | Transient, AC small-signal, DC operating point SPICE | C ABI / Process-Isolated | SPICE Netlist (`.cir`) | Raw vector data, CSV | Fast stack | **BENCHMARK ADAPTER + job execution** (`spice_netlist`) |
| **KiCad CLI** | Electronics / ECAD | PCB design rule check (DRC), Gerber generation | Process-Isolated CLI | `.kicad_pcb`, `.kicad_sch` | Gerber, Excellon drill | 2 GB RAM | **BENCHMARK ADAPTER + job execution** (`kicad_pcb`) |
| **pandapower** | Electrical Power | Balanced 3-phase AC load flow, short circuit calculation | Python Subprocess IPC | JSON grid topology | Bus voltages, branch loads | 2 GB RAM | **BENCHMARK ADAPTER + job execution** (`pandapower_network`) |
| **OpenDSS** | Electrical Power | Distribution feeder simulation, PV/storage hosting capacity | C ABI / Subprocess | OpenDSS script | Line losses, profile charts | 4 GB RAM | **BENCHMARK ADAPTER + job execution** (`opendss_circuit`) |
| **Cantera** | Chemical Engineering| Gas-phase kinetics, equilibrium, 1D laminar flames | Python / C++ Bridge | YAML / CTI mechanism | Species mole fractions | Single-thread | **BENCHMARK ADAPTER + job execution** (`cantera_mixture`) |
| **DWSIM** | Chemical Engineering| Steady-state chemical process flowsheets, distillation | Process-Isolated CLI | DWSIM flowsheet XML | Stream compositions, enthalpy | 4 Cores, 8 GB | **BENCHMARK ADAPTER** (IAPWS-IF97 enthalpy) |
| **RDKit** | Molecular Modeling | 2D SMILES parsing, 3D conformer generation, MMFF94 forcefield | C++ ABI / Subprocess | SMILES, SDF, MOL | PDB, 3D MOL coordinates | 2 GB RAM | **BENCHMARK ADAPTER + job execution** (`rdkit_smiles`) |
| **OpenVSP** | Aerospace | Parametric aircraft geometry, vortex lattice aerodynamics | Process-Isolated CLI | `.vsp3`, `.vspscript` | Aero polar data, STL | 4 Cores | **BENCHMARK ADAPTER + JOB EXECUTION** (sphere area and volume; `openvsp_script`) |
| **JSBSim** | Aerospace | 6-DOF atmospheric flight dynamics simulation | C++ / CLI Subprocess | Flight dynamics model XML | State telemetry CSV | Real-time | **BENCHMARK ADAPTER + job execution** (`jsbsim_aircraft`) |
| **MuJoCo** | Robotics | Articulated multibody contact physics, forward/inverse dynamics | C ABI / Native Wrapper | MJCF XML, URDF | Generalized coordinates $q$, $\tau$ | 60 FPS real-time | **BENCHMARK ADAPTER + job execution** (`mujoco_model`) |
| **EPANET** | Environmental | Water distribution hydraulics, water age, chlorine decay | C ABI / Process-Isolated | EPANET `.inp` | Junction pressures, pipe flows | Fast stack | **BENCHMARK ADAPTER + job execution** (`epanet_inp`) |
| **EPA SWMM** | Environmental | Stormwater urban catchment runoff, sewer routing | C ABI / Process-Isolated | SWMM `.inp` | Hydrographs, overflow volume | Fast stack | **BENCHMARK ADAPTER + job execution** (`swmm_inp`) |
| **MODFLOW** | Geoscience | 3D finite-difference groundwater flow & head calculation | Process-Isolated Subprocess | MODFLOW 6 package files | Head arrays, cell budgets | 4 GB RAM | **BENCHMARK ADAPTER + job execution** (`modflow_model`) |
