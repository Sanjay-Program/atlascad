//! Analytic B-rep STEP export.
//!
//! The writer is truck's own STEP serialiser ([`truck_stepio::out`]), fed the kernel's live
//! topological solid rather than a tessellation. A planar face is written as a real `PLANE` and a
//! straight edge as a real `LINE`; nothing is approximated into triangles.
//!
//! # Verified slice
//!
//! Planar bodies with straight edges — boxes, plates, extruded polylines and planar boolean
//! results. Open CASCADE reads such a file as the kernel's own faces (`6` for a box, not `12`
//! triangles), with the exact volume and a valid closed solid. `crates/cad-kernel-truck`'s tests
//! assert the entity content, and `scripts/check-step-occt.py` asserts the independent reader's
//! answer.
//!
//! A body with any other surface or curve is **refused**, with the offending face or edge named:
//!
//! * a revolved face is a genuine `SURFACE_OF_REVOLUTION`, but truck represents the circular edges
//!   as cubic B-splines within 1e-4 mm, and Open CASCADE then calls the shell invalid. Writing that
//!   file would look analytic while a commercial reader rejects it.
//! * a boolean intersection edge is an `IntersectionCurve`, which truck's writer cannot express.
//!
//! The fix for both is exact curve geometry (or a `CIRCLE`/`B_SPLINE_CURVE` mapper) in the kernel,
//! not a looser test. Until then the caller is told to request the tessellated representation.
//!
//! # Schema
//!
//! The entities truck emits are the AP214 geometry subset (`ADVANCED_BREP_SHAPE_REPRESENTATION`,
//! `FACE_SURFACE`, analytic surfaces). Those entities are also part of the AP242 managed model
//! based 3D engineering MIM, so the header declares AP242 and the protocol definition names it.
//! Only the header and the product name are ours; the geometry text is truck's.

use truck_modeling as mt;
use truck_stepio::out;

use cad_contract::error::{KernelError, Result};

/// AP242 schema name used in `FILE_SCHEMA`.
pub const AP242_SCHEMA: &str =
    "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }";

/// Why this solid cannot be written analytically yet, if it cannot.
fn unsupported_geometry(solid: &mt::Solid) -> Option<String> {
    let surface_kind = |surface: &mt::Surface| match surface {
        mt::Surface::Plane(_) => None,
        mt::Surface::BSplineSurface(_) => Some("a B-spline surface"),
        mt::Surface::NurbsSurface(_) => Some("a NURBS surface"),
        mt::Surface::RevolutedCurve(_) => Some("a surface of revolution"),
    };
    for (index, face) in solid.face_iter().enumerate() {
        if let Some(kind) = surface_kind(&face.surface()) {
            return Some(format!("face {} is {kind}", index + 1));
        }
    }

    let curve_kind = |curve: &mt::Curve| match curve {
        mt::Curve::Line(_) => None,
        mt::Curve::BSplineCurve(_) => Some("a B-spline edge"),
        mt::Curve::NurbsCurve(_) => Some("a NURBS edge"),
        mt::Curve::IntersectionCurve(_) => Some("an intersection-curve edge"),
    };
    let mut seen = std::collections::HashSet::new();
    for edge in solid.edge_iter() {
        if !seen.insert(edge.id()) {
            continue;
        }
        if let Some(kind) = curve_kind(&edge.curve()) {
            return Some(format!("an edge is {kind}"));
        }
    }
    None
}

/// The complete AP242 text for one solid.
pub(crate) fn step_text(solid: &mt::Solid, name: &str) -> Result<String> {
    if let Some(reason) = unsupported_geometry(solid) {
        return Err(KernelError::Failed(format!(
            "this body is not described analytically by the current writer ({reason}); request \
             representation=tessellated for a faceted file"
        )));
    }

    let compressed = solid.compress();
    let models: out::StepModels<'_, _, _, _> = std::iter::once(&compressed).collect();
    let mut text = String::new();
    if write_display(&mut text, &models).is_err() {
        let why = text
            .lines()
            .last()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .unwrap_or("the kernel has no analytic surface for this face");
        return Err(KernelError::Failed(format!(
            "STEP export of this body is not described analytically: {why}"
        )));
    }

    // truck writes an AP214 product structure; replace the protocol and schema, give the product
    // its real name, and use the ADVANCED_FACE entity (a subtype of FACE_SURFACE) that AP242
    // advanced-brep readers expect.
    let escaped = name.replace('\'', "''");
    let body = text
        .replace(
            "#1 = APPLICATION_PROTOCOL_DEFINITION('international standard', 'automotive_design', 2000, #2);",
            "#1 = APPLICATION_PROTOCOL_DEFINITION('international standard', 'ap242_managed_model_based_3d_engineering', 2020, #2);",
        )
        .replace(
            "#7 = PRODUCT('','','', (#8));",
            &format!("#7 = PRODUCT('{escaped}','{escaped}','', (#8));"),
        )
        .replace("FACE_SURFACE(", "ADVANCED_FACE(");

    Ok(format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('AtlasCAD analytic boundary representation','2;1'),'2;1');\nFILE_NAME('{escaped}.stp','1970-01-01T00:00:00',('AtlasCAD'),('AtlasCAD'),'AtlasCAD','AtlasCAD','');\nFILE_SCHEMA(('{AP242_SCHEMA}'));\nENDSEC;\nDATA;\n{body}ENDSEC;\nEND-ISO-10303-21;\n"
    ))
}

/// Format `display`, keeping the partial text so a failure can name its reason.
fn write_display(text: &mut String, display: &impl std::fmt::Display) -> std::fmt::Result {
    use std::fmt::Write;
    write!(text, "{display}")
}
