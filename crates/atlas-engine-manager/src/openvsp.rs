//! Real OpenVSP adapter, running `vspscript` for both the benchmark and submitted jobs.
//!
//! Two entry points share the same interpreter and library path: `run_sphere_benchmark` runs the
//! sphere case below and checks it against closed forms, while `run_script` runs a caller's whole
//! AngelScript and reports the files it wrote.
//!
//! OpenVSP is a parametric aircraft geometry tool. This adapter writes an AngelScript file, runs it
//! with OpenVSP's own batch interpreter `vspscript`, and compares the computed-component geometry
//! with closed forms: an ellipsoid with three equal semi-axes is a sphere, so its wetted area must
//! be `4πr²` and its volume `4/3πr³`, both fixed by the radius alone.
//!
//! The comparison is a tessellation convergence check as well as a geometry check: the computed
//! area and volume are taken from OpenVSP's triangulated model, which approaches the analytic values
//! from below as `Tess_U`/`Tess_W` rise. At the 128 × 128 the case uses, the sphere is resolved to
//! about a hundredth of a percent.
//!
//! Discovery: `ATLAS_OPENVSP` names the OpenVSP installation (the directory holding `vspscript`,
//! `opt/OpenVSP`, or a prefix with either), the binary itself, or `vspscript` on `PATH`.

use crate::process::{output_with_timeout, provenance};
use serde::Serialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Semi-axis of the test ellipsoid, in metres: all three are equal, so it is a sphere of radius 1.
const SEMI_AXIS_M: f64 = 1.0;
/// Tessellation factor per direction. The analytic values are approached from below, so this is the
/// knob that decides the residual error; 128 resolves the sphere to about 0.01 %.
const TESSELLATION: u32 = 128;
/// The value `X_Len`/`Y_Len`/`Z_Len` take: OpenVSP's bounding-box parameters are full lengths.
const BOX_LENGTH_M: f64 = 2.0 * SEMI_AXIS_M;

/// Verified result of one real OpenVSP run.
#[derive(Debug, Clone, Serialize)]
pub struct OpenVspBenchmark {
    /// OpenVSP release, read from the interpreter's own banner.
    pub solver_version: String,
    /// The `vspscript` executable that was run.
    pub executable: String,
    /// Radius of the test sphere, in metres.
    pub sphere_radius_m: f64,
    pub tessellation: u32,
    /// `4πr²`, the exact wetted area.
    pub exact_wetted_area_m2: f64,
    /// OpenVSP's computed wetted area for the tessellated sphere.
    pub simulated_wetted_area_m2: f64,
    /// `4/3πr³`, the exact volume.
    pub exact_volume_m3: f64,
    /// OpenVSP's computed volume for the tessellated sphere.
    pub simulated_volume_m3: f64,
    /// `|simulated − exact|` as a percentage of the exact wetted area.
    pub area_error_percent: f64,
    /// `|simulated − exact|` as a percentage of the exact volume.
    pub volume_error_percent: f64,
    /// The larger of the two errors, as a percentage.
    pub error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the script and the two computed values.
    pub provenance_hash: String,
}

/// The `vspscript` executable, when an installation is present.
#[must_use]
pub fn discover_executable() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_OPENVSP") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
        let candidates = [
            path.join("vspscript"),
            path.join("bin").join("vspscript"),
            path.join("opt").join("OpenVSP").join("vspscript"),
        ];
        if let Some(found) = candidates.into_iter().find(|candidate| candidate.is_file()) {
            return Some(found);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join("vspscript"))
        .find(|candidate| candidate.is_file())
}

/// The `vspscript` executable and its release, when the interpreter answers.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let executable = discover_executable()?;
    let version = solver_version(&executable).ok()?;
    Some((executable, version))
}

/// Detected OpenVSP release, or an error naming the missing installation.
pub fn probe_version() -> Result<String, String> {
    let executable = discover_executable()
        .ok_or("OpenVSP is not installed: put vspscript on PATH or set ATLAS_OPENVSP")?;
    solver_version(&executable)
}

/// The release from `vspscript --help`, whose second line reads
/// `Vehicle Sketch Pad 3.57.1`.
fn solver_version(executable: &Path) -> Result<String, String> {
    let mut command = Command::new(executable);
    command.arg("--help");
    apply_library_path(&mut command);
    let outcome = output_with_timeout(command, Duration::from_secs(30))?;
    let text = String::from_utf8_lossy(&outcome.stdout);
    let line = text
        .lines()
        .find(|line| line.contains("Vehicle Sketch Pad"))
        .ok_or_else(|| format!("cannot read the OpenVSP release from: {}", text.trim()))?;
    line.split_whitespace()
        .find(|token| {
            token.starts_with(|character: char| character.is_ascii_digit()) && token.contains('.')
        })
        .map(str::to_string)
        .ok_or_else(|| format!("cannot read the OpenVSP release from: {}", text.trim()))
}

/// Point the interpreter at the shared library it was linked against but distributions disagree
/// about, without dropping what the caller already set.
///
/// The vendor package is linked against `libcminpack.so.1`, which Fedora and Arch do not ship under
/// that soname, so the adapter accepts an extra search directory under `ATLAS_OPENVSP` or
/// `ATLAS_OPENVSP_LIBS` alongside whatever the environment already has.
fn apply_library_path(command: &mut Command) {
    let mut parts: Vec<PathBuf> = Vec::new();
    if let Ok(configured) = env::var("ATLAS_OPENVSP") {
        let root = PathBuf::from(configured);
        let root = if root.is_file() {
            root.parent().map(Path::to_path_buf).unwrap_or(root)
        } else {
            root
        };
        parts.push(root.join("deps").join("lib64"));
        parts.push(root.join("lib64"));
        parts.push(root.clone());
    }
    if let Ok(extra) = env::var("ATLAS_OPENVSP_LIBS") {
        parts.push(PathBuf::from(extra));
    }
    if let Some(existing) = env::var_os("LD_LIBRARY_PATH") {
        parts.extend(env::split_paths(&existing));
    }
    if let Ok(joined) = env::join_paths(parts) {
        command.env("LD_LIBRARY_PATH", joined);
    }
}

/// The AngelScript case: build the sphere, tessellate it, and write the computed-component results
/// to a CSV the adapter reads back.
fn script_text(csv_name: &str) -> String {
    format!(
        r#"void main()
{{
    string eid = AddGeom( "ELLIPSOID", "" );
    SetParmVal( eid, "X_Len", "BBox", {BOX_LENGTH_M} );
    SetParmVal( eid, "Y_Len", "BBox", {BOX_LENGTH_M} );
    SetParmVal( eid, "Z_Len", "BBox", {BOX_LENGTH_M} );
    SetParmVal( eid, "Tess_U", "Shape", {TESSELLATION} );
    SetParmVal( eid, "Tess_W", "Shape", {TESSELLATION} );
    Update();
    ComputeCompGeom( SET_ALL, false, 0 );
    string comp = FindLatestResultsID( "Comp_Geom" );
    WriteResultsCSVFile( comp, "{csv_name}" );
    Print( "atlas: results written" );
}}
"#
    )
}

/// Pull one numeric result out of the CSV that `WriteResultsCSVFile` writes. The file is a flat
/// `name,value` list, so the value is read by name rather than by position.
fn csv_value(csv: &str, name: &str) -> Result<f64, String> {
    csv.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(',')?;
            (key.trim() == name).then_some(value.trim().to_string())
        })
        .ok_or_else(|| format!("OpenVSP's results file has no {name} row"))?
        .parse::<f64>()
        .map_err(|error| format!("cannot parse OpenVSP's {name}: {error}"))
}

/// Exact wetted area and volume of the test sphere.
#[must_use]
pub fn exact_measures() -> (f64, f64) {
    let area = 4.0 * std::f64::consts::PI * SEMI_AXIS_M * SEMI_AXIS_M;
    let volume = 4.0 / 3.0 * std::f64::consts::PI * SEMI_AXIS_M.powi(3);
    (area, volume)
}

/// Run OpenVSP on the sphere case and compare its computed area and volume with the closed forms.
pub fn run_sphere_benchmark(timeout: Duration) -> Result<OpenVspBenchmark, String> {
    let (executable, version) = available()
        .ok_or("OpenVSP is not installed: put vspscript on PATH or set ATLAS_OPENVSP")?;
    let started = Instant::now();
    let workspace = env::temp_dir().join(format!(
        "atlas-openvsp-{}-{}",
        std::process::id(),
        started.elapsed().as_nanos()
    ));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    let csv_path = workspace.join("comp.csv");
    let csv_name = csv_path.display().to_string();
    let script = script_text(&csv_name);
    let script_path = workspace.join("sphere.vspscript");
    fs::write(&script_path, &script)
        .map_err(|error| format!("cannot write the script: {error}"))?;

    let mut command = Command::new(&executable);
    command
        .arg("-script")
        .arg(&script_path)
        .current_dir(&workspace);
    apply_library_path(&mut command);
    let outcome = output_with_timeout(command, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let stdout = String::from_utf8_lossy(&outcome.stdout);
    if !stdout.contains("atlas: results written") {
        let _ = fs::remove_dir_all(&workspace);
        return Err(format!(
            "vspscript did not finish the case: {}",
            stdout.trim().lines().last().unwrap_or("no output")
        ));
    }
    let csv = fs::read_to_string(&csv_path)
        .map_err(|error| format!("OpenVSP wrote no results file: {error}"))?;
    let simulated_wetted_area_m2 = csv_value(&csv, "Wet_Area")?;
    let simulated_volume_m3 = csv_value(&csv, "Wet_Vol")?;
    let (exact_wetted_area_m2, exact_volume_m3) = exact_measures();
    let area_error_percent =
        (simulated_wetted_area_m2 - exact_wetted_area_m2).abs() / exact_wetted_area_m2 * 100.0;
    let volume_error_percent =
        (simulated_volume_m3 - exact_volume_m3).abs() / exact_volume_m3 * 100.0;
    let error_percent = area_error_percent.max(volume_error_percent);

    // The script that ran carries the absolute path of this run's results file, so the digest uses
    // the same case with a fixed name: two runs of the same case then agree.
    let canonical = script_text("comp.csv");
    let provenance_hash = provenance(&[
        canonical.as_bytes(),
        format!("{simulated_wetted_area_m2:.6}").as_bytes(),
        format!("{simulated_volume_m3:.6}").as_bytes(),
    ]);

    let benchmark = OpenVspBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        sphere_radius_m: SEMI_AXIS_M,
        tessellation: TESSELLATION,
        exact_wetted_area_m2,
        simulated_wetted_area_m2,
        exact_volume_m3,
        simulated_volume_m3,
        area_error_percent,
        volume_error_percent,
        error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    };
    let _ = fs::remove_dir_all(&workspace);
    Ok(benchmark)
}

/// A file the interpreter wrote, named as it appears in the job's work directory.
#[derive(Debug, Clone, Serialize)]
pub struct ScriptFile {
    pub name: String,
    pub bytes: u64,
}

/// Verified result of one real `vspscript` run of a submitted script.
#[derive(Debug, Clone, Serialize)]
pub struct ScriptRun {
    pub solver_version: String,
    pub executable: String,
    pub exit_code: Option<i32>,
    pub log: String,
    pub artifacts: Vec<ScriptFile>,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted script and the sizes of the files it wrote.
    pub provenance_hash: String,
}

/// Run a caller-supplied AngelScript through `vspscript` and return what it wrote.
///
/// The script is written verbatim as `job.vspscript` and run as `vspscript -script job.vspscript`,
/// exactly as it would be by hand, so anything OpenVSP's API exposes is reachable. The interpreter
/// returns a non-zero exit code when the script does not compile or throws, and that is reported as
/// an error carrying OpenVSP's own `ERR` line rather than as a run with no results.
///
/// The digest covers the script and the *sizes* of the files it wrote, not their bytes: OpenVSP
/// stamps a geometry id that changes on every run into the CSV results, so two identical runs write
/// the same number of bytes with different content. The size list is still run-stable and the
/// adapter's test asserts it, so a change that made it unstable would fail the test rather than
/// quietly weaken the digest.
pub fn run_script(script: &str, timeout: Duration) -> Result<ScriptRun, String> {
    let (executable, version) = available()
        .ok_or("OpenVSP is not installed: put vspscript on PATH or set ATLAS_OPENVSP")?;
    let started = Instant::now();
    let workspace = env::temp_dir().join(format!(
        "atlas-openvsp-job-{}-{}",
        std::process::id(),
        started.elapsed().as_nanos()
    ));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    fs::write(workspace.join("job.vspscript"), script)
        .map_err(|error| format!("cannot write the script: {error}"))?;

    // The interpreter prints its compile and error trace, which goes to a file for the same reason
    // every other adapter's log does: a pipe could fill and stall the run.
    let log_path = workspace.join("vspscript.log");
    let log =
        fs::File::create(&log_path).map_err(|error| format!("cannot create the log: {error}"))?;
    let errors = log
        .try_clone()
        .map_err(|error| format!("cannot duplicate the log handle: {error}"))?;
    let mut command = Command::new(&executable);
    command
        .arg("-script")
        .arg("job.vspscript")
        .current_dir(&workspace)
        .stdout(log)
        .stderr(errors);
    apply_library_path(&mut command);
    let exit_code = match run_interpreter(command, timeout) {
        Ok(exit_code) => exit_code,
        Err(error) => {
            let _ = fs::remove_dir_all(&workspace);
            return Err(error);
        }
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let solver_log = fs::read_to_string(&log_path).unwrap_or_default();

    if exit_code != Some(0) {
        let detail = solver_log
            .lines()
            .find(|line| line.contains(" : ERR  :") || line.contains("Error ExecuteScript"))
            .map(str::trim)
            .map(str::to_string)
            .or_else(|| {
                solver_log
                    .lines()
                    .last()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "vspscript printed no error".to_string());
        let _ = fs::remove_dir_all(&workspace);
        return Err(format!(
            "vspscript did not finish the script (exit {}): {detail}",
            exit_code.map_or("signal".to_string(), |code| code.to_string())
        ));
    }

    let mut artifacts: Vec<ScriptFile> = Vec::new();
    if let Ok(entries) = fs::read_dir(&workspace) {
        for entry in entries.filter_map(Result::ok) {
            if !entry.path().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "job.vspscript" || name == "vspscript.log" {
                continue;
            }
            artifacts.push(ScriptFile {
                name,
                bytes: entry.metadata().map_or(0, |metadata| metadata.len()),
            });
        }
    }
    artifacts.sort_by(|left, right| left.name.cmp(&right.name));
    let _ = fs::remove_dir_all(&workspace);

    let sizes = artifacts
        .iter()
        .map(|artifact| format!("{}={}", artifact.name, artifact.bytes))
        .collect::<Vec<_>>()
        .join(";");
    Ok(ScriptRun {
        solver_version: version,
        executable: executable.display().to_string(),
        exit_code,
        log: solver_log,
        artifacts,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[script.as_bytes(), sizes.as_bytes()]),
    })
}

/// Run the prepared `vspscript` command in its own directory, returning the exit code.
fn run_interpreter(mut command: Command, timeout: Duration) -> Result<Option<i32>, String> {
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start vspscript: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code()),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("vspscript exceeded {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(format!("cannot wait for vspscript: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference values are the whole point of the benchmark, so they are checked against
    /// numbers written out here rather than recomputed by the same expression.
    #[test]
    fn exact_measures_match_hand_values() {
        let (area, volume) = exact_measures();
        assert!((area - 12.566_370_614_359_172).abs() < 1e-12);
        assert!((volume - 4.188_790_204_786_390_5).abs() < 1e-12);
    }

    /// The script must describe a sphere (three equal bounding-box lengths) and ask for results.
    #[test]
    fn script_builds_a_sphere_and_writes_results() {
        let script = script_text("/tmp/comp.csv");
        assert!(script.contains(r#"AddGeom( "ELLIPSOID", "" )"#));
        assert_eq!(script.matches("\"BBox\"").count(), 3);
        assert!(script.contains("ComputeCompGeom"));
        assert!(script.contains("WriteResultsCSVFile"));
        assert!(script.contains("/tmp/comp.csv"));
    }

    /// A submitted script is run as written. OpenVSP stamps a per-run geometry id into its results,
    /// so the digest covers the script and the file sizes; those must be identical across runs for
    /// the claim to hold.
    #[test]
    fn a_submitted_script_runs_and_hashes_the_same_twice() -> Result<(), String> {
        if discover_executable().is_none() {
            eprintln!("SKIP: vspscript is not installed in this environment");
            return Ok(());
        }
        let script = script_text("comp.csv");
        let first = run_script(&script, Duration::from_secs(180))?;
        assert_eq!(first.exit_code, Some(0), "log: {}", first.log);
        assert_eq!(first.artifacts.len(), 1, "artifacts: {:?}", first.artifacts);
        assert_eq!(first.artifacts[0].name, "comp.csv");
        assert!(first.artifacts[0].bytes > 0);
        let second = run_script(&script, Duration::from_secs(180))?;
        assert_eq!(second.provenance_hash, first.provenance_hash);
        assert_eq!(second.artifacts[0].bytes, first.artifacts[0].bytes);
        Ok(())
    }

    /// A script the interpreter cannot compile is an error carrying its own `ERR` line.
    #[test]
    fn a_script_the_interpreter_rejects_returns_its_own_error() -> Result<(), String> {
        if discover_executable().is_none() {
            eprintln!("SKIP: vspscript is not installed in this environment");
            return Ok(());
        }
        match run_script(
            "void main() { NoSuchFunction(); }",
            Duration::from_secs(180),
        ) {
            Err(message) => {
                assert!(message.contains("did not finish the script"), "{message}");
                assert!(message.contains("NoSuchFunction"), "{message}");
                Ok(())
            }
            Ok(run) => Err(format!(
                "expected a rejected script, got exit code {:?}",
                run.exit_code
            )),
        }
    }

    /// Results are read by name from the flat CSV, so a reordered file still yields the right values.
    #[test]
    fn csv_values_are_read_by_name() -> Result<(), String> {
        let csv = "Results_Name,Comp_Geom\nNum_Meshes,1\nWet_Area,12.5650\nWet_Vol,4.18766\n\
Total_Wet_Area,12.5650\n";
        assert!((csv_value(csv, "Wet_Area")? - 12.565).abs() < 1e-12);
        assert!((csv_value(csv, "Wet_Vol")? - 4.18766).abs() < 1e-12);
        assert!(csv_value(csv, "Missing").is_err());
        Ok(())
    }
}
