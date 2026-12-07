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
//! The same rule covers the library engines whose input is their own data format — a pandapower
//! network, an EPANET or SWMM `.inp` model, an RDKit molecule — since a solid carries no buses,
//! pipes or molecular graph.
//!
//! Only `ngspice` (a circuit), `calculix` (a finite-element deck) and `su2` (a CFD configuration
//! with a surface mesh) have no starter template here: there is no geometry mapping for any of them
//! that would not be an invention, so their form keeps the adapter's example text.

use crate::execution::{
    CANTERA_JOB_TYPE, ENERGYPLUS_JOB_TYPE, EPANET_JOB_TYPE, GMSH_JOB_TYPE, IFC_JOB_TYPE,
    JSBSIM_JOB_TYPE, KICAD_JOB_TYPE, MODFLOW_JOB_TYPE, MUJOCO_JOB_TYPE, OCCT_JOB_TYPE,
    OPENDSS_JOB_TYPE, OPENFOAM_JOB_TYPE, OPENVSP_JOB_TYPE, PANDAPOWER_JOB_TYPE, RDKIT_JOB_TYPE,
    SWMM_JOB_TYPE,
};
use crate::{
    cantera, energyplus, epanet, ifcopenshell, jsbsim, kicad, modflow, mujoco, occt, opendss,
    openfoam, pandapower, rdkit, swmm,
};
use serde::Serialize;

/// Every job type this module can start a form with.
const SUPPORTED_TEMPLATES: &[&str] = &[
    GMSH_JOB_TYPE,
    OPENVSP_JOB_TYPE,
    ENERGYPLUS_JOB_TYPE,
    PANDAPOWER_JOB_TYPE,
    EPANET_JOB_TYPE,
    SWMM_JOB_TYPE,
    RDKIT_JOB_TYPE,
    OPENFOAM_JOB_TYPE,
    MUJOCO_JOB_TYPE,
    CANTERA_JOB_TYPE,
    KICAD_JOB_TYPE,
    IFC_JOB_TYPE,
    MODFLOW_JOB_TYPE,
    JSBSIM_JOB_TYPE,
    OPENDSS_JOB_TYPE,
    OCCT_JOB_TYPE,
];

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
                 supported templates: {}",
                SUPPORTED_TEMPLATES.join(", ")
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
        PANDAPOWER_JOB_TYPE => Ok(pandapower_network()),
        EPANET_JOB_TYPE => Ok(epanet_network()),
        SWMM_JOB_TYPE => Ok(swmm_network()),
        RDKIT_JOB_TYPE => Ok(rdkit_smiles()),
        OPENFOAM_JOB_TYPE => Ok(openfoam_case()),
        MUJOCO_JOB_TYPE => Ok(mujoco_model()),
        CANTERA_JOB_TYPE => Ok(cantera_mixture()),
        KICAD_JOB_TYPE => Ok(kicad_board()),
        IFC_JOB_TYPE => Ok(ifc_model()),
        OPENDSS_JOB_TYPE => Ok(opendss_circuit()),
        MODFLOW_JOB_TYPE => Ok(modflow_model()),
        JSBSIM_JOB_TYPE => Ok(jsbsim_aircraft()),
        OCCT_JOB_TYPE => Ok(occt_step()),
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

/// The two-bus network the pandapower adapter is benchmarked with.
///
/// A CAD solid carries no bus, line or load, so this is a verified starting point labelled as the
/// adapter's case, not a translation of the model.
#[must_use]
pub fn pandapower_network() -> Template {
    Template {
        engine_id: "pandapower",
        job_type: PANDAPOWER_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "network",
            text: pandapower::example_network().to_string(),
        }],
        notes: vec![
            "This is the two-bus network the pandapower adapter is benchmarked with: a slack bus at \
             1 pu feeding a 1 MW load through 0.1 + 0.1j pu of line impedance."
                .to_string(),
            "A CAD solid has no buses, lines or loads, so the text is a verified starting point, \
             not a model of the active document."
                .to_string(),
        ],
    }
}

/// The one-pipe network the EPANET adapter is benchmarked with, as an `.inp` file.
#[must_use]
pub fn epanet_network() -> Template {
    Template {
        engine_id: "epanet",
        job_type: EPANET_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "network",
            text: epanet::example_network().to_string(),
        }],
        notes: vec![
            "This is the one-pipe network the EPANET adapter is benchmarked with: a 100 m head \
             reservoir feeding a 0.05 m³/s junction through 1 km of 300 mm pipe."
                .to_string(),
            "A CAD solid has no reservoirs, junctions or pipes, so the text is a verified starting \
             point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// The single-conduit model the SWMM adapter is benchmarked with, as an `.inp` file.
#[must_use]
pub fn swmm_network() -> Template {
    Template {
        engine_id: "swmm",
        job_type: SWMM_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "network",
            text: swmm::example_network().to_string(),
        }],
        notes: vec![
            "This is the single-conduit model the SWMM adapter is benchmarked with: 100 m of 500 mm \
             pipe on a 0.5 % grade carrying a constant 0.1 m³/s inflow."
                .to_string(),
            "A CAD solid has no catchments, nodes or conduits, so the text is a verified starting \
             point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// Benzene in SMILES, the molecule the RDKit adapter is benchmarked with.
#[must_use]
pub fn rdkit_smiles() -> Template {
    Template {
        engine_id: "rdkit",
        job_type: RDKIT_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "smiles",
            text: rdkit::example_smiles().to_string(),
        }],
        notes: vec![
            "This is the molecule the RDKit adapter is benchmarked with: benzene, C6H6."
                .to_string(),
            "A CAD solid carries no molecular graph, so the text is a verified starting point, not \
             a molecule taken from the active document."
                .to_string(),
        ],
    }
}

/// The whole OpenFOAM case the adapter is benchmarked with, as a JSON map of path to file text.
///
/// An OpenFOAM job is a case directory, so the template carries every dictionary the verified run
/// uses rather than an empty shell; a solid has no honest mapping to a set of case files.
#[must_use]
pub fn openfoam_case() -> Template {
    let files: serde_json::Map<String, serde_json::Value> = openfoam::example_case()
        .into_iter()
        .map(|(path, text)| (path, serde_json::Value::String(text)))
        .collect();
    let text = serde_json::to_string_pretty(&files).unwrap_or_else(|_| "{}".to_string());
    Template {
        engine_id: "openfoam",
        job_type: OPENFOAM_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter { name: "case", text }],
        notes: vec![
            "This is the planar Couette case the OpenFOAM adapter is benchmarked with: a 100 mm \
             × 10 mm channel, a moving top wall and `icoFoam` to 20 s."
                .to_string(),
            "A CAD solid has no mesh, boundary conditions or solver settings, so the text is a \
             verified starting point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// The MJCF model the MuJoCo adapter drops from a known height.
#[must_use]
pub fn mujoco_model() -> Template {
    Template {
        engine_id: "mujoco",
        job_type: MUJOCO_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "model",
            text: mujoco::example_model().to_string(),
        }],
        notes: vec![
            "This is the free-fall model the MuJoCo adapter is benchmarked with: one body with a \
             free joint 10 m above the ground, stepped at 1e-5 s."
                .to_string(),
            "A CAD solid carries no joints, inertias or actuators, so the text is a verified \
             starting point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// The mixture the Cantera adapter equilibrates: stoichiometric methane in air.
#[must_use]
pub fn cantera_mixture() -> Template {
    Template {
        engine_id: "cantera",
        job_type: CANTERA_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "mixture",
            text: cantera::example_mixture().to_string(),
        }],
        notes: vec![
            "This is the mixture the Cantera adapter is benchmarked with: `gri30.yaml`, methane and \
             air, equilibrated at constant enthalpy and pressure."
                .to_string(),
            "A CAD solid has no chemical composition, so the text is a verified starting point, \
             not a model of the active document."
                .to_string(),
        ],
    }
}

/// The board the KiCad adapter is benchmarked with: three track pairs under the clearance rule.
#[must_use]
pub fn kicad_board() -> Template {
    Template {
        engine_id: "kicad",
        job_type: KICAD_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "board",
            text: kicad::example_board(),
        }],
        notes: vec![
            "This is the board the KiCad adapter is benchmarked with: three pairs of tracks on \
             separate nets whose gaps violate the default 0.20 mm clearance."
                .to_string(),
            "A CAD solid has no copper, nets or footprints, so the text is a verified starting \
             point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// The IFC4 wall the IfcOpenShell adapter builds and re-meshes.
#[must_use]
pub fn ifc_model() -> Template {
    Template {
        engine_id: "ifcopenshell",
        job_type: IFC_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "model",
            text: ifcopenshell::example_model().to_string(),
        }],
        notes: vec![
            "This is the model the IfcOpenShell adapter is benchmarked with: an IFC4 wall 2 × 0.2 \
             × 3 m extruded from a rectangle."
                .to_string(),
            "A CAD solid carries no IFC entities, so the text is a verified starting point, not a \
             model of the active document."
                .to_string(),
        ],
    }
}

/// The aircraft the JSBSim adapter is verified with: a mass with no lift and no drag.
#[must_use]
pub fn jsbsim_aircraft() -> Template {
    Template {
        engine_id: "jsbsim",
        job_type: JSBSIM_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "aircraft",
            text: jsbsim::example_aircraft().to_string(),
        }],
        notes: vec![
            "This is the aircraft the JSBSim adapter is checked with: 2,000 lb with no lift and no \
             drag, which one simulated second from rest must drop by ½ g t²."
                .to_string(),
            "A CAD solid has no mass, surfaces or engines, so the file is a verified starting \
             point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// The STEP file the OCCT adapter reads back: the same holed box its boolean benchmark cuts.
#[must_use]
pub fn occt_step() -> Template {
    Template {
        engine_id: "occt",
        job_type: OCCT_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "step",
            text: occt::STEP_FIXTURE.to_string(),
        }],
        notes: vec![
            "This is the file the OCCT adapter is checked with: a 40 × 30 × 20 mm box with an \
             r = 6 mm through-hole, written by OCCT's own STEP writer, so reading it back must \
             return the same 21 738.053 mm³ volume."
                .to_string(),
            "It is an exchange file, not a translation of the active document: a solid carries no \
             B-rep file until it is exported."
                .to_string(),
        ],
    }
}

/// The model the MODFLOW 6 adapter solves, as the files the solver reads.
#[must_use]
pub fn modflow_model() -> Template {
    let files = modflow::example_model();
    let model = files
        .iter()
        .map(|(path, text)| (path.clone(), serde_json::Value::from(text.clone())))
        .collect::<serde_json::Map<_, _>>();
    Template {
        engine_id: "modflow",
        job_type: MODFLOW_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "model",
            text: serde_json::Value::Object(model).to_string(),
        }],
        notes: vec![
            format!(
                "The confined aquifer the MODFLOW 6 adapter is benchmarked with, as the {} files \
                 `mf6` reads: a ten-cell, single-layer aquifer at K = 10 m/day with a fixed head of \
                 100 m and 90 m at its two ends.",
                files.len()
            ),
            "A CAD solid has no aquifer, grid or boundary packages, so the files are a verified \
             starting point, not a model of the active document."
                .to_string(),
        ],
    }
}

/// The circuit the OpenDSS adapter solves, written in OpenDSS's own command language.
#[must_use]
pub fn opendss_circuit() -> Template {
    Template {
        engine_id: "opendss",
        job_type: OPENDSS_JOB_TYPE,
        source: "adapter_case",
        parameters: vec![TemplateParameter {
            name: "circuit",
            text: opendss::example_circuit().to_string(),
        }],
        notes: vec![
            "This is the feeder the OpenDSS adapter is benchmarked with, as the `.dss` commands that \
             build it: 1 km of 0.1 + j0.1 Ω line at 12.47 kV feeding 1 MW at unity power factor."
                .to_string(),
            "A CAD solid has no buses, lines or loads, so the text is a verified starting point, \
             not a model of the active document."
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
    fn library_templates_hold_the_input_their_adapter_is_benchmarked_with()
    -> Result<(), Box<dyn std::error::Error>> {
        for (job_type, engine_id, parameter) in [
            (PANDAPOWER_JOB_TYPE, "pandapower", "network"),
            (EPANET_JOB_TYPE, "epanet", "network"),
            (SWMM_JOB_TYPE, "swmm", "network"),
            (RDKIT_JOB_TYPE, "rdkit", "smiles"),
            (OPENFOAM_JOB_TYPE, "openfoam", "case"),
            (MUJOCO_JOB_TYPE, "mujoco", "model"),
            (CANTERA_JOB_TYPE, "cantera", "mixture"),
            (KICAD_JOB_TYPE, "kicad", "board"),
            (IFC_JOB_TYPE, "ifcopenshell", "model"),
            (OPENDSS_JOB_TYPE, "opendss", "circuit"),
            (MODFLOW_JOB_TYPE, "modflow", "model"),
            (JSBSIM_JOB_TYPE, "jsbsim", "aircraft"),
        ] {
            let template = template(job_type, "studio", None).map_err(|_| "template")?;
            assert_eq!(template.engine_id, engine_id, "{job_type}");
            assert_eq!(template.source, "adapter_case", "{job_type}");
            assert_eq!(template.parameters.len(), 1, "{job_type}");
            assert_eq!(template.parameters[0].name, parameter, "{job_type}");
            assert!(
                !template.parameters[0].text.trim().is_empty(),
                "{job_type}: a template must carry text"
            );
            assert!(
                template
                    .notes
                    .iter()
                    .any(|note| note.contains("active document")),
                "{job_type}: the note must say the text is not the document: {:?}",
                template.notes
            );
        }
        // The pandapower template is a JSON network and the two `.inp` templates carry their own
        // sections, so each is the format its engine reads rather than free text.
        let pandapower = template(PANDAPOWER_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        let parsed: serde_json::Value = serde_json::from_str(&pandapower.parameters[0].text)?;
        assert!(
            parsed["buses"]
                .as_array()
                .is_some_and(|buses| buses.len() == 2)
        );
        for job_type in [EPANET_JOB_TYPE, SWMM_JOB_TYPE] {
            let template = template(job_type, "studio", None).map_err(|_| "template")?;
            assert!(
                template.parameters[0].text.contains("[JUNCTIONS]"),
                "{job_type}: an `.inp` model needs its junction section"
            );
        }
        assert_eq!(
            template(RDKIT_JOB_TYPE, "studio", None)
                .map_err(|_| "template")?
                .parameters[0]
                .text,
            "c1ccccc1"
        );
        // The OpenFOAM template is a whole case directory, keyed by path.
        let openfoam = template(OPENFOAM_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        let case: serde_json::Value = serde_json::from_str(&openfoam.parameters[0].text)?;
        let files = case.as_object().ok_or("a case is a JSON object")?;
        assert!(files.contains_key("system/controlDict"), "{files:?}");
        assert!(files.contains_key("system/blockMeshDict"), "{files:?}");
        assert!(files.contains_key("0/U"), "{files:?}");
        // The MuJoCo template is the MJCF the adapter runs, and the Cantera one the mixture.
        let mujoco = template(MUJOCO_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        assert!(mujoco.parameters[0].text.contains("<mujoco>"), "{mujoco:?}");
        let cantera = template(CANTERA_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        let mixture: serde_json::Value = serde_json::from_str(&cantera.parameters[0].text)?;
        assert!(mixture.get("composition").is_some(), "{mixture}");
        // The KiCad template is a board file and the IFC one a STEP file.
        let kicad = template(KICAD_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        assert!(
            kicad.parameters[0].text.starts_with("(kicad_pcb"),
            "{kicad:?}"
        );
        let ifc = template(IFC_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        assert!(
            ifc.parameters[0].text.contains("IFCWALL"),
            "the template must be the adapter's wall"
        );
        let circuit = template(OPENDSS_JOB_TYPE, "studio", None).map_err(|_| "template")?;
        assert!(
            circuit.parameters[0].text.contains("New Circuit.atlas"),
            "the template must be the adapter's feeder"
        );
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
