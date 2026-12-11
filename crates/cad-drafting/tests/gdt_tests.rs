//! Feature control frames: the document, the sheet and the DXF exchange.
//!
//! These tests are the acceptance evidence for the documentation-semantics module. They use a real
//! drawing through the real writer and the real reader — no mocks — so a regression in either half
//! fails here.

use cad_contract::ids::DocumentId;
use cad_contract::units::Unit;
use cad_drafting::{
    DEFAULT_TOLERANCE_HEIGHT, Draft, EntityKind, GeometricCharacteristic, PaperSize, Sheet,
    from_dxf,
};

fn frame(anchored_to: Option<u64>) -> EntityKind {
    EntityKind::ToleranceFrame {
        characteristic: GeometricCharacteristic::Flatness,
        tolerance_mm: 0.05,
        datums: vec!["A".into(), "B".into()],
        at: [20.0, 40.0],
        height: 3.5,
        anchored_to: anchored_to.and_then(|id| cad_contract::ids::EntityId::new(id).ok()),
    }
}

fn drawing_with_frame() -> Result<Draft, Box<dyn std::error::Error>> {
    let mut draft = Draft::new("Bracket", DocumentId::new(7), Unit::Millimeter);
    draft.add_entity(
        "0",
        EntityKind::Rectangle {
            origin: [0.0, 0.0],
            width: 40.0,
            height: 30.0,
        },
    )?;
    draft.add_entity("0", frame(None))?;
    Ok(draft)
}

#[test]
fn content_is_canonical_and_reparsed_exactly() -> Result<(), Box<dyn std::error::Error>> {
    let text = EntityKind::tolerance_content(
        GeometricCharacteristic::ProfileOfASurface,
        0.1,
        &["A".to_string(), "B".to_string(), "C".to_string()],
    );
    assert_eq!(text, "PROFILE_OF_A_SURFACE 0.1 A B C");
    let Some((characteristic, tolerance, datums)) = EntityKind::parse_tolerance_content(&text)
    else {
        return Err("canonical content did not parse".into());
    };
    assert_eq!(characteristic, GeometricCharacteristic::ProfileOfASurface);
    assert!((tolerance - 0.1).abs() < 1e-12);
    assert_eq!(datums, vec!["A", "B", "C"]);

    // A gdt.shx escape string is not decoded into a guessed characteristic.
    assert!(EntityKind::parse_tolerance_content(r"{\Fgdt;c}%%v0.05").is_none());
    assert!(EntityKind::parse_tolerance_content("FLATNESS 0 A").is_none());
    Ok(())
}

#[test]
fn a_flatness_callout_is_written_as_a_dxf_tolerance_entity()
-> Result<(), Box<dyn std::error::Error>> {
    let draft = drawing_with_frame()?;
    let dxf = draft.to_dxf();

    // The entity type is TOLERANCE, not a pile of loose lines, and its content is the frame.
    let lines: Vec<&str> = dxf.lines().collect();
    let Some(tolerance_at) = lines
        .chunks(2)
        .position(|pair| pair.len() == 2 && pair[0].trim() == "0" && pair[1] == "TOLERANCE")
    else {
        return Err("no TOLERANCE record was written".into());
    };
    let mut groups = std::collections::HashMap::new();
    let mut cursor = tolerance_at * 2 + 2;
    while cursor + 1 < lines.len() {
        let code = lines[cursor].trim();
        if code == "0" {
            break;
        }
        groups.insert(code.to_string(), lines[cursor + 1]);
        cursor += 2;
    }
    assert_eq!(groups.get("1"), Some(&"FLATNESS 0.05 A B"));
    assert_eq!(groups.get("10"), Some(&"20"));
    assert_eq!(groups.get("20"), Some(&"40"));
    assert_eq!(groups.get("8"), Some(&"0"));
    Ok(())
}

#[test]
fn the_callout_survives_a_dxf_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let draft = drawing_with_frame()?;
    let dxf = draft.to_dxf();
    let imported = from_dxf("Bracket", DocumentId::new(7), &dxf)?;

    assert!(
        imported.report.skipped.is_empty(),
        "{:?}",
        imported.report.skipped
    );
    let Some(frame) = imported
        .draft
        .entities()
        .iter()
        .find(|entity| matches!(entity.kind, EntityKind::ToleranceFrame { .. }))
    else {
        return Err("the frame was not read back".into());
    };
    assert_eq!(
        frame.kind,
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.05,
            datums: vec!["A".into(), "B".into()],
            at: [20.0, 40.0],
            // A DXF TOLERANCE record has no height group, so the stated default is restored.
            height: DEFAULT_TOLERANCE_HEIGHT,
            anchored_to: None,
        }
    );
    Ok(())
}

#[test]
fn a_glyph_only_callout_is_reported_rather_than_guessed() -> Result<(), Box<dyn std::error::Error>>
{
    // Shape of a file written by a program that uses the gdt.shx escape convention. This reader
    // cannot decode the escape, so the record is counted as skipped instead of becoming a frame
    // with an invented characteristic.
    let dxf = "\
0\nSECTION\n2\nENTITIES\n\
0\nLINE\n8\n0\n10\n0\n20\n0\n30\n0\n11\n10\n21\n0\n31\n0\n\
0\nTOLERANCE\n8\n0\n10\n5\n20\n5\n30\n0\n1\n{\\Fgdt;c}%%v0.05\n\
0\nENDSEC\n0\nEOF\n";
    let imported = from_dxf("Glyph", DocumentId::new(8), dxf)?;
    assert_eq!(imported.report.entities, 1);
    assert_eq!(imported.report.skipped, vec![("TOLERANCE".to_string(), 1)]);
    Ok(())
}

#[test]
fn removing_the_controlled_entity_removes_the_callout() -> Result<(), Box<dyn std::error::Error>> {
    let mut draft = Draft::new("Bracket", DocumentId::new(9), Unit::Millimeter);
    let plate = draft.add_entity(
        "0",
        EntityKind::Rectangle {
            origin: [0.0, 0.0],
            width: 40.0,
            height: 30.0,
        },
    )?;
    let callout = draft.add_entity("0", frame(Some(plate.get())))?;
    assert!(draft.entity(callout).is_some());
    assert!(draft.dangling_tolerance_frames().is_empty());

    draft.remove_entity(plate)?;
    assert!(
        draft.entity(callout).is_none(),
        "the frame went with the feature it controls"
    );
    assert_eq!(draft.entities().len(), 0);

    // One undo brings both back: the removal was a single user edit, not two.
    draft.undo()?;
    assert!(draft.entity(plate).is_some());
    assert!(draft.entity(callout).is_some());
    Ok(())
}

#[test]
fn malformed_frames_are_refused() -> Result<(), Box<dyn std::error::Error>> {
    let mut draft = Draft::new("Bracket", DocumentId::new(10), Unit::Millimeter);
    let mut bad = vec![
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.0,
            datums: vec![],
            at: [0.0, 0.0],
            height: 3.5,
            anchored_to: None,
        },
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.05,
            datums: vec!["A B".into()],
            at: [0.0, 0.0],
            height: 3.5,
            anchored_to: None,
        },
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.05,
            datums: vec!["A".into(), "a".into()],
            at: [0.0, 0.0],
            height: 3.5,
            anchored_to: None,
        },
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.05,
            datums: vec!["A".into(), "B".into(), "C".into(), "D".into()],
            at: [0.0, 0.0],
            height: 3.5,
            anchored_to: None,
        },
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.05,
            datums: vec![],
            at: [0.0, 0.0],
            height: 0.0,
            anchored_to: None,
        },
    ];
    for kind in bad.drain(..) {
        assert!(
            draft.add_entity("0", kind.clone()).is_err(),
            "{kind:?} should have been refused"
        );
    }
    assert!(draft.entities().is_empty());
    Ok(())
}

#[test]
fn the_sheet_plots_the_frame_with_its_content() -> Result<(), Box<dyn std::error::Error>> {
    let draft = drawing_with_frame()?;
    let mut sheet = Sheet::new("Bracket");
    sheet.paper = PaperSize::A4;
    let plot = sheet.plot(&draft)?;
    let content = EntityKind::tolerance_content(
        GeometricCharacteristic::Flatness,
        0.05,
        &["A".to_string(), "B".to_string()],
    );
    assert!(
        plot.texts.iter().any(|text| text.value == content),
        "the frame's content is plotted: {:?}",
        plot.texts
            .iter()
            .map(|text| &text.value)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn the_frame_survives_document_json() -> Result<(), Box<dyn std::error::Error>> {
    let draft = drawing_with_frame()?;
    let json = serde_json::to_string(&draft)?;
    let restored: Draft = serde_json::from_str(&json)?;
    assert_eq!(restored.entities().len(), draft.entities().len());
    let Some(frame) = restored
        .entities()
        .iter()
        .find(|entity| matches!(entity.kind, EntityKind::ToleranceFrame { .. }))
    else {
        return Err("the frame did not survive persistence".into());
    };
    assert_eq!(
        frame.kind,
        frame_kind(&draft)?,
        "persistence is lossless for the frame's semantic fields"
    );
    Ok(())
}

fn frame_kind(draft: &Draft) -> Result<EntityKind, Box<dyn std::error::Error>> {
    match draft
        .entities()
        .iter()
        .find(|entity| matches!(entity.kind, EntityKind::ToleranceFrame { .. }))
    {
        Some(entity) => Ok(entity.kind.clone()),
        None => Err("the fixture has no frame".into()),
    }
}
