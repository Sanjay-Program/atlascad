//! Write a DXF drawing that carries one semantic feature control frame.
//!
//! Used by `scripts/check-dxf-gdt.py` and CI: the file is produced by the product and then read by
//! ezdxf, a foreign DXF reader, so the exchange claim is checked outside the crate that writes it.
//!
//! Usage: `cargo run -p cad-drafting --example gdt_fixture -- [OUT_DIR]`

use cad_contract::ids::DocumentId;
use cad_contract::units::Unit;
use cad_drafting::{Draft, EntityKind, GeometricCharacteristic};
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/gdt-fixtures"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let mut draft = Draft::new("Bracket", DocumentId::new(1), Unit::Millimeter);
    let plate = draft.add_entity(
        "0",
        EntityKind::Rectangle {
            origin: [0.0, 0.0],
            width: 40.0,
            height: 30.0,
        },
    )?;
    draft.add_entity(
        "0",
        EntityKind::ToleranceFrame {
            characteristic: GeometricCharacteristic::Flatness,
            tolerance_mm: 0.05,
            datums: vec!["A".into(), "B".into()],
            at: [20.0, 40.0],
            height: 3.5,
            anchored_to: Some(plate),
        },
    )?;

    let path = out_dir.join("flatness.dxf");
    std::fs::write(&path, draft.to_dxf())?;
    println!("{}", path.display());
    Ok(())
}
