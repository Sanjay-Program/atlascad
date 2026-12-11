# AtlasCAD Competitive Program

**As of:** 2026-12-11. **Commit:** `c81a678` plus the local 3D-feature change (M1 planar AP242, M8 media, M6 local auth, M3 mate solver, M4 feature control frames and M2 fillet/chamfer/shell shipped).

This document turns the December 2026 competitor research into a sequenced program. It is written
against what this repository verifies, not against marketing pages: the authoritative lists are
[`docs/feature-matrix.md`](../feature-matrix.md), [`docs/cad/CAD_CAPABILITIES.md`](../cad/CAD_CAPABILITIES.md)
and [`docs/cam/CAM_CAPABILITIES.md`](../cam/CAM_CAPABILITIES.md). Anything not listed there as
verified is treated as absent here, even when a README sentence sounds grander.

The rule for every module: **a module closes only when its acceptance test runs on a real fixture
through a real boundary and fails when the behaviour regresses.** A module that compiles or returns
a plausible payload is not done.

---

## 1. Where AtlasCAD actually stands (verified 2026-12-10)

| Area | Verified today | Not verified / absent |
|---|---|---|
| Modelling | Parametric feature tree, sketch profiles, extrude/join/cut/revolve, multi-body, mass properties, patterns, drawing editor, DXF/PDF, **kernel-level fillet/chamfer/shell for box bodies (OCCT-measured)** | General B-rep blends and non-vertical edges, sweep/loft, feature-tree nodes for features, analytic STEP surfaces, direct modelling |
| Assemblies | Bill of materials, interference checks, clearance reports, **mate solver (concentric/coincident/distance, parent/child tree, residual-verified CLI)** | Assembly document and component poses, angle/tangent mates, DOF reporting, motion, exploded views, assembly drawings |
| Documentation | Plan drawing, dimensions, DXF/PDF export, **semantic feature control frames** (characteristic + zone + datums) written as real DXF `TOLERANCE` entities and re-read by ezdxf | GD&T annotation UI, surface-finish/weld symbols, revision tables |
| Exchange | STEP AP214 faceted export/import, **AP242 analytic export for planar bodies** (OCCT-verified: 6 faces, 1000.000000 mm³ for a cube), STL, 3MF, glTF 2.0, Unity package | AP242 for revolved/B-spline bodies, IGES, Parasolid/ACIS import |
| Simulation | Linear static, modal, steady-state thermal, 27 analytical domains, real CalculiX/gmsh/ngspice adapters with honest refusal | Nonlinear, buckling FEA, CFD, 5-axis machine simulation |
| CAM | 2.5D/3-axis toolpaths, feeds/speeds, tool wear, postprocessors, 5-axis kinematic output | 5-axis simultaneous collision-checked toolpaths, turning, nesting |
| Data/AI | Typed 195-command registry, 187 MCP tools resolving to real executors, provenance, audit log | Real identity/SSO, durable multi-user collaboration, cloud sync |
| Media | 3-way grade baked to a real 17³ `.cube` LUT; NLE timeline with OTIO; **24-frame 320×240 H.264 render of the document mesh, ffprobe-verified, with measured EBU R128 loudness and an MP4 download** | Decode, ProRes/AV1, GPU encode |

Verified evidence at this commit: 1,127 workspace tests in 123 suites, 65/65 studio HTTP tests, an independently recomputed assembly-mate solution,
an OCCT measurement of the fillet/chamfer/shell fixtures (7930.916668 / 7840.000000 / 2168.000000 mm³),
1,579 live-demo assertions (`scripts/live-demo.py`, exit 0), an Open CASCADE round-trip of the
analytic STEP writer (6 faces, 1000.000000 mm³), an ffprobe-verified 24-frame H.264 render with
measured EBU R128 loudness, clippy `-D warnings`, fmt clean.

---

## 2. What changed in the market (research notes, December 2026)

These are vendor-documented capabilities that set the bar for the modules below. They are not
AtlasCAD claims.

| Vendor | Documented 2026 capability | Consequence for us |
|---|---|---|
| Onshape (PTC) | Changelog 1.223 (2026-10-30): ISO 13715 edge-condition symbols, Flow (G3) sketch constraint, custom standard-content libraries, URDF subassembly merge; AI Advisor on mobile; Onshape Labs MCP servers (FeatureScript, Metadata, Import/Export, Render Studio, Drawings); CAM Studio in beta | MCP is now table stakes. Our advantage must be that every tool maps to a typed, auditable command — not that we have an MCP server. |
| SOLIDWORKS (Dassault) | R2026x FD03/FD04: LEO assembly performance analysis, thread simplification, auto-generated drawings incl. section views, GD&T attachment and dimension editing, background drawing updates, assembly-instruction generation | Drawings and large-assembly responsiveness are the AI battleground. Our drawing engine must gain semantic GD&T before AI can help. |
| Autodesk Fusion | Cloud CAD+CAM+CAE in one subscription; generative design and simulation credits | Bundling is the pricing pressure; AtlasCAD's answer is verified breadth per command, not price alone. |
| FreeCAD 26.3 | Open-source parametric kernel, Assembly workbench, TechDraw | Our open-source comparison must beat it on verified exchange and honest simulation, not on feature count. |

The pattern: competitors are connecting AI to **their own live data model** through tool protocols.
AtlasCAD already has the protocol and the audit trail; what it lacks is depth in the geometry and
documentation that those tools operate on.

---

## 3. Program structure

Work is grouped into eight modules. Each has a single owner-visible outcome, a public interface and
acceptance tests. Modules are ordered so that later ones do not depend on unverified earlier ones.

### M0 — Trust boundary (continuous, no end date)

**Outcome:** no endpoint, command, tool or workflow can report success for work it did not do.

- Scope: every HTTP handler, `atlas commands exec`, MCP `tools/call`, workflow step, media render.
- Interface: `StudioError::{BadRequest, Unavailable, SolverRejected}`; MCP `isError: true` with a
  reason string; workflow task status `Failed` with the executor's message.
- Acceptance:
  - `cargo test -p cad-studio --test http_api` passes, including the refusal tests.
  - `python3 scripts/live-demo.py` exits 0 with engines absent (refusals) and present (real runs).
  - A grep audit finds no `"status": "rendered"`/`"Success"` literal that is not backed by a
    produced artefact.
- Shipped this cycle: command defaults resolved from the registry, MCP tool resolution, colour
  grade LUT, composition-only media payload.

### M1 — Analytic B-Rep exchange (STEP AP242) — *partially shipped*

**Outcome:** a commercial reader opens AtlasCAD's STEP with real surfaces, not a triangle soup.

- **Shipped this cycle:** the kernel writes its live B-rep through truck's STEP serialiser with an
  AP242 header and the real product name. Planar bodies (boxes, plates, extruded polylines) export
  as one `ADVANCED_FACE` over a real `PLANE` per face and a `LINE` per straight edge, inside a
  `MANIFOLD_SOLID_BREP`. Open CASCADE reads a 10 mm cube as **6 faces, one valid solid,
  1000.000000 mm³** (`scripts/check-step-occt.py`, CI job `analytic-step`).
- Interface: `export.step.cad` and `/api/export/step` take `representation: "ap242" |
  "tessellated"` (default ap242). A body the writer cannot describe analytically is **refused**
  with the offending face or edge named; it is never silently faceted.
- **Remaining, gated on exact edge geometry:** revolved bodies are refused because truck samples
  their circular edges as B-splines within 1e-4 mm, and OCCT then reports the shell as invalid
  (measured: 150.781412 mm³ against the analytic 150.796447, `valid=false`). Boolean results carry
  `IntersectionCurve` edges and are refused for the same reason. The next step is exact `CIRCLE`
  edges (or a `CIRCLE` mapper in the writer), not a looser test. B-spline/NURBS faces and a
  filleted-plate fixture follow once M2 exists.
- Acceptance still to meet: cylinder and filleted plate round-trip within 1e-6 relative volume.
- Competitor bar: every commercial CAD writes analytic AP242 for arbitrary B-reps. Prismatic parts
  now match that bar and are verified by a foreign kernel; revolved parts do not yet.

### M2 — 3D feature depth — *fillet, chamfer and shell shipped for box bodies*

**Outcome:** fillet, chamfer, shell, sweep and loft produce valid solids and survive rebuild.

- **Shipped this cycle:** `cad-kernel-truck::features` — `fillet_vertical_edges`,
  `chamfer_vertical_edges` and `shell` (each with a `_with_budget` twin and an explicit arc-count
  entry point for the fillet). All three meet the acceptance criteria on a 20 × 20 × 20 box:
  - fillet at r = 2 measures **7930.917 mm³** against the closed form 7931.327 mm³ (−0.005 %,
    from the faceted arc) and 2324.41 mm² surface within 0.1 %;
  - chamfer at 2 mm measures **7840.000 mm³** and 2290.274 mm², both exact;
  - shell at 1 mm measures **2168.000 mm³** (= 8000 − 18³) and 4344.000 mm², watertight;
  - changing the radius and changing it back produces **byte-identical STEP** to a fresh build.
  A foreign kernel measures the same fixtures: `scripts/check-solid-features.py` reads the exported
  STEP with Open CASCADE and reports one valid solid each (7930.916668 / 7840.000000 /
  2168.000000 mm³), in CI (`external-tools`) and in `scripts/gate.sh`.
- **Refusals, not silent no-ops:** a radius above half the smaller plan dimension, a chamfer at or
  above it, and a wall of half the smallest dimension or more return `TooLarge` with the limit in the
  message; a non-positive or non-finite size returns `Invalid`; fewer than four chords per quadrant
  returns `Invalid`; a body that does not fill its own bounding box returns `Failed` naming its
  measured and bounding volumes. A refusal inserts no solid.
- **The fillet is faceted, and says so:** it is a prism over four arcs of 64 inscribed chords —
  0.00015 mm worst sagitta at r = 2 — with no B-rep blend face. `features::prism_measurement_mm`
  returns the exact polygon volume and area (`2·A + P·h`), which is what the tests and OCCT confirm.
- **In the document, as features:** `FeatureKind::Fillet`/`Chamfer`/`Shell` (project schema 12)
  are ordered history steps that consume no sketch and rewrite the body built by the earlier
  features. Each owns the parameter that drives it (`fillet_2_size`, `chamfer_3_size`, …), so an
  edit to that parameter rebuilds the blend; the build-cache key hashes the resolved radius, so a
  changed radius is a cache miss rather than a stale body (tested). `cad.solid.fillet`,
  `cad.solid.chamfer` and `cad.solid.shell` run on the open document through
  `/api/commands/execute` and return the rebuilt feature's measured volume, surface and bounds: a
  20 mm cube filleted r = 2 reports 7930.917 mm³ and `GET /api/state` shows the same body; a shell
  at 1 mm reports 2168.000 mm³ and 4344.000 mm². A modifier the kernel refuses is `422` with its
  own measured reason (chamfering the already-filleted body names the measured 7930.917 mm³ inside
  an 8000 mm³ bounding box) and the document keeps the last good body and feature count. The model
  tree lists the feature with its size and no sketch.
- **Still absent:** fillet/chamfer/shell on general B-reps and on edges other than the four vertical
  ones, open-face shells, sweep and loft, dedicated `/api/cad/*` routes (the commands are the
  interface) and any studio UI control for these operations — the commands can be driven from the
  API, not yet from a button or dialog.
- Competitor bar: table stakes since the 1990s; today's differentiator is rebuild stability. We have
  the stability (byte-identical rebuild) for these three operations and not yet the modelling depth.

### M3 — Assemblies and mates — *solver shipped, not yet in the document*

**Outcome:** components can be positioned by mates, moved, and checked for clash.

- **Shipped this cycle:** `cad-assembly` — rigid poses (quaternion), feature frames, and
  `concentric`/`coincident`/`distance` mates over a parent/child tree. Convergence requires every
  mate ≤ 1e-9 mm and 1e-9 rad measured at the final pose; contradictory mates return
  `NotConverged` naming the worst mate and residual, never a best-effort pose. A pin-in-hole fixture
  solves to the analytically predicted pose (block origin `[0, 0, 10]`, hole `+x` → pin `+z`) in one
  iteration. `atlas assembly solve --job JOB.json [--out SOLUTION.json]` is the interface (exit 2 for
  a malformed job, 3 for a refusal), and `scripts/check-assembly-mates.py` recomputes every residual
  from the emitted poses in CI, independently of the solver.
- **Still absent:** assembly document and component instances with transforms, `angle`/`tangent`/
  `parallel`/`perpendicular` mates, degrees-of-freedom reporting, exploded views, mate-driven clash
  re-runs and BOM quantity updates, and the studio/UI integration through `assembly.*` commands.
- Acceptance still to meet: the clash/BOM behaviour above, and a measured 1,000-instance solve.
- Competitor bar: Onshape assemblies with configurations and center-of-mass tracking; SOLIDWORKS
  large-assembly performance. We start with correctness, then measure solve time on 1,000 instances.

### M4 — Documentation semantics — *feature control frames shipped*

**Outcome:** drawings carry machine-readable GD&T, not only lines.

- **Shipped this cycle:** `EntityKind::ToleranceFrame` stores the characteristic (all fourteen ISO
  1101 / ASME Y14.5 characteristics), the tolerance zone and up to three datum references as
  separate fields — not as text a caller could type into any annotation. `Draft::to_dxf` writes a
  real DXF `TOLERANCE` entity whose content is a canonical string (`FLATNESS 0.05 A B`), and
  `from_dxf` parses that string back into the same fields. The sheet plots the frame as a boxed
  strip with its own text, so the PDF and the DXF show the same callout.
  `scripts/check-dxf-gdt.py` re-reads the exported file with **ezdxf** in the CI `external-tools`
  job, audits it, and re-derives the characteristic, zone, datum order, insertion point and layer
  with its own tokeniser — the writer is never its own witness. `cargo run -p cad-drafting --example
  gdt_fixture` is the producer. Eight workspace tests cover the round trip, the sheet, JSON
  persistence, refuse-bad-input and the referential rule below.
- **Referential integrity:** a frame may be anchored to the entity it controls (`anchored_to`), and
  `Draft::remove_entity` removes an anchored frame in the same undo step. `dangling_tolerance_frames()`
  reports any frame left pointing at nothing by a hand-edited file. This is the acceptance rule —
  no orphan callouts — expressed against drawing entities, because the document has no separate
  “view” object yet.
- **Still absent:** a drawing-panel UI for placing frames, surface-finish and weld symbols, datum
  feature symbols as first-class entities, revision tables, and the `drawing.annotation.add` /
  `semantic: true` command surface (the existing `drawing.dxf.export` and `/api/export/dxf` emit the
  frames because they serialise the same document).
- Interface: `EntityKind::ToleranceFrame`, `Draft::to_dxf`/`from_dxf`, `/api/draft/entity`, and the
  `gdt_fixture` example that CI reads with ezdxf.
- Acceptance met: the flatness callout exports a `TOLERANCE` entity that ezdxf reads with the same
  characteristic, zone and datum order. Acceptance still to meet: the UI surface and the other
  symbol families.
- Competitor bar: SOLIDWORKS FD04 AI attaches GD&T to preselected annotations; that presupposes a
  semantic model we must build first. The semantic model now exists for feature control frames.

### M5 — Manufacturing reach

**Outcome:** 5-axis simultaneous toolpaths are collision-checked against stock and holder.

- Scope: drive/tilt strategies, machine kinematics, gouge and collision checks, postprocessor
  output for at least one real 5-axis controller.
- Interface: `cam.toolpaths.generate` gains `mode: "5axis"`, `machine_id`, `collision_report`.
- Acceptance:
  - A impeller-like fixture produces a path with no stock or holder collision (checked by the
    existing toolpath validator), and the simulated removal matches the target within tolerance.
  - A deliberately impossible orientation is refused with the offending segment index.
- Competitor bar: Fusion/Onshape CAM; our claim must be verified simulation, not feature count.

### M6 — Identity and collaboration — *partially shipped*

**Outcome:** a second user can be granted scoped access and every change is attributable.

- **Shipped this cycle:** Argon2id password accounts persisted beside the project, random 256-bit
  bearer sessions with a 12-hour expiry, `401` + audit row on a wrong password, and opt-in
  `--require-auth` enforcement at the router: every `/api/*` call except health and sign-in needs a
  verified session, and `Viewer` writes are `403`. The demo identity switch is refused in that
  mode. Integration test: no session `401`, demo switch `401`, wrong password `401`, Viewer `403`,
  engineer `200`, account survives a restart.
- **Still absent:** SSO/OIDC (refused with `501`), MFA, password reset, per-document revisions with
  `409` conflict detection, and comments anchored to entities with attribution. The README and
  `docs/ENTERPRISE_IDENTITY_AND_RBAC.md` now state this rather than claiming SSO.
- Interface: `/api/auth/register`, `/api/auth/login`, `Authorization: Bearer`, `--require-auth`.
- Acceptance still to meet: expired token `401`, revision conflict `409`, SSO adapter.

### M7 — Performance and scale

**Outcome:** published numbers on named workloads, not adjectives.

- Scope: rebuild benchmark (1,000-feature part), assembly solve benchmark (1,000 instances),
  mesh/solve benchmark, HTTP p95 under 50 concurrent clients.
- Interface: `scripts/bench.py --workload <name>` writing JSON with host, commit, p50/p95.
- Acceptance: numbers committed under `docs/performance/` and re-run in CI with a 10% regression gate.
- Competitor bar: SOLIDWORKS' own AI assembly-performance analysis shows users care about open and
  rebuild time; we need numbers before claiming any.

### M8 — Media and twin depth — *shipped*

**Outcome:** the creative pipeline produces files a real NLE can open.

- Scope: render a frame sequence from the document mesh, encode with an external tool, measure
  loudness with EBU R128, expose the MP4 for download.
- **Shipped this cycle:**
  - `atlas-render-core::rasterize_mesh` draws the evaluated document mesh with a z-buffer, flat
    shading and one directional light; cost is linear in triangles, so a real part renders.
  - `/api/media/render` traces 24 frames at 320×240, encodes H.264 with `libx264`, and verifies
    the written file with `ffprobe` (`codec=h264`, dimensions, frame count) before reporting it.
  - Loudness is the `ffmpeg ebur128` integrated value of the real one-second stereo mix
    (440 Hz at −18 dBFS + 660 Hz at −24 dBFS, measured −23.7 LUFS), not a target echoed back.
  - `/api/media/render.mp4` returns the same bytes the payload measured; the HTTP test asserts the
    `ftyp` box and a non-empty file.
  - Absent `ffmpeg`/`ffprobe` is a `501` naming the tool; a frame or encode failure is a `422`.
  - Every frame is traced from the mesh: no placeholder frames, and `not_computed` is empty only
    because every listed deliverable was produced.
- Still absent: decode, ProRes/AV1 output, GPU encoding, and real NLE import verification beyond
  `ffprobe` (OTIO/FCPXML schema validation remains separate).

---

## 4. Sequencing and gates

| Order | Module | Depends on | Gate to start |
|---:|---|---|---|
| 1 | M1 analytic STEP | — | **box shipped**; cylinder waits on exact circular edges |
| 2 | M2 3D features | M1 (validation via exchange) | **fillet/chamfer/shell on a box pass closed-form volume and area, and OCCT measures the exported STEP**; document commands and UI remain |
| 3 | M3 assemblies | M2 (component solids) | **solver + independent residual check shipped**; document/UI and clash re-runs remain |
| 4 | M4 documentation | M3 (assembly views) | **feature control frames + ezdxf-verified DXF `TOLERANCE` shipped**; UI, finish/weld symbols and revision tables remain |
| 5 | M5 5-axis CAM | M3 (fixtures) | collision validator covers holder |
| 6 | M6 identity | — (parallel) | **local password auth shipped**; SSO and revisions remain |
| 7 | M7 performance | M2, M3 | benchmarks exist to regress |
| 8 | M8 media | — (parallel) | **shipped**: ffprobe-verified H.264 + R128 |

M0 runs continuously and blocks every release.

Release gate per module:

1. `cargo test --workspace` green; totals in README updated.
2. `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` clean.
3. `scripts/live-demo.py` exit 0 with and without engine binaries.
4. New acceptance test fails when the feature is reverted (checked by the reviewer).
5. Docs updated: capability list, known limits and the honest gap table.

---

## 5. Sources for the December 2026 market notes

- Onshape platform and drawings/assemblies feature pages: <https://www.onshape.com/en/platform>,
  <https://www.onshape.com/en/features/drawings>
- Onshape changelog 1.223 (2026-10-30): <https://www.onshape.com/en/changelog>
- Onshape Labs MCP servers: <https://www.onshape.com/en/features/onshape-labs>
- Onshape CAM Studio beta: <https://www.onshape.com/en/features/cam-studio>
- SOLIDWORKS 2026 AI functionality (SP3/SP4): <https://help.solidworks.com/2026/english/WhatsNew/c_wn2026_ai_functionality.htm>,
  <https://help.solidworks.com/2026/english/WhatsNew/c_wn2026_ai_functionality_sp4_fd04.htm?id=1.0.0>
- SOLIDWORKS 2026 auto-generated drawings: <https://help.solidworks.com/2026/english/whatsnew/c_wn2026_drawings_auto_generate_drawings_sp4.htm>
- SOLIDWORKS 2026 what's new: <https://www.solidworks.com/product/whats-new-2026>

Vendor revenue, pricing and funding figures used in the market report are recorded in the chat
research deliverable; they are not repeated here because they change every quarter and this file is
about engineering scope, not financial claims.

## 6. What this program will not do

- It will not claim SSO, RBAC enforcement, analytic STEP, assemblies, 5-axis CAM or video encoding
  before the acceptance tests above exist.
- It will not add a tool, command or endpoint that returns a plausible payload without running the
  underlying work.
- It will not compare AtlasCAD to competitors on feature counts alone; comparisons use the verified
  column of `docs/feature-matrix.md`.
