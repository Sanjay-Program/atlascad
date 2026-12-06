//! Real IfcOpenShell benchmark adapter.
//!
//! IfcOpenShell is a Python/C++ IFC toolkit, so this adapter builds an IFC4 wall through its API,
//! re-reads the geometry through the same library's mesher and sums the signed tetrahedron volumes
//! of the triangles it produced. The reference is the analytic volume of the extruded rectangle, so
//! the check covers the IFC representation, the unit assignment and the mesher, not just one call.
//!
//! The interpreter is discovered by [`crate::python`]; `ifcopenshell` must be importable from it.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Wall dimensions of the test case, in metres.
const LENGTH_M: f64 = 2.0;
const HEIGHT_M: f64 = 3.0;
const THICKNESS_M: f64 = 0.2;

/// Verified result of one real IfcOpenShell run.
#[derive(Debug, Clone, Serialize)]
pub struct IfcopenshellBenchmark {
    pub solver_version: String,
    pub executable: String,
    pub wall_length_m: f64,
    pub wall_height_m: f64,
    pub wall_thickness_m: f64,
    /// Volume of the triangulated IFC geometry, in m³.
    pub measured_volume_m3: f64,
    /// `length × height × thickness`, in m³.
    pub analytic_volume_m3: f64,
    pub error_percent: f64,
    pub vertices: u64,
    pub triangles: u64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// Verified result of one submitted IFC model.
#[derive(Debug, Clone, Serialize)]
pub struct IfcopenshellJob {
    pub solver_version: String,
    pub executable: String,
    /// The schema the file declares, for example `IFC4`.
    pub schema: String,
    pub entity_count: u64,
    /// How many entities of each type the file holds, largest first.
    pub by_type: BTreeMap<String, u64>,
    /// Products the mesher processed, capped at [`MAX_MESHED_PRODUCTS`].
    pub products: u64,
    pub triangles: u64,
    /// Volume of the meshed products, in m³.
    pub volume_m3: f64,
    /// `[min x, min y, min z, max x, max y, max z]` of the meshed geometry, in metres.
    pub bounds_m: Vec<f64>,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted file and the solver's stdout.
    pub provenance_hash: String,
}

/// Most products one job meshes, so a large building model answers in bounded time.
pub const MAX_MESHED_PRODUCTS: u64 = 200;

/// The IFC4 wall the adapter builds, as the file it writes.
#[must_use]
pub fn example_model() -> &'static str {
    include_str!("ifc_wall.ifc")
}

/// Whether `text` is a STEP physical file, which is what an IFC model is.
#[must_use]
pub fn is_ifc(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("ISO-10303-21;") && text.trim_end().ends_with("END-ISO-10303-21;")
}

/// Open a submitted IFC model, count what it holds and mesh its products.
///
/// The file is passed to IfcOpenShell exactly as written, so the library's own parser decides
/// whether it is an IFC model; the counts and the volume come from the library's reader and mesher.
pub fn run_model(text: &str, timeout: Duration) -> Result<IfcopenshellJob, String> {
    let (executable, version) = available().ok_or(
        "ifcopenshell is not importable: set ATLAS_PYTHON to an interpreter with ifcopenshell installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json_with_input(job_script(), "model.ifc", text, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let schema = result
        .get("schema")
        .and_then(serde_json::Value::as_str)
        .ok_or("the solver output has no schema")?
        .to_string();
    let by_type = result
        .get("by_type")
        .and_then(serde_json::Value::as_object)
        .ok_or("the solver output has no entity counts")?
        .iter()
        .map(|(kind, count)| (kind.clone(), count.as_u64().unwrap_or(0)))
        .collect();
    let bounds_m = result
        .get("bounds_m")
        .and_then(serde_json::Value::as_array)
        .ok_or("the solver output has no bounds")?
        .iter()
        .map(|value| value.as_f64().unwrap_or(f64::NAN))
        .collect::<Vec<_>>();
    if bounds_m.len() != 6 {
        return Err(format!(
            "the solver reported {} bounds values, expected six",
            bounds_m.len()
        ));
    }

    let provenance_hash = provenance(&[text.as_bytes(), stdout.as_bytes()]);
    Ok(IfcopenshellJob {
        solver_version: version,
        executable: executable.display().to_string(),
        schema,
        entity_count: python::number(&result, "entity_count")? as u64,
        by_type,
        products: python::number(&result, "products")? as u64,
        triangles: python::number(&result, "triangles")? as u64,
        volume_m3: python::number(&result, "volume_m3")?,
        bounds_m,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    })
}

/// Read the submitted file, count its entities and mesh up to [`MAX_MESHED_PRODUCTS`] products.
fn job_script() -> &'static str {
    r#"import json
import os
import collections
import ifcopenshell
import ifcopenshell.geom

with open(os.environ["ATLAS_JOB_INPUT"]) as handle:
    text = handle.read()

model = ifcopenshell.file.from_string(text)
counts = collections.Counter(entity.is_a() for entity in model)
settings = ifcopenshell.geom.settings()
volume = 0.0
triangles = 0
products = 0
bounds = [float("inf")] * 3 + [float("-inf")] * 3
for product in model.by_type("IfcProduct"):
    if not getattr(product, "Representation", None):
        continue
    if products >= 200:
        break
    shape = ifcopenshell.geom.create_shape(settings, product)
    verts = shape.geometry.verts
    faces = shape.geometry.faces
    products += 1
    triangles += len(faces) // 3
    for index in range(0, len(faces), 3):
        a, b, c = faces[index] * 3, faces[index + 1] * 3, faces[index + 2] * 3
        ax, ay, az = verts[a : a + 3]
        bx, by, bz = verts[b : b + 3]
        cx, cy, cz = verts[c : c + 3]
        volume += (
            ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx)
        ) / 6.0
    for index in range(0, len(verts), 3):
        for axis in range(3):
            value = verts[index + axis]
            bounds[axis] = min(bounds[axis], value)
            bounds[axis + 3] = max(bounds[axis + 3], value)

print(json.dumps({
    "schema": str(model.schema),
    "entity_count": sum(counts.values()),
    "by_type": dict(counts.most_common(12)),
    "products": products,
    "triangles": triangles,
    "volume_m3": abs(volume),
    "bounds_m": bounds if products else [0.0] * 6,
}))
"#
}

/// The interpreter and the IfcOpenShell version, when the module is importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    let version = python::module_version("ifcopenshell", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected IfcOpenShell version, or an error when it cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version("ifcopenshell", Duration::from_secs(60))
}

/// Build and re-mesh the IFC wall, then compare the enclosed volume with the analytic value.
pub fn run_wall_volume_benchmark(timeout: Duration) -> Result<IfcopenshellBenchmark, String> {
    let (executable, version) = available().ok_or(
        "ifcopenshell is not importable: set ATLAS_PYTHON to an interpreter with ifcopenshell installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let measured_volume_m3 = python::number(&result, "volume_m3")?;
    let vertices = python::number(&result, "vertices")? as u64;
    let triangles = python::number(&result, "triangles")? as u64;
    let analytic_volume_m3 = LENGTH_M * HEIGHT_M * THICKNESS_M;
    let error_percent =
        (measured_volume_m3 - analytic_volume_m3).abs() / analytic_volume_m3 * 100.0;
    if triangles == 0 {
        return Err("IfcOpenShell returned geometry with no triangles".to_string());
    }

    Ok(IfcopenshellBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        wall_length_m: LENGTH_M,
        wall_height_m: HEIGHT_M,
        wall_thickness_m: THICKNESS_M,
        measured_volume_m3,
        analytic_volume_m3,
        error_percent,
        vertices,
        triangles,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[benchmark_script().as_bytes(), stdout.as_bytes()]),
    })
}

fn benchmark_script() -> &'static str {
    r#"import json
import ifcopenshell
import ifcopenshell.api.aggregate
import ifcopenshell.api.context
import ifcopenshell.api.geometry
import ifcopenshell.api.project
import ifcopenshell.api.root
import ifcopenshell.api.spatial
import ifcopenshell.api.unit
import ifcopenshell.geom

model = ifcopenshell.api.project.create_file()
project = ifcopenshell.api.root.create_entity(model, ifc_class="IfcProject", name="AtlasWall")
length = ifcopenshell.api.unit.add_si_unit(model, unit_type="LENGTHUNIT")
ifcopenshell.api.unit.assign_unit(model, units=[length])
site = ifcopenshell.api.root.create_entity(model, ifc_class="IfcSite", name="Site")
ifcopenshell.api.aggregate.assign_object(model, products=[site], relating_object=project)
context = ifcopenshell.api.context.add_context(model, context_type="Model")
representation = ifcopenshell.api.geometry.add_wall_representation(
    model, context=context, length=2.0, height=3.0, thickness=0.2
)
wall = ifcopenshell.api.root.create_entity(model, ifc_class="IfcWall", name="Wall")
ifcopenshell.api.geometry.assign_representation(
    model, product=wall, representation=representation
)
ifcopenshell.api.spatial.assign_container(model, products=[wall], relating_structure=site)

shape = ifcopenshell.geom.create_shape(ifcopenshell.geom.settings(), wall)
verts = shape.geometry.verts
faces = shape.geometry.faces
volume = 0.0
for index in range(0, len(faces), 3):
    a, b, c = faces[index] * 3, faces[index + 1] * 3, faces[index + 2] * 3
    ax, ay, az = verts[a : a + 3]
    bx, by, bz = verts[b : b + 3]
    cx, cy, cz = verts[c : c + 3]
    volume += (
        ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx)
    ) / 6.0

print(json.dumps({
    "volume_m3": abs(volume),
    "vertices": len(verts) // 3,
    "triangles": len(faces) // 3,
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytic_volume_is_one_point_two_cubic_metres() {
        assert!((LENGTH_M * HEIGHT_M * THICKNESS_M - 1.2).abs() < 1e-12);
    }

    #[test]
    fn only_a_step_file_is_an_ifc_model() {
        assert!(is_ifc(example_model()));
        assert!(is_ifc(
            "  ISO-10303-21;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n"
        ));
        assert!(!is_ifc("<?xml version=\"1.0\"?><ifc/>"));
        assert!(!is_ifc("ISO-10303-21;\nDATA;\n"));
    }

    #[test]
    fn a_submitted_model_is_counted_and_meshed() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: ifcopenshell is not importable in this environment");
            return Ok(());
        }
        let job =
            run_model(example_model(), Duration::from_secs(120)).map_err(std::io::Error::other)?;
        assert_eq!(job.schema, "IFC4");
        assert_eq!(job.entity_count, 23);
        assert_eq!(job.by_type.get("IfcWall").copied(), Some(1));
        assert_eq!(job.products, 1);
        assert_eq!(job.triangles, 12);
        assert!(
            (job.volume_m3 - 1.2).abs() < 1e-9,
            "the submitted wall is {} m³, not the extruded 2 × 0.2 × 3 m",
            job.volume_m3
        );
        assert_eq!(job.bounds_m.len(), 6);
        assert!((job.bounds_m[3] - 2.0).abs() < 1e-9, "{:?}", job.bounds_m);
        assert!((job.bounds_m[4] - 0.2).abs() < 1e-9, "{:?}", job.bounds_m);
        assert!((job.bounds_m[5] - 3.0).abs() < 1e-9, "{:?}", job.bounds_m);
        assert!(job.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_file_that_is_not_ifc_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: ifcopenshell is not importable in this environment");
            return Ok(());
        }
        let error = run_model(
            "ISO-10303-21;\nDATA;\n#1=NOTANENTITY('x');\nENDSEC;\nEND-ISO-10303-21;\n",
            Duration::from_secs(60),
        )
        .err()
        .unwrap_or_default();
        assert!(!error.is_empty(), "an unknown entity must fail");
        Ok(())
    }

    #[test]
    fn benchmark_runs_when_ifcopenshell_is_importable() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: ifcopenshell is not importable in this environment");
            return Ok(());
        }
        let result =
            run_wall_volume_benchmark(Duration::from_secs(180)).map_err(std::io::Error::other)?;
        assert_eq!(result.vertices, 8);
        assert_eq!(result.triangles, 12);
        assert!(
            result.error_percent < 1e-9,
            "IFC volume {} m³ differs from {} m³ by {:.3e}%",
            result.measured_volume_m3,
            result.analytic_volume_m3,
            result.error_percent
        );
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
