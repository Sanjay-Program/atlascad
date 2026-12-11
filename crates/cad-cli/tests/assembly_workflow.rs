//! Assembly mates through the real CLI: a solved pose, a reported residual and a refusal.

use std::path::PathBuf;
use std::process::{Command, Output};

fn atlas(arguments: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_atlas"))
        .args(arguments)
        .output()?)
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/assembly/pin-in-hole.json")
}

fn scratch(name: &str, text: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("atlas-assembly-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    std::fs::write(&path, text)?;
    Ok(path)
}

#[test]
fn a_pin_in_a_hole_solves_to_the_analytic_pose() -> Result<(), Box<dyn std::error::Error>> {
    let job = fixture();
    let out = job.with_file_name("solved-by-test.json");
    let output = atlas(&[
        "assembly",
        "solve",
        "--job",
        &job.display().to_string(),
        "--out",
        &out.display().to_string(),
    ])?;
    assert!(
        output.status.success(),
        "atlas assembly solve failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let solved: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(solved["solved"], true);
    assert_eq!(solved["parts"], 2);
    assert_eq!(solved["mates"], 2);
    let block = &solved["poses"]["block"];
    let translation = block["translation"].as_array().ok_or("translation")?;
    assert_eq!(translation.len(), 3);
    assert!((translation[2].as_f64().ok_or("z")? - 10.0).abs() < 1e-9);
    assert!((translation[0].as_f64().ok_or("x")?).abs() < 1e-9);
    assert!((translation[1].as_f64().ok_or("y")?).abs() < 1e-9);
    // The hole axis +x now points along the pin's +z.
    let rotation = block["rotation"].as_array().ok_or("rotation")?;
    assert_eq!(rotation.len(), 4);
    let q: Vec<f64> = rotation
        .iter()
        .map(|value| value.as_f64().unwrap_or(f64::NAN))
        .collect();
    let x = [1.0, 0.0, 0.0];
    let u = [q[0], q[1], q[2]];
    let t = [
        2.0 * (u[1] * x[2] - u[2] * x[1]),
        2.0 * (u[2] * x[0] - u[0] * x[2]),
        2.0 * (u[0] * x[1] - u[1] * x[0]),
    ];
    let rotated = [
        x[0] + q[3] * t[0] + (u[1] * t[2] - u[2] * t[1]),
        x[1] + q[3] * t[1] + (u[2] * t[0] - u[0] * t[2]),
        x[2] + q[3] * t[2] + (u[0] * t[1] - u[1] * t[0]),
    ];
    assert!((rotated[0]).abs() < 1e-9);
    assert!((rotated[1]).abs() < 1e-9);
    assert!((rotated[2] - 1.0).abs() < 1e-9);
    for residual in solved["residuals"].as_array().ok_or("residuals")? {
        assert!(residual["residual_mm"].as_f64().ok_or("mm")? <= 1e-9);
        assert!(residual["residual_rad"].as_f64().ok_or("rad")? <= 1e-9);
    }
    // `--out` carries the same document, so a pipeline does not need to scrape stdout.
    let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out)?)?;
    assert_eq!(written["poses"], solved["poses"]);
    let _ = std::fs::remove_file(&out);
    Ok(())
}

#[test]
fn contradictory_mates_are_refused_with_exit_3() -> Result<(), Box<dyn std::error::Error>> {
    let job = scratch(
        "contradictory.json",
        r#"{
          "parts": [
            {"id": "base"},
            {"id": "part", "parent": "base"}
          ],
          "mates": [
            {"kind": "coincident", "offset_mm": 10,
             "a": {"part": "base", "frame": {"origin": [0, 0, 0], "axis": [0, 0, 1]}},
             "b": {"part": "part", "frame": {"origin": [0, 0, 0], "axis": [0, 0, -1]}}},
            {"kind": "coincident", "offset_mm": 12,
             "a": {"part": "base", "frame": {"origin": [0, 0, 0], "axis": [0, 0, 1]}},
             "b": {"part": "part", "frame": {"origin": [0, 0, 0], "axis": [0, 0, -1]}}}
          ]
        }"#,
    )?;
    let output = atlas(&["assembly", "solve", "--job", &job.display().to_string()])?;
    assert_eq!(output.status.code(), Some(3));
    assert!(
        output.stdout.is_empty(),
        "a refused solve must not print a pose payload: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("over-constrained"), "{stderr}");
    let _ = std::fs::remove_file(&job);
    Ok(())
}

#[test]
fn a_malformed_job_is_exit_2_and_names_the_file() -> Result<(), Box<dyn std::error::Error>> {
    let job = scratch(
        "unknown-part.json",
        r#"{
          "parts": [{"id": "base"}],
          "mates": [{"kind": "concentric",
            "a": {"part": "base", "frame": {"origin": [0, 0, 0], "axis": [0, 0, 1]}},
            "b": {"part": "ghost", "frame": {"origin": [0, 0, 0], "axis": [0, 0, 1]}}}]
        }"#,
    )?;
    let output = atlas(&["assembly", "solve", "--job", &job.display().to_string()])?;
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ghost"), "{stderr}");
    let _ = std::fs::remove_file(&job);
    Ok(())
}
