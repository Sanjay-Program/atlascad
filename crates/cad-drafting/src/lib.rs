//! A 2D drafting document: the layer/entity model a drawing is made of, with versioned
//! persistence and DXF R12 output.
//!
//! This is the first slice of the drafting workspace. It is deliberately a *document*, not a
//! drawing surface: geometry, layers, undo and a tested exchange format come before any UI, because
//! a drawing that cannot be saved and opened elsewhere is not a drawing.
//!
//! # What is here
//!
//! 1. Layers with an ACI colour, visibility and a lock. A locked layer refuses edits; a hidden layer
//!    still holds its geometry and exports as an *off* DXF layer (negative colour), which is how a
//!    DXF reader is told the layer is off rather than losing it.
//! 2. Entities: point, line, circle, arc and polyline (closed or open). Every entity is validated
//!    before it enters the document: finite coordinates, positive radius, at least two distinct
//!    polyline points.
//! 3. Bounded undo/redo over layers and geometry together.
//! 4. Versioned JSON persistence that refuses unknown fields and newer schemas, with a size cap
//!    checked before parsing.
//! 5. **DXF R12 (AC1009) output**: header, LTYPE and LAYER tables, entities, EOF. A polyline is
//!    written as its segments because R12 predates `LWPOLYLINE`; that is a stated reduction, not a
//!    loss of geometry.
//!
//! 6. **Semantic GD&T**: a feature control frame ([`EntityKind::ToleranceFrame`]) stores its
//!    characteristic, tolerance zone and datum references as fields, and the DXF writer emits it as
//!    a real `TOLERANCE` entity that the reader parses back. A frame can be anchored to the entity
//!    it controls, and removing that entity removes the frame.
//!
//! # What is not here, and is not claimed
//!
//! Hatch, Xrefs, layouts, surface-finish and weld symbols, revision tables, DWG, and any
//! interactive editor. Those are other slices; none is advertised by this crate.
//!
//! # Units
//!
//! Coordinates are stored in the document's own unit (the header's [`Unit`]), and the DXF writer
//! records that unit in `$INSUNITS` (4 = mm, 5 = cm, 6 = m, 1 = in, 2 = ft). Nothing here converts
//! silently: the numbers written are the numbers stored.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cad_contract::document::DocumentHeader;
use cad_contract::ids::{DocumentId, EntityId};
use cad_contract::units::Unit;
use serde::{Deserialize, Serialize};
use std::path::Path;

mod dxf;
pub mod edit;
mod pdf;
mod sheet;

pub use dxf::{DxfImport, ImportReport, MAX_DXF_BYTES, from_dxf};
pub use edit::{
    AreaInquiry, DistanceInquiry, EntityProperties, SectionProperties, analyze_circle_section,
    analyze_cross_section, arc_from_3_points, chamfer_lines, circle_from_2_points,
    circle_from_3_points, explode_entity, extend_line, fillet_lines, generate_hatch_lines,
    join_entities, line_intersection, measure_distance, measure_polygon_area, mirror_entity,
    offset_entity, polar_array_entities, rectangular_array_entities, regular_polygon,
    rotate_entity, scale_entity, translate_entity, trim_line,
};
pub use pdf::{PDF_VERSION, helvetica_width_pt, mm_to_pt, to_pdf};
pub use sheet::{
    MAX_SHEET_TEXT, Orientation, PaperSize, Plot, PlotError, PlotLine, PlotText, STANDARD_SCALES,
    Sheet, TextAlign, plotted_entity_count, scale_label,
};

/// Payload schema of a `.zdraft` drawing file.
///
/// * Schema 1 is the first schema: layers, entities, undo history and the next entity id.
pub const DRAFT_SCHEMA: u32 = 1;

/// Largest accepted serialized drawing, checked before parsing untrusted input.
pub const MAX_DRAFT_BYTES: u64 = 32 * 1024 * 1024;

/// Most snapshots kept for undo. A drawing edits cheaply, so the bound is purely about memory.
pub const MAX_UNDO: usize = 64;

/// Most points a single polyline may hold, so a hostile file cannot ask for an unbounded loop.
pub const MAX_POLYLINE_POINTS: usize = 4096;

/// Longest text accepted in one text or dimension entity, in characters.
pub const MAX_TEXT_CHARS: usize = 512;

/// Longest layer name accepted, in characters.
pub const MAX_LAYER_NAME_CHARS: usize = 255;

/// Layer name every new drawing starts with. `0` is the conventional default in DXF.
pub const DEFAULT_LAYER: &str = "0";

/// Cap height a feature control frame returns with after a DXF round trip.
///
/// DXF's `TOLERANCE` entity carries content, an insertion point and an X axis — no text height
/// group. The height is therefore document data that the exchange format cannot represent, and the
/// reader restores this stated default rather than inventing a size.
pub const DEFAULT_TOLERANCE_HEIGHT: f64 = 3.5;

/// Most datum references a feature control frame may carry, in reading order.
pub const MAX_DATUMS: usize = 3;

/// The geometric characteristic of a feature control frame, named as ISO 1101 / ASME Y14.5 name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeometricCharacteristic {
    Straightness,
    Flatness,
    Circularity,
    Cylindricity,
    ProfileOfALine,
    ProfileOfASurface,
    Angularity,
    Perpendicularity,
    Parallelism,
    Position,
    Concentricity,
    Symmetry,
    CircularRunout,
    TotalRunout,
}

impl GeometricCharacteristic {
    /// Uppercase token used in the DXF `TOLERANCE` content string.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Straightness => "STRAIGHTNESS",
            Self::Flatness => "FLATNESS",
            Self::Circularity => "CIRCULARITY",
            Self::Cylindricity => "CYLINDRICITY",
            Self::ProfileOfALine => "PROFILE_OF_A_LINE",
            Self::ProfileOfASurface => "PROFILE_OF_A_SURFACE",
            Self::Angularity => "ANGULARITY",
            Self::Perpendicularity => "PERPENDICULARITY",
            Self::Parallelism => "PARALLELISM",
            Self::Position => "POSITION",
            Self::Concentricity => "CONCENTRICITY",
            Self::Symmetry => "SYMMETRY",
            Self::CircularRunout => "CIRCULAR_RUNOUT",
            Self::TotalRunout => "TOTAL_RUNOUT",
        }
    }

    /// Parse the token written by [`Self::token`], case-insensitively.
    pub fn from_token(token: &str) -> Option<Self> {
        let token = token.trim().to_ascii_uppercase();
        let all = [
            Self::Straightness,
            Self::Flatness,
            Self::Circularity,
            Self::Cylindricity,
            Self::ProfileOfALine,
            Self::ProfileOfASurface,
            Self::Angularity,
            Self::Perpendicularity,
            Self::Parallelism,
            Self::Position,
            Self::Concentricity,
            Self::Symmetry,
            Self::CircularRunout,
            Self::TotalRunout,
        ];
        all.into_iter().find(|item| item.token() == token)
    }
}

/// Errors a drafting operation can produce.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DraftError {
    #[error("document: {0}")]
    Document(#[from] cad_contract::document::DocumentError),
    #[error("{0}")]
    Invalid(String),
    #[error("unknown layer `{0}`")]
    UnknownLayer(String),
    #[error("unknown entity {0}")]
    UnknownEntity(u64),
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    #[error("drawing schema {found} is newer than supported schema {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("I/O at {path}: {message}")]
    Io { path: String, message: String },
}

/// Standard CAD linetypes for layers and entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Linetype {
    #[default]
    Continuous,
    Hidden,
    Center,
    Phantom,
    Dashed,
    Dot,
}

impl Linetype {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Continuous => "CONTINUOUS",
            Self::Hidden => "HIDDEN",
            Self::Center => "CENTER",
            Self::Phantom => "PHANTOM",
            Self::Dashed => "DASHED",
            Self::Dot => "DOT",
        }
    }

    /// Dash pattern in millimetres [dash_len, space_len, ...] for vector plotting.
    pub fn dash_pattern(&self) -> &'static [f64] {
        match self {
            Self::Continuous => &[],
            Self::Hidden => &[3.0, 1.5],
            Self::Center => &[8.0, 1.5, 1.5, 1.5],
            Self::Phantom => &[10.0, 1.5, 1.5, 1.5, 1.5, 1.5],
            Self::Dashed => &[5.0, 2.0],
            Self::Dot => &[0.5, 1.5],
        }
    }
}

/// One drawing layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub name: String,
    /// AutoCAD Color Index, 1–255.
    pub color: u8,
    /// A hidden layer keeps its geometry and is written to DXF as an off layer.
    pub visible: bool,
    /// A locked layer refuses new entities and removals; it still exports.
    pub locked: bool,
    /// Plotted line weight in millimetres. R12 has no line-weight table, so it is document data
    /// only, kept for a later DXF version rather than silently dropped on export.
    pub line_weight_mm: f64,
    /// Standard CAD linetype.
    #[serde(default)]
    pub linetype: Linetype,
}

impl Layer {
    fn new(name: &str, color: u8) -> Self {
        Layer {
            name: name.to_string(),
            color,
            visible: true,
            locked: false,
            line_weight_mm: 0.25,
            linetype: Linetype::Continuous,
        }
    }
}

/// A drawing entity's geometry, in document units, in the XY plane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EntityKind {
    Point {
        at: [f64; 2],
    },
    Line {
        start: [f64; 2],
        end: [f64; 2],
    },
    Circle {
        center: [f64; 2],
        radius: f64,
    },
    /// An arc of `radius` about `center`, from `start_degrees` counter-clockwise to `end_degrees`.
    Arc {
        center: [f64; 2],
        radius: f64,
        start_degrees: f64,
        end_degrees: f64,
    },
    /// A polyline through `points`. A closed loop repeats no point: the last point joins the first.
    Polyline {
        points: Vec<[f64; 2]>,
        closed: bool,
    },
    /// One line of text with its baseline start at `at`; `height` is the cap height in document
    /// units. A drawing without text is not a drawing, and a title block is text.
    Text {
        at: [f64; 2],
        height: f64,
        value: String,
    },
    /// A linear dimension between two points, measured in document units.
    ///
    /// `offset` moves the dimension line along the left normal of `start -> end`, so a positive
    /// offset puts it on the side you get by turning left from `start` to `end`. `text` overrides the
    /// measured value; `None` means the measurement is drawn.
    Dimension {
        start: [f64; 2],
        end: [f64; 2],
        offset: f64,
        text: Option<String>,
    },
    /// A radial or diameter dimension on a circular arc or circle.
    RadialDimension {
        center: [f64; 2],
        target: [f64; 2],
        leader_offset: f64,
        is_diameter: bool,
        text: Option<String>,
    },
    /// A rectangle defined by its orthogonal origin corner, width, and height.
    Rectangle {
        origin: [f64; 2],
        width: f64,
        height: f64,
    },
    /// An ellipse centered at `center` with radii along the document X and Y axes.
    Ellipse {
        center: [f64; 2],
        radius_x: f64,
        radius_y: f64,
    },
    /// A smooth cubic Catmull-Rom spline passing through `points`.
    Spline {
        points: Vec<[f64; 2]>,
        closed: bool,
    },
    /// A reusable block insertion instance placed at `position`.
    Insert {
        block_name: String,
        position: [f64; 2],
        scale: [f64; 2],
        rotation_degrees: f64,
    },
    /// A geometric tolerance: the feature control frame that says what a feature must satisfy.
    ///
    /// This is a **semantic** annotation, not a picture of one: the characteristic, the tolerance
    /// zone and the datum references are separate fields, so the frame can be exported as a DXF
    /// `TOLERANCE` entity and read back by a foreign program instead of arriving as loose lines.
    ///
    /// `anchored_to` names the drawing entity this frame controls. Removing that entity removes the
    /// frame in the same undo step, so a sheet never carries a callout pointing at nothing.
    ToleranceFrame {
        characteristic: GeometricCharacteristic,
        /// Tolerance zone size in document units, always positive.
        tolerance_mm: f64,
        /// Datum references in reading order, e.g. `["A", "B"]`.
        #[serde(default)]
        datums: Vec<String>,
        /// Bottom-left corner of the frame.
        at: [f64; 2],
        /// Cap height of the frame text, in document units.
        height: f64,
        /// The entity this frame controls, when the caller attached it to one.
        #[serde(default)]
        anchored_to: Option<EntityId>,
    },
}

impl EntityKind {
    /// The canonical DXF `TOLERANCE` content string for a feature control frame.
    ///
    /// DXF draws geometric symbols through the `gdt.shx` font's escape codes. No reader without
    /// that font shows them, and a wrong escape renders as an unrelated symbol, so the
    /// characteristic is **spelled** (`FLATNESS 0.05 A B`) instead of drawn as a possibly-wrong
    /// glyph. The string is canonical: [`Self::parse_tolerance_content`] reads it back exactly.
    pub fn tolerance_content(
        characteristic: GeometricCharacteristic,
        tolerance_mm: f64,
        datums: &[String],
    ) -> String {
        let mut text = format!("{} {}", characteristic.token(), number(tolerance_mm));
        for datum in datums {
            text.push(' ');
            text.push_str(datum);
        }
        text
    }

    /// Read a content string written by [`Self::tolerance_content`].
    ///
    /// Returns the characteristic, the positive zone size and the datum references in order. A
    /// string that is not a frame is `None` rather than a guess.
    pub fn parse_tolerance_content(
        content: &str,
    ) -> Option<(GeometricCharacteristic, f64, Vec<String>)> {
        let mut words = content.split_whitespace();
        let characteristic = GeometricCharacteristic::from_token(words.next()?)?;
        let tolerance_mm: f64 = words.next()?.parse().ok()?;
        if !tolerance_mm.is_finite() || tolerance_mm <= 0.0 {
            return None;
        }
        let datums: Vec<String> = words.map(ToString::to_string).collect();
        if datums.len() > MAX_DATUMS {
            return None;
        }
        Some((characteristic, tolerance_mm, datums))
    }
}

impl EntityKind {
    /// Stable label used by reports and the DXF writer.
    pub const fn label(&self) -> &'static str {
        match self {
            EntityKind::Point { .. } => "point",
            EntityKind::Line { .. } => "line",
            EntityKind::Circle { .. } => "circle",
            EntityKind::Arc { .. } => "arc",
            EntityKind::Polyline { .. } => "polyline",
            EntityKind::Text { .. } => "text",
            EntityKind::Dimension { .. } => "dimension",
            EntityKind::RadialDimension { .. } => "radial_dimension",
            EntityKind::Rectangle { .. } => "rectangle",
            EntityKind::Ellipse { .. } => "ellipse",
            EntityKind::Spline { .. } => "spline",
            EntityKind::Insert { .. } => "insert",
            EntityKind::ToleranceFrame { .. } => "tolerance_frame",
        }
    }

    fn validate(&self) -> Result<(), DraftError> {
        match self {
            EntityKind::Point { at } => validate_point(at),
            EntityKind::Line { start, end } => {
                validate_point(start)?;
                validate_point(end)?;
                if start == end {
                    return Err(DraftError::Invalid(
                        "a line needs two distinct endpoints".into(),
                    ));
                }
                Ok(())
            }
            EntityKind::Circle { center, radius } => {
                validate_point(center)?;
                validate_radius(*radius)?;
                Ok(())
            }
            EntityKind::Arc {
                center,
                radius,
                start_degrees,
                end_degrees,
            } => {
                validate_point(center)?;
                validate_radius(*radius)?;
                if !start_degrees.is_finite() || !end_degrees.is_finite() {
                    return Err(DraftError::Invalid(
                        "arc angles must be finite numbers of degrees".into(),
                    ));
                }
                if (end_degrees - start_degrees).rem_euclid(360.0) == 0.0 {
                    return Err(DraftError::Invalid(
                        "an arc needs a non-zero sweep; use a circle for a full turn".into(),
                    ));
                }
                Ok(())
            }
            EntityKind::Polyline { points, closed: _ } => {
                if points.len() < 2 {
                    return Err(DraftError::Invalid(format!(
                        "a polyline needs at least 2 points, got {}",
                        points.len()
                    )));
                }
                if points.len() > MAX_POLYLINE_POINTS {
                    return Err(DraftError::Invalid(format!(
                        "a polyline accepts at most {MAX_POLYLINE_POINTS} points, got {}",
                        points.len()
                    )));
                }
                for point in points {
                    validate_point(point)?;
                }
                for pair in points.windows(2) {
                    if pair[0] == pair[1] {
                        return Err(DraftError::Invalid(
                            "a polyline must not repeat a consecutive point".into(),
                        ));
                    }
                }
                Ok(())
            }
            EntityKind::Text { at, height, value } => {
                validate_point(at)?;
                if !height.is_finite() || *height <= 0.0 {
                    return Err(DraftError::Invalid(
                        "a text height must be a finite positive number".into(),
                    ));
                }
                if value.trim().is_empty() {
                    return Err(DraftError::Invalid(
                        "a text entity needs at least one visible character".into(),
                    ));
                }
                if value.chars().count() > MAX_TEXT_CHARS {
                    return Err(DraftError::Invalid(format!(
                        "a text accepts at most {MAX_TEXT_CHARS} characters"
                    )));
                }
                if value.contains(['\n', '\r']) {
                    return Err(DraftError::Invalid(
                        "a text entity is one line; use another entity for the next".into(),
                    ));
                }
                Ok(())
            }
            EntityKind::Dimension {
                start,
                end,
                offset,
                text,
            } => {
                validate_point(start)?;
                validate_point(end)?;
                if start == end {
                    return Err(DraftError::Invalid(
                        "a dimension needs two distinct points to measure between".into(),
                    ));
                }
                if !offset.is_finite() {
                    return Err(DraftError::Invalid(
                        "a dimension offset must be finite".into(),
                    ));
                }
                if let Some(text) = text
                    && text.chars().count() > MAX_TEXT_CHARS
                {
                    return Err(DraftError::Invalid(format!(
                        "a dimension label accepts at most {MAX_TEXT_CHARS} characters"
                    )));
                }
                Ok(())
            }
            EntityKind::RadialDimension {
                center,
                target,
                leader_offset,
                text,
                ..
            } => {
                validate_point(center)?;
                validate_point(target)?;
                let radius = (target[0] - center[0]).hypot(target[1] - center[1]);
                if radius <= 1e-9 {
                    return Err(DraftError::Invalid(
                        "a radial dimension requires a non-zero radius".into(),
                    ));
                }
                if !leader_offset.is_finite() {
                    return Err(DraftError::Invalid(
                        "a radial dimension leader offset must be finite".into(),
                    ));
                }
                if let Some(text) = text
                    && text.chars().count() > MAX_TEXT_CHARS
                {
                    return Err(DraftError::Invalid(format!(
                        "a dimension label accepts at most {MAX_TEXT_CHARS} characters"
                    )));
                }
                Ok(())
            }
            EntityKind::Rectangle {
                origin,
                width,
                height,
            } => {
                validate_point(origin)?;
                if !width.is_finite() || !height.is_finite() || *width == 0.0 || *height == 0.0 {
                    return Err(DraftError::Invalid(
                        "a rectangle must have finite, non-zero width and height".into(),
                    ));
                }
                Ok(())
            }
            EntityKind::Ellipse {
                center,
                radius_x,
                radius_y,
            } => {
                validate_point(center)?;
                validate_radius(*radius_x)?;
                validate_radius(*radius_y)?;
                Ok(())
            }
            EntityKind::Spline { points, closed: _ } => {
                if points.len() < 2 {
                    return Err(DraftError::Invalid(format!(
                        "a spline needs at least 2 points, got {}",
                        points.len()
                    )));
                }
                if points.len() > MAX_POLYLINE_POINTS {
                    return Err(DraftError::Invalid(format!(
                        "a spline accepts at most {MAX_POLYLINE_POINTS} points, got {}",
                        points.len()
                    )));
                }
                for point in points {
                    validate_point(point)?;
                }
                for pair in points.windows(2) {
                    if pair[0] == pair[1] {
                        return Err(DraftError::Invalid(
                            "a spline must not repeat a consecutive point".into(),
                        ));
                    }
                }
                Ok(())
            }
            EntityKind::Insert {
                block_name,
                position,
                scale,
                rotation_degrees,
            } => {
                validate_point(position)?;
                if !scale[0].is_finite()
                    || !scale[1].is_finite()
                    || scale[0].abs() < 1e-9
                    || scale[1].abs() < 1e-9
                {
                    return Err(DraftError::Invalid(
                        "an insert scale must be non-zero finite numbers".into(),
                    ));
                }
                if !rotation_degrees.is_finite() {
                    return Err(DraftError::Invalid(
                        "an insert rotation must be finite".into(),
                    ));
                }
                if block_name.trim().is_empty() || block_name.len() > 64 {
                    return Err(DraftError::Invalid(
                        "a block name must be between 1 and 64 characters".into(),
                    ));
                }
                Ok(())
            }
            EntityKind::ToleranceFrame {
                tolerance_mm,
                datums,
                at,
                height,
                ..
            } => {
                validate_point(at)?;
                if !height.is_finite() || *height <= 0.0 {
                    return Err(DraftError::Invalid(
                        "a feature control frame needs a finite positive text height".into(),
                    ));
                }
                if !tolerance_mm.is_finite() || *tolerance_mm <= 0.0 {
                    return Err(DraftError::Invalid(
                        "a feature control frame needs a finite positive tolerance zone".into(),
                    ));
                }
                if datums.len() > MAX_DATUMS {
                    return Err(DraftError::Invalid(format!(
                        "a feature control frame accepts at most {MAX_DATUMS} datum references, got {}",
                        datums.len()
                    )));
                }
                for (index, datum) in datums.iter().enumerate() {
                    let trimmed = datum.trim();
                    if trimmed.is_empty() || trimmed.len() > 8 {
                        return Err(DraftError::Invalid(format!(
                            "datum reference {index} must be between 1 and 8 characters"
                        )));
                    }
                    if trimmed.contains(char::is_whitespace) {
                        return Err(DraftError::Invalid(format!(
                            "datum reference `{datum}` must not contain whitespace"
                        )));
                    }
                    if datums[..index]
                        .iter()
                        .any(|earlier| earlier.eq_ignore_ascii_case(trimmed))
                    {
                        return Err(DraftError::Invalid(format!(
                            "datum reference `{datum}` is repeated"
                        )));
                    }
                }
                Ok(())
            }
        }
    }
}

fn validate_point(point: &[f64; 2]) -> Result<(), DraftError> {
    if !point[0].is_finite() || !point[1].is_finite() {
        return Err(DraftError::Invalid(
            "coordinates must be finite numbers".into(),
        ));
    }
    Ok(())
}

fn validate_radius(radius: f64) -> Result<(), DraftError> {
    if !radius.is_finite() || radius <= 0.0 {
        return Err(DraftError::Invalid(
            "a radius must be a finite positive number".into(),
        ));
    }
    Ok(())
}

/// One entity on a layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id: EntityId,
    pub layer: String,
    pub kind: EntityKind,
}

/// A reusable block definition with a base insertion point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub name: String,
    pub base_point: [f64; 2],
    pub entities: Vec<EntityKind>,
}

/// Summary report of unreferenced items removed by a PURGE operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PurgeReport {
    pub purged_layers: Vec<String>,
    pub purged_blocks: Vec<String>,
}

/// Summary report of entities removed or merged by an OVERKILL operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OverkillReport {
    pub duplicate_entities_removed: usize,
    pub collinear_lines_merged: usize,
}

/// The editable state an undo snapshot captures: layers, geometry and the id counter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    layers: Vec<Layer>,
    entities: Vec<Entity>,
    next_entity: u64,
    #[serde(default)]
    blocks: Vec<Block>,
}

/// A 2D drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub schema: u32,
    pub header: DocumentHeader,
    pub name: String,
    layers: Vec<Layer>,
    entities: Vec<Entity>,
    next_entity: u64,
    #[serde(default)]
    blocks: Vec<Block>,
    #[serde(default)]
    undo: Vec<Snapshot>,
    #[serde(default)]
    redo: Vec<Snapshot>,
}

/// Two-dimensional bounds: `[min_x, min_y, max_x, max_y]`.
pub type Bounds = [f64; 4];

impl Draft {
    /// An empty drawing in `unit` with the conventional `0` layer.
    pub fn new(name: impl Into<String>, document: DocumentId, unit: Unit) -> Self {
        Draft {
            schema: DRAFT_SCHEMA,
            header: DocumentHeader::new(document, unit),
            name: name.into(),
            layers: vec![Layer::new(DEFAULT_LAYER, 7)],
            entities: Vec::new(),
            next_entity: 1,
            blocks: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// The layers, in creation order.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The entities, in creation order.
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// Look a layer up by name.
    pub fn layer(&self, name: &str) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.name == name)
    }

    /// Add a layer with an ACI colour. Names are trimmed, non-empty, bounded and unique
    /// case-insensitively, so `outline` and `OUTLINE` cannot both exist.
    pub fn add_layer(&mut self, name: &str, color: u8) -> Result<(), DraftError> {
        let name = validate_layer_name(name)?;
        if !(1..=255).contains(&color) {
            return Err(DraftError::Invalid(
                "a layer colour must be an ACI index from 1 to 255".into(),
            ));
        }
        if self
            .layers
            .iter()
            .any(|layer| layer.name.eq_ignore_ascii_case(name))
        {
            return Err(DraftError::Invalid(format!(
                "layer `{name}` already exists"
            )));
        }
        self.push_undo();
        self.layers.push(Layer::new(name, color));
        Ok(())
    }

    /// Change a layer's colour.
    pub fn set_layer_color(&mut self, name: &str, color: u8) -> Result<(), DraftError> {
        if !(1..=255).contains(&color) {
            return Err(DraftError::Invalid(
                "a layer colour must be an ACI index from 1 to 255".into(),
            ));
        }
        self.push_undo();
        let layer = self.layer_mut(name)?;
        layer.color = color;
        Ok(())
    }

    /// Show or hide a layer. Hiding keeps the geometry; the DXF writer records the layer as off.
    pub fn set_layer_visible(&mut self, name: &str, visible: bool) -> Result<(), DraftError> {
        self.push_undo();
        let layer = self.layer_mut(name)?;
        layer.visible = visible;
        Ok(())
    }

    /// Lock or unlock a layer. A lock refuses geometry edits on that layer only.
    pub fn set_layer_locked(&mut self, name: &str, locked: bool) -> Result<(), DraftError> {
        self.push_undo();
        let layer = self.layer_mut(name)?;
        layer.locked = locked;
        Ok(())
    }

    /// Set a layer's plotted line weight, in millimetres.
    pub fn set_layer_line_weight(&mut self, name: &str, weight_mm: f64) -> Result<(), DraftError> {
        if !weight_mm.is_finite() || weight_mm < 0.0 {
            return Err(DraftError::Invalid(
                "a line weight must be a finite, non-negative number of millimetres".into(),
            ));
        }
        self.push_undo();
        let layer = self.layer_mut(name)?;
        layer.line_weight_mm = weight_mm;
        Ok(())
    }

    /// Set a layer's standard CAD linetype.
    pub fn set_layer_linetype(&mut self, name: &str, linetype: Linetype) -> Result<(), DraftError> {
        self.push_undo();
        let layer = self.layer_mut(name)?;
        layer.linetype = linetype;
        Ok(())
    }

    /// Add a validated entity to an existing, unlocked layer.
    pub fn add_entity(&mut self, layer: &str, kind: EntityKind) -> Result<EntityId, DraftError> {
        kind.validate()?;
        let target = self
            .layer(layer)
            .ok_or_else(|| DraftError::UnknownLayer(layer.to_string()))?;
        if target.locked {
            return Err(DraftError::Invalid(format!(
                "layer `{layer}` is locked, so it accepts no geometry"
            )));
        }
        let id = EntityId::new(self.next_entity)
            .map_err(|error| DraftError::Invalid(error.to_string()))?;
        let next = self
            .next_entity
            .checked_add(1)
            .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
        self.push_undo();
        self.next_entity = next;
        self.entities.push(Entity {
            id,
            layer: layer.to_string(),
            kind,
        });
        Ok(id)
    }

    /// Add a group of validated entities as one undo step.
    ///
    /// A leader or an angular dimension is several primitives, but it is one edit to the user: a
    /// single Ctrl+Z must remove the whole annotation, and a locked layer must reject the group
    /// before any of it is written.
    pub fn add_entity_batch(
        &mut self,
        entities: &[(String, EntityKind)],
    ) -> Result<Vec<EntityId>, DraftError> {
        if entities.is_empty() {
            return Ok(Vec::new());
        }
        for (layer, kind) in entities {
            kind.validate()?;
            let target = self
                .layer(layer)
                .ok_or_else(|| DraftError::UnknownLayer(layer.clone()))?;
            if target.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{layer}` is locked, so it accepts no geometry"
                )));
            }
        }
        let count = u64::try_from(entities.len())
            .map_err(|_| DraftError::Invalid("too many entities in one batch".into()))?;
        let next = self
            .next_entity
            .checked_add(count)
            .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
        self.push_undo();
        let mut ids = Vec::with_capacity(entities.len());
        for (layer, kind) in entities {
            let id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            self.next_entity += 1;
            self.entities.push(Entity {
                id,
                layer: layer.clone(),
                kind: kind.clone(),
            });
            ids.push(id);
        }
        self.next_entity = next;
        Ok(ids)
    }

    /// Add a rectangle to an existing, unlocked layer.
    pub fn add_rectangle(
        &mut self,
        layer: &str,
        origin: [f64; 2],
        width: f64,
        height: f64,
    ) -> Result<EntityId, DraftError> {
        self.add_entity(
            layer,
            EntityKind::Rectangle {
                origin,
                width,
                height,
            },
        )
    }

    /// Add an ellipse to an existing, unlocked layer.
    pub fn add_ellipse(
        &mut self,
        layer: &str,
        center: [f64; 2],
        radius_x: f64,
        radius_y: f64,
    ) -> Result<EntityId, DraftError> {
        self.add_entity(
            layer,
            EntityKind::Ellipse {
                center,
                radius_x,
                radius_y,
            },
        )
    }

    /// Add a cubic Catmull-Rom spline curve through `points` to an existing, unlocked layer.
    pub fn add_spline(
        &mut self,
        layer: &str,
        points: Vec<[f64; 2]>,
        closed: bool,
    ) -> Result<EntityId, DraftError> {
        self.add_entity(layer, EntityKind::Spline { points, closed })
    }

    /// Add crosshatch pattern lines inside a closed polygon boundary.
    pub fn add_hatch(
        &mut self,
        layer: &str,
        points: &[[f64; 2]],
        pattern: &str,
        angle_deg: f64,
        spacing: f64,
    ) -> Result<Vec<EntityId>, DraftError> {
        let target = self
            .layer(layer)
            .ok_or_else(|| DraftError::UnknownLayer(layer.to_string()))?;
        if target.locked {
            return Err(DraftError::Invalid(format!("layer `{layer}` is locked")));
        }
        let segments = edit::generate_hatch_lines(points, pattern, angle_deg, spacing)?;
        if segments.is_empty() {
            return Ok(Vec::new());
        }

        self.push_undo();
        let mut ids = Vec::with_capacity(segments.len());
        for seg in segments {
            let id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id,
                layer: layer.to_string(),
                kind: EntityKind::Line {
                    start: [seg[0], seg[1]],
                    end: [seg[2], seg[3]],
                },
            });
            ids.push(id);
        }
        Ok(ids)
    }

    /// Add a circle defined by two diameter endpoints.
    pub fn add_circle_2p(
        &mut self,
        layer: &str,
        p1: [f64; 2],
        p2: [f64; 2],
    ) -> Result<EntityId, DraftError> {
        let kind = edit::circle_from_2_points(p1, p2)?;
        self.add_entity(layer, kind)
    }

    /// Add a circumcircle defined by three points.
    pub fn add_circle_3p(
        &mut self,
        layer: &str,
        p1: [f64; 2],
        p2: [f64; 2],
        p3: [f64; 2],
    ) -> Result<EntityId, DraftError> {
        let kind = edit::circle_from_3_points(p1, p2, p3)?;
        self.add_entity(layer, kind)
    }

    /// Add an arc defined by three points (start, through, end).
    pub fn add_arc_3p(
        &mut self,
        layer: &str,
        p1: [f64; 2],
        p2: [f64; 2],
        p3: [f64; 2],
    ) -> Result<EntityId, DraftError> {
        let kind = edit::arc_from_3_points(p1, p2, p3)?;
        self.add_entity(layer, kind)
    }

    /// Add a regular polygon (inscribed or circumscribed).
    pub fn add_polygon(
        &mut self,
        layer: &str,
        center: [f64; 2],
        radius: f64,
        sides: usize,
        inscribed: bool,
        start_angle_deg: f64,
    ) -> Result<EntityId, DraftError> {
        let kind = edit::regular_polygon(center, radius, sides, inscribed, start_angle_deg)?;
        self.add_entity(layer, kind)
    }

    /// Add a radial or diameter dimension.
    pub fn add_radial_dimension(
        &mut self,
        layer: &str,
        center: [f64; 2],
        target: [f64; 2],
        leader_offset: f64,
        is_diameter: bool,
        text: Option<String>,
    ) -> Result<EntityId, DraftError> {
        self.add_entity(
            layer,
            EntityKind::RadialDimension {
                center,
                target,
                leader_offset,
                is_diameter,
                text,
            },
        )
    }

    /// Add a radial or diameter dimension picking an existing circle or arc by entity ID.
    pub fn add_dimension_for_curve(
        &mut self,
        layer: &str,
        entity_id: EntityId,
        pick_angle_deg: f64,
        leader_offset: f64,
        is_diameter: bool,
        text: Option<String>,
    ) -> Result<EntityId, DraftError> {
        let (center, radius) = match self.entity(entity_id).map(|e| &e.kind) {
            Some(EntityKind::Circle { center, radius }) => (*center, *radius),
            Some(EntityKind::Arc { center, radius, .. }) => (*center, *radius),
            Some(other) => {
                return Err(DraftError::Invalid(format!(
                    "cannot add radial dimension to entity of kind `{}` (requires circle or arc)",
                    other.label()
                )));
            }
            None => return Err(DraftError::UnknownEntity(entity_id.get())),
        };
        let rad = pick_angle_deg.to_radians();
        let target = [
            center[0] + radius * rad.cos(),
            center[1] + radius * rad.sin(),
        ];
        self.add_radial_dimension(layer, center, target, leader_offset, is_diameter, text)
    }

    /// Return all reusable block definitions in the drawing.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Look up a block definition by name (case-insensitive).
    pub fn block(&self, name: &str) -> Option<&Block> {
        self.blocks
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Add a named reusable block definition storing entities relative to `base_point`.
    pub fn add_block(
        &mut self,
        name: &str,
        base_point: [f64; 2],
        entities: Vec<EntityKind>,
    ) -> Result<(), DraftError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(DraftError::Invalid("a block name must not be empty".into()));
        }
        if name.chars().count() > MAX_LAYER_NAME_CHARS {
            return Err(DraftError::Invalid(format!(
                "a block name accepts at most {MAX_LAYER_NAME_CHARS} characters"
            )));
        }
        if self.block(name).is_some() {
            return Err(DraftError::Invalid(format!(
                "a block named `{name}` already exists"
            )));
        }
        validate_point(&base_point)?;
        if entities.is_empty() {
            return Err(DraftError::Invalid(
                "a block definition must contain at least one entity".into(),
            ));
        }
        for ent in &entities {
            ent.validate()?;
        }
        self.push_undo();
        self.blocks.push(Block {
            name: name.to_string(),
            base_point,
            entities,
        });
        Ok(())
    }

    /// Add a block insert entity placing block `block_name` at `position` with anisotropic `scale` and `rotation_degrees`.
    pub fn add_insert(
        &mut self,
        layer: &str,
        block_name: &str,
        position: [f64; 2],
        scale: [f64; 2],
        rotation_degrees: f64,
    ) -> Result<EntityId, DraftError> {
        let bname = block_name.trim();
        if self.block(bname).is_none() {
            return Err(DraftError::Invalid(format!(
                "referenced block `{bname}` does not exist"
            )));
        }
        self.add_entity(
            layer,
            EntityKind::Insert {
                block_name: bname.to_string(),
                position,
                scale,
                rotation_degrees,
            },
        )
    }

    /// Explodes an insert entity into its component transformed entities on the insert's layer.
    pub fn explode_insert(&mut self, id: EntityId) -> Result<Vec<EntityId>, DraftError> {
        let position = self
            .entities
            .iter()
            .position(|entity| entity.id == id)
            .ok_or_else(|| DraftError::UnknownEntity(id.get()))?;
        let entity = &self.entities[position];
        let layer_name = entity.layer.clone();
        if self.layer(&layer_name).is_some_and(|layer| layer.locked) {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked, so its insert cannot be exploded"
            )));
        }
        let (block_name, ins_pos, ins_scale, ins_rot) = match &entity.kind {
            EntityKind::Insert {
                block_name,
                position,
                scale,
                rotation_degrees,
            } => (block_name.clone(), *position, *scale, *rotation_degrees),
            _ => {
                return Err(DraftError::Invalid(
                    "cannot explode an entity that is not an insert".into(),
                ));
            }
        };
        let block = self
            .block(&block_name)
            .ok_or_else(|| DraftError::Invalid(format!("block `{block_name}` not found")))?
            .clone();

        self.push_undo();
        self.entities.remove(position);

        let mut new_ids = Vec::with_capacity(block.entities.len());
        for child in &block.entities {
            let transformed =
                transform_block_entity(child, block.base_point, ins_pos, ins_scale, ins_rot);
            let new_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: new_id,
                layer: layer_name.clone(),
                kind: transformed,
            });
            new_ids.push(new_id);
        }
        Ok(new_ids)
    }

    /// Remove an entity. The layer must exist and be unlocked.
    pub fn remove_entity(&mut self, id: EntityId) -> Result<(), DraftError> {
        let position = self
            .entities
            .iter()
            .position(|entity| entity.id == id)
            .ok_or(DraftError::UnknownEntity(id.get()))?;
        let layer_name = self.entities[position].layer.clone();
        if self.layer(&layer_name).is_some_and(|layer| layer.locked) {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked, so its geometry cannot be removed"
            )));
        }
        self.push_undo();
        self.entities.remove(position);
        // A feature control frame that controls this entity is removed with it, in the same undo
        // step: a sheet must never carry a callout pointing at geometry that is no longer there.
        self.entities.retain(|candidate| {
            !matches!(
                &candidate.kind,
                EntityKind::ToleranceFrame {
                    anchored_to: Some(anchor),
                    ..
                } if *anchor == id
            )
        });
        Ok(())
    }

    /// Entities whose feature control frame points at something that is no longer in the drawing.
    ///
    /// The document prevents this by removing attached frames with their target, so an empty list
    /// is the expected result. Loading a hand-edited JSON file can still produce a dangling frame,
    /// and a caller that wants to warn rather than refuse asks this.
    pub fn dangling_tolerance_frames(&self) -> Vec<EntityId> {
        self.entities
            .iter()
            .filter(|entity| match &entity.kind {
                EntityKind::ToleranceFrame {
                    anchored_to: Some(anchor),
                    ..
                } => self.entity(*anchor).is_none(),
                _ => false,
            })
            .map(|entity| entity.id)
            .collect()
    }

    /// Lookup an entity by id.
    pub fn entity(&self, id: EntityId) -> Option<&Entity> {
        self.entities.iter().find(|entity| entity.id == id)
    }

    /// Update the geometry kind of an existing entity on an unlocked layer.
    pub fn update_entity_kind(
        &mut self,
        id: EntityId,
        new_kind: EntityKind,
    ) -> Result<(), DraftError> {
        new_kind.validate()?;
        let pos = self
            .entities
            .iter()
            .position(|e| e.id == id)
            .ok_or(DraftError::UnknownEntity(id.get()))?;
        let layer_name = self.entities[pos].layer.clone();
        if self.layer(&layer_name).is_some_and(|l| l.locked) {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked"
            )));
        }
        self.push_undo();
        self.entities[pos].kind = new_kind;
        Ok(())
    }

    /// Translate one or more entities by displacement (dx, dy).
    pub fn translate_entities(
        &mut self,
        ids: &[EntityId],
        dx: f64,
        dy: f64,
    ) -> Result<(), DraftError> {
        if ids.is_empty() {
            return Ok(());
        }
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
        }
        let mut new_kinds = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let transformed = edit::translate_entity(&ent.kind, dx, dy)?;
            transformed.validate()?;
            new_kinds.push((*id, transformed));
        }
        self.push_undo();
        for (id, transformed) in new_kinds {
            if let Some(pos) = self.entities.iter().position(|e| e.id == id) {
                self.entities[pos].kind = transformed;
            }
        }
        Ok(())
    }

    /// Duplicate one or more entities shifted by displacement (dx, dy).
    pub fn copy_entities(
        &mut self,
        ids: &[EntityId],
        dx: f64,
        dy: f64,
    ) -> Result<Vec<EntityId>, DraftError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
        }
        let mut copies = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let copied_kind = edit::translate_entity(&ent.kind, dx, dy)?;
            copied_kind.validate()?;
            copies.push((ent.layer.clone(), copied_kind));
        }
        self.push_undo();
        let mut new_ids = Vec::with_capacity(copies.len());
        for (layer, kind) in copies {
            let new_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: new_id,
                layer,
                kind,
            });
            new_ids.push(new_id);
        }
        Ok(new_ids)
    }

    /// Rotate one or more entities around center by angle_rad counter-clockwise.
    pub fn rotate_entities(
        &mut self,
        ids: &[EntityId],
        center: [f64; 2],
        angle_rad: f64,
    ) -> Result<(), DraftError> {
        if ids.is_empty() {
            return Ok(());
        }
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
        }
        let mut new_kinds = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let transformed = edit::rotate_entity(&ent.kind, center, angle_rad)?;
            transformed.validate()?;
            new_kinds.push((*id, transformed));
        }
        self.push_undo();
        for (id, transformed) in new_kinds {
            if let Some(pos) = self.entities.iter().position(|e| e.id == id) {
                self.entities[pos].kind = transformed;
            }
        }
        Ok(())
    }

    /// Scale one or more entities around base by factor > 0.
    pub fn scale_entities(
        &mut self,
        ids: &[EntityId],
        base: [f64; 2],
        factor: f64,
    ) -> Result<(), DraftError> {
        if ids.is_empty() {
            return Ok(());
        }
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
        }
        let mut new_kinds = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let transformed = edit::scale_entity(&ent.kind, base, factor)?;
            transformed.validate()?;
            new_kinds.push((*id, transformed));
        }
        self.push_undo();
        for (id, transformed) in new_kinds {
            if let Some(pos) = self.entities.iter().position(|e| e.id == id) {
                self.entities[pos].kind = transformed;
            }
        }
        Ok(())
    }

    /// Mirror one or more entities across an axis line (p1, p2).
    /// If erase_source is true, updates source entities; otherwise duplicates mirrored entities.
    pub fn mirror_entities(
        &mut self,
        ids: &[EntityId],
        p1: [f64; 2],
        p2: [f64; 2],
        erase_source: bool,
    ) -> Result<Vec<EntityId>, DraftError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
        }
        let mut mirrored = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let mir = edit::mirror_entity(&ent.kind, p1, p2)?;
            mir.validate()?;
            mirrored.push((*id, ent.layer.clone(), mir));
        }
        self.push_undo();
        if erase_source {
            for (id, _, mir) in mirrored {
                if let Some(pos) = self.entities.iter().position(|e| e.id == id) {
                    self.entities[pos].kind = mir;
                }
            }
            Ok(ids.to_vec())
        } else {
            let mut new_ids = Vec::with_capacity(mirrored.len());
            for (_, layer, mir) in mirrored {
                let new_id = EntityId::new(self.next_entity)
                    .map_err(|error| DraftError::Invalid(error.to_string()))?;
                let next = self
                    .next_entity
                    .checked_add(1)
                    .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
                self.next_entity = next;
                self.entities.push(Entity {
                    id: new_id,
                    layer,
                    kind: mir,
                });
                new_ids.push(new_id);
            }
            Ok(new_ids)
        }
    }

    /// Offsets entity with `id` by distance and adds the new offset entity to the same layer.
    pub fn offset_entity(
        &mut self,
        id: EntityId,
        distance: f64,
        side: f64,
    ) -> Result<EntityId, DraftError> {
        let ent = self.entity(id).ok_or(DraftError::UnknownEntity(id.get()))?;
        let layer_name = ent.layer.clone();
        let target_layer = self
            .layer(&layer_name)
            .ok_or_else(|| DraftError::UnknownLayer(layer_name.clone()))?;
        if target_layer.locked {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked"
            )));
        }
        let offset_kind = edit::offset_entity(&ent.kind, distance, side)?;
        offset_kind.validate()?;

        self.push_undo();
        let new_id = EntityId::new(self.next_entity)
            .map_err(|error| DraftError::Invalid(error.to_string()))?;
        let next = self
            .next_entity
            .checked_add(1)
            .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
        self.next_entity = next;
        self.entities.push(Entity {
            id: new_id,
            layer: layer_name,
            kind: offset_kind,
        });
        Ok(new_id)
    }

    /// Fillets two lines with radius `radius`. Trims both lines and creates a tangent arc if radius > 0.
    pub fn fillet(
        &mut self,
        id1: EntityId,
        id2: EntityId,
        radius: f64,
    ) -> Result<Option<EntityId>, DraftError> {
        let ent1 = self
            .entity(id1)
            .ok_or(DraftError::UnknownEntity(id1.get()))?;
        let ent2 = self
            .entity(id2)
            .ok_or(DraftError::UnknownEntity(id2.get()))?;
        let layer1 = self
            .layer(&ent1.layer)
            .ok_or_else(|| DraftError::UnknownLayer(ent1.layer.clone()))?;
        let layer2 = self
            .layer(&ent2.layer)
            .ok_or_else(|| DraftError::UnknownLayer(ent2.layer.clone()))?;
        if layer1.locked || layer2.locked {
            return Err(DraftError::Invalid(
                "one or both line layers are locked".into(),
            ));
        }
        let (new_l1, new_l2, opt_arc) = edit::fillet_lines(&ent1.kind, &ent2.kind, radius)?;
        new_l1.validate()?;
        new_l2.validate()?;
        if let Some(ref arc) = opt_arc {
            arc.validate()?;
        }
        let arc_layer = ent1.layer.clone();

        self.push_undo();
        if let Some(pos) = self.entities.iter().position(|e| e.id == id1) {
            self.entities[pos].kind = new_l1;
        }
        if let Some(pos) = self.entities.iter().position(|e| e.id == id2) {
            self.entities[pos].kind = new_l2;
        }

        if let Some(arc) = opt_arc {
            let arc_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: arc_id,
                layer: arc_layer,
                kind: arc,
            });
            Ok(Some(arc_id))
        } else {
            Ok(None)
        }
    }

    /// Chamfers two lines with cutback distances `d1` and `d2`. Trims both lines and creates a bevel line.
    pub fn chamfer(
        &mut self,
        id1: EntityId,
        id2: EntityId,
        d1: f64,
        d2: f64,
    ) -> Result<EntityId, DraftError> {
        let ent1 = self
            .entity(id1)
            .ok_or(DraftError::UnknownEntity(id1.get()))?;
        let ent2 = self
            .entity(id2)
            .ok_or(DraftError::UnknownEntity(id2.get()))?;
        let layer1 = self
            .layer(&ent1.layer)
            .ok_or_else(|| DraftError::UnknownLayer(ent1.layer.clone()))?;
        let layer2 = self
            .layer(&ent2.layer)
            .ok_or_else(|| DraftError::UnknownLayer(ent2.layer.clone()))?;
        if layer1.locked || layer2.locked {
            return Err(DraftError::Invalid(
                "one or both line layers are locked".into(),
            ));
        }
        let (new_l1, new_l2, bevel) = edit::chamfer_lines(&ent1.kind, &ent2.kind, d1, d2)?;
        new_l1.validate()?;
        new_l2.validate()?;
        bevel.validate()?;
        let bevel_layer = ent1.layer.clone();

        self.push_undo();
        if let Some(pos) = self.entities.iter().position(|e| e.id == id1) {
            self.entities[pos].kind = new_l1;
        }
        if let Some(pos) = self.entities.iter().position(|e| e.id == id2) {
            self.entities[pos].kind = new_l2;
        }

        let bevel_id = EntityId::new(self.next_entity)
            .map_err(|error| DraftError::Invalid(error.to_string()))?;
        let next = self
            .next_entity
            .checked_add(1)
            .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
        self.next_entity = next;
        self.entities.push(Entity {
            id: bevel_id,
            layer: bevel_layer,
            kind: bevel,
        });
        Ok(bevel_id)
    }

    /// Trims a Line entity at cutting boundaries based on a picked point.
    pub fn trim(
        &mut self,
        target_id: EntityId,
        boundary_ids: &[EntityId],
        pick_point: [f64; 2],
    ) -> Result<Vec<EntityId>, DraftError> {
        let (layer_name, (start, end)) = {
            let ent = self
                .entity(target_id)
                .ok_or(DraftError::UnknownEntity(target_id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
            match ent.kind {
                EntityKind::Line { start, end } => (ent.layer.clone(), (start, end)),
                _ => {
                    return Err(DraftError::Invalid(
                        "TRIM currently operates on Line entities".into(),
                    ));
                }
            }
        };

        let mut boundaries = Vec::new();
        for &b_id in boundary_ids {
            if b_id != target_id
                && let Some(b_ent) = self.entity(b_id)
            {
                boundaries.push(b_ent.kind.clone());
            }
        }
        if boundaries.is_empty() {
            for ent in &self.entities {
                if ent.id != target_id {
                    boundaries.push(ent.kind.clone());
                }
            }
        }

        let new_segments = edit::trim_line(start, end, &boundaries, pick_point)?;
        for seg in &new_segments {
            seg.validate()?;
        }

        self.push_undo();
        self.entities.retain(|e| e.id != target_id);

        let mut new_ids = Vec::with_capacity(new_segments.len());
        for seg in new_segments {
            let new_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: new_id,
                layer: layer_name.clone(),
                kind: seg,
            });
            new_ids.push(new_id);
        }

        Ok(new_ids)
    }

    /// Extends a Line entity to boundary edges at `pick_point`.
    pub fn extend(
        &mut self,
        target_id: EntityId,
        boundary_ids: &[EntityId],
        pick_point: [f64; 2],
    ) -> Result<EntityId, DraftError> {
        let (start, end) = {
            let ent = self
                .entity(target_id)
                .ok_or(DraftError::UnknownEntity(target_id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
            match ent.kind {
                EntityKind::Line { start, end } => (start, end),
                _ => {
                    return Err(DraftError::Invalid(
                        "EXTEND currently operates on Line entities".into(),
                    ));
                }
            }
        };

        let mut boundaries = Vec::new();
        for &b_id in boundary_ids {
            if b_id != target_id
                && let Some(b_ent) = self.entity(b_id)
            {
                boundaries.push(b_ent.kind.clone());
            }
        }
        if boundaries.is_empty() {
            for ent in &self.entities {
                if ent.id != target_id {
                    boundaries.push(ent.kind.clone());
                }
            }
        }

        let extended_line = edit::extend_line(start, end, &boundaries, pick_point)?;
        extended_line.validate()?;

        self.push_undo();
        if let Some(ent) = self.entities.iter_mut().find(|e| e.id == target_id) {
            ent.kind = extended_line;
        }

        Ok(target_id)
    }

    /// Explodes compound entity `id` (Insert, Rectangle or Polyline) into fundamental entities.
    pub fn explode_entity(&mut self, id: EntityId) -> Result<Vec<EntityId>, DraftError> {
        let pos = self
            .entities
            .iter()
            .position(|e| e.id == id)
            .ok_or(DraftError::UnknownEntity(id.get()))?;
        if matches!(self.entities[pos].kind, EntityKind::Insert { .. }) {
            return self.explode_insert(id);
        }
        let layer_name = self.entities[pos].layer.clone();
        let target_layer = self
            .layer(&layer_name)
            .ok_or_else(|| DraftError::UnknownLayer(layer_name.clone()))?;
        if target_layer.locked {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked"
            )));
        }
        let sub_entities = edit::explode_entity(&self.entities[pos].kind)?;
        for sub in &sub_entities {
            sub.validate()?;
        }

        self.push_undo();
        self.entities.remove(pos);
        let mut new_ids = Vec::with_capacity(sub_entities.len());
        for sub in sub_entities {
            let sub_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: sub_id,
                layer: layer_name.clone(),
                kind: sub,
            });
            new_ids.push(sub_id);
        }
        Ok(new_ids)
    }

    /// Combines multiple contiguous lines and open polylines into a single unified Polyline entity.
    pub fn join_entities(
        &mut self,
        ids: &[EntityId],
        tolerance: f64,
    ) -> Result<EntityId, DraftError> {
        if ids.is_empty() {
            return Err(DraftError::Invalid("no entities provided to join".into()));
        }
        let mut kinds = Vec::with_capacity(ids.len());
        let mut target_layer = None;

        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
            if target_layer.is_none() {
                target_layer = Some(ent.layer.clone());
            }
            kinds.push(ent.kind.clone());
        }

        let joined_kind = edit::join_entities(&kinds, tolerance)?;
        joined_kind.validate()?;
        let layer_name = target_layer.unwrap_or_else(|| DEFAULT_LAYER.to_string());

        self.push_undo();
        self.entities.retain(|e| !ids.contains(&e.id));

        let new_id = EntityId::new(self.next_entity)
            .map_err(|error| DraftError::Invalid(error.to_string()))?;
        let next = self
            .next_entity
            .checked_add(1)
            .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
        self.next_entity = next;
        self.entities.push(Entity {
            id: new_id,
            layer: layer_name,
            kind: joined_kind,
        });

        Ok(new_id)
    }

    /// Creates a 2D rectangular array of copies of `ids`.
    pub fn rectangular_array(
        &mut self,
        ids: &[EntityId],
        rows: usize,
        cols: usize,
        row_spacing: f64,
        col_spacing: f64,
    ) -> Result<Vec<EntityId>, DraftError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        if rows == 0 || cols == 0 {
            return Err(DraftError::Invalid(
                "rows and columns must be at least 1".into(),
            ));
        }
        if !row_spacing.is_finite() || !col_spacing.is_finite() {
            return Err(DraftError::Invalid("spacing must be finite".into()));
        }
        if rows == 1 && cols == 1 {
            return Ok(Vec::new());
        }

        let mut original_entities = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
            original_entities.push((ent.layer.clone(), ent.kind.clone()));
        }

        let mut copies = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                if r == 0 && c == 0 {
                    continue;
                }
                let dx = (c as f64) * col_spacing;
                let dy = (r as f64) * row_spacing;
                for (layer, kind) in &original_entities {
                    let copied_kind = edit::translate_entity(kind, dx, dy)?;
                    copied_kind.validate()?;
                    copies.push((layer.clone(), copied_kind));
                }
            }
        }

        self.push_undo();
        let mut new_ids = Vec::with_capacity(copies.len());
        for (layer, kind) in copies {
            let new_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: new_id,
                layer,
                kind,
            });
            new_ids.push(new_id);
        }

        Ok(new_ids)
    }

    /// Creates a polar (circular) array of copies of `ids` around `center`.
    pub fn polar_array(
        &mut self,
        ids: &[EntityId],
        count: usize,
        center: [f64; 2],
        fill_angle_deg: f64,
        rotate_items: bool,
    ) -> Result<Vec<EntityId>, DraftError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        if count < 2 {
            return Err(DraftError::Invalid(
                "polar array count must be at least 2".into(),
            ));
        }
        if !fill_angle_deg.is_finite() || fill_angle_deg.abs() < 1e-6 {
            return Err(DraftError::Invalid(
                "fill angle must be non-zero finite".into(),
            ));
        }
        if !center[0].is_finite() || !center[1].is_finite() {
            return Err(DraftError::Invalid(
                "center coordinates must be finite".into(),
            ));
        }

        let mut original_entities = Vec::with_capacity(ids.len());
        for id in ids {
            let ent = self
                .entity(*id)
                .ok_or(DraftError::UnknownEntity(id.get()))?;
            let layer = self
                .layer(&ent.layer)
                .ok_or_else(|| DraftError::UnknownLayer(ent.layer.clone()))?;
            if layer.locked {
                return Err(DraftError::Invalid(format!(
                    "layer `{}` is locked",
                    ent.layer
                )));
            }
            original_entities.push((ent.layer.clone(), ent.kind.clone()));
        }

        let is_full_circle = (fill_angle_deg.abs() - 360.0).abs() < 1e-6;
        let step = if is_full_circle {
            fill_angle_deg / (count as f64)
        } else {
            fill_angle_deg / ((count - 1) as f64)
        };

        let mut copies = Vec::new();
        for i in 1..count {
            let angle = (i as f64) * step;
            if rotate_items {
                for (layer, kind) in &original_entities {
                    let copied_kind = edit::rotate_entity(kind, center, angle)?;
                    copied_kind.validate()?;
                    copies.push((layer.clone(), copied_kind));
                }
            } else {
                let rad = angle.to_radians();
                let cos_a = rad.cos();
                let sin_a = rad.sin();
                for (layer, kind) in &original_entities {
                    let anchor = match kind {
                        EntityKind::Point { at } => *at,
                        EntityKind::Line { start, end } => {
                            [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5]
                        }
                        EntityKind::Circle { center: c, .. } => *c,
                        EntityKind::Arc { center: c, .. } => *c,
                        EntityKind::Polyline { points, .. } => {
                            let sx: f64 = points.iter().map(|p| p[0]).sum();
                            let sy: f64 = points.iter().map(|p| p[1]).sum();
                            [sx / points.len() as f64, sy / points.len() as f64]
                        }
                        EntityKind::Rectangle {
                            origin,
                            width,
                            height,
                        } => [origin[0] + width * 0.5, origin[1] + height * 0.5],
                        EntityKind::Ellipse { center: c, .. } => *c,
                        EntityKind::Text { at, .. } => *at,
                        EntityKind::Dimension { start, end, .. } => {
                            [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5]
                        }
                        EntityKind::RadialDimension { target, .. } => *target,
                        EntityKind::Insert { position, .. } => *position,
                        EntityKind::ToleranceFrame { at, .. } => *at,
                        EntityKind::Spline { points, .. } => {
                            let sx: f64 = points.iter().map(|p| p[0]).sum();
                            let sy: f64 = points.iter().map(|p| p[1]).sum();
                            [sx / points.len() as f64, sy / points.len() as f64]
                        }
                    };
                    let rel_x = anchor[0] - center[0];
                    let rel_y = anchor[1] - center[1];
                    let rot_x = center[0] + rel_x * cos_a - rel_y * sin_a;
                    let rot_y = center[1] + rel_x * sin_a + rel_y * cos_a;
                    let dx = rot_x - anchor[0];
                    let dy = rot_y - anchor[1];
                    let copied_kind = edit::translate_entity(kind, dx, dy)?;
                    copied_kind.validate()?;
                    copies.push((layer.clone(), copied_kind));
                }
            }
        }

        self.push_undo();
        let mut new_ids = Vec::with_capacity(copies.len());
        for (layer, kind) in copies {
            let new_id = EntityId::new(self.next_entity)
                .map_err(|error| DraftError::Invalid(error.to_string()))?;
            let next = self
                .next_entity
                .checked_add(1)
                .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
            self.next_entity = next;
            self.entities.push(Entity {
                id: new_id,
                layer,
                kind,
            });
            new_ids.push(new_id);
        }

        Ok(new_ids)
    }

    /// Computes engineering cross-sectional properties for a closed entity.
    pub fn inquire_section(&self, id: EntityId) -> Result<edit::SectionProperties, DraftError> {
        let ent = self.entity(id).ok_or(DraftError::UnknownEntity(id.get()))?;
        match &ent.kind {
            EntityKind::Circle { center, radius } => edit::analyze_circle_section(*center, *radius),
            EntityKind::Rectangle {
                origin,
                width,
                height,
            } => {
                let [x, y] = origin;
                let pts = [
                    *origin,
                    [x + width, *y],
                    [x + width, y + height],
                    [*x, y + height],
                ];
                edit::analyze_cross_section(&pts)
            }
            EntityKind::Polyline { points, closed } => {
                if !closed {
                    return Err(DraftError::Invalid(
                        "section analysis requires a closed polyline".into(),
                    ));
                }
                edit::analyze_cross_section(points)
            }
            _ => Err(DraftError::Invalid(
                "section analysis requires a closed entity (Circle, Rectangle, or closed Polyline)"
                    .into(),
            )),
        }
    }

    fn alloc_entity_id(&mut self) -> Result<EntityId, DraftError> {
        let id = EntityId::new(self.next_entity)
            .map_err(|error| DraftError::Invalid(error.to_string()))?;
        let next = self
            .next_entity
            .checked_add(1)
            .ok_or_else(|| DraftError::Invalid("entity id space exhausted".into()))?;
        self.next_entity = next;
        Ok(id)
    }

    /// Purges unreferenced layers and unreferenced block definitions from the drawing,
    /// matching AutoCAD PURGE behaviour. The default "0" layer is never purged.
    pub fn purge(&mut self) -> PurgeReport {
        use std::collections::HashSet;

        let mut used_layers = HashSet::new();
        for entity in &self.entities {
            used_layers.insert(entity.layer.to_ascii_lowercase());
        }

        let mut purged_layers = Vec::new();
        for layer in &self.layers {
            if layer.name.eq_ignore_ascii_case(DEFAULT_LAYER) {
                continue;
            }
            if !used_layers.contains(&layer.name.to_ascii_lowercase()) {
                purged_layers.push(layer.name.clone());
            }
        }

        let mut used_blocks = HashSet::new();
        let mut queue = Vec::new();
        for entity in &self.entities {
            if let EntityKind::Insert { block_name, .. } = &entity.kind {
                let lower = block_name.to_ascii_lowercase();
                if used_blocks.insert(lower.clone()) {
                    queue.push(lower);
                }
            }
        }
        while let Some(blk_name) = queue.pop() {
            if let Some(blk) = self
                .blocks
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(&blk_name))
            {
                for ek in &blk.entities {
                    if let EntityKind::Insert { block_name, .. } = ek {
                        let lower = block_name.to_ascii_lowercase();
                        if used_blocks.insert(lower.clone()) {
                            queue.push(lower);
                        }
                    }
                }
            }
        }

        let mut purged_blocks = Vec::new();
        for block in &self.blocks {
            if !used_blocks.contains(&block.name.to_ascii_lowercase()) {
                purged_blocks.push(block.name.clone());
            }
        }

        if purged_layers.is_empty() && purged_blocks.is_empty() {
            return PurgeReport::default();
        }

        self.push_undo();

        let purged_layers_set: HashSet<String> = purged_layers
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        self.layers
            .retain(|layer| !purged_layers_set.contains(&layer.name.to_ascii_lowercase()));

        let purged_blocks_set: HashSet<String> = purged_blocks
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        self.blocks
            .retain(|block| !purged_blocks_set.contains(&block.name.to_ascii_lowercase()));

        PurgeReport {
            purged_layers,
            purged_blocks,
        }
    }

    /// Deletes duplicate entities and merges collinear overlapping/touching lines on the same layer,
    /// matching AutoCAD OVERKILL behaviour. Locked layers are protected and never modified.
    pub fn overkill(&mut self, tolerance: Option<f64>) -> OverkillReport {
        let tol = match tolerance {
            Some(t) if t.is_finite() && t > 0.0 => t,
            _ => 1e-4,
        };

        let locked_layers: std::collections::HashSet<String> = self
            .layers
            .iter()
            .filter(|l| l.locked)
            .map(|l| l.name.to_ascii_lowercase())
            .collect();

        let mut duplicate_entities_removed = 0;
        let mut to_remove = std::collections::HashSet::new();

        let n = self.entities.len();
        for i in 0..n {
            if to_remove.contains(&i) {
                continue;
            }
            let e1 = &self.entities[i];
            if locked_layers.contains(&e1.layer.to_ascii_lowercase()) {
                continue;
            }
            for j in (i + 1)..n {
                if to_remove.contains(&j) {
                    continue;
                }
                let e2 = &self.entities[j];
                if !e1.layer.eq_ignore_ascii_case(&e2.layer) {
                    continue;
                }
                if entities_are_duplicate(&e1.kind, &e2.kind, tol) {
                    to_remove.insert(j);
                    duplicate_entities_removed += 1;
                }
            }
        }

        let mut current_entities = Vec::with_capacity(n.saturating_sub(duplicate_entities_removed));
        for (idx, ent) in self.entities.iter().enumerate() {
            if !to_remove.contains(&idx) {
                current_entities.push(ent.clone());
            }
        }

        let mut collinear_lines_merged = 0;
        let mut changed = true;
        while changed {
            changed = false;
            let count = current_entities.len();
            'outer: for i in 0..count {
                if locked_layers.contains(&current_entities[i].layer.to_ascii_lowercase()) {
                    continue;
                }
                for j in (i + 1)..count {
                    if !current_entities[i]
                        .layer
                        .eq_ignore_ascii_case(&current_entities[j].layer)
                    {
                        continue;
                    }
                    if let Some(merged_kind) = try_merge_collinear_lines(
                        &current_entities[i].kind,
                        &current_entities[j].kind,
                        tol,
                    ) {
                        current_entities[i].kind = merged_kind;
                        current_entities.remove(j);
                        collinear_lines_merged += 1;
                        changed = true;
                        break 'outer;
                    }
                }
            }
        }

        if duplicate_entities_removed == 0 && collinear_lines_merged == 0 {
            return OverkillReport::default();
        }

        self.push_undo();
        self.entities = current_entities;

        OverkillReport {
            duplicate_entities_removed,
            collinear_lines_merged,
        }
    }

    /// Divides an entity into `segments` equal lengths by placing Point entities along it,
    /// matching AutoCAD DIVIDE behaviour.
    pub fn divide(
        &mut self,
        entity_id: EntityId,
        segments: usize,
    ) -> Result<Vec<EntityId>, DraftError> {
        if segments < 2 {
            return Err(DraftError::Invalid(
                "divide requires at least 2 segments".into(),
            ));
        }
        let (layer_name, kind) = {
            let ent = self
                .entity(entity_id)
                .ok_or(DraftError::UnknownEntity(entity_id.get()))?;
            (ent.layer.clone(), ent.kind.clone())
        };
        if self.layer(&layer_name).is_some_and(|l| l.locked) {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked, so it cannot be divided"
            )));
        }
        let total_len = entity_length(&kind);
        if total_len <= 0.0 || !total_len.is_finite() {
            return Err(DraftError::Invalid("entity has no length to divide".into()));
        }

        let closed = is_entity_closed(&kind);
        let num_points = if closed { segments } else { segments - 1 };
        let mut sampled_points = Vec::with_capacity(num_points);

        if closed {
            for k in 0..segments {
                let frac = (k as f64) / (segments as f64);
                sampled_points.push(sample_curve_point(&kind, frac)?);
            }
        } else {
            for k in 1..segments {
                let frac = (k as f64) / (segments as f64);
                sampled_points.push(sample_curve_point(&kind, frac)?);
            }
        }

        self.push_undo();
        let mut created_ids = Vec::with_capacity(sampled_points.len());
        for pt in sampled_points {
            let id = self.alloc_entity_id()?;
            self.entities.push(Entity {
                id,
                layer: layer_name.clone(),
                kind: EntityKind::Point { at: pt },
            });
            created_ids.push(id);
        }

        Ok(created_ids)
    }

    /// Measures an entity by placing Point entities at fixed interval distances along it,
    /// matching AutoCAD MEASURE behaviour.
    pub fn measure_intervals(
        &mut self,
        entity_id: EntityId,
        interval: f64,
    ) -> Result<Vec<EntityId>, DraftError> {
        if interval <= 0.0 || !interval.is_finite() {
            return Err(DraftError::Invalid(
                "measurement interval must be a positive finite number".into(),
            ));
        }
        let (layer_name, kind) = {
            let ent = self
                .entity(entity_id)
                .ok_or(DraftError::UnknownEntity(entity_id.get()))?;
            (ent.layer.clone(), ent.kind.clone())
        };
        if self.layer(&layer_name).is_some_and(|l| l.locked) {
            return Err(DraftError::Invalid(format!(
                "layer `{layer_name}` is locked, so it cannot be measured"
            )));
        }
        let total_len = entity_length(&kind);
        if total_len <= 0.0 || !total_len.is_finite() {
            return Err(DraftError::Invalid(
                "entity has no length to measure".into(),
            ));
        }

        let mut points = Vec::new();
        let mut d = interval;
        while d < total_len - 1e-9 {
            let frac = d / total_len;
            points.push(sample_curve_point(&kind, frac)?);
            d += interval;
        }

        if points.is_empty() {
            return Ok(Vec::new());
        }

        self.push_undo();
        let mut created_ids = Vec::with_capacity(points.len());
        for pt in points {
            let id = self.alloc_entity_id()?;
            self.entities.push(Entity {
                id,
                layer: layer_name.clone(),
                kind: EntityKind::Point { at: pt },
            });
            created_ids.push(id);
        }

        Ok(created_ids)
    }

    /// Copies layer properties from source entity to target entities,
    /// matching AutoCAD MATCHPROP behaviour.
    pub fn match_properties(
        &mut self,
        source_id: EntityId,
        target_ids: &[EntityId],
    ) -> Result<usize, DraftError> {
        let source_layer = self
            .entity(source_id)
            .ok_or(DraftError::UnknownEntity(source_id.get()))?
            .layer
            .clone();

        let mut targets_to_update = Vec::new();
        for &target_id in target_ids {
            let target = self
                .entity(target_id)
                .ok_or(DraftError::UnknownEntity(target_id.get()))?;
            if self.layer(&target.layer).is_some_and(|l| l.locked) {
                return Err(DraftError::Invalid(format!(
                    "target entity #{} is on locked layer `{}`",
                    target_id.get(),
                    target.layer
                )));
            }
            if !target.layer.eq_ignore_ascii_case(&source_layer) {
                targets_to_update.push(target_id);
            }
        }

        if targets_to_update.is_empty() {
            return Ok(0);
        }

        self.push_undo();
        let count = targets_to_update.len();
        for id in targets_to_update {
            if let Some(pos) = self.entities.iter().position(|e| e.id == id) {
                self.entities[pos].layer = source_layer.clone();
            }
        }

        Ok(count)
    }

    /// Drop the undo and redo history.
    ///
    /// Used when a drawing arrives whole rather than by editing — an import, for instance. Undoing
    /// back through the records of a file that was never edited here is not a history anyone wants.
    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Undo the last change.
    pub fn undo(&mut self) -> Result<(), DraftError> {
        let previous = self.undo.pop().ok_or(DraftError::NothingToUndo)?;
        self.redo.push(self.snapshot());
        self.restore(previous);
        Ok(())
    }

    /// Redo the last undone change.
    pub fn redo(&mut self) -> Result<(), DraftError> {
        let next = self.redo.pop().ok_or(DraftError::NothingToRedo)?;
        self.undo.push(self.snapshot());
        self.restore(next);
        Ok(())
    }

    /// Snapshots available to undo.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Snapshots available to redo.
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Bounds of an individual entity, resolving reusable block geometry if it is an insert.
    pub fn entity_bounds(&self, id: EntityId) -> Option<Bounds> {
        let entity = self.entity(id)?;
        Some(self.entity_kind_bounds(&entity.kind))
    }

    /// Evaluates the bounds of an entity kind, resolving blocks if it is an insert.
    pub fn entity_kind_bounds(&self, kind: &EntityKind) -> Bounds {
        match kind {
            EntityKind::Insert {
                block_name,
                position,
                scale,
                rotation_degrees,
            } => {
                if let Some(block) = self.block(block_name) {
                    let mut b: Option<Bounds> = None;
                    for child in &block.entities {
                        let transformed = transform_block_entity(
                            child,
                            block.base_point,
                            *position,
                            *scale,
                            *rotation_degrees,
                        );
                        extend(&mut b, entity_bounds(&transformed));
                    }
                    b.unwrap_or([position[0], position[1], position[0], position[1]])
                } else {
                    [position[0], position[1], position[0], position[1]]
                }
            }
            other => entity_bounds(other),
        }
    }

    /// Bounds of every entity, or `None` for an empty drawing. A hidden layer still counts: the
    /// geometry exists and a drawing that changes extents when a layer is switched off would be a
    /// surprise in a plot.
    pub fn bounds(&self) -> Option<Bounds> {
        let mut bounds: Option<Bounds> = None;
        for entity in &self.entities {
            extend(&mut bounds, self.entity_kind_bounds(&entity.kind));
        }
        bounds
    }

    /// Bounds of the geometry alone: every entity except text and dimensions.
    ///
    /// Annotation sits beside a part, so a drawing's overall dimensions must measure the part and
    /// not its own dimension lines. A drawing with no geometry (text only, say) has no geometry
    /// bounds, which is why this returns `Option` even when [`Draft::bounds`] would not.
    pub fn geometry_bounds(&self) -> Option<Bounds> {
        let mut bounds: Option<Bounds> = None;
        for entity in &self.entities {
            if matches!(
                entity.kind,
                EntityKind::Text { .. }
                    | EntityKind::Dimension { .. }
                    | EntityKind::RadialDimension { .. }
            ) {
                continue;
            }
            extend(&mut bounds, self.entity_kind_bounds(&entity.kind));
        }
        bounds
    }

    /// Total drawn length of every entity, in document units. A point contributes nothing.
    pub fn total_length(&self) -> f64 {
        self.entities
            .iter()
            .map(|entity| match &entity.kind {
                EntityKind::Insert {
                    block_name,
                    position,
                    scale,
                    rotation_degrees,
                } => {
                    if let Some(block) = self.block(block_name) {
                        block
                            .entities
                            .iter()
                            .map(|child| {
                                let transformed = transform_block_entity(
                                    child,
                                    block.base_point,
                                    *position,
                                    *scale,
                                    *rotation_degrees,
                                );
                                entity_length(&transformed)
                            })
                            .sum()
                    } else {
                        0.0
                    }
                }
                other => entity_length(other),
            })
            .sum()
    }

    /// Number of entities on `layer`.
    pub fn entities_on(&self, layer: &str) -> usize {
        self.entities
            .iter()
            .filter(|entity| entity.layer == layer)
            .count()
    }

    pub fn to_json(&self) -> Result<String, DraftError> {
        serde_json::to_string_pretty(self)
            .map_err(|error| DraftError::Invalid(format!("cannot serialise drawing: {error}")))
    }

    /// Parse and validate a drawing. Unknown fields and newer schemas are refused rather than
    /// partially read, so a file is never silently downgraded.
    pub fn from_json(bytes: &[u8]) -> Result<Self, DraftError> {
        if bytes.len() as u64 > MAX_DRAFT_BYTES {
            return Err(DraftError::Invalid(format!(
                "drawing exceeds the {MAX_DRAFT_BYTES}-byte limit"
            )));
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| DraftError::Invalid(format!("not valid JSON: {error}")))?;
        let schema = value
            .get("schema")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| DraftError::Invalid("missing `schema`".into()))?;
        let schema = u32::try_from(schema).unwrap_or(u32::MAX);
        if schema != DRAFT_SCHEMA {
            return Err(DraftError::UnsupportedSchema {
                found: schema,
                supported: DRAFT_SCHEMA,
            });
        }
        let draft: Draft = serde_json::from_value(value)
            .map_err(|error| DraftError::Invalid(format!("drawing JSON: {error}")))?;
        draft.validate()?;
        Ok(draft)
    }

    /// Check the document invariants a loaded or edited drawing must satisfy.
    pub fn validate(&self) -> Result<(), DraftError> {
        if self.schema != DRAFT_SCHEMA {
            return Err(DraftError::UnsupportedSchema {
                found: self.schema,
                supported: DRAFT_SCHEMA,
            });
        }
        if self.layers.is_empty() {
            return Err(DraftError::Invalid(
                "a drawing needs at least one layer".into(),
            ));
        }
        if self.name.trim().is_empty() {
            return Err(DraftError::Invalid("drawing name must not be empty".into()));
        }
        if self.undo.len() > MAX_UNDO || self.redo.len() > MAX_UNDO {
            return Err(DraftError::Invalid(format!(
                "drawing history exceeds the {MAX_UNDO}-snapshot limit"
            )));
        }
        validate_contents(&self.layers, &self.entities, self.next_entity)?;
        for snapshot in self.undo.iter().chain(self.redo.iter()) {
            validate_contents(&snapshot.layers, &snapshot.entities, snapshot.next_entity)?;
        }
        Ok(())
    }

    /// Save atomically: write a temporary file beside the target, then rename it into place, so a
    /// crash cannot leave a half-written drawing under the real name.
    pub fn save(&self, path: &Path) -> Result<(), DraftError> {
        self.validate()?;
        let json = self.to_json()?;
        let temporary = path.with_extension("zdraft.tmp");
        std::fs::write(&temporary, json.as_bytes()).map_err(|source| DraftError::Io {
            path: temporary.display().to_string(),
            message: source.to_string(),
        })?;
        std::fs::rename(&temporary, path).map_err(|source| DraftError::Io {
            path: path.display().to_string(),
            message: source.to_string(),
        })?;
        Ok(())
    }

    /// Load a drawing, refusing anything larger than the cap before reading it.
    pub fn load(path: &Path) -> Result<Self, DraftError> {
        let metadata = std::fs::metadata(path).map_err(|source| DraftError::Io {
            path: path.display().to_string(),
            message: source.to_string(),
        })?;
        if metadata.len() > MAX_DRAFT_BYTES {
            return Err(DraftError::Invalid(format!(
                "drawing exceeds the {MAX_DRAFT_BYTES}-byte limit"
            )));
        }
        let bytes = std::fs::read(path).map_err(|source| DraftError::Io {
            path: path.display().to_string(),
            message: source.to_string(),
        })?;
        Self::from_json(&bytes)
    }

    /// DXF R12 (AC1009) text: header, `LTYPE` and `LAYER` tables, entities, EOF.
    ///
    /// A polyline is written as its segments, because R12 has no `LWPOLYLINE`. A locked or hidden
    /// layer still exports; a hidden layer is written with a **negative** colour, which is how DXF
    /// records an off layer, so the information survives the round trip through a reader.
    pub fn to_dxf(&self) -> String {
        let mut out = String::new();
        let bounds = self.bounds();

        // HEADER
        pair(&mut out, 0, "SECTION");
        pair(&mut out, 2, "HEADER");
        pair(&mut out, 9, "$ACADVER");
        pair(&mut out, 1, "AC1009");
        pair(&mut out, 9, "$INSUNITS");
        pair(&mut out, 70, &insunits(self.header.units).to_string());
        if let Some([min_x, min_y, max_x, max_y]) = bounds {
            pair(&mut out, 9, "$EXTMIN");
            point(&mut out, 10, [min_x, min_y]);
            pair(&mut out, 9, "$EXTMAX");
            point(&mut out, 10, [max_x, max_y]);
        }
        pair(&mut out, 0, "ENDSEC");

        // TABLES: a single continuous line type, then the layers.
        pair(&mut out, 0, "SECTION");
        pair(&mut out, 2, "TABLES");

        pair(&mut out, 0, "TABLE");
        pair(&mut out, 2, "LTYPE");
        pair(&mut out, 70, "6");
        // CONTINUOUS
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, "CONTINUOUS");
        pair(&mut out, 70, "0");
        pair(&mut out, 3, "Solid line");
        pair(&mut out, 72, "65");
        pair(&mut out, 73, "0");
        pair(&mut out, 40, "0.0");
        // HIDDEN
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, "HIDDEN");
        pair(&mut out, 70, "0");
        pair(&mut out, 3, "Hidden __ __ __ __ __ __ __ __ __ __");
        pair(&mut out, 72, "65");
        pair(&mut out, 73, "2");
        pair(&mut out, 40, "9.525");
        pair(&mut out, 49, "6.35");
        pair(&mut out, 49, "-3.175");
        // CENTER
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, "CENTER");
        pair(&mut out, 70, "0");
        pair(&mut out, 3, "Center ____ _ ____ _ ____ _ ____");
        pair(&mut out, 72, "65");
        pair(&mut out, 73, "4");
        pair(&mut out, 40, "31.75");
        pair(&mut out, 49, "19.05");
        pair(&mut out, 49, "-6.35");
        pair(&mut out, 49, "6.35");
        pair(&mut out, 49, "-6.35");
        // PHANTOM
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, "PHANTOM");
        pair(&mut out, 70, "0");
        pair(&mut out, 3, "Phantom ______ _ _ ______ _ _ ______");
        pair(&mut out, 72, "65");
        pair(&mut out, 73, "6");
        pair(&mut out, 40, "38.1");
        pair(&mut out, 49, "19.05");
        pair(&mut out, 49, "-6.35");
        pair(&mut out, 49, "6.35");
        pair(&mut out, 49, "-6.35");
        pair(&mut out, 49, "6.35");
        pair(&mut out, 49, "-6.35");
        // DASHED
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, "DASHED");
        pair(&mut out, 70, "0");
        pair(&mut out, 3, "Dashed __ __ __ __ __ __ __ __ __");
        pair(&mut out, 72, "65");
        pair(&mut out, 73, "2");
        pair(&mut out, 40, "19.05");
        pair(&mut out, 49, "12.7");
        pair(&mut out, 49, "-6.35");
        // DOT
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, "DOT");
        pair(&mut out, 70, "0");
        pair(&mut out, 3, "Dot . . . . . . . . . . . . . . . .");
        pair(&mut out, 72, "65");
        pair(&mut out, 73, "2");
        pair(&mut out, 40, "6.35");
        pair(&mut out, 49, "0.0");
        pair(&mut out, 49, "-6.35");
        pair(&mut out, 0, "ENDTAB");

        pair(&mut out, 0, "TABLE");
        pair(&mut out, 2, "LAYER");
        pair(&mut out, 70, &self.layers.len().to_string());
        for layer in &self.layers {
            pair(&mut out, 0, "LAYER");
            pair(&mut out, 2, &layer.name);
            pair(&mut out, 70, "0");
            let color = if layer.visible {
                i64::from(layer.color)
            } else {
                -i64::from(layer.color)
            };
            pair(&mut out, 62, &color.to_string());
            pair(&mut out, 6, layer.linetype.name());
        }
        pair(&mut out, 0, "ENDTAB");
        pair(&mut out, 0, "ENDSEC");

        // BLOCKS
        pair(&mut out, 0, "SECTION");
        pair(&mut out, 2, "BLOCKS");
        for block in &self.blocks {
            pair(&mut out, 0, "BLOCK");
            pair(&mut out, 8, "0");
            pair(&mut out, 2, &block.name);
            pair(&mut out, 70, "0");
            point(&mut out, 10, block.base_point);
            pair(&mut out, 3, &block.name);
            for kind in &block.entities {
                write_entity_kind(&mut out, "0", kind);
            }
            pair(&mut out, 0, "ENDBLK");
            pair(&mut out, 8, "0");
        }
        pair(&mut out, 0, "ENDSEC");

        // ENTITIES
        pair(&mut out, 0, "SECTION");
        pair(&mut out, 2, "ENTITIES");
        for entity in &self.entities {
            write_entity(&mut out, entity);
        }
        pair(&mut out, 0, "ENDSEC");
        pair(&mut out, 0, "EOF");
        out
    }

    fn layer_mut(&mut self, name: &str) -> Result<&mut Layer, DraftError> {
        let position = self
            .layers
            .iter()
            .position(|layer| layer.name == name)
            .ok_or_else(|| DraftError::UnknownLayer(name.to_string()))?;
        self.layers
            .get_mut(position)
            .ok_or_else(|| DraftError::UnknownLayer(name.to_string()))
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            layers: self.layers.clone(),
            entities: self.entities.clone(),
            next_entity: self.next_entity,
            blocks: self.blocks.clone(),
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.layers = snapshot.layers;
        self.entities = snapshot.entities;
        self.next_entity = snapshot.next_entity;
        self.blocks = snapshot.blocks;
    }

    fn push_undo(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
}

fn validate_layer_name(name: &str) -> Result<&str, DraftError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(DraftError::Invalid("a layer name must not be empty".into()));
    }
    if trimmed.chars().count() > MAX_LAYER_NAME_CHARS {
        return Err(DraftError::Invalid(format!(
            "a layer name accepts at most {MAX_LAYER_NAME_CHARS} characters"
        )));
    }
    if trimmed.contains(['\n', '\r']) {
        return Err(DraftError::Invalid(
            "a layer name must not contain a line break".into(),
        ));
    }
    Ok(trimmed)
}

fn validate_contents(
    layers: &[Layer],
    entities: &[Entity],
    next_entity: u64,
) -> Result<(), DraftError> {
    if layers.is_empty() {
        return Err(DraftError::Invalid(
            "a drawing needs at least one layer".into(),
        ));
    }
    let mut names: Vec<String> = Vec::with_capacity(layers.len());
    for layer in layers {
        let name = validate_layer_name(&layer.name)?;
        if !(1..=255).contains(&layer.color) {
            return Err(DraftError::Invalid(format!(
                "layer `{name}` has an invalid colour"
            )));
        }
        if !layer.line_weight_mm.is_finite() || layer.line_weight_mm < 0.0 {
            return Err(DraftError::Invalid(format!(
                "layer `{name}` has an invalid line weight"
            )));
        }
        if names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            return Err(DraftError::Invalid(format!(
                "layer `{name}` is defined twice"
            )));
        }
        names.push(name.to_string());
    }

    let mut ids: Vec<u64> = Vec::with_capacity(entities.len());
    let mut max_id = 0;
    for entity in entities {
        let id = entity.id.get();
        if ids.contains(&id) {
            return Err(DraftError::Invalid(format!("entity id {id} is duplicated")));
        }
        ids.push(id);
        max_id = max_id.max(id);
        if !names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&entity.layer))
        {
            return Err(DraftError::UnknownLayer(entity.layer.clone()));
        }
        entity.kind.validate()?;
    }
    if next_entity <= max_id {
        return Err(DraftError::Invalid(
            "next entity id must be greater than every stored entity id".into(),
        ));
    }
    Ok(())
}

fn extend(bounds: &mut Option<Bounds>, other: Bounds) {
    *bounds = Some(match *bounds {
        None => other,
        Some(current) => [
            current[0].min(other[0]),
            current[1].min(other[1]),
            current[2].max(other[2]),
            current[3].max(other[3]),
        ],
    });
}

/// Bounds of one entity. An arc includes its endpoints and every cardinal point inside its sweep,
/// because a quarter arc from 10° to 80° reaches no cardinal point but one from 10° to 100° reaches
/// 90° and its top is part of the bounding box.
fn entity_bounds(kind: &EntityKind) -> Bounds {
    match kind {
        EntityKind::Point { at } => [at[0], at[1], at[0], at[1]],
        EntityKind::Line { start, end } => [
            start[0].min(end[0]),
            start[1].min(end[1]),
            start[0].max(end[0]),
            start[1].max(end[1]),
        ],
        EntityKind::Circle { center, radius } => [
            center[0] - radius,
            center[1] - radius,
            center[0] + radius,
            center[1] + radius,
        ],
        EntityKind::Arc {
            center,
            radius,
            start_degrees,
            end_degrees,
        } => {
            let sweep = (end_degrees - start_degrees).rem_euclid(360.0);
            let mut bounds: Option<Bounds> = None;
            for offset in [0.0, sweep] {
                let angle = (start_degrees + offset).to_radians();
                let point = [
                    center[0] + radius * angle.cos(),
                    center[1] + radius * angle.sin(),
                ];
                extend(&mut bounds, [point[0], point[1], point[0], point[1]]);
            }
            for cardinal in [0.0, 90.0, 180.0, 270.0] {
                if (cardinal - start_degrees).rem_euclid(360.0) <= sweep {
                    let angle = cardinal.to_radians();
                    let point = [
                        center[0] + radius * angle.cos(),
                        center[1] + radius * angle.sin(),
                    ];
                    extend(&mut bounds, [point[0], point[1], point[0], point[1]]);
                }
            }
            bounds.unwrap_or([center[0], center[1], center[0], center[1]])
        }
        EntityKind::Text { at, height, value } => {
            // The width of a string is the font's business; a drawing needs an extent, so the box is
            // estimated at 0.6 of the cap height per character. It is an estimate and the docs say so.
            let width = 0.6 * height * value.chars().count() as f64;
            [at[0], at[1], at[0] + width, at[1] + height]
        }
        EntityKind::Dimension {
            start, end, offset, ..
        } => {
            let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
            let length = dx.hypot(dy);
            let (nx, ny) = if length > 0.0 {
                (-dy / length * offset, dx / length * offset)
            } else {
                (0.0, 0.0)
            };
            let corners = [
                *start,
                *end,
                [start[0] + nx, start[1] + ny],
                [end[0] + nx, end[1] + ny],
            ];
            let mut bounds: Option<Bounds> = None;
            for point in corners {
                extend(&mut bounds, [point[0], point[1], point[0], point[1]]);
            }
            bounds.unwrap_or([start[0], start[1], end[0], end[1]])
        }
        EntityKind::RadialDimension {
            center,
            target,
            leader_offset,
            is_diameter,
            ..
        } => {
            let (dx, dy) = (target[0] - center[0], target[1] - center[1]);
            let r = dx.hypot(dy);
            let (ux, uy) = if r > 1e-9 {
                (dx / r, dy / r)
            } else {
                (1.0, 0.0)
            };
            let elbow = [
                target[0] + ux * leader_offset,
                target[1] + uy * leader_offset,
            ];
            let shoulder_dx = if ux >= 0.0 { 6.0 } else { -6.0 };
            let shoulder = [elbow[0] + shoulder_dx, elbow[1]];
            let mut corners = vec![*center, *target, elbow, shoulder];
            if *is_diameter {
                corners.push([center[0] - ux * r, center[1] - uy * r]);
            }
            let mut bounds: Option<Bounds> = None;
            for point in corners {
                extend(&mut bounds, [point[0], point[1], point[0], point[1]]);
            }
            bounds.unwrap_or([center[0], center[1], target[0], target[1]])
        }
        EntityKind::Polyline { points, .. } => {
            let mut bounds: Option<Bounds> = None;
            for point in points {
                extend(&mut bounds, [point[0], point[1], point[0], point[1]]);
            }
            bounds.unwrap_or([0.0, 0.0, 0.0, 0.0])
        }
        EntityKind::Rectangle {
            origin,
            width,
            height,
        } => {
            let x1 = origin[0];
            let y1 = origin[1];
            let x2 = origin[0] + width;
            let y2 = origin[1] + height;
            [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)]
        }
        EntityKind::Ellipse {
            center,
            radius_x,
            radius_y,
        } => [
            center[0] - radius_x,
            center[1] - radius_y,
            center[0] + radius_x,
            center[1] + radius_y,
        ],
        EntityKind::Spline { points, closed } => {
            let sampled = sample_spline(points, *closed, 8);
            let mut bounds: Option<Bounds> = None;
            for point in &sampled {
                extend(&mut bounds, [point[0], point[1], point[0], point[1]]);
            }
            bounds.unwrap_or([0.0, 0.0, 0.0, 0.0])
        }
        EntityKind::Insert { position, .. } => [position[0], position[1], position[0], position[1]],
        EntityKind::ToleranceFrame {
            characteristic,
            datums,
            at,
            height,
            ..
        } => {
            // A frame is not measured geometry, but its extents must include it or the exported
            // `$EXTMIN`/`$EXTMAX` would cut the callout off the sheet. The width is estimated from
            // the characters in the content at 0.62 em, which is generous rather than optimistic.
            let characters = characteristic.token().len()
                + datums.iter().map(|datum| datum.len() + 1).sum::<usize>()
                + 8;
            let width = height * 0.62 * characters as f64;
            [at[0], at[1], at[0] + width, at[1] + height]
        }
    }
}

/// Drawn length of one entity, in document units.
fn entity_length(kind: &EntityKind) -> f64 {
    match kind {
        EntityKind::Point { .. } => 0.0,
        EntityKind::Line { start, end } => distance(start, end),
        EntityKind::Circle { radius, .. } => std::f64::consts::TAU * radius,
        EntityKind::Arc {
            radius,
            start_degrees,
            end_degrees,
            ..
        } => {
            let sweep = (end_degrees - start_degrees).rem_euclid(360.0).to_radians();
            radius * sweep
        }
        EntityKind::Polyline { points, closed } => {
            let mut length: f64 = points
                .windows(2)
                .map(|pair| distance(&pair[0], &pair[1]))
                .sum();
            if *closed && let (Some(first), Some(last)) = (points.first(), points.last()) {
                length += distance(first, last);
            }
            length
        }
        EntityKind::Rectangle { width, height, .. } => 2.0 * (width.abs() + height.abs()),
        EntityKind::Ellipse {
            radius_x, radius_y, ..
        } => {
            let a = radius_x.abs();
            let b = radius_y.abs();
            std::f64::consts::PI * (3.0 * (a + b) - ((3.0 * a + b) * (a + 3.0 * b)).sqrt())
        }
        EntityKind::Spline { points, closed } => {
            let sampled = sample_spline(points, *closed, 16);
            let mut length: f64 = sampled
                .windows(2)
                .map(|pair| distance(&pair[0], &pair[1]))
                .sum();
            if *closed && let (Some(first), Some(last)) = (sampled.first(), sampled.last()) {
                length += distance(first, last);
            }
            length
        }
        // Annotation has no drawn length: a dimension is a measurement of geometry that is already
        // counted, so adding it here would double-count the part.
        EntityKind::Text { .. }
        | EntityKind::Dimension { .. }
        | EntityKind::RadialDimension { .. }
        | EntityKind::Insert { .. }
        | EntityKind::ToleranceFrame { .. } => 0.0,
    }
}

/// Sample a cubic Catmull-Rom spline through `points`.
pub(crate) fn sample_spline(
    points: &[[f64; 2]],
    closed: bool,
    samples_per_segment: usize,
) -> Vec<[f64; 2]> {
    let n = points.len();
    if n < 2 {
        return points.to_vec();
    }
    let steps = samples_per_segment.max(2);
    let mut sampled = Vec::new();

    let num_segments = if closed { n } else { n - 1 };
    for i in 0..num_segments {
        let p1 = points[i];
        let p2 = points[(i + 1) % n];
        let p0 = if closed {
            points[(i + n - 1) % n]
        } else if i == 0 {
            [2.0 * p1[0] - p2[0], 2.0 * p1[1] - p2[1]]
        } else {
            points[i - 1]
        };
        let p3 = if closed {
            points[(i + 2) % n]
        } else if i + 2 < n {
            points[i + 2]
        } else {
            [2.0 * p2[0] - p1[0], 2.0 * p2[1] - p1[1]]
        };

        let start_step = if i == 0 { 0 } else { 1 };
        for step in start_step..=steps {
            let t = step as f64 / steps as f64;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1[0])
                    + (-p0[0] + p2[0]) * t
                    + (2.0 * p0[0] - 5.0 * p1[0] + 4.0 * p2[0] - p3[0]) * t2
                    + (-p0[0] + 3.0 * p1[0] - 3.0 * p2[0] + p3[0]) * t3);
            let y = 0.5
                * ((2.0 * p1[1])
                    + (-p0[1] + p2[1]) * t
                    + (2.0 * p0[1] - 5.0 * p1[1] + 4.0 * p2[1] - p3[1]) * t2
                    + (-p0[1] + 3.0 * p1[1] - 3.0 * p2[1] + p3[1]) * t3);
            sampled.push([x, y]);
        }
    }
    sampled
}

fn distance(a: &[f64; 2], b: &[f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    dx.hypot(dy)
}

fn angles_approx_eq(a: f64, b: f64, tol_deg: f64) -> bool {
    let diff = (a - b).rem_euclid(360.0);
    diff <= tol_deg || (360.0 - diff) <= tol_deg
}

fn is_entity_closed(kind: &EntityKind) -> bool {
    match kind {
        EntityKind::Circle { .. } | EntityKind::Rectangle { .. } | EntityKind::Ellipse { .. } => {
            true
        }
        EntityKind::Polyline { closed, .. } | EntityKind::Spline { closed, .. } => *closed,
        _ => false,
    }
}

pub(crate) fn sample_curve_point(kind: &EntityKind, fraction: f64) -> Result<[f64; 2], DraftError> {
    let t = fraction.clamp(0.0, 1.0);
    match kind {
        EntityKind::Line { start, end } => Ok([
            start[0] + t * (end[0] - start[0]),
            start[1] + t * (end[1] - start[1]),
        ]),
        EntityKind::Circle { center, radius } => {
            let angle = t * std::f64::consts::TAU;
            Ok([
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ])
        }
        EntityKind::Arc {
            center,
            radius,
            start_degrees,
            end_degrees,
        } => {
            let mut sweep = (end_degrees - start_degrees).rem_euclid(360.0);
            if sweep == 0.0 && ((end_degrees - start_degrees).abs() > 1e-6) {
                sweep = 360.0;
            }
            let angle = (start_degrees + t * sweep).to_radians();
            Ok([
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ])
        }
        EntityKind::Polyline { points, closed } => {
            if points.is_empty() {
                return Err(DraftError::Invalid("polyline has no points".into()));
            }
            if points.len() == 1 {
                return Ok(points[0]);
            }
            let mut all_points = points.clone();
            if *closed
                && points.first() != points.last()
                && let Some(first) = points.first()
            {
                all_points.push(*first);
            }
            let seg_lengths: Vec<f64> = all_points
                .windows(2)
                .map(|w| distance(&w[0], &w[1]))
                .collect();
            let total: f64 = seg_lengths.iter().sum();
            if total <= 0.0 {
                return Ok(all_points[0]);
            }
            let target_dist = t * total;
            let mut accum = 0.0;
            for (i, len) in seg_lengths.iter().enumerate() {
                if accum + len >= target_dist || i == seg_lengths.len() - 1 {
                    let seg_t = if *len > 1e-9 {
                        (target_dist - accum) / len
                    } else {
                        0.0
                    };
                    let seg_t = seg_t.clamp(0.0, 1.0);
                    let p0 = all_points[i];
                    let p1 = all_points[i + 1];
                    return Ok([
                        p0[0] + seg_t * (p1[0] - p0[0]),
                        p0[1] + seg_t * (p1[1] - p0[1]),
                    ]);
                }
                accum += len;
            }
            Ok(all_points[all_points.len() - 1])
        }
        EntityKind::Rectangle {
            origin,
            width,
            height,
        } => {
            let p0 = *origin;
            let p1 = [origin[0] + width, origin[1]];
            let p2 = [origin[0] + width, origin[1] + height];
            let p3 = [origin[0], origin[1] + height];
            let poly = EntityKind::Polyline {
                points: vec![p0, p1, p2, p3],
                closed: true,
            };
            sample_curve_point(&poly, t)
        }
        EntityKind::Ellipse {
            center,
            radius_x,
            radius_y,
        } => {
            let angle = t * std::f64::consts::TAU;
            Ok([
                center[0] + radius_x * angle.cos(),
                center[1] + radius_y * angle.sin(),
            ])
        }
        EntityKind::Spline { points, closed } => {
            let sampled = sample_spline(points, *closed, 16);
            let poly = EntityKind::Polyline {
                points: sampled,
                closed: *closed,
            };
            sample_curve_point(&poly, t)
        }
        _ => Err(DraftError::Invalid(format!(
            "entity kind `{}` cannot be divided or measured",
            kind.label()
        ))),
    }
}

fn entities_are_duplicate(k1: &EntityKind, k2: &EntityKind, tol: f64) -> bool {
    match (k1, k2) {
        (EntityKind::Point { at: p1 }, EntityKind::Point { at: p2 }) => distance(p1, p2) <= tol,
        (EntityKind::Line { start: s1, end: e1 }, EntityKind::Line { start: s2, end: e2 }) => {
            (distance(s1, s2) <= tol && distance(e1, e2) <= tol)
                || (distance(s1, e2) <= tol && distance(e1, s2) <= tol)
        }
        (
            EntityKind::Circle {
                center: c1,
                radius: r1,
            },
            EntityKind::Circle {
                center: c2,
                radius: r2,
            },
        ) => distance(c1, c2) <= tol && (r1 - r2).abs() <= tol,
        (
            EntityKind::Arc {
                center: c1,
                radius: r1,
                start_degrees: s1,
                end_degrees: e1,
            },
            EntityKind::Arc {
                center: c2,
                radius: r2,
                start_degrees: s2,
                end_degrees: e2,
            },
        ) => {
            distance(c1, c2) <= tol
                && (r1 - r2).abs() <= tol
                && angles_approx_eq(*s1, *s2, 0.01)
                && angles_approx_eq(*e1, *e2, 0.01)
        }
        (
            EntityKind::Rectangle {
                origin: o1,
                width: w1,
                height: h1,
            },
            EntityKind::Rectangle {
                origin: o2,
                width: w2,
                height: h2,
            },
        ) => distance(o1, o2) <= tol && (w1 - w2).abs() <= tol && (h1 - h2).abs() <= tol,
        (
            EntityKind::Ellipse {
                center: c1,
                radius_x: rx1,
                radius_y: ry1,
            },
            EntityKind::Ellipse {
                center: c2,
                radius_x: rx2,
                radius_y: ry2,
            },
        ) => distance(c1, c2) <= tol && (rx1 - rx2).abs() <= tol && (ry1 - ry2).abs() <= tol,
        (
            EntityKind::Polyline {
                points: pts1,
                closed: cl1,
            },
            EntityKind::Polyline {
                points: pts2,
                closed: cl2,
            },
        ) => {
            if cl1 != cl2 || pts1.len() != pts2.len() {
                false
            } else {
                pts1.iter()
                    .zip(pts2.iter())
                    .all(|(p1, p2)| distance(p1, p2) <= tol)
            }
        }
        (
            EntityKind::Spline {
                points: pts1,
                closed: cl1,
            },
            EntityKind::Spline {
                points: pts2,
                closed: cl2,
            },
        ) => {
            if cl1 != cl2 || pts1.len() != pts2.len() {
                false
            } else {
                pts1.iter()
                    .zip(pts2.iter())
                    .all(|(p1, p2)| distance(p1, p2) <= tol)
            }
        }
        (
            EntityKind::Text {
                at: a1,
                height: h1,
                value: v1,
            },
            EntityKind::Text {
                at: a2,
                height: h2,
                value: v2,
            },
        ) => distance(a1, a2) <= tol && (h1 - h2).abs() <= tol && v1 == v2,
        (
            EntityKind::Dimension {
                start: s1,
                end: e1,
                offset: o1,
                text: t1,
            },
            EntityKind::Dimension {
                start: s2,
                end: e2,
                offset: o2,
                text: t2,
            },
        ) => {
            distance(s1, s2) <= tol && distance(e1, e2) <= tol && (o1 - o2).abs() <= tol && t1 == t2
        }
        (
            EntityKind::RadialDimension {
                center: c1,
                target: t1,
                leader_offset: lo1,
                is_diameter: d1,
                text: txt1,
            },
            EntityKind::RadialDimension {
                center: c2,
                target: t2,
                leader_offset: lo2,
                is_diameter: d2,
                text: txt2,
            },
        ) => {
            distance(c1, c2) <= tol
                && distance(t1, t2) <= tol
                && (lo1 - lo2).abs() <= tol
                && d1 == d2
                && txt1 == txt2
        }
        (
            EntityKind::Insert {
                block_name: b1,
                position: p1,
                scale: sc1,
                rotation_degrees: r1,
            },
            EntityKind::Insert {
                block_name: b2,
                position: p2,
                scale: sc2,
                rotation_degrees: r2,
            },
        ) => {
            b1.eq_ignore_ascii_case(b2)
                && distance(p1, p2) <= tol
                && (sc1[0] - sc2[0]).abs() <= tol
                && (sc1[1] - sc2[1]).abs() <= tol
                && angles_approx_eq(*r1, *r2, 0.01)
        }
        _ => false,
    }
}

fn try_merge_collinear_lines(k1: &EntityKind, k2: &EntityKind, tol: f64) -> Option<EntityKind> {
    let (s1, e1) = match k1 {
        EntityKind::Line { start, end } => (*start, *end),
        _ => return None,
    };
    let (s2, e2) = match k2 {
        EntityKind::Line { start, end } => (*start, *end),
        _ => return None,
    };

    let dx1 = e1[0] - s1[0];
    let dy1 = e1[1] - s1[1];
    let len1 = dx1.hypot(dy1);
    if len1 < tol {
        return None;
    }
    let u1 = [dx1 / len1, dy1 / len1];
    let n1 = [-u1[1], u1[0]];

    let dx2 = e2[0] - s2[0];
    let dy2 = e2[1] - s2[1];
    let len2 = dx2.hypot(dy2);
    if len2 < tol {
        return None;
    }
    let u2 = [dx2 / len2, dy2 / len2];

    let dot = u1[0] * u2[0] + u1[1] * u2[1];
    if (1.0 - dot.abs()) > 1e-4 {
        return None;
    }

    let dist_s2 = ((s2[0] - s1[0]) * n1[0] + (s2[1] - s1[1]) * n1[1]).abs();
    let dist_e2 = ((e2[0] - s1[0]) * n1[0] + (e2[1] - s1[1]) * n1[1]).abs();
    if dist_s2 > tol || dist_e2 > tol {
        return None;
    }

    let t_s1 = 0.0_f64;
    let t_e1 = len1;
    let t_s2 = (s2[0] - s1[0]) * u1[0] + (s2[1] - s1[1]) * u1[1];
    let t_e2 = (e2[0] - s1[0]) * u1[0] + (e2[1] - s1[1]) * u1[1];

    let min1 = t_s1.min(t_e1);
    let max1 = t_s1.max(t_e1);
    let min2 = t_s2.min(t_e2);
    let max2 = t_s2.max(t_e2);

    if min1.max(min2) > max1.min(max2) + tol {
        return None;
    }

    let merged_min = min1.min(min2);
    let merged_max = max1.max(max2);

    let start = [s1[0] + merged_min * u1[0], s1[1] + merged_min * u1[1]];
    let end = [s1[0] + merged_max * u1[0], s1[1] + merged_max * u1[1]];

    Some(EntityKind::Line { start, end })
}

fn insunits(unit: Unit) -> i64 {
    match unit {
        Unit::Inch => 1,
        Unit::Foot => 2,
        Unit::Millimeter => 4,
        Unit::Centimeter => 5,
        Unit::Meter => 6,
    }
}

/// One DXF group: a code on its own line, then the value on the next.
fn pair(out: &mut String, code: i32, value: &str) {
    out.push_str(&code.to_string());
    out.push('\n');
    out.push_str(value);
    out.push('\n');
}

fn point(out: &mut String, code: i32, at: [f64; 2]) {
    pair(out, code, &number(at[0]));
    pair(out, code + 10, &number(at[1]));
    pair(out, code + 20, "0");
}

/// A DXF coordinate. Six decimals is more than a millimetre drawing needs, and trailing zeros are
/// trimmed so an integer coordinate reads `10` rather than `10.000000`.
fn number(value: f64) -> String {
    let value = if value.abs() < 5e-7 { 0.0 } else { value };
    let mut text = format!("{value:.6}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text.is_empty() || text == "-0" {
        "0".to_string()
    } else {
        text
    }
}

/// Transforms a child entity within a block definition into world coordinate space
/// given the block's base point, insert position, anisotropic scale [sx, sy], and rotation in degrees.
pub fn transform_block_entity(
    kind: &EntityKind,
    base_point: [f64; 2],
    position: [f64; 2],
    scale: [f64; 2],
    rotation_degrees: f64,
) -> EntityKind {
    let rad = rotation_degrees.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();

    let transform_pt = |p: [f64; 2]| -> [f64; 2] {
        let rx = p[0] - base_point[0];
        let ry = p[1] - base_point[1];
        let sx = rx * scale[0];
        let sy = ry * scale[1];
        let tx = sx * cos_a - sy * sin_a;
        let ty = sx * sin_a + sy * cos_a;
        [tx + position[0], ty + position[1]]
    };

    match kind {
        EntityKind::Point { at } => EntityKind::Point {
            at: transform_pt(*at),
        },
        EntityKind::Line { start, end } => EntityKind::Line {
            start: transform_pt(*start),
            end: transform_pt(*end),
        },
        EntityKind::Circle { center, radius } => {
            let new_center = transform_pt(*center);
            let sx_abs = scale[0].abs();
            let sy_abs = scale[1].abs();
            if (sx_abs - sy_abs).abs() < 1e-6 {
                EntityKind::Circle {
                    center: new_center,
                    radius: radius * sx_abs,
                }
            } else {
                EntityKind::Ellipse {
                    center: new_center,
                    radius_x: radius * sx_abs,
                    radius_y: radius * sy_abs,
                }
            }
        }
        EntityKind::Arc {
            center,
            radius,
            start_degrees,
            end_degrees,
        } => {
            let new_center = transform_pt(*center);
            let s_rad = start_degrees.to_radians();
            let e_rad = end_degrees.to_radians();
            let p_start = [
                center[0] + radius * s_rad.cos(),
                center[1] + radius * s_rad.sin(),
            ];
            let p_end = [
                center[0] + radius * e_rad.cos(),
                center[1] + radius * e_rad.sin(),
            ];
            let t_start = transform_pt(p_start);
            let t_end = transform_pt(p_end);
            let new_start = (t_start[1] - new_center[1])
                .atan2(t_start[0] - new_center[0])
                .to_degrees()
                .rem_euclid(360.0);
            let new_end = (t_end[1] - new_center[1])
                .atan2(t_end[0] - new_center[0])
                .to_degrees()
                .rem_euclid(360.0);
            let sx_abs = scale[0].abs();
            let sy_abs = scale[1].abs();
            if (sx_abs - sy_abs).abs() < 1e-6 {
                let (ns, ne) = if (scale[0] < 0.0) ^ (scale[1] < 0.0) {
                    (new_end, new_start)
                } else {
                    (new_start, new_end)
                };
                EntityKind::Arc {
                    center: new_center,
                    radius: radius * sx_abs,
                    start_degrees: ns,
                    end_degrees: ne,
                }
            } else {
                let sweep = (end_degrees - start_degrees).rem_euclid(360.0);
                let steps = 24.max((sweep / 15.0).ceil() as usize);
                let mut pts = Vec::with_capacity(steps + 1);
                for i in 0..=steps {
                    let a = (start_degrees + sweep * (i as f64) / (steps as f64)).to_radians();
                    let pt = [center[0] + radius * a.cos(), center[1] + radius * a.sin()];
                    pts.push(transform_pt(pt));
                }
                EntityKind::Polyline {
                    points: pts,
                    closed: false,
                }
            }
        }
        EntityKind::Polyline { points, closed } => EntityKind::Polyline {
            points: points.iter().copied().map(transform_pt).collect(),
            closed: *closed,
        },
        EntityKind::Rectangle {
            origin,
            width,
            height,
        } => {
            let p0 = *origin;
            let p1 = [origin[0] + width, origin[1]];
            let p2 = [origin[0] + width, origin[1] + height];
            let p3 = [origin[0], origin[1] + height];
            EntityKind::Polyline {
                points: vec![
                    transform_pt(p0),
                    transform_pt(p1),
                    transform_pt(p2),
                    transform_pt(p3),
                ],
                closed: true,
            }
        }
        EntityKind::Ellipse {
            center,
            radius_x,
            radius_y,
        } => {
            let new_center = transform_pt(*center);
            let sx_abs = scale[0].abs();
            let sy_abs = scale[1].abs();
            let rot_norm = rotation_degrees.rem_euclid(180.0);
            if rot_norm < 1e-6 || (rot_norm - 90.0).abs() < 1e-6 {
                let (rx, ry) = if (rot_norm - 90.0).abs() < 1e-6 {
                    (radius_y * sy_abs, radius_x * sx_abs)
                } else {
                    (radius_x * sx_abs, radius_y * sy_abs)
                };
                EntityKind::Ellipse {
                    center: new_center,
                    radius_x: rx,
                    radius_y: ry,
                }
            } else {
                let steps = 32;
                let mut pts = Vec::with_capacity(steps);
                for i in 0..steps {
                    let a = (i as f64) * std::f64::consts::TAU / (steps as f64);
                    let pt = [
                        center[0] + radius_x * a.cos(),
                        center[1] + radius_y * a.sin(),
                    ];
                    pts.push(transform_pt(pt));
                }
                EntityKind::Polyline {
                    points: pts,
                    closed: true,
                }
            }
        }
        EntityKind::Spline { points, closed } => EntityKind::Spline {
            points: points.iter().copied().map(transform_pt).collect(),
            closed: *closed,
        },
        EntityKind::Text { at, height, value } => {
            let avg_scale = (scale[0].abs() + scale[1].abs()) * 0.5;
            EntityKind::Text {
                at: transform_pt(*at),
                height: height * avg_scale,
                value: value.clone(),
            }
        }
        EntityKind::Dimension {
            start,
            end,
            offset,
            text,
        } => {
            let avg_scale = (scale[0].abs() + scale[1].abs()) * 0.5;
            EntityKind::Dimension {
                start: transform_pt(*start),
                end: transform_pt(*end),
                offset: offset * avg_scale,
                text: text.clone(),
            }
        }
        EntityKind::RadialDimension {
            center,
            target,
            leader_offset,
            is_diameter,
            text,
        } => {
            let avg_scale = (scale[0].abs() + scale[1].abs()) * 0.5;
            EntityKind::RadialDimension {
                center: transform_pt(*center),
                target: transform_pt(*target),
                leader_offset: leader_offset * avg_scale,
                is_diameter: *is_diameter,
                text: text.clone(),
            }
        }
        EntityKind::Insert {
            block_name,
            position: child_pos,
            scale: child_scale,
            rotation_degrees: child_rot,
        } => {
            let new_pos = transform_pt(*child_pos);
            let new_scale = [scale[0] * child_scale[0], scale[1] * child_scale[1]];
            let new_rot = (rotation_degrees + child_rot).rem_euclid(360.0);
            EntityKind::Insert {
                block_name: block_name.clone(),
                position: new_pos,
                scale: new_scale,
                rotation_degrees: new_rot,
            }
        }
        EntityKind::ToleranceFrame {
            characteristic,
            tolerance_mm,
            datums,
            at,
            height,
            anchored_to,
        } => {
            let avg_scale = (scale[0].abs() + scale[1].abs()) * 0.5;
            EntityKind::ToleranceFrame {
                characteristic: *characteristic,
                tolerance_mm: *tolerance_mm,
                datums: datums.clone(),
                at: transform_pt(*at),
                height: height * avg_scale,
                anchored_to: *anchored_to,
            }
        }
    }
}

fn write_entity(out: &mut String, entity: &Entity) {
    write_entity_kind(out, entity.layer.as_str(), &entity.kind);
}

fn write_entity_kind(out: &mut String, layer: &str, kind: &EntityKind) {
    match kind {
        EntityKind::Point { at } => {
            pair(out, 0, "POINT");
            pair(out, 8, layer);
            point(out, 10, *at);
        }
        EntityKind::Line { start, end } => {
            pair(out, 0, "LINE");
            pair(out, 8, layer);
            point(out, 10, *start);
            point(out, 11, *end);
        }
        EntityKind::Circle { center, radius } => {
            pair(out, 0, "CIRCLE");
            pair(out, 8, layer);
            point(out, 10, *center);
            pair(out, 40, &number(*radius));
        }
        EntityKind::Arc {
            center,
            radius,
            start_degrees,
            end_degrees,
        } => {
            pair(out, 0, "ARC");
            pair(out, 8, layer);
            point(out, 10, *center);
            pair(out, 40, &number(*radius));
            pair(out, 50, &number(start_degrees.rem_euclid(360.0)));
            pair(out, 51, &number(end_degrees.rem_euclid(360.0)));
        }
        EntityKind::Text { at, height, value } => {
            pair(out, 0, "TEXT");
            pair(out, 8, layer);
            point(out, 10, *at);
            pair(out, 40, &number(*height));
            pair(out, 1, value);
        }
        EntityKind::Dimension {
            start,
            end,
            offset,
            text,
        } => write_dimension(out, layer, *start, *end, *offset, text.as_deref()),
        EntityKind::RadialDimension {
            center,
            target,
            leader_offset,
            is_diameter,
            text,
        } => write_radial_dimension(
            out,
            layer,
            *center,
            *target,
            *leader_offset,
            *is_diameter,
            text.as_deref(),
        ),
        EntityKind::Polyline { points, closed } => {
            for pair_points in points.windows(2) {
                pair(out, 0, "LINE");
                pair(out, 8, layer);
                point(out, 10, pair_points[0]);
                point(out, 11, pair_points[1]);
            }
            // A closed loop's last point joins its first; R12 has no polyline entity here, so that
            // closing segment is a segment like any other and must not be lost.
            if *closed
                && points.len() > 2
                && let (Some(first), Some(last)) = (points.first(), points.last())
            {
                pair(out, 0, "LINE");
                pair(out, 8, layer);
                point(out, 10, *last);
                point(out, 11, *first);
            }
        }
        EntityKind::Rectangle {
            origin,
            width,
            height,
        } => {
            let p0 = *origin;
            let p1 = [origin[0] + width, origin[1]];
            let p2 = [origin[0] + width, origin[1] + height];
            let p3 = [origin[0], origin[1] + height];
            let corners = [p0, p1, p2, p3];
            for i in 0..4 {
                pair(out, 0, "LINE");
                pair(out, 8, layer);
                point(out, 10, corners[i]);
                point(out, 11, corners[(i + 1) % 4]);
            }
        }
        EntityKind::Ellipse {
            center,
            radius_x,
            radius_y,
        } => {
            let steps = 64;
            for i in 0..steps {
                let a1 = std::f64::consts::TAU * (i as f64) / (steps as f64);
                let a2 = std::f64::consts::TAU * ((i + 1) as f64) / (steps as f64);
                let pt1 = [
                    center[0] + radius_x * a1.cos(),
                    center[1] + radius_y * a1.sin(),
                ];
                let pt2 = [
                    center[0] + radius_x * a2.cos(),
                    center[1] + radius_y * a2.sin(),
                ];
                pair(out, 0, "LINE");
                pair(out, 8, layer);
                point(out, 10, pt1);
                point(out, 11, pt2);
            }
        }
        EntityKind::Spline { points, closed } => {
            let sampled = sample_spline(points, *closed, 16);
            for pair_points in sampled.windows(2) {
                pair(out, 0, "LINE");
                pair(out, 8, layer);
                point(out, 10, pair_points[0]);
                point(out, 11, pair_points[1]);
            }
            if *closed
                && let (Some(first), Some(last)) = (sampled.first(), sampled.last())
                && first != last
            {
                pair(out, 0, "LINE");
                pair(out, 8, layer);
                point(out, 10, *last);
                point(out, 11, *first);
            }
        }
        EntityKind::Insert {
            block_name,
            position,
            scale,
            rotation_degrees,
        } => {
            pair(out, 0, "INSERT");
            pair(out, 8, layer);
            pair(out, 2, block_name);
            point(out, 10, *position);
            pair(out, 41, &number(scale[0]));
            pair(out, 42, &number(scale[1]));
            pair(out, 50, &number(*rotation_degrees));
        }
        EntityKind::ToleranceFrame {
            characteristic,
            tolerance_mm,
            datums,
            at,
            ..
        } => {
            pair(out, 0, "TOLERANCE");
            pair(out, 8, layer);
            point(out, 10, *at);
            pair(
                out,
                1,
                &EntityKind::tolerance_content(*characteristic, *tolerance_mm, datums),
            );
            // The X axis of the frame runs along +X in the drawing; a switched pair here would
            // mirror the frame in a foreign reader.
            pair(out, 11, "1.0");
            pair(out, 21, "0.0");
            pair(out, 31, "0.0");
            pair(out, 3, "STANDARD");
        }
    }
}

/// A linear dimension as DXF R12 accepts it without a dimension block.
///
/// R12's `DIMENSION` entity points at a block containing its own geometry, which an exploded form
/// avoids entirely: the extension lines, the dimension line, the ticks and the value are written as
/// ordinary `LINE` and `TEXT` entities. That reads correctly in every program, at the cost of being
/// editable only as loose lines. The reduction is stated rather than hidden.
fn write_dimension(
    out: &mut String,
    layer: &str,
    start: [f64; 2],
    end: [f64; 2],
    offset: f64,
    text: Option<&str>,
) {
    let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
    let length = dx.hypot(dy);
    if length <= f64::EPSILON {
        return;
    }
    let (nx, ny) = (-dy / length, dx / length);
    let a = [start[0] + nx * offset, start[1] + ny * offset];
    let b = [end[0] + nx * offset, end[1] + ny * offset];
    let mut line = |from: [f64; 2], to: [f64; 2]| {
        pair(out, 0, "LINE");
        pair(out, 8, layer);
        point(out, 10, from);
        point(out, 11, to);
    };
    line(start, a);
    line(end, b);
    line(a, b);

    // Ticks at 2% of the measured length, so they stay visible on a 2 mm feature and a 2 m one.
    let tick = (length * 0.02).max(0.4);
    for point in [a, b] {
        line(
            [point[0] - tick, point[1] - tick],
            [point[0] + tick, point[1] + tick],
        );
    }

    let height = (length * 0.06).clamp(0.8, 5.0);
    let value = text.map_or_else(|| number(length), ToString::to_string);
    let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0 + height * 0.4];
    pair(out, 0, "TEXT");
    pair(out, 8, layer);
    point(out, 10, mid);
    pair(out, 40, &number(height));
    pair(out, 1, &value);
}

fn write_radial_dimension(
    out: &mut String,
    layer: &str,
    center: [f64; 2],
    target: [f64; 2],
    leader_offset: f64,
    is_diameter: bool,
    text: Option<&str>,
) {
    let (dx, dy) = (target[0] - center[0], target[1] - center[1]);
    let radius = dx.hypot(dy);
    if radius <= f64::EPSILON {
        return;
    }
    let (ux, uy) = (dx / radius, dy / radius);
    let elbow = [
        target[0] + ux * leader_offset,
        target[1] + uy * leader_offset,
    ];
    let shoulder_dx = if ux >= 0.0 { 6.0 } else { -6.0 };
    let shoulder = [elbow[0] + shoulder_dx, elbow[1]];

    let mut line = |from: [f64; 2], to: [f64; 2]| {
        pair(out, 0, "LINE");
        pair(out, 8, layer);
        point(out, 10, from);
        point(out, 11, to);
    };

    if is_diameter {
        let opposite = [center[0] - ux * radius, center[1] - uy * radius];
        line(opposite, target);
    } else {
        line(center, target);
    }
    line(target, elbow);
    line(elbow, shoulder);

    // Arrowhead ticks at target
    let tick = (radius * 0.05).clamp(0.5, 3.0);
    let (nx, ny) = (-uy * tick * 0.5, ux * tick * 0.5);
    line(
        [target[0] - ux * tick + nx, target[1] - uy * tick + ny],
        target,
    );
    line(
        [target[0] - ux * tick - nx, target[1] - uy * tick - ny],
        target,
    );

    let height = 3.0;
    let val_str = if is_diameter {
        format!("%%c{}", number(radius * 2.0))
    } else {
        format!("R{}", number(radius))
    };
    let value = text.unwrap_or(&val_str);
    let text_at = [shoulder[0].min(elbow[0]) + 1.0, shoulder[1] + 1.0];
    pair(out, 0, "TEXT");
    pair(out, 8, layer);
    point(out, 10, text_at);
    pair(out, 40, &number(height));
    pair(out, 1, value);
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn drawing() -> Draft {
        Draft::new("plate", DocumentId::new(1), Unit::Millimeter)
    }

    #[test]
    fn a_new_drawing_has_the_default_layer_and_no_geometry() {
        let draft = drawing();
        assert_eq!(draft.layers().len(), 1);
        assert_eq!(draft.layers()[0].name, DEFAULT_LAYER);
        assert!(draft.entities().is_empty());
        assert_eq!(draft.bounds(), None);
        assert_eq!(draft.total_length(), 0.0);
        assert!(draft.validate().is_ok());
    }

    #[test]
    fn an_entity_needs_an_existing_layer() -> TestResult {
        let mut draft = drawing();
        match draft.add_entity(
            "OUTLINE",
            EntityKind::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            },
        ) {
            Err(DraftError::UnknownLayer(name)) => assert_eq!(name, "OUTLINE"),
            other => return Err(format!("unexpected: {other:?}").into()),
        }
        assert!(draft.entities().is_empty());
        assert_eq!(draft.undo_depth(), 0, "a refused add is not an undo step");
        Ok(())
    }

    #[test]
    fn invalid_geometry_is_refused_before_it_enters_the_document() -> TestResult {
        let mut draft = drawing();
        let cases = [
            EntityKind::Line {
                start: [0.0, 0.0],
                end: [0.0, 0.0],
            },
            EntityKind::Line {
                start: [f64::NAN, 0.0],
                end: [1.0, 0.0],
            },
            EntityKind::Circle {
                center: [0.0, 0.0],
                radius: 0.0,
            },
            EntityKind::Arc {
                center: [0.0, 0.0],
                radius: 5.0,
                start_degrees: 30.0,
                end_degrees: 30.0,
            },
            EntityKind::Polyline {
                points: vec![[0.0, 0.0]],
                closed: false,
            },
            EntityKind::Polyline {
                points: vec![[0.0, 0.0], [0.0, 0.0]],
                closed: false,
            },
        ];
        for case in cases {
            assert!(
                draft.add_entity(DEFAULT_LAYER, case.clone()).is_err(),
                "{case:?} was accepted"
            );
        }
        assert!(draft.entities().is_empty());
        Ok(())
    }

    #[test]
    fn layer_names_are_unique_case_insensitively_and_bounded() -> TestResult {
        let mut draft = drawing();
        draft.add_layer("Outline", 1)?;
        assert!(draft.add_layer("outline", 2).is_err());
        assert!(draft.add_layer("   ", 1).is_err());
        assert!(draft.add_layer("x", 0).is_err());
        let long = "a".repeat(MAX_LAYER_NAME_CHARS + 1);
        assert!(draft.add_layer(&long, 1).is_err());
        assert_eq!(draft.layers().len(), 2);
        Ok(())
    }

    #[test]
    fn a_locked_layer_refuses_geometry_and_a_hidden_layer_accepts_it() -> TestResult {
        let mut draft = drawing();
        draft.add_layer("LOCKED", 1)?;
        draft.add_layer("HIDDEN", 2)?;
        draft.set_layer_locked("LOCKED", true)?;
        draft.set_layer_visible("HIDDEN", false)?;

        let line = EntityKind::Line {
            start: [0.0, 0.0],
            end: [10.0, 0.0],
        };
        assert!(draft.add_entity("LOCKED", line.clone()).is_err());
        let id = draft.add_entity("HIDDEN", line)?;
        assert!(draft.remove_entity(id).is_ok());
        let id = draft.add_entity(DEFAULT_LAYER, EntityKind::Point { at: [1.0, 1.0] })?;
        draft.set_layer_locked(DEFAULT_LAYER, true)?;
        assert!(draft.remove_entity(id).is_err());
        assert_eq!(draft.entities().len(), 1);
        Ok(())
    }

    #[test]
    fn undo_and_redo_restore_layers_and_geometry_together() -> TestResult {
        let mut draft = drawing();
        draft.add_layer("WALLS", 3)?;
        let line = draft.add_entity(
            "WALLS",
            EntityKind::Line {
                start: [0.0, 0.0],
                end: [4.0, 0.0],
            },
        )?;
        assert_eq!(draft.entities().len(), 1);
        draft.remove_entity(line)?;
        assert!(draft.entities().is_empty());

        draft.undo()?;
        assert_eq!(draft.entities().len(), 1);
        draft.undo()?;
        assert!(draft.entities().is_empty());
        draft.undo()?;
        assert_eq!(draft.layers().len(), 1);

        draft.redo()?;
        assert_eq!(draft.layers().len(), 2);
        draft.redo()?;
        assert_eq!(draft.entities().len(), 1);
        // The third undo emptied the drawing, so the third redo brings that state back.
        draft.redo()?;
        assert!(draft.entities().is_empty());
        assert_eq!(draft.layers().len(), 2);
        assert!(matches!(draft.redo(), Err(DraftError::NothingToRedo)));
        Ok(())
    }

    #[test]
    fn bounds_and_lengths_are_analytic() -> TestResult {
        let mut draft = drawing();
        // A 10 x 5 closed rectangle has perimeter 30 and bounds 0,0..10,5.
        draft.add_entity(
            DEFAULT_LAYER,
            EntityKind::Polyline {
                points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]],
                closed: true,
            },
        )?;
        // A 90 degree arc of radius 2 at (0,0) from 0 to 90 adds pi/2 * 2 = 3.14159 to the length
        // and reaches the top of the circle at (0,2).
        draft.add_entity(
            DEFAULT_LAYER,
            EntityKind::Arc {
                center: [0.0, 0.0],
                radius: 2.0,
                start_degrees: 0.0,
                end_degrees: 90.0,
            },
        )?;
        let bounds = draft.bounds().ok_or("bounds")?;
        assert!((bounds[0] - 0.0).abs() < 1e-12, "min x {bounds:?}");
        assert!((bounds[1] - 0.0).abs() < 1e-12, "min y {bounds:?}");
        assert!((bounds[2] - 10.0).abs() < 1e-12, "max x {bounds:?}");
        assert!((bounds[3] - 5.0).abs() < 1e-12, "max y {bounds:?}");
        let expected = 30.0 + std::f64::consts::FRAC_PI_2 * 2.0;
        assert!(
            (draft.total_length() - expected).abs() < 1e-9,
            "length {}",
            draft.total_length()
        );
        // A circle of radius 2 contributes 4 * pi.
        draft.add_entity(
            DEFAULT_LAYER,
            EntityKind::Circle {
                center: [5.0, 2.5],
                radius: 2.0,
            },
        )?;
        assert!(
            (draft.total_length() - (expected + 4.0 * std::f64::consts::PI)).abs() < 1e-9,
            "length {}",
            draft.total_length()
        );
        Ok(())
    }

    #[test]
    fn a_drawing_round_trips_through_save_and_load() -> TestResult {
        let dir = std::env::temp_dir().join(format!("cad-drafting-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("plan.zdraft");
        let mut draft = Draft::new("plan", DocumentId::new(2), Unit::Inch);
        draft.add_layer("DIM", 4)?;
        draft.add_entity(
            "DIM",
            EntityKind::Circle {
                center: [1.0, 2.0],
                radius: 0.5,
            },
        )?;
        draft.save(&path)?;
        let loaded = Draft::load(&path)?;
        assert_eq!(loaded, draft);
        assert_eq!(loaded.header.units, Unit::Inch);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn unknown_fields_and_newer_schemas_are_refused() -> TestResult {
        let draft = drawing();
        let json = draft.to_json()?;
        let mut value: serde_json::Value = serde_json::from_str(&json)?;
        value["schema"] = serde_json::json!(99);
        let bytes = serde_json::to_vec(&value)?;
        assert!(matches!(
            Draft::from_json(&bytes),
            Err(DraftError::UnsupportedSchema { found: 99, .. })
        ));

        let mut value: serde_json::Value = serde_json::from_str(&json)?;
        value["secret"] = serde_json::json!(true);
        let bytes = serde_json::to_vec(&value)?;
        assert!(Draft::from_json(&bytes).is_err());
        Ok(())
    }

    #[test]
    fn a_load_refuses_an_entity_on_a_missing_layer() -> TestResult {
        let mut draft = drawing();
        draft.add_entity(DEFAULT_LAYER, EntityKind::Point { at: [0.0, 0.0] })?;
        let json = draft.to_json()?;
        let mut value: serde_json::Value = serde_json::from_str(&json)?;
        value["entities"][0]["layer"] = serde_json::json!("GHOST");
        let bytes = serde_json::to_vec(&value)?;
        assert!(matches!(
            Draft::from_json(&bytes),
            Err(DraftError::UnknownLayer(name)) if name == "GHOST"
        ));
        Ok(())
    }

    #[test]
    fn dxf_output_has_the_r12_structure_and_analytic_coordinates() -> TestResult {
        let mut draft = Draft::new("plate", DocumentId::new(1), Unit::Millimeter);
        draft.add_layer("OUTLINE", 1)?;
        draft.add_entity(
            "OUTLINE",
            EntityKind::Line {
                start: [0.0, 0.0],
                end: [10.5, -2.0],
            },
        )?;
        draft.add_entity(
            "OUTLINE",
            EntityKind::Circle {
                center: [5.0, 5.0],
                radius: 2.5,
            },
        )?;
        draft.add_entity(
            "OUTLINE",
            EntityKind::Arc {
                center: [0.0, 0.0],
                radius: 4.0,
                start_degrees: 0.0,
                end_degrees: 90.0,
            },
        )?;
        let dxf = draft.to_dxf();

        assert!(
            dxf.starts_with("0\nSECTION\n"),
            "{}",
            &dxf[..40.min(dxf.len())]
        );
        assert!(dxf.contains("$ACADVER\n1\nAC1009\n"), "not R12");
        assert!(dxf.contains("$INSUNITS\n70\n4\n"), "units missing");
        assert!(dxf.contains("TABLE\n2\nLAYER\n70\n2\n"), "layer table");
        assert!(
            dxf.contains("LAYER\n2\nOUTLINE\n70\n0\n62\n1\n"),
            "layer entry"
        );
        assert!(dxf.contains("0\nLINE\n8\nOUTLINE\n10\n0\n20\n0\n30\n0\n11\n10.5\n21\n-2\n"));
        assert!(dxf.contains("0\nCIRCLE\n8\nOUTLINE\n10\n5\n20\n5\n30\n0\n40\n2.5\n"));
        assert!(dxf.contains("0\nARC\n8\nOUTLINE\n10\n0\n20\n0\n30\n0\n40\n4\n50\n0\n51\n90\n"));
        assert!(dxf.ends_with("0\nENDSEC\n0\nEOF\n"), "no EOF");
        assert_eq!(dxf.matches("\n0\nLINE\n").count(), 1);
        Ok(())
    }

    #[test]
    fn a_hidden_layer_is_written_as_an_off_layer_and_a_polyline_as_segments() -> TestResult {
        let mut draft = drawing();
        draft.add_layer("HIDDEN", 3)?;
        draft.set_layer_visible("HIDDEN", false)?;
        draft.add_entity(
            "HIDDEN",
            EntityKind::Polyline {
                points: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                closed: false,
            },
        )?;
        let dxf = draft.to_dxf();
        assert!(
            dxf.contains("LAYER\n2\nHIDDEN\n70\n0\n62\n-3\n"),
            "a hidden layer must carry a negative colour"
        );
        // Three points are two segments in R12, and both are on the hidden layer.
        assert_eq!(dxf.matches("\n0\nLINE\n").count(), 2);
        assert_eq!(dxf.matches("\n8\nHIDDEN\n").count(), 2);
        assert_eq!(dxf.matches("\n8\nHIDDEN\n").count(), 2);
        Ok(())
    }

    #[test]
    fn a_closed_polyline_writes_its_closing_segment() -> TestResult {
        let mut draft = drawing();
        draft.add_entity(
            DEFAULT_LAYER,
            EntityKind::Polyline {
                points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]],
                closed: true,
            },
        )?;
        let dxf = draft.to_dxf();
        assert_eq!(
            dxf.matches("\n0\nLINE\n").count(),
            4,
            "a closed 4-point loop is 4 segments"
        );
        // The closing segment runs from the last point back to the first.
        assert!(dxf.contains("10\n0\n20\n5\n30\n0\n11\n0\n21\n0\n"));
        Ok(())
    }

    #[test]
    fn every_entity_kind_labels_and_validates_consistently() -> TestResult {
        let mut draft = drawing();
        let kinds = [
            EntityKind::Point { at: [0.0, 0.0] },
            EntityKind::Line {
                start: [0.0, 0.0],
                end: [1.0, 1.0],
            },
            EntityKind::Circle {
                center: [0.0, 0.0],
                radius: 1.0,
            },
            EntityKind::Arc {
                center: [0.0, 0.0],
                radius: 1.0,
                start_degrees: 0.0,
                end_degrees: 180.0,
            },
            EntityKind::Polyline {
                points: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0]],
                closed: true,
            },
            EntityKind::Rectangle {
                origin: [0.0, 0.0],
                width: 10.0,
                height: 5.0,
            },
            EntityKind::Ellipse {
                center: [0.0, 0.0],
                radius_x: 6.0,
                radius_y: 3.0,
            },
            EntityKind::Spline {
                points: vec![[0.0, 0.0], [2.0, 3.0], [5.0, 2.0], [7.0, 0.0]],
                closed: false,
            },
        ];
        for kind in kinds {
            let label = kind.label();
            draft.add_entity(DEFAULT_LAYER, kind)?;
            assert!(!label.is_empty());
        }
        assert_eq!(draft.entities().len(), 8);
        draft.validate()?;
        Ok(())
    }

    #[test]
    fn advanced_drafting_entities_validate_and_behave_analytically() -> TestResult {
        let mut draft = drawing();

        // 1. Rectangle
        let rect_id = draft.add_rectangle(DEFAULT_LAYER, [2.0, 3.0], 10.0, 4.0)?;
        assert_eq!(rect_id.get(), 1);
        let rect_bounds = draft.bounds().ok_or("rect bounds")?;
        assert_eq!(rect_bounds, [2.0, 3.0, 12.0, 7.0]);
        assert_eq!(draft.total_length(), 28.0); // 2 * (10 + 4)

        // Invalid rectangles
        assert!(
            draft
                .add_rectangle(DEFAULT_LAYER, [0.0, 0.0], 0.0, 5.0)
                .is_err()
        );
        assert!(
            draft
                .add_rectangle(DEFAULT_LAYER, [0.0, 0.0], 5.0, f64::NAN)
                .is_err()
        );

        // 2. Ellipse
        let mut draft_ell = drawing();
        let ell_id = draft_ell.add_ellipse(DEFAULT_LAYER, [0.0, 0.0], 5.0, 3.0)?;
        assert_eq!(ell_id.get(), 1);
        let ell_bounds = draft_ell.bounds().ok_or("ell bounds")?;
        assert_eq!(ell_bounds, [-5.0, -3.0, 5.0, 3.0]);
        // Ramanujan ellipse perimeter for a=5, b=3 is ~25.52699
        let ell_len = draft_ell.total_length();
        assert!((ell_len - 25.52699).abs() < 1e-3, "ell_len = {ell_len}");

        // Circle special case of ellipse: a=4, b=4 => perimeter exactly 8*pi
        let mut draft_circ_ell = drawing();
        draft_circ_ell.add_ellipse(DEFAULT_LAYER, [0.0, 0.0], 4.0, 4.0)?;
        assert!((draft_circ_ell.total_length() - 8.0 * std::f64::consts::PI).abs() < 1e-9);

        // Invalid ellipse
        assert!(
            draft
                .add_ellipse(DEFAULT_LAYER, [0.0, 0.0], 0.0, 2.0)
                .is_err()
        );
        assert!(
            draft
                .add_ellipse(DEFAULT_LAYER, [0.0, 0.0], -1.0, 2.0)
                .is_err()
        );

        // 3. Spline
        let mut draft_sp = drawing();
        let pts = vec![[0.0, 0.0], [5.0, 10.0], [10.0, 0.0]];
        let sp_id = draft_sp.add_spline(DEFAULT_LAYER, pts.clone(), false)?;
        assert_eq!(sp_id.get(), 1);
        let sp_bounds = draft_sp.bounds().ok_or("spline bounds")?;
        assert!(sp_bounds[0] <= 0.0 && sp_bounds[2] >= 10.0);
        assert!(sp_bounds[1] <= 0.0 && sp_bounds[3] >= 10.0);
        assert!(draft_sp.total_length() > 20.0); // curved arc length > straight line segments

        // Spline validation
        assert!(
            draft
                .add_spline(DEFAULT_LAYER, vec![[0.0, 0.0]], false)
                .is_err()
        );
        assert!(
            draft
                .add_spline(DEFAULT_LAYER, vec![[0.0, 0.0], [0.0, 0.0]], false)
                .is_err()
        );

        // 4. DXF export & Sheet plot
        let mut multi = drawing();
        multi.add_rectangle(DEFAULT_LAYER, [0.0, 0.0], 10.0, 5.0)?;
        multi.add_ellipse(DEFAULT_LAYER, [20.0, 20.0], 4.0, 2.0)?;
        multi.add_spline(
            DEFAULT_LAYER,
            vec![[0.0, 0.0], [5.0, 5.0], [10.0, 0.0]],
            true,
        )?;

        let dxf = multi.to_dxf();
        assert!(dxf.contains("0\nSECTION\n2\nENTITIES\n"));
        // 4 lines from rect + 64 lines from ellipse + 48 lines from closed 3-segment spline = 116 LINE entities
        assert_eq!(dxf.matches("\n0\nLINE\n").count(), 4 + 64 + 48);

        // Sheet plotting verification
        let sheet = Sheet::new("test");
        let plot = sheet.plot(&multi)?;
        assert_eq!(plotted_entity_count(&multi), 3);
        // plot.lines[0] is the page border frame. plot.lines[1..=3] are the 3 entities.
        assert!(plot.lines[1].closed); // rectangle is closed
        assert!(plot.lines[2].closed); // ellipse is closed
        assert!(plot.lines[3].closed); // spline is closed

        Ok(())
    }
}

/// Why a project's plan could not be drawn.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("project: {0}")]
    Project(#[from] cad_document::ProjectError),
    #[error("drawing: {0}")]
    Draft(#[from] DraftError),
}

/// The plan outline of a solid project, in millimetres, as a closed loop.
///
/// This is the drawing a part's model implies without any drafting work by the user: the profile
/// the body was extruded from, which is exactly what the part occupies seen from above. It lives
/// here rather than in an application so the CLI and the studio cannot disagree about it.
///
/// The sketch profile is stored in document units, so the outline is converted to millimetres and
/// the drawing built from it is millimetre-native. A drawing that silently mixed inches and
/// millimetres would be worse than no drawing.
pub fn plan_outline(
    project: &cad_document::Project,
) -> Result<Vec<[f64; 2]>, cad_document::ProjectError> {
    let sketch = project
        .features()
        .last()
        .and_then(|feature| feature.sketch_id)
        .and_then(|id| project.sketch(id))
        .or_else(|| project.sketches().first())
        .ok_or_else(|| {
            cad_document::ProjectError::Invalid("the project has no sketch to outline".into())
        })?;
    project.sketch_profile_mm(sketch)
}

/// A plan-view drawing of a project: one closed outline on a layer named `OUTLINE`.
pub fn plan_draft(project: &cad_document::Project) -> Result<Draft, PlanError> {
    let outline = plan_outline(project)?;
    let mut draft = Draft::new(
        format!("{} plan", project.name),
        cad_contract::ids::DocumentId::new(1),
        cad_contract::units::Unit::Millimeter,
    );
    draft.add_layer("OUTLINE", 1)?;
    draft.add_entity(
        "OUTLINE",
        EntityKind::Polyline {
            points: outline,
            closed: true,
        },
    )?;
    // A plan arrives whole. Its construction is not a history the editor should be able to undo
    // through: the first undo in the panel must undo the user's first edit, not the generator.
    draft.clear_history();
    Ok(draft)
}

/// An orthographic multi-view engineering drawing of a 3D solid project:
/// - Top View (Plan) with section cutting line A-A
/// - Front View (Elevation) with dimensions and centerline
/// - Right Side View (Profile) with dimensions and centerline
/// - Section View A-A with ANSI31 45° crosshatch lines
///
/// Organized onto standard engineering layers:
/// `OUTLINE` (visible geometry), `HIDDEN` (internal features), `CENTER` (centerlines),
/// `SECTION` (cutting plane), `HATCH` (ANSI31 cross-hatching), `DIMENSIONS` (measurements),
/// and `TEXT` (view annotations).
pub fn multiview_draft(project: &cad_document::Project) -> Result<Draft, PlanError> {
    let outline = plan_outline(project)?;
    if outline.is_empty() {
        return Err(PlanError::Project(cad_document::ProjectError::Invalid(
            "empty plan outline".into(),
        )));
    }

    // Determine bounding box of top view
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &outline {
        if p[0] < min_x {
            min_x = p[0];
        }
        if p[1] < min_y {
            min_y = p[1];
        }
        if p[0] > max_x {
            max_x = p[0];
        }
        if p[1] > max_y {
            max_y = p[1];
        }
    }
    let w = (max_x - min_x).max(1.0);
    let h = (max_y - min_y).max(1.0);

    // Determine depth from project features or default
    let depth = project
        .features()
        .first()
        .and_then(|f| match &f.kind {
            cad_document::FeatureKind::Extrude { depth_param, .. } => {
                project.parameter(depth_param).ok()
            }
            _ => None,
        })
        .unwrap_or(20.0);

    let spacing = (w.max(h) * 0.35).max(30.0);

    let mut draft = Draft::new(
        format!("{} Multi-View", project.name),
        cad_contract::ids::DocumentId::new(1),
        cad_contract::units::Unit::Millimeter,
    );

    // Standard engineering layers
    draft.add_layer("OUTLINE", 7)?;
    draft.add_layer("HIDDEN", 8)?;
    draft.add_layer("CENTER", 1)?;
    draft.add_layer("SECTION", 4)?;
    draft.add_layer("HATCH", 2)?;
    draft.add_layer("DIMENSIONS", 3)?;
    draft.add_layer("TEXT", 7)?;

    // 1. TOP VIEW (Plan) at [0, 0]
    draft.add_entity(
        "OUTLINE",
        EntityKind::Polyline {
            points: outline,
            closed: true,
        },
    )?;

    // Top view centerline
    let mid_y = (min_y + max_y) * 0.5;
    draft.add_entity(
        "CENTER",
        EntityKind::Line {
            start: [min_x - 5.0, mid_y],
            end: [max_x + 5.0, mid_y],
        },
    )?;

    // Section cutting plane line A-A
    draft.add_entity(
        "SECTION",
        EntityKind::Line {
            start: [min_x - 10.0, mid_y],
            end: [max_x + 10.0, mid_y],
        },
    )?;
    draft.add_entity(
        "TEXT",
        EntityKind::Text {
            at: [min_x - 14.0, mid_y - 2.0],
            height: 4.0,
            value: "A".into(),
        },
    )?;
    draft.add_entity(
        "TEXT",
        EntityKind::Text {
            at: [max_x + 11.0, mid_y - 2.0],
            height: 4.0,
            value: "A".into(),
        },
    )?;
    draft.add_entity(
        "TEXT",
        EntityKind::Text {
            at: [min_x, min_y - 8.0],
            height: 3.5,
            value: "TOP VIEW (PLAN)".into(),
        },
    )?;

    // 2. FRONT VIEW (Elevation) placed below top view
    let y_front = min_y - spacing - depth;
    draft.add_rectangle("OUTLINE", [min_x, y_front], w, depth)?;
    let mid_x = (min_x + max_x) * 0.5;
    draft.add_entity(
        "CENTER",
        EntityKind::Line {
            start: [mid_x, y_front - 5.0],
            end: [mid_x, y_front + depth + 5.0],
        },
    )?;
    draft.add_entity(
        "DIMENSIONS",
        EntityKind::Dimension {
            start: [min_x, y_front],
            end: [max_x, y_front],
            offset: -8.0,
            text: None,
        },
    )?;
    draft.add_entity(
        "DIMENSIONS",
        EntityKind::Dimension {
            start: [min_x, y_front],
            end: [min_x, y_front + depth],
            offset: 8.0,
            text: None,
        },
    )?;
    draft.add_entity(
        "TEXT",
        EntityKind::Text {
            at: [min_x, y_front - 15.0],
            height: 3.5,
            value: "FRONT VIEW".into(),
        },
    )?;

    // 3. RIGHT SIDE VIEW (Profile) placed to right of front view
    let x_right = max_x + spacing;
    draft.add_rectangle("OUTLINE", [x_right, y_front], h, depth)?;
    let mid_rx = x_right + h * 0.5;
    draft.add_entity(
        "CENTER",
        EntityKind::Line {
            start: [mid_rx, y_front - 5.0],
            end: [mid_rx, y_front + depth + 5.0],
        },
    )?;
    draft.add_entity(
        "DIMENSIONS",
        EntityKind::Dimension {
            start: [x_right, y_front],
            end: [x_right + h, y_front],
            offset: -8.0,
            text: None,
        },
    )?;
    draft.add_entity(
        "TEXT",
        EntityKind::Text {
            at: [x_right, y_front - 15.0],
            height: 3.5,
            value: "RIGHT SIDE VIEW".into(),
        },
    )?;

    // 4. SECTION VIEW A-A placed to right of top view
    let sec_pts = vec![
        [x_right, min_y],
        [x_right + w, min_y],
        [x_right + w, min_y + depth],
        [x_right, min_y + depth],
    ];
    draft.add_entity(
        "OUTLINE",
        EntityKind::Polyline {
            points: sec_pts.clone(),
            closed: true,
        },
    )?;
    draft.add_hatch("HATCH", &sec_pts, "ANSI31", 45.0, 3.0)?;
    draft.add_entity(
        "TEXT",
        EntityKind::Text {
            at: [x_right, min_y - 8.0],
            height: 3.5,
            value: "SECTION A-A (CROSS SECTION)".into(),
        },
    )?;

    draft.clear_history();
    Ok(draft)
}
