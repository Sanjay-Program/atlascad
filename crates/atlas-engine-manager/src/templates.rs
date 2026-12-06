//! Starter job inputs built from the active document.
//!
//! The engine manager's submission form holds the input each adapter is tested with, so a submitted
//! job is the same kind of program a verified run uses. That input is fixed text, though: it does
//! not know what the user has modelled. This module answers the next question — "what does a
//! solver input for *this* document look like" — for the job types whose geometry maps onto the
//! solver's own vocabulary:
//!
//! * a Gmsh `.geo` script whose box spans the document's axis-aligned bounds, and
//! * an OpenVSP AngelScript whose ellipsoid spans the same bounds,
//!
//! plus the EnergyPlus design-day case, whose input is a complete schema rather than a shape and so
//! cannot be derived from CAD geometry at all: the studio hands back the case its own adapter
//! benchmark runs, which is the honest starting point until a CAD-to-thermal-zone mapping exists.
//!
//! Only `ngspice` (a circuit), `calculix` (a finite-element deck) and `su2` (a CFD configuration
//! with a surface mesh) have no starter template here: there is no geometry mapping for any of them
//! that would not be an invention, so their form keeps the adapter's example text.

use crate::energyplus;
use crate::execution::{ENERGYPLUS_JOB_TYPE, GMSH_JOB_TYPE, OPENVSP_JOB_TYPE};
use serde::Serialize;

/// The document's axis-aligned bounds, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Bounds {
    /// Extent along each axis; never negative, since `min` is the component-wise minimum.
    #[must_use]
    pub fn extent(&self) -> [f64; 3] {
        [
            (self.max[0] - self.min[0]).max(0.0),
            (self.max[1] - self.min[1]).max(0.0),
            (self.max[2] - self.min[2]).max(0.0),
        ]
    }

    /// Centre of the box.
    #[must_use]
    pub fn centre(&self) -> [f64; 3] {
        [
            (self.min[0] + self.max[0]) / 2.0,
            (self.min[1] + self.max[1]) / 2.0,
            (self.min[2] + self.max[2]) / 2.0,
        ]
    }
}

/// One parameter of the template, under the name the job type expects it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TemplateParameter {
    pub name: &'static str,
    pub text: String,
}

/// Why no template was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// The job type has no starter input derived from the document.
    Unsupported(String),
    /// The job type maps geometry, and the document has no solid to take bounds from.
    NoGeometry(&'static str),
}

impl std::fmt::Display for TemplateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TemplateError::Unsupported(job_type) => write!(
                formatter,
                "no starter input is derived from the active document for job type `{job_type}`; \
                 supported templates: {GMSH_JOB_TYPE}, {ENERGYPLUS_JOB_TYPE}, {OPENVSP_JOB_TYPE}"
            ),
            TemplateError::NoGeometry(what) => write!(
                formatter,
                "this project has no solid to {what}: build a body before asking for a template"
            ),
        }
    }
}

impl std::error::Error for TemplateError {}

/// A starter input, with the evidence for where each parameter's text came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Template {
    pub engine_id: &'static str,
    pub job_type: &'static str,
    /// `active_document` when the text was derived from the model, `adapter_case` when it is the
    /// input the adapter's own benchmark runs.
    pub source: &'static str,
    pub parameters: Vec<TemplateParameter>,
    pub notes: Vec<String>,
}

/// Build the starter input for `job_type`.
///
/// `bounds` is the active document's axis-aligned bounds, required by the geometry job types and
/// ignored by the rest.
///
/// # Errors
/// `Unsupported` when no template exists for the job type, `NoGeometry` when the job type maps the
/// document's geometry and none was supplied.
pub fn template(
    job_type: &str,
    document: &str,
    bounds: Option<Bounds>,
) -> Result<Template, TemplateError> {
    match job_type {
        GMSH_JOB_TYPE => {
            let bounds = bounds.ok_or(TemplateError::NoGeometry(
                "take bounds from for a Gmsh script",
            ))?;
            Ok(gmsh_box(document, bounds))
        }
        OPENVSP_JOB_TYPE => {
            let bounds = bounds.ok_or(TemplateError::NoGeometry(
                "take bounds from for an OpenVSP script",
            ))?;
            Ok(openvsp_ellipsoid(document, bounds))
        }
        ENERGYPLUS_JOB_TYPE => Ok(energyplus_design_day()),
        other => Err(TemplateError::Unsupported(other.to_string())),
    }
}

/// A `.geo` script meshing a box over the document's bounds.
///
/// A box is what the bounds describe, so the script is a true statement about the document only
/// when the body is a box; the comment in the script and the note both say so.
#[must_use]
pub fn gmsh_box(document: &str, bounds: Bounds) -> Template {
    let extent = bounds.extent();
    let characteristic = (extent[0].max(extent[1]).max(extent[2]) / 10.0).clamp(0.5, 100.0);
    let script = format!(
        "// AtlasCAD document \"{document}\": a box over its axis-aligned bounds\n\
         // ({x} x {y} x {z} mm). Replace the box with the body's own surfaces when it is not one.\n\
         SetFactory(\"OpenCASCADE\");\n\
         Box(1) = {{{x0}, {y0}, {z0}, {x}, {y}, {z}}};\n\
         Mesh.CharacteristicLengthMax = {characteristic};\n\
         Mesh 3;\n",
        x = quantity(extent[0]),
        y = quantity(extent[1]),
        z = quantity(extent[2]),
        x0 = quantity(bounds.min[0]),
        y0 = quantity(bounds.min[1]),
        z0 = quantity(bounds.min[2]),
        characteristic = quantity(characteristic),
    );
    Template {
        engine_id: "gmsh",
        job_type: GMSH_JOB_TYPE,
        source: "active_document",
        parameters: vec![TemplateParameter {
            name: "geo",
            text: script,
        }],
        notes: vec![format!(
            "Built from the active document's bounds: {x} x {y} x {z} mm at ({x0}, {y0}, {z0}); \
             a box is exact only when the body is one.",
            x = quantity(extent[0]),
            y = quantity(extent[1]),
            z = quantity(extent[2]),
            x0 = quantity(bounds.min[0]),
            y0 = quantity(bounds.min[1]),
            z0 = quantity(bounds.min[2]),
        )],
    }
}

/// An AngelScript that builds an ellipsoid spanning the document's bounds and writes its
/// component results, mirroring what the adapter's benchmark script does.
#[must_use]
pub fn openvsp_ellipsoid(document: &str, bounds: Bounds) -> Template {
    let extent = bounds.extent();
    let centre = bounds.centre();
    let script = format!(
        "void main()\n{{\n\
         \x20   // AtlasCAD document \"{document}\": an ellipsoid spanning its axis-aligned\n\
         \x20   // bounds ({x} x {y} x {z} mm, centre at {cx}, {cy}, {cz}).\n\
         \x20   string eid = AddGeom( \"ELLIPSOID\", \"\" );\n\
         \x20   SetParmVal( eid, \"X_Location\", \"XForm\", {cx} );\n\
         \x20   SetParmVal( eid, \"Y_Location\", \"XForm\", {cy} );\n\
         \x20   SetParmVal( eid, \"Z_Location\", \"XForm\", {cz} );\n\
         \x20   SetParmVal( eid, \"X_Len\", \"BBox\", {rx} );\n\
         \x20   SetParmVal( eid, \"Y_Len\", \"BBox\", {ry} );\n\
         \x20   SetParmVal( eid, \"Z_Len\", \"BBox\", {rz} );\n\
         \x20   Update();\n\
         \x20   ComputeCompGeom( SET_ALL, false, 0 );\n\
         \x20   string comp = FindLatestResultsID( \"Comp_Geom\" );\n\
         \x20   WriteResultsCSVFile( comp, \"comp.csv\" );\n\
         }}\n",
        x = quantity(extent[0]),
        y = quantity(extent[1]),
        z = quantity(extent[2]),
        cx = quantity(centre[0]),
        cy = quantity(centre[1]),
        cz = quantity(centre[2]),
        rx = quantity(extent[0] / 2.0),
        ry = quantity(extent[1] / 2.0),
        rz = quantity(extent[2] / 2.0),
    );
    Template {
        engine_id: "openvsp",
        job_type: OPENVSP_JOB_TYPE,
        source: "active_document",
        parameters: vec![TemplateParameter {
            name: "script",
            text: script,
        }],
        notes: vec![format!(
            "Built from the active document's bounds: an ellipsoid of semi-axes {rx}, {ry}, {rz} mm \
             at ({cx}, {cy}, {cz}); the body's own shape is not translated, so edit the script for \
             a real model.",
            rx = quantity(extent[0] / 2.0),
            ry = quantity(extent[1] / 2.0),
            rz = quantity(extent[2] / 2.0),
            cx = quantity(centre[0]),
            cy = quantity(centre[1]),
            cz = quantity(centre[2]),
        )],
    }
}

/// The EnergyPlus design-day case the adapter's own benchmark runs.
///
/// A thermal zone is not a CAD solid: the studio has no mapping from a B-rep body to surfaces,
/// constructions and schedules, and inventing one would produce a case that simulates but does not
/// describe the model. So the template is the adapter's verified case, labelled as such.
#[must_use]
pub fn energyplus_design_day() -> Template {
    Template {
        engine_id: "energyplus",
        job_type: ENERGYPLUS_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "epjson",
            text: energyplus::design_day_case(),
        }],
        notes: vec![
            "This is the design-day case the EnergyPlus adapter is benchmarked with: one zone, \
             constant outdoor temperature, 24 hourly report rows."
                .to_string(),
            "The studio does not translate a CAD solid into thermal surfaces, so the case is a \
             verified starting point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// Compact fixed-precision number for solver scripts: no exponent, no trailing zeros.
fn quantity(value: f64) -> String {
    let rounded = (value * 1e6).round() / 1e6;
    let mut text = format!("{rounded:.6}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" { "0".to_string() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Bounds {
        Bounds {
            min: [0.0, 0.0, 0.0],
            max: [40.0, 30.0, 10.0],
        }
    }

    #[test]
    fn bounds_report_their_extent_and_centre() {
        let bounds = Bounds {
            min: [-5.0, 2.0, 0.0],
            max: [15.0, 12.0, 4.0],
        };
        assert_eq!(bounds.extent(), [20.0, 10.0, 4.0]);
        assert_eq!(bounds.centre(), [5.0, 7.0, 2.0]);
    }

    #[test]
    fn a_gmsh_template_boxes_the_documents_bounds() -> Result<(), Box<dyn std::error::Error>> {
        let template =
            template(GMSH_JOB_TYPE, "bracket", Some(bounds())).map_err(|_| "template")?;
        assert_eq!(template.source, "active_document");
        assert_eq!(template.engine_id, "gmsh");
        let geo = &template.parameters[0];
        assert_eq!(geo.name, "geo");
        assert!(
            geo.text.contains("Box(1) = {0, 0, 0, 40, 30, 10};"),
            "{}",
            geo.text
        );
        assert!(geo.text.contains("Mesh 3;"), "{}", geo.text);
        assert!(geo.text.contains("\"bracket\""), "{}", geo.text);
        // A long edge of 40 mm is meshed at a 4 mm characteristic length.
        assert!(
            geo.text.contains("Mesh.CharacteristicLengthMax = 4;"),
            "{}",
            geo.text
        );
        assert!(
            template.notes[0].contains("40 x 30 x 10"),
            "{:?}",
            template.notes
        );
        Ok(())
    }

    #[test]
    fn an_openvsp_template_spans_the_bounds_with_an_ellipsoid()
    -> Result<(), Box<dyn std::error::Error>> {
        let template =
            template(OPENVSP_JOB_TYPE, "wing", Some(bounds())).map_err(|_| "template")?;
        let script = &template.parameters[0];
        assert_eq!(script.name, "script");
        assert!(script.text.contains("void main()"), "{}", script.text);
        assert!(
            script
                .text
                .contains("SetParmVal( eid, \"X_Len\", \"BBox\", 20 )"),
            "{}",
            script.text
        );
        assert!(
            script
                .text
                .contains("SetParmVal( eid, \"Z_Location\", \"XForm\", 5 )"),
            "{}",
            script.text
        );
        assert!(
            script
                .text
                .contains("WriteResultsCSVFile( comp, \"comp.csv\" )"),
            "{}",
            script.text
        );
        Ok(())
    }

    #[test]
    fn the_energyplus_template_is_the_adapters_design_day_case()
    -> Result<(), Box<dyn std::error::Error>> {
        let template = template(ENERGYPLUS_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        assert_eq!(template.source, "adapter_case");
        assert_eq!(template.parameters[0].name, "epjson");
        // It is the same text the adapter runs, so it must parse as the epJSON object it claims.
        let parsed: serde_json::Value = serde_json::from_str(&template.parameters[0].text)?;
        assert!(parsed.get("Building").is_some(), "missing Building");
        assert!(parsed.get("Zone").is_some(), "missing Zone");
        Ok(())
    }

    #[test]
    fn a_job_type_without_a_mapping_is_refused_and_names_what_it_supports()
    -> Result<(), Box<dyn std::error::Error>> {
        let error = template("spice_netlist", "studio", None)
            .err()
            .ok_or("a job type without a mapping must be refused")?;
        let message = error.to_string();
        assert!(message.contains("spice_netlist"), "{message}");
        assert!(message.contains(GMSH_JOB_TYPE), "{message}");
        assert!(message.contains(ENERGYPLUS_JOB_TYPE), "{message}");
        assert!(message.contains(OPENVSP_JOB_TYPE), "{message}");
        Ok(())
    }

    #[test]
    fn a_geometry_template_without_a_solid_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let error = template(GMSH_JOB_TYPE, "empty", None)
            .err()
            .ok_or("a geometry template without bounds must be refused")?;
        assert!(error.to_string().contains("has no solid"), "{error}");
        Ok(())
    }

    #[test]
    fn quantities_are_fixed_precision_without_trailing_zeros() {
        assert_eq!(quantity(40.0), "40");
        assert_eq!(quantity(0.0), "0");
        assert_eq!(quantity(-0.0), "0");
        assert_eq!(quantity(1.0 / 3.0), "0.333333");
        assert_eq!(quantity(12.5), "12.5");
    }
}
