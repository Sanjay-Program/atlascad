//! The MCP surface end to end: engine tools that run the registry, and honest refusals.

use std::process::{Command, Output};

fn atlas(arguments: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_atlas"))
        .args(arguments)
        .output()?)
}

fn call(tool: &str) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let output = atlas(&["mcp", "call", "--tool", tool])?;
    assert!(
        output.status.success(),
        "atlas mcp call {tool} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn the_engine_tools_are_declared() -> Result<(), Box<dyn std::error::Error>> {
    let output = atlas(&["mcp", "tools"])?;
    assert!(output.status.success());
    let tools: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout)?;
    for name in ["atlas_engines_list", "atlas_engine_run"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .ok_or_else(|| format!("{name} is missing from the tool list"))?;
        assert!(
            tool["description"].as_str().unwrap_or_default().len() > 20,
            "{name} should describe what it does"
        );
    }
    Ok(())
}

#[test]
fn the_catalog_tool_reports_the_live_registry() -> Result<(), Box<dyn std::error::Error>> {
    let response = call("atlas_engines_list")?;
    let result = &response["result"];
    assert!(!result["isError"].as_bool().unwrap_or(true));
    assert_eq!(result["structuredContent"]["count"], 24);
    assert_eq!(result["structuredContent"]["runnable"], 19);
    Ok(())
}

#[test]
fn a_tool_without_an_executor_does_not_claim_success() -> Result<(), Box<dyn std::error::Error>> {
    let response = call("atlas_export_step")?;
    let result = &response["result"];
    assert!(result["isError"].as_bool().unwrap_or(false));
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or("content text should be a string")?;
    assert!(text.contains("no work was performed"), "{text}");
    Ok(())
}
