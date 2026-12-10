//! Write the analytic STEP fixture the independent OCCT check reads.
//!
//! ```bash
//! cargo run -p cad-kernel-truck --example step_fixtures -- target/step-fixtures
//! target/occt-venv/bin/python scripts/check-step-occt.py target/step-fixtures/box.stp \
//!     --expect-faces 6 --expect-volume 1000
//! ```
//!
//! The box is a shape whose analytic volume and face count are known, so the checker compares an
//! independent reader's answer against closed-form values rather than against our own writer.

use cad_contract::kernel::Kernel;
use cad_kernel_truck::TruckKernel;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "target/step-fixtures".into()),
    );
    std::fs::create_dir_all(&out)?;

    let mut kernel = TruckKernel::new();
    let cube = kernel.extrude(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], 10.0)?;
    std::fs::write(out.join("box.stp"), kernel.export_step(cube, "Box")?)?;

    println!("wrote {}", out.join("box.stp").display());
    Ok(())
}
