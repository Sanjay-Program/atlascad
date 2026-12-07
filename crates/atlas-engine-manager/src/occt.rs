//! Real Open CASCADE (OCCT) benchmark adapter, driven through pythonocc-core.
//!
//! OCCT is a B-Rep kernel shipped as a C++ library, so this adapter drives it through its
//! Python bindings: it builds a box, cuts a cylindrical through-hole with the boolean engine and
//! asks OCCT's own geometric-properties algorithm for the volume, surface area and centre of mass
//! of the resulting solid. The references are the closed-form values of the same solid
//! (`a·b·c − πr²h` for the volume, the box faces minus two hole circles plus the bore wall for the
//! area, the box centre for the centroid), so the check covers the boolean operation, the
//! tessellation-free mass properties and the solid's validity, not one function call.
//!
//! The interpreter is discovered by [`crate::python`]; `OCC` must be importable from it.

use crate::process::provenance;
use crate::python;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Box dimensions of the test case, in millimetres.
const BOX_LENGTH_MM: f64 = 40.0;
const BOX_WIDTH_MM: f64 = 30.0;
const BOX_HEIGHT_MM: f64 = 20.0;
/// Radius of the cylindrical through-hole drilled along the box height, in millimetres.
const HOLE_RADIUS_MM: f64 = 6.0;
/// Density used for the derived mass, in kg/m³ (steel).
const DENSITY_KG_M3: f64 = 7_850.0;

/// Verified result of one real OCCT run.
#[derive(Debug, Clone, Serialize)]
pub struct OcctBenchmark {
    pub solver_version: String,
    pub executable: String,
    pub box_length_mm: f64,
    pub box_width_mm: f64,
    pub box_height_mm: f64,
    pub hole_radius_mm: f64,
    /// Volume of the cut solid from OCCT's geometric properties, in mm³.
    pub measured_volume_mm3: f64,
    /// `a·b·c − πr²h`, in mm³.
    pub analytic_volume_mm3: f64,
    /// Surface area of the cut solid, in mm².
    pub measured_area_mm2: f64,
    /// Box faces, less the two hole circles, plus the bore wall, in mm².
    pub analytic_area_mm2: f64,
    /// Centre of mass of the cut solid, in mm.
    pub centroid_mm: [f64; 3],
    /// `measured_volume_mm3 × density`, in kg.
    pub mass_kg: f64,
    /// Whether `BRepCheck_Analyzer` accepts the boolean result as a valid solid.
    pub valid_solid: bool,
    /// Volume error against the closed form, in percent.
    pub error_percent: f64,
    /// Surface-area error against the closed form, in percent.
    pub area_error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the solver's stdout.
    pub provenance_hash: String,
}

/// The interpreter and the OCCT version, when the bindings are importable.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let python = python::discover_python()?;
    // pythonocc-core ships no distribution metadata, so the version is the module's `VERSION`.
    let version =
        python::module_version_or_attribute("OCC", "VERSION", Duration::from_secs(60)).ok()?;
    Some((python, version))
}

/// Detected OCCT version, or an error when the bindings cannot be imported.
pub fn probe_version() -> Result<String, String> {
    python::module_version_or_attribute("OCC", "VERSION", Duration::from_secs(60))
}

/// Cut the hole, measure the solid and compare with the closed-form values.
pub fn run_boolean_volume_benchmark(timeout: Duration) -> Result<OcctBenchmark, String> {
    let (executable, version) = available().ok_or(
        "OCC is not importable: set ATLAS_PYTHON to an interpreter with pythonocc-core installed",
    )?;
    let started = Instant::now();
    let (result, stdout) = python::run_json(benchmark_script(), timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let measured_volume_mm3 = python::number(&result, "volume_mm3")?;
    let measured_area_mm2 = python::number(&result, "area_mm2")?;
    let valid_solid = python::boolean(&result, "valid")?;
    if !valid_solid {
        return Err("OCCT's boolean result is not a valid solid".to_string());
    }
    let centroid = result
        .get("centroid_mm")
        .and_then(serde_json::Value::as_array)
        .filter(|values| values.len() == 3)
        .ok_or("OCCT returned no three-component centre of mass")?;
    let mut centroid_mm = [0.0; 3];
    for (slot, value) in centroid_mm.iter_mut().zip(centroid) {
        *slot = value
            .as_f64()
            .ok_or("OCCT returned a non-numeric centre of mass")?;
    }

    let analytic_volume_mm3 = analytic_volume_mm3();
    let analytic_area_mm2 = analytic_area_mm2();
    let error_percent =
        (measured_volume_mm3 - analytic_volume_mm3).abs() / analytic_volume_mm3 * 100.0;
    let area_error_percent =
        (measured_area_mm2 - analytic_area_mm2).abs() / analytic_area_mm2 * 100.0;

    Ok(OcctBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        box_length_mm: BOX_LENGTH_MM,
        box_width_mm: BOX_WIDTH_MM,
        box_height_mm: BOX_HEIGHT_MM,
        hole_radius_mm: HOLE_RADIUS_MM,
        measured_volume_mm3,
        analytic_volume_mm3,
        measured_area_mm2,
        analytic_area_mm2,
        centroid_mm,
        mass_kg: measured_volume_mm3 * DENSITY_KG_M3 * 1e-9,
        valid_solid,
        error_percent,
        area_error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[benchmark_script().as_bytes(), stdout.as_bytes()]),
    })
}

/// `a·b·c − πr²h`, the volume of the box with a centred through-hole.
fn analytic_volume_mm3() -> f64 {
    BOX_LENGTH_MM * BOX_WIDTH_MM * BOX_HEIGHT_MM
        - std::f64::consts::PI * HOLE_RADIUS_MM * HOLE_RADIUS_MM * BOX_HEIGHT_MM
}

/// Box faces, less the two circles the hole removes, plus the cylindrical bore wall.
fn analytic_area_mm2() -> f64 {
    let box_faces = 2.0
        * (BOX_LENGTH_MM * BOX_WIDTH_MM
            + BOX_LENGTH_MM * BOX_HEIGHT_MM
            + BOX_WIDTH_MM * BOX_HEIGHT_MM);
    let hole_circles = 2.0 * std::f64::consts::PI * HOLE_RADIUS_MM * HOLE_RADIUS_MM;
    let bore_wall = 2.0 * std::f64::consts::PI * HOLE_RADIUS_MM * BOX_HEIGHT_MM;
    box_faces - hole_circles + bore_wall
}

fn benchmark_script() -> &'static str {
    r#"import json
import math
from OCC.Core.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCC.Core.BRepCheck import BRepCheck_Analyzer
from OCC.Core.BRepGProp import brepgprop
from OCC.Core.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder
from OCC.Core.GProp import GProp_GProps
from OCC.Core.gp import gp_Ax2, gp_Dir, gp_Pnt

box = BRepPrimAPI_MakeBox(40.0, 30.0, 20.0).Shape()
hole = BRepPrimAPI_MakeCylinder(
    gp_Ax2(gp_Pnt(20.0, 15.0, 0.0), gp_Dir(0.0, 0.0, 1.0)), 6.0, 20.0
).Shape()
cut = BRepAlgoAPI_Cut(box, hole).Shape()

volume = GProp_GProps()
brepgprop.VolumeProperties(cut, volume)
area = GProp_GProps()
brepgprop.SurfaceProperties(cut, area)
centre = volume.CentreOfMass()

print(json.dumps({
    "volume_mm3": volume.Mass(),
    "area_mm2": area.Mass(),
    "centroid_mm": [centre.X(), centre.Y(), centre.Z()],
    "valid": bool(BRepCheck_Analyzer(cut).IsValid()),
}))
"#
}

/// The STEP file the adapter's job is benchmarked with: the same 40 × 30 × 20 mm box with an
/// r = 6 mm through-hole, written by OCCT's own STEP writer (AP214, 434 entities).
pub const STEP_FIXTURE: &str = include_str!("occt_holed_box.step");

/// Whether `text` is an ISO-10303-21 exchange file, the format OCCT's STEP reader accepts.
#[must_use]
pub fn is_step(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("ISO-10303-21;") && text.contains("END-ISO-10303-21;")
}

/// Verified result of reading one submitted STEP model with OCCT.
#[derive(Debug, Clone, Serialize)]
pub struct OcctStepJob {
    pub solver_version: String,
    pub executable: String,
    /// Bytes of the submitted exchange file.
    pub file_bytes: usize,
    /// Roots the reader transferred into the model.
    pub roots: u64,
    /// Solids in the transferred shape.
    pub solids: u64,
    /// Whether `BRepCheck_Analyzer` accepts the transferred shape.
    pub valid_solid: bool,
    /// Volume of the transferred shape from OCCT's geometric properties, in mm³.
    pub volume_mm3: f64,
    /// Surface area of the transferred shape, in mm².
    pub area_mm2: f64,
    /// Centre of mass of the transferred shape, in mm.
    pub centroid_mm: [f64; 3],
    /// Axis-aligned bounds of the transferred shape (`xmin, ymin, zmin, xmax, ymax, zmax`), in mm,
    /// as OCCT's `Bnd_Box` reports them: the envelope carries its 1e-7 mm gap.
    pub bounds_mm: [f64; 6],
    pub elapsed_ms: u64,
    /// FNV-1a over the reader script and the solver's stdout.
    pub provenance_hash: String,
}

/// Read a submitted STEP file with OCCT and report the mass properties it computes.
///
/// The file is written to a private scratch directory and handed to the reader by path, so the
/// submitted text is data the kernel parses, never code the interpreter runs.
pub fn run_step_model(step: &str, timeout: Duration) -> Result<OcctStepJob, String> {
    let (executable, version) = available().ok_or(
        "OCC is not importable: set ATLAS_PYTHON to an interpreter with pythonocc-core installed",
    )?;
    let started = Instant::now();
    let (result, stdout) =
        python::run_json_with_input(step_job_script(), "model.step", step, timeout)?;
    if let Some(error) = result.get("error").and_then(serde_json::Value::as_str) {
        return Err(format!("OCCT rejected the submitted STEP file: {error}"));
    }
    let roots = python::number(&result, "roots")? as u64;
    let solids = python::number(&result, "solids")? as u64;
    let valid_solid = python::boolean(&result, "valid")?;
    let volume_mm3 = python::number(&result, "volume_mm3")?;
    if roots == 0 {
        return Err("OCCT transferred no root from the submitted STEP file".to_string());
    }
    if solids == 0 {
        return Err(
            "the submitted STEP file holds no solid: only bodies with volume can be measured"
                .to_string(),
        );
    }
    if !valid_solid {
        return Err(
            "OCCT's B-rep check rejects the solid read from the submitted file".to_string(),
        );
    }
    if !volume_mm3.is_finite() || volume_mm3 <= 0.0 {
        return Err(format!(
            "OCCT measured a volume of {volume_mm3} mm³, so the submitted file describes no solid"
        ));
    }
    let centroid_mm = vector(&result, "centroid_mm", 3)?;
    let bounds_mm = vector(&result, "bounds_mm", 6)?;
    let mut centroid = [0.0; 3];
    centroid.copy_from_slice(&centroid_mm);
    let mut bounds = [0.0; 6];
    bounds.copy_from_slice(&bounds_mm);

    Ok(OcctStepJob {
        solver_version: version,
        executable: executable.display().to_string(),
        file_bytes: step.len(),
        roots,
        solids,
        valid_solid,
        volume_mm3,
        area_mm2: python::number(&result, "area_mm2")?,
        centroid_mm: centroid,
        bounds_mm: bounds,
        elapsed_ms: u64::try_from(started.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .max(1),
        provenance_hash: provenance(&[step_job_script().as_bytes(), stdout.as_bytes()]),
    })
}

/// A fixed-length numeric array from the solver's JSON object.
fn vector(value: &serde_json::Value, key: &str, length: usize) -> Result<Vec<f64>, String> {
    let values = value
        .get(key)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("the solver output has no `{key}` array"))?;
    if values.len() != length {
        return Err(format!(
            "the solver output's `{key}` has {} values instead of {length}",
            values.len()
        ));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_f64()
                .ok_or_else(|| format!("the solver output's `{key}` has a non-numeric value"))
        })
        .collect()
}

fn step_job_script() -> &'static str {
    r#"import json
import os
from OCC.Core.Bnd import Bnd_Box
from OCC.Core.BRepBndLib import brepbndlib
from OCC.Core.BRepCheck import BRepCheck_Analyzer
from OCC.Core.BRepGProp import brepgprop
from OCC.Core.GProp import GProp_GProps
from OCC.Core.IFSelect import IFSelect_RetDone
from OCC.Core.STEPControl import STEPControl_Reader
from OCC.Core.TopAbs import TopAbs_SOLID
from OCC.Core.TopExp import TopExp_Explorer

reader = STEPControl_Reader()
status = reader.ReadFile(os.environ["ATLAS_JOB_INPUT"])
if status != IFSelect_RetDone:
    print(json.dumps({"error": "its STEP reader returned status %d" % status}))
    raise SystemExit(0)
roots = reader.TransferRoots()
shape = reader.OneShape()
if roots == 0 or shape is None:
    print(json.dumps({"error": "it transferred no root from the exchange file"}))
    raise SystemExit(0)

solids = 0
explorer = TopExp_Explorer(shape, TopAbs_SOLID)
while explorer.More():
    solids += 1
    explorer.Next()

volume = GProp_GProps()
brepgprop.VolumeProperties(shape, volume)
area = GProp_GProps()
brepgprop.SurfaceProperties(shape, area)
centre = volume.CentreOfMass()
bounds = Bnd_Box()
brepbndlib.Add(shape, bounds)

print(json.dumps({
    "roots": int(roots),
    "solids": solids,
    "valid": bool(BRepCheck_Analyzer(shape).IsValid()),
    "volume_mm3": volume.Mass(),
    "area_mm2": area.Mass(),
    "centroid_mm": [centre.X(), centre.Y(), centre.Z()],
    "bounds_mm": list(bounds.Get()),
}))
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closed_forms_match_the_hand_calculation() {
        // 40 x 30 x 20 box, six-millimetre-radius bore through the twenty-millimetre height.
        let volume = analytic_volume_mm3();
        assert!((volume - (24_000.0 - std::f64::consts::PI * 720.0)).abs() < 1e-9);
        assert!((volume - 21_738.053_289_415_35).abs() < 1e-6);
        let area = analytic_area_mm2();
        assert!((area - 5_727.787_565_803_085).abs() < 1e-6);
    }

    #[test]
    fn only_an_exchange_file_is_recognised_as_step() {
        assert!(is_step(STEP_FIXTURE));
        assert!(!is_step("{\"model\": 1}"));
        assert!(!is_step("ISO-10303-21;\nDATA;\n"));
        assert!(!is_step(""));
        // The fixture is the cut solid the benchmark builds, so its closed form is the same.
        assert!(STEP_FIXTURE.len() > 10_000, "{}", STEP_FIXTURE.len());
    }

    #[test]
    fn the_fixture_is_read_back_to_the_closed_form() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: pythonocc-core is not importable in this environment");
            return Ok(());
        }
        let job = run_step_model(STEP_FIXTURE, Duration::from_secs(180))
            .map_err(std::io::Error::other)?;
        assert!(job.valid_solid);
        assert_eq!(job.solids, 1);
        assert_eq!(job.file_bytes, STEP_FIXTURE.len());
        let volume_error =
            (job.volume_mm3 - analytic_volume_mm3()).abs() / analytic_volume_mm3() * 100.0;
        let area_error = (job.area_mm2 - analytic_area_mm2()).abs() / analytic_area_mm2() * 100.0;
        assert!(
            volume_error < 1e-9,
            "STEP round trip volume {} mm³ differs from {} mm³ by {volume_error:.3e}%",
            job.volume_mm3,
            analytic_volume_mm3()
        );
        assert!(area_error < 1e-9, "{area_error:.3e}%");
        // The bore is centred, so the centroid stays on the box's mid-plane.
        assert!(
            (job.centroid_mm[0] - 20.0).abs() < 1e-6,
            "{:?}",
            job.centroid_mm
        );
        assert!(
            (job.centroid_mm[1] - 15.0).abs() < 1e-6,
            "{:?}",
            job.centroid_mm
        );
        assert!((job.bounds_mm[0]).abs() < 1e-6, "{:?}", job.bounds_mm);
        assert!(
            (job.bounds_mm[3] - 40.0).abs() < 1e-6,
            "{:?}",
            job.bounds_mm
        );
        assert!(
            (job.bounds_mm[4] - 30.0).abs() < 1e-6,
            "{:?}",
            job.bounds_mm
        );
        assert!(
            (job.bounds_mm[5] - 20.0).abs() < 1e-6,
            "{:?}",
            job.bounds_mm
        );

        let again = run_step_model(STEP_FIXTURE, Duration::from_secs(180))
            .map_err(std::io::Error::other)?;
        assert_eq!(job.provenance_hash, again.provenance_hash);
        assert!(job.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_file_the_reader_rejects_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: pythonocc-core is not importable in this environment");
            return Ok(());
        }
        // The header is a valid exchange file, but the entity is not STEP syntax, so OCCT's
        // reader reports a failure status instead of a model.
        let broken = "ISO-10303-21;\nHEADER;\nDATA;\n#1 = ;\nENDSEC;\nEND-ISO-10303-21;\n";
        assert!(is_step(broken));
        let error = run_step_model(broken, Duration::from_secs(180))
            .err()
            .ok_or("a malformed entity must not be read as a model")?;
        assert!(error.contains("rejected"), "{error}");

        // A well-formed file that carries no shape at all transfers no root.
        let empty = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\n\
                     FILE_NAME('x','',(''),(''),'','','');\n\
                     FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\nENDSEC;\n\
                     END-ISO-10303-21;\n";
        let error = run_step_model(empty, Duration::from_secs(180))
            .err()
            .ok_or("a file with an empty data section must not be read as a model")?;
        assert!(error.contains("no root"), "{error}");
        Ok(())
    }

    #[test]
    fn benchmark_runs_when_pythonocc_is_importable() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: pythonocc-core is not importable in this environment");
            return Ok(());
        }
        let result = run_boolean_volume_benchmark(Duration::from_secs(180))
            .map_err(std::io::Error::other)?;
        assert!(result.valid_solid);
        assert!(
            result.error_percent < 1e-9,
            "OCCT volume {} mm³ differs from {} mm³ by {:.3e}%",
            result.measured_volume_mm3,
            result.analytic_volume_mm3,
            result.error_percent
        );
        assert!(
            result.area_error_percent < 1e-9,
            "OCCT area {} mm² differs from {} mm² by {:.3e}%",
            result.measured_area_mm2,
            result.analytic_area_mm2,
            result.area_error_percent
        );
        // The bore is centred on the box, so the centroid stays at the box centre.
        let expected_centroid = [BOX_LENGTH_MM / 2.0, BOX_WIDTH_MM / 2.0, BOX_HEIGHT_MM / 2.0];
        for (axis, (measured, expected)) in ["x", "y", "z"]
            .iter()
            .zip(result.centroid_mm.iter().zip(expected_centroid))
        {
            assert!(
                (measured - expected).abs() < 1e-9,
                "centroid {axis} is {measured} mm, expected {expected} mm"
            );
        }
        assert!((result.mass_kg - result.measured_volume_mm3 * DENSITY_KG_M3 * 1e-9).abs() < 1e-12);
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
