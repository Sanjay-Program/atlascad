//! The command registry from the headless CLI: discovery is real, execution refuses.

use std::process::{Command, Output};

fn atlas(arguments: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_atlas"))
        .args(arguments)
        .output()?)
}

#[test]
fn commands_list_and_info_come_from_the_registry() -> Result<(), Box<dyn std::error::Error>> {
    let output = atlas(&["commands", "list"])?;
    assert!(
        output.status.success(),
        "atlas commands list failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let commands: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(commands.as_array().map(Vec::len), Some(192));

    let info = atlas(&["commands", "info", "sim.aerodynamics.solve"])?;
    assert!(info.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&info.stdout)?;
    assert_eq!(schema["id"], "sim.aerodynamics.solve");
    assert_eq!(schema["arguments"][0]["name"], "airspeed_m_s");

    Ok(())
}

#[test]
fn commands_exec_refuses_rather_than_inventing_a_result() -> Result<(), Box<dyn std::error::Error>>
{
    // The CLI has no open document, kernel or engine session. Naming a command must not produce a
    // made-up convergence value: it must exit 2 with the real paths that can run it.
    let output = atlas(&["commands", "exec", "sim.aerodynamics.solve", "--args", "{}"])?;
    assert_eq!(output.status.code(), Some(2));
    assert!(
        output.stdout.is_empty(),
        "a refused command must not print an output payload: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("no open document"), "{message}");
    assert!(message.contains("/api/commands/execute"), "{message}");

    Ok(())
}
