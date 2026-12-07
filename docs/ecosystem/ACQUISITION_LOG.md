# AtlasCAD Engine Acquisition & Verification Log

Acquisition here means **provenance and licence research**: identifying the canonical upstream,
pinning a release and confirming the licence. It is not integration.

Earlier versions of this page recorded "Gate A–E passed" and an `ADAPTED` status for every engine.
No build, adapter or numerical gate had been run for those engines, so those statements were
removed.

## Executed and verified on this host

| Engine | Version | How it was obtained | What was actually verified |
| --- | --- | --- | --- |
| `truck` | 0.6.0 (vendored) | Workspace dependency (`crates/cad-kernel-truck`) | Parametric extrude/cut/revolve and export paths covered by workspace tests |
| CalculiX `ccx` | 2.23 | `pip install cad-ccx` (conda-forge build), rootless | Real axial-tension run parsed and compared with `F L/(A E)`: 0.404% error, plus a submitted `*INP` deck through `/api/engines/run` (exit 0, 40 ms, run-stable digest; a rejected deck returns `422`). See [`ENGINE_BENCHMARKS.md`](../validation/ENGINE_BENCHMARKS.md) |
| ngspice | 41 | conda-forge via micromamba, rootless | Real RC step transient parsed and compared with `1 - exp(-t/RC)`: 0.0101% max error |

Every adapter is benchmark-scoped: `/api/engines/health` reports the detected binary or imported
module and `/api/engines/benchmark` returns the measured comparison against the independent
reference. Job execution through `/api/engines/run` exists where an adapter has a general entry
point — `ngspice` runs a submitted `spice_netlist` deck, `calculix` a submitted
`calculix_input_deck`, `gmsh` a submitted `gmsh_geo_mesh` script, `su2` a submitted `su2_config`
with its mesh, `energyplus` a submitted `energyplus_case` with an optional weather file and
`openvsp` a submitted `openvsp_script` — plus the engines whose own data format is the entry point:
`pandapower` a submitted `pandapower_network`, `epanet` an `epanet_inp` model, `swmm` a `swmm_inp`
model, `rdkit` an `rdkit_smiles` molecule, `openfoam` an `openfoam_case` (a whole case directory),
`mujoco` a `mujoco_model` MJCF, `cantera` a `cantera_mixture`, `kicad` a `kicad_pcb` board and
`ifcopenshell` an `ifc_file` model, `opendss` an `opendss_circuit` script, `modflow` a
`modflow_model` file set, `jsbsim` a `jsbsim_aircraft` configuration and `occt` an `occt_step`
exchange file. The other engines refuse with `501` and name the job types they support.

## Researched, not integrated

The remaining entries in
[`UPSTREAM_REPOSITORY_REGISTRY.md`](UPSTREAM_REPOSITORY_REGISTRY.md) are provenance records: the
canonical repository, pinned release and licence for engines that AtlasCAD may support later. No
binary is bundled, downloaded at build time or invoked, and no result is produced for them.

## Provenance and licence policy

- Every candidate is recorded with its canonical URL, pinned version and SPDX licence.
- Copyleft engines (GPL/LGPL) are only considered for process isolation, never static linking.
- No engine's source is vendored without an entry in `third_party/MANIFEST.md` and
  `third_party/licenses/ATTRIBUTION.md`.
- A licence record is not a compatibility statement; compatibility is only claimed after an
  adapter runs in CI or on a recorded host.
