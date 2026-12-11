//! Write the STEP fixtures the independent OCCT check measures.
//!
//! ```bash
//! cargo run -p cad-kernel-truck --example feature_fixtures -- target/feature-fixtures
//! target/occt-venv/bin/python scripts/check-solid-features.py target/feature-fixtures
//! ```
//!
//! Each fixture is a 20 mm cube with one feature applied. Their volumes and surface areas are
//! computable by hand (and recomputed in Python by the checker), so the check compares a foreign
//! kernel's measurement against arithmetic rather than against this crate's own report.

use cad_contract::kernel::Kernel;
use cad_kernel_truck::TruckKernel;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "target/feature-fixtures".into()),
    );
    std::fs::create_dir_all(&out)?;

    let mut kernel = TruckKernel::new();
    let cube = kernel.extrude(&[[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]], 20.0)?;

    let filleted = kernel.fillet_vertical_edges(cube, 2.0)?;
    std::fs::write(
        out.join("filleted_box.stp"),
        kernel.export_step(filleted, "FilletedBox")?,
    )?;

    let chamfered = kernel.chamfer_vertical_edges(cube, 2.0)?;
    std::fs::write(
        out.join("chamfered_box.stp"),
        kernel.export_step(chamfered, "ChamferedBox")?,
    )?;

    let shelled = kernel.shell(cube, 1.0)?;
    std::fs::write(
        out.join("shelled_box.stp"),
        kernel.export_step(shelled, "ShelledBox")?,
    )?;

    for name in ["filleted_box.stp", "chamfered_box.stp", "shelled_box.stp"] {
        println!("wrote {}", out.join(name).display());
    }
    Ok(())
}
