//! The engine commands end to end: the registry with its contracts, and a real submitted job.

use std::process::{Command, Output};

fn atlas(arguments: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_atlas"))
        .args(arguments)
        .output()?)
}

#[test]
fn engines_lists_the_registry_and_each_job_contract() -> Result<(), Box<dyn std::error::Error>> {
    let output = atlas(&["engines"])?;
    assert!(
        output.status.success(),
        "atlas engines failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let catalog: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(catalog["count"], 24);
    assert_eq!(catalog["runnable"], 19);
    let engines = catalog["engines"].as_array().ok_or("engines")?;
    let find = |id: &str| {
        engines
            .iter()
            .find(|engine| engine["id"] == id)
            .cloned()
            .ok_or_else(|| format!("{id} is missing from the catalog"))
    };
    let occt = find("occt")?;
    assert_eq!(occt["job_type"], "occt_step");
    assert_eq!(occt["parameters"][0]["name"], "step");
    assert_eq!(occt["parameters"][0]["required"], true);
    // An engine whose only entry point is an API call advertises no job type at all.
    let opensees = find("opensees")?;
    assert!(opensees["job_type"].is_null(), "{opensees}");
    assert_eq!(opensees["parameters"].as_array().map(Vec::len), Some(0));
    Ok(())
}

#[test]
fn a_job_the_adapter_cannot_run_exits_two() -> Result<(), Box<dyn std::error::Error>> {
    // No adapter: nothing is executed and the message names the engine.
    let output = atlas(&[
        "engines", "run", "--engine", "opensees", "--param", "model=x",
    ])?;
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("opensees"), "{message}");

    // An installed adapter still refuses input that is not its own data format.
    let output = atlas(&[
        "engines",
        "run",
        "--engine",
        "occt",
        "--param",
        "step=hello",
    ])?;
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("ISO-10303-21"), "{message}");

    // A parameter the contract does not name is a mistake worth reporting, not ignoring.
    let output = atlas(&["engines", "run", "--engine", "occt", "--param", "model=x"])?;
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("reads: step"), "{message}");
    Ok(())
}

#[test]
fn a_submitted_step_file_is_read_or_the_solver_rejection_exits_three()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = std::env::temp_dir().join(format!("atlas-engines-{}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    // OCCT's reader reports a failure status for a malformed entity, which is a solver rejection.
    let broken = directory.join("broken.step");
    std::fs::write(
        &broken,
        "ISO-10303-21;\nHEADER;\nDATA;\n#1 = ;\nENDSEC;\nEND-ISO-10303-21;\n",
    )?;
    let output = atlas(&[
        "engines",
        "run",
        "--engine",
        "occt",
        "--param",
        &format!("step=@{}", broken.display()),
    ])?;
    // Without pythonocc-core the engine is not installed and nothing starts (exit 2); with it the
    // reader runs and refuses the file (exit 3). Both are refusals, never a fabricated result.
    let code = output.status.code();
    assert!(code == Some(2) || code == Some(3), "exit {code:?}");
    if code == Some(3) {
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("rejected"), "{message}");
    }

    // The adapter's own fixture is a real job: it must come back with a measured volume and a
    // digest that does not depend on the run.
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../atlas-engine-manager/src/occt_holed_box.step");
    let output = atlas(&[
        "engines",
        "run",
        "--engine",
        "occt",
        "--param",
        &format!("step=@{}", fixture.display()),
    ])?;
    if output.status.code() == Some(2)
        && String::from_utf8_lossy(&output.stderr).contains("not installed")
    {
        std::fs::remove_dir_all(&directory)?;
        eprintln!("SKIP: pythonocc-core is not importable in this environment");
        return Ok(());
    }
    assert!(
        output.status.success(),
        "atlas engines run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(result["success"], true);
    assert_eq!(result["output"]["job_type"], "occt_step");
    assert_eq!(result["output"]["solids"], 1);
    let volume = result["output"]["volume_mm3"].as_f64().ok_or("volume")?;
    let expected = 40.0 * 30.0 * 20.0 - std::f64::consts::PI * 36.0 * 20.0;
    assert!(
        (volume - expected).abs() / expected < 1e-9,
        "{volume} mm3 against {expected} mm3"
    );
    assert!(
        result["provenance_hash"]
            .as_str()
            .ok_or("provenance_hash")?
            .starts_with("fnv1a64-")
    );

    std::fs::remove_dir_all(&directory)?;
    Ok(())
}
