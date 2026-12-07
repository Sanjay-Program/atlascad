# AtlasCAD — Upstream Repository Registry

## Verified Canonical Repositories


> **Status correction (2026-12-05).** `ADAPTED` previously meant only "source identified".
> Twenty-one external projects now have execution adapters (benchmark scope); every row without an
> adapter says `NO ADAPTER`. Job execution through `/api/engines/run` is wired for whole solver
> inputs (ngspice `spice_netlist`, CalculiX `calculix_input_deck`, Gmsh `gmsh_geo_mesh`, SU2
> `su2_config`, EnergyPlus `energyplus_case`, OpenVSP `openvsp_script`) and for the engines whose own
> data format is the entry point (pandapower `pandapower_network`, EPANET `epanet_inp`, SWMM
> `swmm_inp`, RDKit `rdkit_smiles`).
> See [`../ecosystem/INTEGRATION_PROGRESS.md`](../ecosystem/INTEGRATION_PROGRESS.md).

| Engine ID | Canonical Upstream Repository | Pinned Release / Commit | Primary Language | License | Target Integration Path | Current Status |
|:---|:---|:---|:---|:---|:---|:---|
| **truck** | `https://github.com/ricosjp/truck` | `0.6.0` (`78d699b`) | Rust | Apache-2.0 | Pure Rust crate in workspace | **BUILT-IN / TESTED** |
| **cad-cae** | Internal / AtlasCAD | `0.1.0` | Apache-2.0 / MIT | Rust | In-process native solver | **BUILT-IN / TESTED** |
| **cad-cam** | Internal / AtlasCAD | `0.1.0` | Apache-2.0 / MIT | Rust | In-process native toolpath | **BUILT-IN / TESTED** |
| **occt** | `https://github.com/Open-Cascade-SAS/OCCT` | `7.8.0` | C++ | LGPL-2.1 w/ exception | C ABI / CLI worker service | **BENCHMARK ADAPTER + job execution** (`occt_step`) |
| **solvespace** | `https://github.com/solvespace/solvespace` | `v3.1` | C++ | GPL-3.0 | Process-isolated CLI worker | **NO ADAPTER** |
| **manifold** | `https://github.com/elalish/manifold` | `v2.5.1` | C++ | Apache-2.0 | C ABI / WASM module | **RESEARCHED** |
| **gmsh** | `https://gitlab.onelab.info/gmsh/gmsh` | `4.13.1` | C++ | GPL-2.0+ | Process-isolated CLI adapter | **BENCHMARK ADAPTER** |
| **calculix** | `https://github.com/Dhondtguido/CalculiX` | `v2.21` | C / Fortran | GPL-2.0 | Process-isolated worker (`ccx`) | **BENCHMARK ADAPTER** |
| **openfoam** | `https://github.com/OpenFOAM/OpenFOAM-dev` | `v11` | C++ | GPL-3.0 | Case generator + runner subprocess | **BENCHMARK ADAPTER + job execution** (`openfoam_case`) |
| **su2** | `https://github.com/su2code/SU2` | `v8.5.0` | C++ | LGPL-2.1 | Config generator + CLI worker | **BENCHMARK ADAPTER** |
| **ifcopenshell**| `https://github.com/IfcOpenShell/IfcOpenShell`| `v0.7.0` | C++ / Python | LGPL-3.0 | CLI parser & serializer | **BENCHMARK ADAPTER + job execution** (`ifc_file`) |
| **energyplus** | `https://github.com/NREL/EnergyPlus` | `26.2.0` | C++ | BSD-3-Clause | IDF/epJSON generator + CLI runner | **BENCHMARK ADAPTER + job execution** (steady-state zone load; `energyplus_case`) |
| **opensees** | `https://github.com/OpenSees/OpenSees` | `v3.6.0` | C++ / Tcl | BSD-like | Process-isolated CLI bridge | **BENCHMARK ADAPTER** |
| **ngspice** | `https://github.com/ngspice/ngspice` | `ngspice-43` | C | BSD-3-Clause / LGPL | Shared library / CLI worker | **BENCHMARK ADAPTER** |
| **kicad** | `https://gitlab.com/kicad/code/kicad` | `10.0.8` | C++ | GPL-3.0+ | File parser & `kicad-cli` runner | **BENCHMARK ADAPTER + job execution** (`kicad_pcb`) |
| **pandapower** | `https://github.com/e2nIEE/pandapower` | `v2.14.11` | Python | BSD-3-Clause | Python IPC worker bridge | **BENCHMARK ADAPTER** |
| **opendss** | `https://github.com/tshort/OpenDSS` | `v9.6.1` | Pascal / C ABI | BSD-3-Clause | C ABI (`libdss_capi`) | **BENCHMARK ADAPTER + job execution** (`opendss_circuit`) |
| **cantera** | `https://github.com/Cantera/cantera` | `v3.0.0` | C++ | BSD-3-Clause | C++ / Python bridge | **BENCHMARK ADAPTER + job execution** (`cantera_mixture`) |
| **dwsim** | `https://github.com/DanWBR/dwsim` | `v9.0.5` | C# / .NET | GPL-3.0 | .NET automation assembly | **Benchmark adapter** (`Automation3`) |
| **rdkit** | `https://github.com/rdkit/rdkit` | `Release_2024_03_1` | C++ | BSD-3-Clause | C++ library / Python adapter | **BENCHMARK ADAPTER** |
| **openvsp** | `https://github.com/OpenVSP/OpenVSP` | `3.57.1` | C++ | NASA Open Source 1.3 | CLI / `vspscript` generator | **BENCHMARK ADAPTER + job execution** (sphere area and volume; `openvsp_script`) |
| **jsbsim** | `https://github.com/JSBSim-Team/jsbsim` | `v1.2.0` | C++ | LGPL-2.1 | C++ bridge / CLI worker | **BENCHMARK ADAPTER + job execution** (`jsbsim_aircraft`) |
| **mujoco** | `https://github.com/google-deepmind/mujoco` | `3.1.5` | C | Apache-2.0 | C API / Native wrapper | **BENCHMARK ADAPTER + job execution** (`mujoco_model`) |
| **epanet** | `https://github.com/USEPA/EPANET` | `v2.2.0` | C | Public Domain / CC0 | C API (`libepanet2`) / CLI | **BENCHMARK ADAPTER** |
| **swmm** | `https://github.com/USEPA/Stormwater-Management-Model` | `v5.2.4` | C | Public Domain / CC0 | C API / CLI runner | **BENCHMARK ADAPTER** |
| **modflow** | `https://github.com/MODFLOW-ORG/modflow6` | `6.4.4` | Fortran | Public Domain (US) | FloPy / CLI runner | **BENCHMARK ADAPTER + job execution** (`modflow_model`) |
