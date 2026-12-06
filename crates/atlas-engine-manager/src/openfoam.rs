//! Real OpenFOAM benchmark adapter, running `blockMesh` and `icoFoam`.
//!
//! OpenFOAM is a finite-volume CFD toolbox. This adapter writes a two-dimensional channel case
//! with cyclic inlet/outlet patches, moves the top wall at a constant speed and leaves the bottom
//! wall at rest, then runs the real `blockMesh` mesh generator and the `icoFoam` PISO solver. In
//! fully developed planar Couette flow the steady velocity profile is exactly linear,
//! `u(y) = U_wall · y / h`, independent of the viscosity, so the profile needs no numerical or
//! experimental reference to check against.
//!
//! The reference is computed here from the wall speed and channel height, not read back from
//! OpenFOAM. The case is laminar (Re = 10 on the channel height) and the exact solution is
//! reached by the transient solver as time grows.
//!
//! Discovery: `ATLAS_OPENFOAM` names the OpenFOAM installation prefix (the directory that holds
//! `bin/icoFoam` and `etc/bashrc`), or `icoFoam` on `PATH` supplies the prefix. The adapter sets
//! `WM_PROJECT_DIR` for the child process, which is the only variable the binaries need.

use crate::process::provenance;
use serde::Serialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Channel and drive of the test case: 100 mm long, 10 mm high, 40 × 40 cells, top wall 10 mm/s,
/// ν = 1e-5 m²/s.
const CHANNEL_LENGTH_M: f64 = 0.1;
const CHANNEL_HEIGHT_M: f64 = 0.01;
const CELLS_X: usize = 40;
const CELLS_Y: usize = 40;
const WALL_VELOCITY_M_S: f64 = 0.01;
const KINEMATIC_VISCOSITY_M2_S: f64 = 1e-5;
const END_TIME_S: f64 = 20.0;
const TIME_STEP_S: f64 = 0.01;

/// Verified result of one real OpenFOAM run.
#[derive(Debug, Clone, Serialize)]
pub struct OpenFoamBenchmark {
    /// OpenFOAM version from the installation's own `etc/bashrc`.
    pub solver_version: String,
    /// The `icoFoam` executable that was run.
    pub executable: String,
    /// OpenFOAM installation prefix.
    pub prefix: String,
    pub cells: u64,
    pub channel_length_m: f64,
    pub channel_height_m: f64,
    pub wall_velocity_m_s: f64,
    pub kinematic_viscosity_m2_s: f64,
    /// `U_wall · h / ν`, which is 10 for the test case.
    pub reynolds_number: f64,
    pub end_time_s: f64,
    pub time_step_s: f64,
    /// Wall-normal sample heights, in metres.
    pub profile_y_m: Vec<f64>,
    /// Streamwise velocity `icoFoam` wrote at each height, in m/s.
    pub profile_u_m_s: Vec<f64>,
    /// `U_wall · y / h` at the same heights, in m/s.
    pub analytic_u_m_s: Vec<f64>,
    /// Largest `|simulated − analytic|`, in m/s.
    pub max_deviation_m_s: f64,
    /// That deviation as a percentage of the wall speed.
    pub error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the case dictionaries and the solver log.
    pub provenance_hash: String,
}

/// The installation prefix, when `bin/icoFoam` exists.
#[must_use]
pub fn find_prefix() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_OPENFOAM") {
        let path = PathBuf::from(configured);
        if path.join("bin").join("icoFoam").is_file() {
            return Some(path);
        }
        // A caller may point straight at the bin directory.
        if path.join("icoFoam").is_file() {
            return path.parent().map(Path::to_path_buf);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .find(|directory| directory.join("icoFoam").is_file())
        .and_then(|directory| directory.parent().map(Path::to_path_buf))
}

/// The `icoFoam` executable and the OpenFOAM version, when an installation is present.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let prefix = find_prefix()?;
    let version = read_version(&prefix).ok()?;
    Some((prefix.join("bin").join("icoFoam"), version))
}

/// Detected OpenFOAM version, or an error naming the missing installation.
pub fn probe_version() -> Result<String, String> {
    let prefix = find_prefix().ok_or_else(|| {
        "OpenFOAM is not installed: set ATLAS_OPENFOAM to its prefix or put icoFoam on PATH"
            .to_string()
    })?;
    read_version(&prefix)
}

/// `WM_PROJECT_VERSION` from the installation's `etc/bashrc`.
fn read_version(prefix: &Path) -> Result<String, String> {
    let bashrc = fs::read_to_string(prefix.join("etc").join("bashrc"))
        .map_err(|error| format!("cannot read the OpenFOAM bashrc: {error}"))?;
    let line = bashrc
        .lines()
        .find(|line| line.trim_start().starts_with("export WM_PROJECT_VERSION="))
        .ok_or("the OpenFOAM bashrc does not declare WM_PROJECT_VERSION")?;
    let version = line
        .split('=')
        .nth(1)
        .map(str::trim)
        .map(|value| value.trim_matches('"').trim_matches('\''))
        .filter(|value| !value.is_empty())
        .ok_or("the OpenFOAM version is empty")?;
    Ok(version.to_string())
}

/// Mesh the channel, run `icoFoam` to its end time and compare the profile with `U y / h`.
pub fn run_couette_benchmark(timeout: Duration) -> Result<OpenFoamBenchmark, String> {
    let (executable, version) = available().ok_or(
        "OpenFOAM is not installed: set ATLAS_OPENFOAM to its prefix or put icoFoam on PATH",
    )?;
    let prefix = find_prefix().ok_or("the OpenFOAM prefix disappeared during the run")?;
    let started = Instant::now();

    let workspace = std::env::temp_dir().join(format!(
        "atlas-openfoam-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    fs::create_dir_all(workspace.join("system"))
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    fs::create_dir_all(workspace.join("constant"))
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    fs::create_dir_all(workspace.join("0"))
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    for (relative, contents) in case_files() {
        fs::write(workspace.join(relative), contents)
            .map_err(|error| format!("cannot write {relative}: {error}"))?;
    }

    run_tool(&prefix, "blockMesh", &workspace, timeout)?;
    run_tool(&prefix, "icoFoam", &workspace, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let time_name = format_time(END_TIME_S);
    let field_path = workspace.join(&time_name).join("U");
    let field = fs::read_to_string(&field_path)
        .map_err(|error| format!("cannot read the {time_name}/U field: {error}"))?;
    let vectors = parse_uniform_field(&field)?;
    let expected_cells = CELLS_X * CELLS_Y;
    if vectors.len() != expected_cells {
        return Err(format!(
            "OpenFOAM wrote {} velocity vectors for a {expected_cells}-cell mesh",
            vectors.len()
        ));
    }

    // blockMesh numbers cells with x fastest, then y, so the mid-channel column is a stride apart.
    let column = CELLS_X / 2;
    let mut profile_y_m = Vec::with_capacity(CELLS_Y);
    let mut profile_u_m_s = Vec::with_capacity(CELLS_Y);
    for row in 0..CELLS_Y {
        let cell = row * CELLS_X + column;
        let y = (row as f64 + 0.5) * CHANNEL_HEIGHT_M / CELLS_Y as f64;
        profile_y_m.push(y);
        profile_u_m_s.push(vectors[cell][0]);
    }
    let analytic_u_m_s: Vec<f64> = profile_y_m
        .iter()
        .map(|y| WALL_VELOCITY_M_S * y / CHANNEL_HEIGHT_M)
        .collect();
    let max_deviation_m_s = profile_u_m_s
        .iter()
        .zip(&analytic_u_m_s)
        .map(|(simulated, analytic)| (simulated - analytic).abs())
        .fold(0.0_f64, f64::max);
    let error_percent = max_deviation_m_s / WALL_VELOCITY_M_S * 100.0;

    // The solver logs carry wall-clock timings, so the digest covers the case dictionaries and the
    // velocity field it produced, which are reproducible, and not the logs.
    let mut digests: Vec<&[u8]> = case_files()
        .iter()
        .map(|(_, text)| text.as_bytes())
        .collect();
    digests.push(field.as_bytes());

    let benchmark = OpenFoamBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        prefix: prefix.display().to_string(),
        cells: expected_cells as u64,
        channel_length_m: CHANNEL_LENGTH_M,
        channel_height_m: CHANNEL_HEIGHT_M,
        wall_velocity_m_s: WALL_VELOCITY_M_S,
        kinematic_viscosity_m2_s: KINEMATIC_VISCOSITY_M2_S,
        reynolds_number: WALL_VELOCITY_M_S * CHANNEL_HEIGHT_M / KINEMATIC_VISCOSITY_M2_S,
        end_time_s: END_TIME_S,
        time_step_s: TIME_STEP_S,
        profile_y_m,
        profile_u_m_s,
        analytic_u_m_s,
        max_deviation_m_s,
        error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&digests),
    };
    let _ = fs::remove_dir_all(&workspace);
    Ok(benchmark)
}

/// One OpenFOAM tool a submitted case ran, with the log it wrote.
#[derive(Debug, Clone, Serialize)]
pub struct OpenFoamToolRun {
    pub tool: String,
    pub exit_code: Option<i32>,
    /// The tool's own output, as written to `log.<tool>`.
    pub log: String,
}

/// A file the case wrote, relative to the case directory.
#[derive(Debug, Clone, Serialize)]
pub struct OpenFoamFile {
    pub name: String,
    pub bytes: u64,
}

/// Verified result of one submitted OpenFOAM case.
#[derive(Debug, Clone, Serialize)]
pub struct OpenFoamJob {
    pub solver_version: String,
    pub prefix: String,
    /// The solver named by `system/controlDict`'s `application` entry.
    pub application: String,
    /// `blockMesh` first when the case carries a `system/blockMeshDict`, then the application.
    pub tools: Vec<OpenFoamToolRun>,
    /// Cells `blockMesh` reported, when the case meshed itself.
    pub cells: Option<u64>,
    /// Files the run wrote, excluding the submitted ones and the tool logs.
    pub files: Vec<OpenFoamFile>,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted dictionaries, each tool's exit code and the output file sizes.
    pub provenance_hash: String,
}

/// The solver a `controlDict` names in its `application` entry.
#[must_use]
pub fn application(control_dict: &str) -> Option<String> {
    control_dict.lines().find_map(|line| {
        // `application pisoFoam;   // the solver` keeps its trailing comment out of the name.
        let line = line.split("//").next().unwrap_or(line).trim();
        let rest = line.strip_prefix("application")?.trim();
        let value = rest
            .strip_suffix(';')
            .or_else(|| rest.split(';').next())
            .unwrap_or(rest)
            .trim();
        (!value.is_empty() && !value.starts_with('{')).then(|| value.to_string())
    })
}

/// Whether `path` is a plain relative path inside the case directory.
///
/// A submitted case names its own files, so a path that is absolute or contains `..` would write
/// outside the job directory; such a key is refused before anything is created.
#[must_use]
pub fn is_case_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The case dictionaries the benchmark runs, keyed by their path inside the case.
#[must_use]
pub fn example_case() -> Vec<(String, String)> {
    case_files()
        .into_iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect()
}

/// Write a submitted case, mesh it when it carries a `blockMeshDict`, run its application and
/// report what the tools wrote.
///
/// The case is exactly what a caller would run by hand: the subdirectories and dictionaries of an
/// OpenFOAM case, with `system/controlDict` naming the solver. Nothing is added to it but the tool
/// logs, and the run happens in a private directory that is removed afterwards.
pub fn run_case(files: &[(String, String)], timeout: Duration) -> Result<OpenFoamJob, String> {
    let prefix = find_prefix().ok_or(
        "OpenFOAM is not installed: set ATLAS_OPENFOAM to its prefix or put icoFoam on PATH",
    )?;
    let version = read_version(&prefix)?;
    let control_dict = files
        .iter()
        .find(|(path, _)| path == "system/controlDict")
        .map(|(_, text)| text.as_str())
        .ok_or("the case has no system/controlDict: an OpenFOAM case is run by its controlDict")?;
    let application = application(control_dict).ok_or(
        "system/controlDict does not name an application, for example `application icoFoam;`",
    )?;
    if !is_case_path(&application) || application.contains('/') {
        return Err(format!(
            "the application `{application}` is not a bare tool name; it must name a program in the OpenFOAM installation"
        ));
    }
    if !prefix.join("bin").join(&application).is_file() {
        return Err(format!(
            "the installation has no `{application}` in {}/bin",
            prefix.display()
        ));
    }

    let started = Instant::now();
    let workspace = std::env::temp_dir().join(format!(
        "atlas-openfoam-job-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    for (relative, contents) in files {
        if !is_case_path(relative) {
            let _ = fs::remove_dir_all(&workspace);
            return Err(format!(
                "the case file `{relative}` is not a relative path inside the case directory"
            ));
        }
        let path = workspace.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {relative}'s directory: {error}"))?;
        }
        fs::write(&path, contents).map_err(|error| format!("cannot write {relative}: {error}"))?;
    }

    let mut tools = Vec::new();
    if files.iter().any(|(path, _)| path == "system/blockMeshDict") {
        tools.push(run_tool(&prefix, "blockMesh", &workspace, timeout)?);
    }
    tools.push(run_tool(&prefix, &application, &workspace, timeout)?);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let submitted: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    let mut written = Vec::new();
    collect_files(&workspace, &workspace, &mut written)
        .map_err(|error| format!("cannot list the case's files: {error}"))?;
    let files_written: Vec<OpenFoamFile> = written
        .into_iter()
        .filter(|(name, _)| !submitted.contains(&name.as_str()) && !name.starts_with("log."))
        .map(|(name, bytes)| OpenFoamFile { name, bytes })
        .collect();
    let cells = tools
        .iter()
        .find(|run| run.tool == "blockMesh")
        .and_then(|run| cell_count(&run.log));

    // The logs carry wall-clock timings and the mesh files are large, so the digest covers the
    // submitted dictionaries, each tool's exit code and the names and sizes of the files written.
    let tool_lines: Vec<String> = tools
        .iter()
        .map(|run| format!("{}={:?}", run.tool, run.exit_code))
        .collect();
    let file_lines: Vec<String> = files_written
        .iter()
        .map(|file| format!("{}={}", file.name, file.bytes))
        .collect();
    let mut digests: Vec<&[u8]> = files.iter().map(|(_, text)| text.as_bytes()).collect();
    digests.extend(tool_lines.iter().map(String::as_bytes));
    digests.extend(file_lines.iter().map(String::as_bytes));
    let provenance_hash = provenance(&digests);

    let _ = fs::remove_dir_all(&workspace);
    Ok(OpenFoamJob {
        solver_version: version,
        prefix: prefix.display().to_string(),
        application,
        tools,
        cells,
        files: files_written,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    })
}

/// `nCells: 1600` from `blockMesh`'s log.
fn cell_count(log: &str) -> Option<u64> {
    log.lines().find_map(|line| {
        let rest = line.split("nCells:").nth(1)?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// Every file under `root`, as a path relative to `base` and its length.
fn collect_files(base: &Path, root: &Path, into: &mut Vec<(String, u64)>) -> std::io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            collect_files(base, &path, into)?;
        } else if let Ok(relative) = path.strip_prefix(base) {
            into.push((relative.to_string_lossy().into_owned(), metadata.len()));
        }
    }
    Ok(())
}

/// Run one OpenFOAM tool with `WM_PROJECT_DIR` set, so no activated shell is required.
///
/// The tool's output goes to `log.<tool>` inside the case rather than to a pipe: `icoFoam` prints
/// a residual block per time step, which overflows a pipe buffer and would block the solver
/// before it could finish.
fn run_tool(
    prefix: &Path,
    tool: &str,
    case: &Path,
    timeout: Duration,
) -> Result<OpenFoamToolRun, String> {
    let log_path = case.join(format!("log.{tool}"));
    let log = fs::File::create(&log_path)
        .map_err(|error| format!("cannot create {tool}'s log: {error}"))?;
    let errors = log
        .try_clone()
        .map_err(|error| format!("cannot duplicate {tool}'s log handle: {error}"))?;

    let mut command = Command::new(prefix.join("bin").join(tool));
    command.arg("-case").arg(case);
    command.env("WM_PROJECT_DIR", prefix);
    command.env("HOME", env::var("HOME").unwrap_or_default());
    let mut search = prefix.join("bin");
    if let Some(existing) = env::var_os("PATH") {
        search.push(":");
        search.push(existing);
    }
    command.env("PATH", search);

    let mut child = command
        .stdout(log)
        .stderr(errors)
        .spawn()
        .map_err(|error| format!("cannot start {tool}: {error}"))?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{tool} exceeded {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(format!("cannot wait for {tool}: {error}")),
        }
    };
    let log_text = fs::read_to_string(&log_path).unwrap_or_default();
    if status.success() {
        return Ok(OpenFoamToolRun {
            tool: tool.to_string(),
            exit_code: status.code(),
            log: log_text,
        });
    }
    let message = log_text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no output")
        .to_string();
    Err(format!("{tool} failed with {status}: {message}"))
}

/// `20` for `20.0`, `0.005` for `0.005`: the directory name OpenFOAM writes the end time under.
fn format_time(time: f64) -> String {
    if (time - time.round()).abs() < 1e-12 {
        format!("{}", time.round() as i64)
    } else {
        format!("{time}")
    }
}

/// Read the vectors of a `nonuniform List<vector>` internal field.
fn parse_uniform_field(text: &str) -> Result<Vec<[f64; 3]>, String> {
    let marker = "nonuniform List<vector>";
    let start = text
        .find(marker)
        .ok_or("the U field has no non-uniform vector list")?;
    let after = &text[start + marker.len()..];
    let open = after
        .find('(')
        .ok_or("the U field has no vector list body")?;
    after[..open]
        .trim()
        .parse::<usize>()
        .map_err(|error| format!("the U field has no list length: {error}"))?;
    let body = &after[open + 1..];
    let mut depth = 1_i32;
    let mut end = body.len();
    for (index, character) in body.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = index;
                    break;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err("the U field's vector list is unterminated".to_string());
    }
    let flattened = body[..end].replace(['(', ')'], " ");
    let components: Vec<f64> = flattened
        .split_whitespace()
        .map(|token| {
            token
                .parse::<f64>()
                .map_err(|error| format!("bad velocity component {token:?}: {error}"))
        })
        .collect::<Result<_, _>>()?;
    if !components.len().is_multiple_of(3) {
        return Err(format!(
            "the U field has {} components, not a multiple of three",
            components.len()
        ));
    }
    Ok(components
        .chunks(3)
        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
        .collect())
}

/// The case dictionaries, keyed by their path inside the case directory.
fn case_files() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "system/blockMeshDict",
            r#"FoamFile { version 2.0; format ascii; class dictionary; object blockMeshDict; }
scale 1;
vertices
(
    (0    0     0)
    (0.1  0     0)
    (0.1  0.01  0)
    (0    0.01  0)
    (0    0     0.001)
    (0.1  0     0.001)
    (0.1  0.01  0.001)
    (0    0.01  0.001)
);
blocks
(
    hex (0 1 2 3 4 5 6 7) (40 40 1) simpleGrading (1 1 1)
);
edges ();
boundary
(
    inlet  { type cyclic; neighbourPatch outlet; faces ((0 4 7 3)); }
    outlet { type cyclic; neighbourPatch inlet;  faces ((1 2 6 5)); }
    bottom { type wall; faces ((0 1 5 4)); }
    top    { type wall; faces ((3 7 6 2)); }
    frontAndBack { type empty; faces ((0 3 2 1) (4 5 6 7)); }
);
"#,
        ),
        (
            "system/controlDict",
            r#"FoamFile { version 2.0; format ascii; class dictionary; object controlDict; }
application     icoFoam;
startFrom       startTime;
startTime       0;
stopAt          endTime;
endTime         20;
deltaT          0.01;
writeControl    timeStep;
writeInterval   1000;
purgeWrite      0;
writeFormat     ascii;
writePrecision  10;
writeCompression off;
timeFormat      general;
timePrecision   6;
runTimeModifiable false;
"#,
        ),
        (
            "system/fvSchemes",
            r#"FoamFile { version 2.0; format ascii; class dictionary; object fvSchemes; }
ddtSchemes { default Euler; }
gradSchemes { default Gauss linear; }
divSchemes { default none; div(phi,U) Gauss linear; }
laplacianSchemes { default Gauss linear corrected; }
interpolationSchemes { default linear; }
snGradSchemes { default corrected; }
"#,
        ),
        (
            "system/fvSolution",
            r#"FoamFile { version 2.0; format ascii; class dictionary; object fvSolution; }
solvers
{
    p
    {
        solver          GAMG;
        smoother        GaussSeidel;
        tolerance       1e-10;
        relTol          0.01;
    }
    pFinal
    {
        $p;
        relTol          0;
    }
    U
    {
        solver          smoothSolver;
        smoother        symGaussSeidel;
        tolerance       1e-10;
        relTol          0.01;
    }
    UFinal
    {
        $U;
        relTol          0;
    }
}
PISO
{
    nCorrectors              2;
    nNonOrthogonalCorrectors 0;
    pRefCell                 0;
    pRefValue                0;
}
"#,
        ),
        (
            "constant/transportProperties",
            r#"FoamFile { version 2.0; format ascii; class dictionary; object transportProperties; }
transportModel  Newtonian;
nu              [0 2 -1 0 0 0 0] 1e-05;
"#,
        ),
        (
            "constant/turbulenceProperties",
            r#"FoamFile { version 2.0; format ascii; class dictionary; object turbulenceProperties; }
simulationType  laminar;
"#,
        ),
        (
            "0/U",
            r#"FoamFile { version 2.0; format ascii; class volVectorField; object U; }
dimensions      [0 1 -1 0 0 0 0];
internalField   uniform (0 0 0);
boundaryField
{
    inlet  { type cyclic; }
    outlet { type cyclic; }
    bottom { type noSlip; }
    top
    {
        type            movingWallVelocity;
        value           uniform (0.01 0 0);
    }
    frontAndBack { type empty; }
}
"#,
        ),
        (
            "0/p",
            r#"FoamFile { version 2.0; format ascii; class volScalarField; object p; }
dimensions      [0 2 -2 0 0 0 0];
internalField   uniform 0;
boundaryField
{
    inlet  { type cyclic; }
    outlet { type cyclic; }
    bottom { type zeroGradient; }
    top    { type zeroGradient; }
    frontAndBack { type empty; }
}
"#,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_couette_solution_is_linear_in_the_height() {
        // u = U y / h is independent of the viscosity; Re only decides how fast it is reached.
        let mid = WALL_VELOCITY_M_S * (CHANNEL_HEIGHT_M / 2.0) / CHANNEL_HEIGHT_M;
        assert!((mid - WALL_VELOCITY_M_S / 2.0).abs() < 1e-15);
        let reynolds = WALL_VELOCITY_M_S * CHANNEL_HEIGHT_M / KINEMATIC_VISCOSITY_M2_S;
        assert!((reynolds - 10.0).abs() < 1e-12);
        // The transient diffusion time is h²/ν = 10 s, well inside the 20 s end time.
        let diffusion_time = CHANNEL_HEIGHT_M * CHANNEL_HEIGHT_M / KINEMATIC_VISCOSITY_M2_S;
        assert!((diffusion_time - 10.0).abs() < 1e-9);
        assert!(diffusion_time < END_TIME_S);
        // The convective Courant number must stay below one for the PISO loop; icoFoam treats
        // the viscous term implicitly, so it imposes no separate step limit here.
        let cell = CHANNEL_HEIGHT_M / CELLS_Y as f64;
        let courant = WALL_VELOCITY_M_S * TIME_STEP_S / cell;
        assert!(courant > 0.0 && courant < 1.0, "Courant number {courant}");
    }

    #[test]
    fn the_field_parser_reads_a_non_uniform_vector_list() -> Result<(), Box<dyn std::error::Error>>
    {
        let field = "dimensions [0 1 -1 0 0 0 0];\ninternalField   nonuniform List<vector> \n3\n(\n(1 0 0)\n(2 0.5 0)\n(-3 0 1e-2)\n)\n;\n";
        let vectors = parse_uniform_field(field).map_err(std::io::Error::other)?;
        assert_eq!(vectors.len(), 3);
        assert_eq!(vectors[1], [2.0, 0.5, 0.0]);
        assert_eq!(vectors[2], [-3.0, 0.0, 0.01]);
        assert!(parse_uniform_field("internalField uniform (0 0 0);").is_err());
        assert_eq!(format_time(20.0), "20");
        assert_eq!(format_time(0.5), "0.5");
        Ok(())
    }

    #[test]
    fn a_control_dict_names_its_application() {
        assert_eq!(
            application("application icoFoam;\n"),
            Some("icoFoam".into())
        );
        assert_eq!(
            application("\napplication     pisoFoam;   // solver\n"),
            Some("pisoFoam".into())
        );
        assert_eq!(application("// application prose\n"), None);
        assert_eq!(application("application;\n"), None);
        assert_eq!(application("startFrom startTime;\n"), None);
    }

    #[test]
    fn case_paths_stay_inside_the_case_directory() {
        assert!(is_case_path("system/controlDict"));
        assert!(is_case_path("0/U"));
        assert!(!is_case_path(""));
        assert!(!is_case_path("/etc/passwd"));
        assert!(!is_case_path("../escape"));
        assert!(!is_case_path("system/../../escape"));
        assert!(!is_case_path("system//controlDict"));
        assert!(!is_case_path("system\\controlDict"));
    }

    #[test]
    fn a_submitted_case_meshes_and_solves() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: OpenFOAM is not installed in this environment");
            return Ok(());
        }
        // The benchmark's own case, run to 2 s instead of 20: the same dictionaries, a shorter job.
        let files: Vec<(String, String)> = example_case()
            .into_iter()
            .map(|(path, text)| {
                let text = if path == "system/controlDict" {
                    text.replace("endTime         20;", "endTime         2;")
                        .replace("writeInterval   1000;", "writeInterval   200;")
                } else {
                    text
                };
                (path, text)
            })
            .collect();
        let job = run_case(&files, Duration::from_secs(300)).map_err(std::io::Error::other)?;
        assert_eq!(job.application, "icoFoam");
        assert_eq!(job.tools.len(), 2, "blockMesh then icoFoam");
        assert_eq!(job.tools[0].tool, "blockMesh");
        assert_eq!(job.tools[1].exit_code, Some(0));
        assert_eq!(job.cells, Some(1600));
        let names: Vec<&str> = job.files.iter().map(|file| file.name.as_str()).collect();
        assert!(names.contains(&"2/U"), "written: {names:?}");
        assert!(
            !names.iter().any(|name| name.starts_with("log.")),
            "the tool logs are excluded: {names:?}"
        );
        assert!(job.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn a_case_without_a_control_dict_or_with_a_bad_path_is_refused() {
        let refusal = run_case(&[("0/U".into(), "".into())], Duration::from_secs(5));
        assert!(refusal.map(|_| ()).err().is_some());
        let control = example_case()
            .into_iter()
            .find(|(path, _)| path == "system/controlDict")
            .map(|(_, text)| text)
            .unwrap_or_default();
        let escape = run_case(
            &[
                ("system/controlDict".into(), control),
                ("../x".into(), "".into()),
            ],
            Duration::from_secs(5),
        );
        assert!(escape.map(|_| ()).err().is_some());
    }

    #[test]
    fn benchmark_runs_when_openfoam_is_installed() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: OpenFOAM is not installed in this environment");
            return Ok(());
        }
        let result =
            run_couette_benchmark(Duration::from_secs(300)).map_err(std::io::Error::other)?;
        assert_eq!(result.cells, 1600);
        assert_eq!(result.profile_u_m_s.len(), CELLS_Y);
        assert!(
            result.error_percent < 1e-5,
            "the profile departs from U y / h by {:.3e}%",
            result.error_percent
        );
        assert!(
            result.solver_version.starts_with('v'),
            "{}",
            result.solver_version
        );
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }
}
