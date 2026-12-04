//! Real DWSIM benchmark adapter, driving DWSIM's `Automation3` API through the .NET runtime.
//!
//! DWSIM is a steady-state process simulator. Its COM-facing `Automation` class needs the Windows
//! forms assembly, but `Automation3` builds and solves a `Flowsheet2` with no UI at all, and that
//! class answers under a plain .NET runtime on Linux: a flowsheet created with `CreateFlowsheet`,
//! given the compound Water and the `Steam Tables (IAPWS-IF97)` property package, holding one
//! material stream at a specified temperature and pressure, solves and reports its own state.
//!
//! The case is fixed before the solver runs, so the answer does not depend on the solver:
//!
//! ```text
//! water at 393.15 K (120 °C) and 101 325 Pa, 1 kg/s, single phase vapour
//! h = 2716.6 kJ/kg        (IAPWS-IF97, 0.1 MPa, 120 °C)
//! ```
//!
//! The adapter compares the solver's reported mass enthalpy with that IAPWS-IF97 value. A second
//! state (liquid water at 293.15 K) checks the same package on the other side of the saturation
//! line: 84.0 kJ/kg against the table's 83.9 kJ/kg.
//!
//! The helper program is C# because that is the only language DWSIM's assemblies expose. It is
//! written to a cache directory, compiled once with the .NET SDK, and then executed; the SDK is
//! therefore part of the adapter's requirements, alongside a DWSIM installation.
//!
//! Discovery: `ATLAS_DWSIM` names the directory holding `DWSIM.Automation.dll` (otherwise the
//! `/usr/local/lib/dwsim` and `/opt/dwsim` locations the vendor `.deb` uses are tried), and the
//! runtime is `ATLAS_DOTNET` or `dotnet` on `PATH`.

use crate::process::{output_with_timeout, provenance};
use serde::Serialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Case temperature, in kelvin: 120 °C, above the 99.97 °C saturation temperature at 1 atm.
const CASE_TEMPERATURE_K: f64 = 393.15;
/// Case pressure, in pascals: one standard atmosphere.
const CASE_PRESSURE_PA: f64 = 101_325.0;
/// Case mass flow, in kg/s.
const CASE_MASS_FLOW_KG_S: f64 = 1.0;
/// IAPWS-IF97 mass enthalpy of superheated steam at 120 °C and 0.101325 MPa, in kJ/kg.
const REFERENCE_ENTHALPY_KJ_KG: f64 = 2716.6;
/// IAPWS-IF97 mass enthalpy of saturated liquid water at 20 °C, in kJ/kg.
const REFERENCE_LIQUID_ENTHALPY_KJ_KG: f64 = 83.9;
/// Second case temperature, in kelvin: 20 °C.
const LIQUID_TEMPERATURE_K: f64 = 293.15;

/// Verified result of one real DWSIM run.
#[derive(Debug, Clone, Serialize)]
pub struct DwsimBenchmark {
    /// DWSIM release, from the automation assembly's file version.
    pub solver_version: String,
    /// .NET runtime version the automation assembly loaded under.
    pub runtime_version: String,
    /// The `dotnet` executable that ran the helper.
    pub executable: String,
    /// Directory holding `DWSIM.Automation.dll`.
    pub installation: String,
    /// The property package the flowsheet was solved with.
    pub property_package: String,
    pub temperature_k: f64,
    pub pressure_pa: f64,
    pub mass_flow_kg_s: f64,
    /// DWSIM's reported mass enthalpy for the superheated steam state, in kJ/kg.
    pub enthalpy_kj_kg: f64,
    /// IAPWS-IF97's value for the same state, in kJ/kg.
    pub reference_enthalpy_kj_kg: f64,
    /// `|simulated − reference|` as a percentage of the reference.
    pub error_percent: f64,
    /// The same package's enthalpy for liquid water at 20 °C, in kJ/kg.
    pub liquid_enthalpy_kj_kg: f64,
    pub reference_liquid_enthalpy_kj_kg: f64,
    /// `|simulated − reference|` as a percentage of the reference, for the liquid state.
    pub liquid_error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the helper source and the states it reported.
    pub provenance_hash: String,
}

/// The directory holding `DWSIM.Automation.dll`, when an installation is present.
#[must_use]
pub fn discover_installation() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(configured) = env::var("ATLAS_DWSIM") {
        candidates.push(PathBuf::from(configured));
    }
    candidates.push(PathBuf::from("/usr/local/lib/dwsim"));
    candidates.push(PathBuf::from("/opt/dwsim"));
    if let Some(home) = env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".local/lib/dwsim"));
    }
    candidates
        .into_iter()
        .find(|directory| directory.join("DWSIM.Automation.dll").is_file())
}

/// The `dotnet` runtime, when one is installed.
#[must_use]
pub fn discover_executable() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_DOTNET") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join("dotnet"))
        .find(|candidate| candidate.is_file())
}

/// The runtime and DWSIM's release, when both are present and answer.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let executable = discover_executable()?;
    let installation = discover_installation()?;
    let version = assembly_version(&installation)?;
    Some((executable, version))
}

/// Detected DWSIM release, or an error naming what is missing.
pub fn probe_version() -> Result<String, String> {
    let installation = discover_installation().ok_or(
        "DWSIM is not installed: install the vendor .deb or set ATLAS_DWSIM to the directory \
         holding DWSIM.Automation.dll",
    )?;
    assembly_version(&installation).ok_or_else(|| {
        format!(
            "cannot read the DWSIM automation assembly version in {}",
            installation.display()
        )
    })
}

/// DWSIM's release, read from the `readme.txt` the vendor ships next to the assemblies, or else
/// from the assembly's own UTF-16 version string. Both survive a discovery through `ATLAS_DWSIM`.
fn assembly_version(installation: &Path) -> Option<String> {
    if let Ok(readme) = fs::read_to_string(installation.join("readme.txt")) {
        for line in readme.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("Version ") {
                let release: String = rest
                    .chars()
                    .take_while(|character| character.is_ascii_digit() || *character == '.')
                    .collect();
                if release.contains('.') {
                    return Some(release);
                }
            }
        }
    }
    let bytes = fs::read(installation.join("DWSIM.Automation.dll")).ok()?;
    // The file-version resource stores its string as UTF-16LE; a version is at least `x.y.z`, so
    // the high byte of every character is zero.
    let mut best: Option<String> = None;
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index].is_ascii_digit() && bytes[index + 1] == 0 {
            let mut text = String::new();
            let mut cursor = index;
            while cursor + 1 < bytes.len() && bytes[cursor + 1] == 0 {
                let character = bytes[cursor];
                if character.is_ascii_digit() || character == b'.' {
                    text.push(char::from(character));
                    cursor += 2;
                } else {
                    break;
                }
            }
            if text.matches('.').count() >= 2 {
                best = Some(text);
                break;
            }
            index = cursor.max(index + 2);
            continue;
        }
        index += 1;
    }
    best
}

/// The C# helper. It builds the flowsheet through `Automation3`, solves it, and prints one JSON
/// object with the states it reported; every field is read back from the solver, nothing is
/// computed here that the adapter also computes.
fn helper_text() -> String {
    r##"using System;
using System.Collections;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.Loader;

static class Program
{
    static string N(double value)
    {
        return value.ToString("R", CultureInfo.InvariantCulture);
    }

    static void Fail(string message)
    {
        var escaped = message.Replace("\\", "\\\\").Replace("\"", "\\\"");
        Console.WriteLine("{\"error\":\"" + escaped + "\"}");
        Environment.Exit(3);
    }

    static int Main(string[] args)
    {
        var directory = args.Length > 0 ? args[0] : "";
        if (!File.Exists(Path.Combine(directory, "DWSIM.Automation.dll")))
        {
            Fail("DWSIM.Automation.dll was not found in the given directory");
        }
        Directory.SetCurrentDirectory(directory);
        AssemblyLoadContext.Default.Resolving += (context, name) =>
        {
            var candidate = Path.Combine(directory, name.Name + ".dll");
            return File.Exists(candidate) ? context.LoadFromAssemblyPath(candidate) : null;
        };

        var automationAssembly = Assembly.LoadFrom(Path.Combine(directory, "DWSIM.Automation.dll"));
        var version = automationAssembly.GetName().Version.ToString();
        var fileVersion = "";
        try
        {
            var attribute = automationAssembly.GetCustomAttributes(false)
                .FirstOrDefault(a => a.GetType().Name == "AssemblyInformationalVersionAttribute");
            if (attribute != null)
            {
                fileVersion = attribute.GetType().GetProperty("InformationalVersion").GetValue(attribute).ToString();
            }
        }
        catch
        {
            fileVersion = "";
        }

        var automationType = automationAssembly.GetType("DWSIM.Automation.Automation3");
        if (automationType == null) Fail("DWSIM.Automation.Automation3 is not in the assembly");
        var automation = Activator.CreateInstance(automationType);
        var create = automationType.GetMethod("CreateFlowsheet");
        object flowsheet;
        try
        {
            flowsheet = create.Invoke(automation, null);
        }
        catch (TargetInvocationException error)
        {
            Fail("CreateFlowsheet failed: " + (error.InnerException ?? error).Message);
            return 3;
        }
        var flowsheetType = flowsheet.GetType();

        flowsheetType.GetMethod("AddCompound").Invoke(flowsheet, new object[] { "Water" });
        var packages = (IDictionary)flowsheetType.GetProperty("AvailablePropertyPackages").GetValue(flowsheet);
        object package = null;
        string packageName = "";
        foreach (DictionaryEntry entry in packages)
        {
            var name = Convert.ToString(entry.Key);
            if (name.IndexOf("Steam Tables", StringComparison.OrdinalIgnoreCase) >= 0)
            {
                package = entry.Value;
                packageName = name;
            }
        }
        if (package == null) Fail("the Steam Tables property package is not available");
        flowsheetType.GetMethod("AddPropertyPackage").Invoke(flowsheet, new[] { package });

        var addObject = flowsheetType.GetMethods()
            .First(m => m.Name == "AddObject" && m.GetParameters().Length == 6
                && m.GetParameters()[0].ParameterType == typeof(string));
        var stream = addObject.Invoke(flowsheet, new object[]
        {
            "Material Stream", 50, 50, "FEED", Guid.NewGuid().ToString(), false,
        });
        if (stream == null) Fail("the material stream could not be added");

        var streamInterface = stream.GetType().GetInterfaces().First(i => i.Name == "IMaterialStream");
        var specType = streamInterface.GetProperty("SpecType");
        specType.SetValue(stream, Enum.Parse(specType.PropertyType, "Temperature_and_Pressure"));
        var setTemperature = streamInterface.GetMethod("SetTemperature");
        var getTemperature = streamInterface.GetMethod("GetTemperature");
        var getPressure = streamInterface.GetMethod("GetPressure");
        var getMassFlow = streamInterface.GetMethod("GetMassFlow");
        var getEnthalpy = streamInterface.GetMethod("GetMassEnthalpy");
        getPressure.Invoke(stream, null);
        streamInterface.GetMethod("SetPressure").Invoke(stream, new object[] { 101325.0 });
        streamInterface.GetMethod("SetMassFlow").Invoke(stream, new object[] { 1.0 });
        var calculatedProperty = stream.GetType().GetProperty("Calculated");
        var calculate = automationType.GetMethod("CalculateFlowsheet2");

        setTemperature.Invoke(stream, new object[] { 393.15 });
        var errors = calculate.Invoke(automation, new[] { flowsheet });
        if (errors != null && ((ICollection)errors).Count > 0)
        {
            Fail("the solver reported " + ((ICollection)errors).Count + " error(s)");
        }
        if (calculatedProperty == null || !(bool)calculatedProperty.GetValue(stream))
        {
            Fail("the material stream is not marked as calculated after the solve");
        }
        var temperature = Convert.ToDouble(getTemperature.Invoke(stream, null));
        var pressure = Convert.ToDouble(getPressure.Invoke(stream, null));
        var massFlow = Convert.ToDouble(getMassFlow.Invoke(stream, null));
        var enthalpy = Convert.ToDouble(getEnthalpy.Invoke(stream, null));

        setTemperature.Invoke(stream, new object[] { 293.15 });
        calculate.Invoke(automation, new[] { flowsheet });
        var liquidTemperature = Convert.ToDouble(getTemperature.Invoke(stream, null));
        var liquidEnthalpy = Convert.ToDouble(getEnthalpy.Invoke(stream, null));
        var liquidVolume = Convert.ToDouble(streamInterface.GetMethod("GetVolumetricFlow").Invoke(stream, null));

        Console.WriteLine("{"
            + "\"assembly_version\":\"" + version + "\","
            + "\"file_version\":\"" + (fileVersion ?? "").Replace("\"", "") + "\","
            + "\"runtime_version\":\"" + Environment.Version + "\","
            + "\"property_package\":\"" + packageName + "\","
            + "\"calculated\":true,"
            + "\"temperature_k\":" + N(temperature) + ","
            + "\"pressure_pa\":" + N(pressure) + ","
            + "\"mass_flow_kg_s\":" + N(massFlow) + ","
            + "\"enthalpy_kj_kg\":" + N(enthalpy) + ","
            + "\"liquid_temperature_k\":" + N(liquidTemperature) + ","
            + "\"liquid_enthalpy_kj_kg\":" + N(liquidEnthalpy) + ","
            + "\"liquid_volumetric_m3_s\":" + N(liquidVolume)
            + "}");
        return 0;
    }
}
"##
    .to_string()
}

/// The helper's project file. No package references, so the build needs no network once the SDK
/// and its targeting pack are installed.
fn project_text() -> String {
    r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>net8.0</TargetFramework>
    <Nullable>disable</Nullable>
    <AssemblyName>dwsim_case</AssemblyName>
    <RootNamespace>dwsim_case</RootNamespace>
    <NoWarn>MSB3277;CS0618;CS8600;CS8602</NoWarn>
    <RestorePackages>false</RestorePackages>
  </PropertyGroup>
</Project>
"#
    .to_string()
}

fn cache_base() -> PathBuf {
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(env::temp_dir)
}

/// Builds the helper once per source revision and returns the compiled entry point.
///
/// Two benchmarks can start at the same moment (the test suite runs them in parallel, and a client
/// can retry), so each build happens in a private scratch directory that is renamed into place once
/// it succeeds: whoever loses the race simply uses the winner's workspace instead of sharing
/// `obj/` with a `dotnet build` that is still writing it.
fn build_helper(dotnet: &Path, timeout: Duration) -> Result<PathBuf, String> {
    let digest = provenance(&[helper_text().as_bytes(), project_text().as_bytes()]);
    let workspace = cache_base().join(format!("atlas-dwsim-{digest}"));
    let assembly = workspace.join("bin/Release/net8.0/dwsim_case.dll");
    if assembly.is_file() {
        return Ok(assembly);
    }
    let scratch = cache_base().join(format!(
        "atlas-dwsim-{digest}.building-{}",
        std::process::id()
    ));
    if scratch.exists() {
        fs::remove_dir_all(&scratch)
            .map_err(|error| format!("cannot clear the helper scratch directory: {error}"))?;
    }
    fs::create_dir_all(&scratch)
        .map_err(|error| format!("cannot create the helper workspace: {error}"))?;
    fs::write(scratch.join("dwsim_case.csproj"), project_text())
        .map_err(|error| format!("cannot write the helper project: {error}"))?;
    fs::write(scratch.join("Program.cs"), helper_text())
        .map_err(|error| format!("cannot write the helper source: {error}"))?;
    let mut command = Command::new(dotnet);
    command
        .current_dir(&scratch)
        .args(["build", "-c", "Release", "--nologo", "-v", "q"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1");
    let output = output_with_timeout(command, timeout);
    let built = match output {
        Ok(output) if output.status.success() => scratch.join("bin/Release/net8.0/dwsim_case.dll"),
        Ok(output) => {
            let _ = fs::remove_dir_all(&scratch);
            return Err(format!(
                "the DWSIM helper did not compile: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&scratch);
            return Err(error);
        }
    };
    if !built.is_file() {
        let _ = fs::remove_dir_all(&scratch);
        return Err("the DWSIM helper compiled without producing an assembly".to_string());
    }
    // Another process may have published the workspace first; then its copy is just as good.
    match fs::rename(&scratch, &workspace) {
        Ok(()) => Ok(assembly),
        Err(_) if assembly.is_file() => {
            let _ = fs::remove_dir_all(&scratch);
            Ok(assembly)
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&scratch);
            Err(format!("cannot publish the DWSIM helper: {error}"))
        }
    }
}

/// Runs the case and compares DWSIM's enthalpy with the IAPWS-IF97 tables.
pub fn run_flash_benchmark(timeout: Duration) -> Result<DwsimBenchmark, String> {
    let dotnet = discover_executable().ok_or(
        "the .NET runtime is not installed: install the .NET SDK or set ATLAS_DOTNET to the dotnet \
         executable",
    )?;
    let installation = discover_installation().ok_or(
        "DWSIM is not installed: install the vendor .deb or set ATLAS_DWSIM to the directory \
         holding DWSIM.Automation.dll",
    )?;
    let started = Instant::now();
    let assembly = build_helper(&dotnet, Duration::from_secs(240))?;
    let version = assembly_version(&installation).unwrap_or_else(|| "unknown".to_string());

    let mut command = Command::new(&dotnet);
    command
        .arg(&assembly)
        .arg(&installation)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1");
    let output = output_with_timeout(command, timeout)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with('{'))
        .ok_or_else(|| {
            format!(
                "the DWSIM helper printed no result: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
        })?;
    let value: serde_json::Value = serde_json::from_str(line)
        .map_err(|error| format!("the helper's output is not JSON: {error}"))?;
    if let Some(error) = value["error"].as_str() {
        return Err(format!("DWSIM refused the case: {error}"));
    }

    let temperature = number(&value, "temperature_k")?;
    let pressure = number(&value, "pressure_pa")?;
    let mass_flow = number(&value, "mass_flow_kg_s")?;
    let enthalpy = number(&value, "enthalpy_kj_kg")?;
    let liquid_enthalpy = number(&value, "liquid_enthalpy_kj_kg")?;
    let liquid_temperature = number(&value, "liquid_temperature_k")?;
    if !value["calculated"].as_bool().unwrap_or(false) {
        return Err("DWSIM did not mark the stream as calculated".to_string());
    }
    if (temperature - CASE_TEMPERATURE_K).abs() > 0.5 {
        return Err(format!(
            "DWSIM solved the stream at {temperature} K instead of the specified {CASE_TEMPERATURE_K} K"
        ));
    }
    if (pressure - CASE_PRESSURE_PA).abs() > 1.0 {
        return Err(format!(
            "DWSIM solved the stream at {pressure} Pa instead of the specified {CASE_PRESSURE_PA} Pa"
        ));
    }
    if (mass_flow - CASE_MASS_FLOW_KG_S).abs() > 1e-9 {
        return Err(format!(
            "DWSIM did not preserve the specified mass flow: {mass_flow} kg/s"
        ));
    }
    if (liquid_temperature - LIQUID_TEMPERATURE_K).abs() > 0.5 {
        return Err(format!(
            "DWSIM solved the liquid state at {liquid_temperature} K instead of {LIQUID_TEMPERATURE_K} K"
        ));
    }

    let error_percent =
        (enthalpy - REFERENCE_ENTHALPY_KJ_KG).abs() / REFERENCE_ENTHALPY_KJ_KG * 100.0;
    let liquid_error_percent = (liquid_enthalpy - REFERENCE_LIQUID_ENTHALPY_KJ_KG).abs()
        / REFERENCE_LIQUID_ENTHALPY_KJ_KG
        * 100.0;
    let runtime = value["runtime_version"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    let package = value["property_package"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    let digest = provenance(&[
        helper_text().as_bytes(),
        project_text().as_bytes(),
        format!("{enthalpy:.9}|{liquid_enthalpy:.9}|{temperature:.9}|{liquid_temperature:.9}")
            .as_bytes(),
    ]);

    Ok(DwsimBenchmark {
        solver_version: version,
        runtime_version: runtime,
        executable: dotnet.display().to_string(),
        installation: installation.display().to_string(),
        property_package: package,
        temperature_k: temperature,
        pressure_pa: pressure,
        mass_flow_kg_s: mass_flow,
        enthalpy_kj_kg: enthalpy,
        reference_enthalpy_kj_kg: REFERENCE_ENTHALPY_KJ_KG,
        error_percent,
        liquid_enthalpy_kj_kg: liquid_enthalpy,
        reference_liquid_enthalpy_kj_kg: REFERENCE_LIQUID_ENTHALPY_KJ_KG,
        liquid_error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        provenance_hash: digest,
    })
}

fn number(value: &serde_json::Value, field: &str) -> Result<f64, String> {
    value[field]
        .as_f64()
        .ok_or_else(|| format!("the helper's output has no numeric `{field}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorded_run_is_scored_against_the_tables() {
        // The enthalpies DWSIM reported on 9.0.5, scored the way the adapter scores them. The
        // reference values are the IAPWS-IF97 tables at 0.1 MPa; the numbers on the left are the
        // solver's own output, so this pins the comparison rather than the constants.
        let steam = 2716.47073364995_f64;
        let liquid = 84.0130581525964_f64;
        let steam_error =
            (steam - REFERENCE_ENTHALPY_KJ_KG).abs() / REFERENCE_ENTHALPY_KJ_KG * 100.0;
        let liquid_error = (liquid - REFERENCE_LIQUID_ENTHALPY_KJ_KG).abs()
            / REFERENCE_LIQUID_ENTHALPY_KJ_KG
            * 100.0;
        assert!((steam_error - 0.0047584).abs() < 1e-6, "{steam_error}");
        assert!((liquid_error - 0.1347535).abs() < 1e-6, "{liquid_error}");
        assert!(
            steam_error < 0.05,
            "the documented tolerance is half a percent at most"
        );
        assert!(liquid_error < 0.5);
    }

    #[test]
    fn helper_and_project_are_self_contained() -> Result<(), String> {
        let help = helper_text();
        let project = project_text();
        assert!(help.contains("DWSIM.Automation.Automation3"));
        assert!(help.contains("Steam Tables"));
        assert!(!help.contains("TODO"));
        assert!(project.contains("<TargetFramework>net8.0</TargetFramework>"));
        // The helper must not reference anything outside the SDK's own reference pack.
        assert!(!project.contains("PackageReference"));
        Ok(())
    }

    #[test]
    fn a_missing_field_is_an_error() -> Result<(), String> {
        let value: serde_json::Value =
            serde_json::from_str(r#"{"calculated":true,"enthalpy_kj_kg":2716.47}"#)
                .map_err(|error| error.to_string())?;
        assert_eq!(number(&value, "enthalpy_kj_kg")?, 2716.47);
        assert!(number(&value, "temperature_k").is_err());
        Ok(())
    }
}
