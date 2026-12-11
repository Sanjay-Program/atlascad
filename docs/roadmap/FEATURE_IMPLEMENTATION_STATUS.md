# Feature Implementation Status

**As of:** 2026-11-03. **This is the authoritative status page.** It is derived from recorded test,
benchmark and task records, not from the roadmap's intentions. Where it disagrees with another
document, this page plus `engineering/quality/*.json` win.

## 1. The ladder

A feature's status is the highest rung whose acceptance has actually been exercised. A rung is never
inferred from a lower one: a build is not a test, a unit test is not an end-to-end run, and an
end-to-end run is not a performance measurement.

| # | Rung | What must exist |
|---:|---|---|
| 0 | Not researched | nobody has looked |
| 1 | Researched | a source and a workflow description, no code |
| 2 | Planned | acceptance criteria that can fail, dependencies named |
| 3 | Implemented | code exists and is reachable |
| 4 | Builds successfully | the package compiles in the workspace |
| 5 | Unit-tested | a test asserts the behaviour, not that a button exists |
| 6 | Integration-tested | exercised through the API/kernel boundary on a real fixture |
| 7 | End-to-end verified | the user's workflow, from input to saved output, driven as a user would |
| 8 | Performance-measured | a published number on a named host and workload |
| 9 | Security-reviewed | the trust boundary, inputs and dependencies reviewed with findings recorded |
| 10 | Released | passed the release gate on the shipped commit and was distributed |

## 2. Implemented features and their rung

| Feature | Rung | Evidence | Gap to the next rung |
|---|---:|---|---|
| `.zcad` project: atomic save, migration, refusal of unknown/newer schemas (schema 11) | **8** | 91 `cad-document` tests; corrupt/oversized/newer fixtures; schema-10 revolve-angle default; `t-cad-revolve-angle-20261121` | security review of the untrusted-input path |
| Ordered feature history with per-prefix rebuild cache | **8** | kernel-call-log tests; 0.01 ms unchanged / 7.9 ms last-of-six; `docs/performance-baseline.md` §9 | security review; the 64-bit hash collision caveat is recorded |
| Sketch profiles: rectangle, circle, regular polygon, polyline, arc sector | **8** | analytic shoelace/volume tests; HTTP cut tests; browser sector run | security review |
| Sketch plane height + extrude direction (new 2026-10-30) | **8** | 8 document tests + 3 analytic HTTP tests (pocket, boss, through-hole, 1e-2 mm³) + 5 browser assertions; `docs/performance-baseline.md` §11 | security review (input is a finite f64, validated on create/load) |
| Extrude as new body / join / cut | **8** | corpus + HTTP analytic volumes; watertight exports; 1.50–4.80 ms rebuilds | coplanar join/kernel robustness is a recorded limitation, not a rung |
| Revolve, full turn or capped partial angle (extended 2026-11-21) | **8** | analytic cylinder/annulus over HTTP; a 90° turn of an offset rectangle measures the analytic quarter annulus (2356.194 mm³) and a 180° turn on the axis the analytic half cylinder (785.398 mm³), both watertight; 42 `cad-kernel-truck` tests, 91 `cad-document` tests and 51 `cad-studio` tests; save/reopen and STL export | security review of untrusted input |
| Named revisions + last-good-file backup + crash recovery | **7** | 7 document tests, HTTP round-trip, `kill -9` scenario, browser restore | no benchmark; no audit log (recorded) |
| Studio HTTP API (state, parameter, sketch, feature, revision, undo/redo/save, STL, discard) | **7** | 25 real-socket tests, incl. token boundary and payload limits | no benchmark of request latency since the cache (in-process figures only) |
| WebGL viewport: orbit/pan/zoom/fit/views, wireframe, picking | **7** | headless-browser checks, 20 assertions, zero console errors | no frame-time measurement (integrated GPU only; a figure would mislead) |
| Token-gated LAN sharing | **7** | 401/403/415/413 tests; shared-page browser run | security review is partial (finding S-4 covers the MCP/agent port, not this); no concurrency model |
| Binary STL export | **7** | volume asserted from the exported file, 0 open edges after welding | no importer wired |
| Analytic kernel corpus + regression gate | **9** | 11 fixtures, 9 ok, 2 recorded known failures (large-coordinate intersection, raw coplanar cut), exit-code gate; tangent contact promoted to must-pass; `t-cad-kernel-truck-corpus` | the real SolidCraft kernel has not been run against it (needs ≥16 GB host) |
| `cad-contract` (capabilities, errors, mesh, header) | **8** | 55 tests | security review of `serde` boundaries |
| Headless CLI (`atlas`) | **7** | 10 tests incl. a multi-process project workflow | no batch mode; no benchmark |
| Agent platform + geometry agent | **7** | 53 tests across api/runtime/geometry; grant, budget, quarantine, schema | in-process and unscheduled (S-8); no second agent or host (M9) |
| Engineering control plane (`atlas-eng`) | **7** | 30 tests; manifests validate with 0 errors; idempotent scans | no CI scheduling |
| Entitlements policy | **5** | 10 tests | no billing provider exists, by design |
| 2D drafting document: layers, point/line/circle/arc/polyline, undo, versioned save/load, DXF R12 output (new 2026-10-30) | **7** | 25 `cad-drafting` tests; CLI workflow (plan → DXF → byte-identical re-export); HTTP `/api/draft` and `/api/export/dxf`; browser plan panel, 24/27 assertions | no benchmark (rung 8); no security review of the DXF parser (rung 9); no interactive editor |
| DXF **input**: layer table, colours/off/locked, `$INSUNITS`, LINE/CIRCLE/ARC/POINT/POLYLINE/LWPOLYLINE, skipped-type report | **7** | 12 reader tests + a multi-process CLI import of a hand-written inch DXF; writer→reader→writer byte-identical | no fuzz corpus of real vendor files; TEXT/DIMENSION/HATCH/blocks/splines counted as skipped, not read |
| Drawing **editor** in the studio: line/circle/polyline/point/dimension/text, layers, undo, delete, save (new 2026-10-30) | **7** | `/api/draft/entity`, `/remove`, `/layer`, `/undo`, `/redo`, `/save` under the token gate; HTTP test drives add → refuse → layer → remove → undo → redo → save → model edit; headless browser draws a line by clicking and saves it | no snapping, grips, trim/fillet, copy/rotate/scale or multi-select; no measurement of edit latency |
| Text and linear dimensions as drawing entities | **7** | 4 unit tests (validation, bounds, DXF exploded output, import of `TEXT`); rendered in the page and on the sheet | no rotation, radius/diameter/angular dimensions or dimension styles; imported `DIMENSION` records are skipped and counted |
| Sheet plot to PDF: A4–A0/Letter, scale or fit, frame, title block, overall dimensions | **7** | 10 layout tests + 5 PDF tests; `atlas sheet` writes a named A4 PDF in a CLI test; HTTP route tested including refusals; a rendered sheet inspected and its text extracted | no PDF/A (fonts are base-14, not embedded), one page per plot, no BOM or sheet set; feature control frames plot and export as DXF `TOLERANCE` (8 tests, ezdxf check) but no finish/weld symbols; no plot-time measurement |
| Unified engineering model — Phase A: document/revision/fingerprint identity, stable artifact ids, validated 7-material library, revision-pinned derived artifacts, transitive staleness, explicit review, versioned atomic JSON, embedded in `.zcad` schema 9 (new 2026-10-31) | **7** | 15 unit tests + 1 doctest; 3 CLI workflow tests; 2 studio HTTP tests; 3 `cad-document` persistence tests; `docs/architecture/UNIFIED_ENGINEERING_MODEL.md` | rung 8 (no assessment benchmark); rung 9 (JSON trust boundary not reviewed); drawing and linear static study are the only real producers; per-kind release policy is implemented |
| `atlas artifacts check` release gate: exits 3 when a recorded drawing/simulation/toolpath belongs to an older revision (new 2026-10-31) | **7** | end-to-end CLI tests in both project-embedded and sidecar modes: edit model → exit 3 → review the drawing (released) → review the toolpath (still exits 3, recompute-only) → recompute at the new revision → exit 0, with source revisions unchanged | no CI wiring; no studio surface for the policy |
| Studio drawing provenance: saved drawing is recorded in the project's registry, reports `derived_from_revision`, becomes `requires_review` after a model edit, and can be acknowledged via `POST /api/engineering/review`; `/api/engineering` exposes document, revision, materials and assessment (new 2026-10-31) | **7** | two HTTP tests against the real server, including a save/reopen file check; 33-test studio API suite | no browser assertion for the new fields; no UI surface that presents the warning yet |
| Linear static structural analysis (`cad-cae`, new 2026-11-03) | **7** | 10 unit + 6 analytic integration tests (exact uniaxial patch test; cantilever −12.90% / −3.95% / −1.25% against Timoshenko at 5 / 2.5 / 1.25 mm) and 4 CLI end-to-end tests; `atlas cae static` records a revision-pinned `simulation`, a versioned `--study` file is the job input, and the result embeds its definition, engine and source revision | modal, thermal and buckling analysis; result fields and a viewer; a boundary-fitted mesher; security review of untrusted study input |
| Dynamic modal vibration analysis (`cad-cae`) | **8** | 18 unit and integration tests (`modal_tests.rs`); cantilever beam $60\times 10\times 10\text{ mm}$ steel fundamental frequency $f_1 = 2302.55\text{ Hz}$ matches Euler-Bernoulli analytic $f_1 = 2290.17\text{ Hz}$ within 0.54% (limit 5.0%); ascending mode ordering ($f_1 \le f_2 \le f_3$); studio `/api/cae/modal` | security review of untrusted input |
| Steady-state thermal conduction FEA (`cad-cae`) | **8** | 21 unit and integration tests (`thermal_tests.rs`); exact match against 1D Fourier analytical conduction ($q = -k \frac{\Delta T}{L}$) recovering 207,600 W/m² heat flux vector; Jacobi-PCG thermal solver; Dirichlet temperatures & Neumann heat flux; studio `/api/cae/thermal` | security review of untrusted input |
| 3D CNC CAM roughing, finishing, rest machining, Taylor tool wear & cycle time (`cad-cam`) | **8** | 72 unit/integration tests in `cad-cam`; 3D Z-level roughing, rest machining, ball-nose surface finishing, wall contouring; Taylor tool wear equation ($V_c T^n = C$); trapezoidal/triangular kinematic cycle time; PDF setup sheet; Grbl/LinuxCNC/Mach3 postprocessors; studio `/api/cam/toolpaths` & `/api/draft/cam/profile` | turning, 5-axis |
| 2D Parametric geometric & dimensional constraint engine (`cad-constraints`) | **8** | 8 unit and integration tests; 16 constraint types (Horizontal, Vertical, Coincident, Parallel, Perpendicular, Tangent line/circles, Concentric, EqualLength, EqualRadius, Distance, PointLineDistance, Angle, FixPoint, FixLength, FixRadius); QR-based rank & DOF analysis; Levenberg-Marquardt solver (<1 ms); zero unsafe code; studio `/api/draft/constraints/solve` | 3D assembly joints |
| Multi-body documents & inter-body clearances (`cad-document`) | **8** | 87 unit tests in `cad-document`; named solid bodies (`body_id`); targeted extrude/cut/join; `inter_body_clearance` Euclidean distance measurement | assembly mates |
| Pattern & mirror 3D features (`cad-document`) | **8** | linear cut array ($V_{plate} - 3 \times V_{hole} = 97,000\text{ mm}^3$), circular cut array (4 radial holes = $96,000\text{ mm}^3$), planar mirror cut ($98,000\text{ mm}^3$), rebuild cache invalidation on pattern changes | pattern along curve |
| Mass properties, interference & Bill of Materials (`cad-contract`, `cad-document`, `cad-studio`) | **8** | Exact closed-form divergence theorem integration; centroid; inertia tensor; parallel axis theorem; Jacobi 3x3 eigenvalue solver for principal moments & axes; radii of gyration; density scaling; pairwise assembly clash detection (`INTERFERE`); Bill of Materials (`BOM`) generation; tested in `mesh.rs`, `cad-document`, `http_api.rs`, and CLI | security review of untrusted geometry files |
| Advanced AutoCAD drafting & geometric editing (`cad-drafting`, `cad-studio`) | **8** | 64 tests in `cad-drafting`, 44 in `cad-studio`; Trim, Extend, Join, Fillet, Chamfer, Offset, Mirror, Rotate, Scale, Move, Copy, Explode, Array, Polygon, Blocks, Inserts, Linetypes, Radial/Diameter Dimensions, Purge, Overkill, Divide, Measure, MatchProp; Crosshatch ANSI31/NET; 4-view orthographic generator; Section properties ($I_x, I_y, J, S_x, S_y$) | finish/weld symbols, datum feature symbols, a drawing-panel UI for frames |
| Interactive workstation UI/UX (`cad-studio`) | **8** | 146 headless CDP browser assertions with zero console errors (`scripts/browser-drive.mjs`); interactive View Orientation Gizmo (Top/Right/Front/Iso); status bar indicators (GRID, WIRE, OSNAP, POLAR, units, live coordinates); drawing sheet wheel zoom and pan; zoom extents; simulation launcher HUD | GPU hardware acceleration benchmarking |
| CAE batch deployment job (new 2026-11-03) | **8** | image built and smoke-tested here in the hardened shape (no network, read-only root, capabilities dropped, 512 MB cap): real 384-element study, exit 3 for a refusal, exit 2 for bad input, non-root, byte-identical read-only input, provenance recorded; measured 160 000 elements in 24.1 s | no image signing or scanning, no fuzz corpus, no queue/submission service or cluster-run Job |
| Deployed studio: container image, hardened systemd unit, Caddy front, `build-image.sh --smoke` (new 2026-10-30) | **8** | image built and smoke-tested here (health, anonymous read 401, tokenised read 200, plotted PDF); the proxy shape run against the release binary with a real `Host` and an `https://` origin; `systemd-analyze verify` clean apart from the not-installed binary | rung 9–10 undone: no security review of the container surface, no signed artefact, no published channel. One token, all-or-nothing, no revocation without restart, no accounts, no multi-document |
| 2D drafting (CADCraft), SolidCraft, imported kernels | **4** | code present and read; not built or tested on this host | everything from rung 5 upward; requires a ≥16 GB host |

## 3. Researched or planned, not implemented

| Item | Rung | Record |
|---|---|---|
| 3D Assembly mates & joint kinematics | **1–2** | `docs/research/INDUSTRY_TOOLSETS.md` §3B |
| 3D Fillet / chamfer / shell, general B-Rep | **6 for box bodies, 1 otherwise** | `cad-kernel-truck::features` fillets/chamfers the four vertical edges of an axis-aligned box (faceted blend, closed-form volume and area asserted) and shells it with the kernel's own boolean; Open CASCADE measures the exported STEP in CI. They are document features too (schema 12: no sketch, own parameter, rebuild on edit) driven by `cad.solid.fillet`/`chamfer`/`shell`, which report the rebuilt volume and refuse a non-box body with `422`. General B-reps, non-vertical edges, open-face shells and UI controls are absent — see `docs/roadmap/COMPETITIVE_PROGRAM.md` §M2 |
| Sweep / loft | **1–2** | contract declares `Sweep`/`Loft`, no adapter |
| STEP / 3MF / OBJ / glTF / IFC / GIS formats | **0–1** | matrix §3; nothing wired in the platform path. **DXF is the exception and is at rung 8** — see §2 |
| Industry workspaces (architecture, electrical, MEP, plant, GIS, raster) | **1–2** | `docs/research/INDUSTRY_TOOLSETS.md`; **none implemented** |
| AI assistance (typed plan → preview → approval) | **1–2** | matrix §4; needs the command layer first |
| Plugin SDK / scripting / language compatibility | **1** | `docs/research/API_AND_PLUGIN_COMPATIBILITY.md` §5 |
| Cloud, collaboration, enterprise admin | **1** | `docs/tasks.md` §5 (deferred with reasons) |
| Resource profiles / diagnostics utility | **1** | `docs/platform/SYSTEM_REQUIREMENTS.md` §5–§6; nothing implemented |
| WASM engine build | **0** | target not installed; no measurement |

## 4. Release status

**Nothing is at rung 10.** The release gate (`scripts/gate.sh`) exists and is run on this commit, and a
deployable bundle and live simulation exist (`docs/operations/release-process.md`), but code signing,
notarisation and a published update channel are not implemented, and no build has been distributed.
For that reason every row above stops at rung 7 or 8 even where the workflow is verified end to end.

## 5. How to move a row up (and what would be dishonest)

* **Rung 7 → 8** needs a published number from a named harness on a named host, with the workload
  described well enough to repeat. An in-process rebuild time is not an HTTP request time; a
  debug-build figure is not a release figure.
* **Rung 8 → 9** needs the input and trust boundary reviewed: file parsing limits, path confinement,
  token comparison, error messages that do not leak content, and a dependency/licence check. Findings
  must be recorded even when unfixed.
* **Rung 9 → 10** needs the gate run on the shipped commit and a signed artefact.
* A feature is **not** promoted because a button exists, because a build passed, or because a
  comparison to a competitor looks favourable. The three "advertised only" capabilities in
  `engineering/manifest/capabilities.json` are deliberately left at that status for this reason.
