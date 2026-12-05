//! Real SU2 benchmark adapter, running `SU2_CFD`.
//!
//! SU2 is a finite-volume CFD suite. This adapter generates a two-dimensional duct whose floor turns
//! through 10° into a compression ramp, writes the mesh in SU2's ASCII format, sets
//! `REF_DIMENSIONALIZATION= DIMENSIONAL` so the solver works in SI units, and runs the real
//! `SU2_CFD` Euler solver at Mach 2.
//!
//! The ramp turns a supersonic stream, so an oblique shock stands on the corner and the pressure
//! behind it is given exactly by the θ–β–M relation and the normal-shock jump condition. Both are
//! solved here from the Mach number and ramp angle alone; nothing is read back from SU2. The
//! comparison is made on the ramp face over the stretch that is still free of the reflection of
//! that shock from the opposite wall, which arrives at
//! `x = RAMP_START + DUCT_HEIGHT / tan β` ≈ 3.47 m.
//!
//! Discovery: `ATLAS_SU2` names the SU2 installation prefix (the directory holding
//! `bin/SU2_CFD`), the binary itself, or `SU2_CFD` on `PATH`.

use crate::process::{output_with_timeout, provenance};
use serde::Serialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Ratio of specific heats for air.
const GAMMA: f64 = 1.4;
const MACH: f64 = 2.0;
/// Ramp deflection, in degrees.
const RAMP_ANGLE_DEG: f64 = 10.0;
/// Height of the duct above the ramp.
const DUCT_HEIGHT_M: f64 = 1.2;
/// Where the floor starts turning into the ramp.
const RAMP_START_M: f64 = 2.0;
const DOMAIN_LENGTH_M: f64 = 9.0;
const CELLS_X: usize = 180;
const CELLS_Y: usize = 60;
const FREESTREAM_PRESSURE_PA: f64 = 101_325.0;
const FREESTREAM_TEMPERATURE_K: f64 = 288.15;
const ITERATIONS: u64 = 4_000;
const CFL: f64 = 10.0;
/// Stretch of the ramp sampled for the comparison: past the corner, and before the shock reflected
/// from the opposite wall returns to the ramp.
const WINDOW_START_M: f64 = 2.2;
const WINDOW_END_M: f64 = 3.2;

/// Verified result of one real SU2 run.
#[derive(Debug, Clone, Serialize)]
pub struct Su2Benchmark {
    /// SU2 release, read from the solver's own banner.
    pub solver_version: String,
    /// The `SU2_CFD` executable that was run.
    pub executable: String,
    pub mesh_nodes: u64,
    pub mesh_cells: u64,
    pub mach: f64,
    pub ramp_angle_deg: f64,
    pub duct_height_m: f64,
    pub freestream_pressure_pa: f64,
    pub freestream_temperature_k: f64,
    pub iterations: u64,
    pub cfl_number: f64,
    /// Oblique-shock angle from the θ–β–M relation, in degrees.
    pub shock_angle_deg: f64,
    /// Normal Mach number ahead of the shock, `M sin β`.
    pub normal_mach: f64,
    /// Ramp-face nodes inside the sampled stretch.
    pub sampled_nodes: usize,
    /// Mean ramp-face pressure SU2 computed, in pascals.
    pub simulated_pressure_pa: f64,
    /// That pressure over the freestream pressure.
    pub simulated_pressure_ratio: f64,
    /// `1 + 2γ/(γ+1) · (M sin β)² − 1)`, the exact pressure ratio.
    pub exact_pressure_ratio: f64,
    /// `|simulated − exact|` as a percentage of the exact ratio.
    pub error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the case files and the sampled pressures.
    pub provenance_hash: String,
}

/// The `SU2_CFD` executable, when an installation is present.
#[must_use]
pub fn discover_executable() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_SU2") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
        let binary = path.join("bin").join("SU2_CFD");
        if binary.is_file() {
            return Some(binary);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join("SU2_CFD"))
        .find(|candidate| candidate.is_file())
}

/// The `SU2_CFD` executable and its release, when SU2 answers.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let executable = discover_executable()?;
    let version = solver_version(&executable).ok()?;
    Some((executable, version))
}

/// Detected SU2 release, or an error naming the missing installation.
pub fn probe_version() -> Result<String, String> {
    let executable = discover_executable()
        .ok_or("SU2 is not installed: put SU2_CFD on PATH or set ATLAS_SU2")?;
    solver_version(&executable)
}

/// The release from `SU2_CFD --help`, which starts `SU2 v8.5.0 "Harrier", The Open-Source CFD
/// Code`. Running the solver with no argument prints no banner, so `--help` is the only cheap
/// answer.
fn solver_version(executable: &Path) -> Result<String, String> {
    let mut command = Command::new(executable);
    command.arg("--help");
    let outcome = output_with_timeout(command, Duration::from_secs(20))?;
    let text = String::from_utf8_lossy(&outcome.stdout);
    let release = text
        .split_whitespace()
        .find_map(|token| token.strip_prefix('v'))
        .filter(|token| token.starts_with(|character: char| character.is_ascii_digit()))
        .map(str::to_string)
        .ok_or_else(|| format!("cannot read the SU2 release from: {}", text.trim()))?;
    Ok(release)
}

/// `β` from the θ–β–M relation for the test Mach number and ramp angle, in radians.
///
/// The relation is `tan θ = 2 cot β (M² sin²β − 1) / (M² (γ + cos 2β) + 2)`. `θ(β)` rises from zero
/// at the Mach angle to a maximum and falls back to zero at 90°, so bisecting between the Mach
/// angle and 90° lands on the weak, attached solution.
fn shock_angle() -> Result<f64, String> {
    let theta = RAMP_ANGLE_DEG.to_radians();
    let mach_angle = (1.0 / MACH).asin();
    let residual = |beta: f64| {
        let sin_beta = MACH * beta.sin();
        (theta.tan()
            - 2.0 / beta.tan() * (sin_beta * sin_beta - 1.0)
                / (MACH * MACH * (GAMMA + (2.0 * beta).cos()) + 2.0))
            / (1.0 + theta.tan().abs())
    };
    // Bracket the first sign change past the Mach angle. Scanning is needed because `θ(β)` falls
    // back to zero at 90°, so the residual is positive again at the upper end and cannot be used as
    // the bracket itself.
    let mut low = mach_angle;
    let mut high = None;
    for step in 1..=1_000 {
        let beta =
            mach_angle + (std::f64::consts::FRAC_PI_2 - mach_angle) * f64::from(step) / 1_000.0;
        if residual(beta) <= 0.0 {
            high = Some(beta);
            break;
        }
        low = beta;
    }
    let mut high = high.ok_or_else(|| {
        format!("the θ–β–M relation has no attached solution at M = {MACH} and {RAMP_ANGLE_DEG}°")
    })?;
    for _ in 0..200 {
        let middle = 0.5 * (low + high);
        if residual(middle) > 0.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    let beta = 0.5 * (low + high);
    if residual(beta).abs() > 1e-12 {
        return Err(format!(
            "the shock-angle solve did not converge: residual {:.3e}",
            residual(beta)
        ));
    }
    Ok(beta)
}

/// Exact pressure ratio across the oblique shock, `p2 / p1`.
fn exact_pressure_ratio(beta: f64) -> f64 {
    let normal_mach = MACH * beta.sin();
    1.0 + 2.0 * GAMMA / (GAMMA + 1.0) * (normal_mach * normal_mach - 1.0)
}

/// Floor height at `x`, in metres: flat, then the ramp.
fn floor_height(x: f64) -> f64 {
    (x - RAMP_START_M).max(0.0) * RAMP_ANGLE_DEG.to_radians().tan()
}

/// A written mesh and the size of the case it describes.
struct Mesh {
    text: String,
    nodes: u64,
    cells: u64,
}

/// Build the duct mesh in SU2's ASCII format.
///
/// Two details of that format are not in the SU2 documentation and are needed for the file to be
/// read: an element line starts with the VTK element type and carries no element id or node count,
/// and a node line is a bare `x y` pair with no id.
fn mesh() -> Mesh {
    let mut xs: Vec<f64> = (0..=CELLS_X)
        .map(|index| DOMAIN_LENGTH_M * index as f64 / CELLS_X as f64)
        .collect();
    if let Some(slot) = xs.iter_mut().find(|x| (**x - RAMP_START_M).abs() < 1e-12) {
        *slot = RAMP_START_M;
    } else {
        xs.push(RAMP_START_M);
        xs.sort_by(|left, right| left.total_cmp(right));
    }
    xs.dedup_by(|left, right| (*left - *right).abs() < 1e-12);

    let nodes_per_column = CELLS_Y + 1;
    let mut points = Vec::with_capacity(xs.len() * nodes_per_column);
    for x in &xs {
        let floor = floor_height(*x);
        for row in 0..nodes_per_column {
            // Cosine clustering towards both walls, so the shock is resolved near the floor.
            let fraction = 0.5 * (1.0 - (std::f64::consts::PI * row as f64 / CELLS_Y as f64).cos());
            points.push((*x, floor + fraction * DUCT_HEIGHT_M));
        }
    }

    let node = |column: usize, row: usize| column * nodes_per_column + row;
    let mut triangles = Vec::with_capacity(2 * (xs.len() - 1) * CELLS_Y);
    for column in 0..xs.len() - 1 {
        for row in 0..CELLS_Y {
            let (a, b) = (node(column, row), node(column + 1, row));
            let (c, d) = (node(column + 1, row + 1), node(column, row + 1));
            triangles.push((a, b, c));
            triangles.push((a, c, d));
        }
    }

    let mut ramp = Vec::new();
    let mut floor = Vec::new();
    for (column, x) in xs.iter().enumerate().take(xs.len() - 1) {
        let edge = (node(column, 0), node(column + 1, 0));
        if *x >= RAMP_START_M - 1e-12 {
            ramp.push(edge);
        } else {
            floor.push(edge);
        }
    }
    let top: Vec<(usize, usize)> = (0..xs.len() - 1)
        .map(|column| (node(column, CELLS_Y), node(column + 1, CELLS_Y)))
        .collect();
    let inlet: Vec<(usize, usize)> = (0..CELLS_Y)
        .map(|row| (node(0, row), node(0, row + 1)))
        .collect();
    let outlet: Vec<(usize, usize)> = (0..CELLS_Y)
        .map(|row| (node(xs.len() - 1, row), node(xs.len() - 1, row + 1)))
        .collect();

    let mut text = String::with_capacity(1 << 20);
    text.push_str("NDIME= 2\n");
    text.push_str(&format!("NELEM= {}\n", triangles.len()));
    for (first, second, third) in &triangles {
        text.push_str(&format!("5 {first} {second} {third}\n"));
    }
    text.push_str(&format!("NPOIN= {}\n", points.len()));
    for (x, y) in &points {
        text.push_str(&format!("{x:.12} {y:.12}\n"));
    }
    let markers = [
        ("ramp", &ramp),
        ("floor", &floor),
        ("top", &top),
        ("inlet", &inlet),
        ("outlet", &outlet),
    ];
    text.push_str(&format!("NMARK= {}\n", markers.len()));
    for (tag, edges) in markers {
        text.push_str(&format!("MARKER_TAG= {tag}\n"));
        text.push_str(&format!("MARKER_ELEM= {}\n", edges.len()));
        for (first, second) in edges {
            text.push_str(&format!("3 {first} {second}\n"));
        }
    }
    Mesh {
        nodes: points.len() as u64,
        cells: triangles.len() as u64,
        text,
    }
}

/// The SU2 configuration for the ramp case.
fn config_text() -> String {
    format!(
        "SOLVER= EULER\n\
         MATH_PROBLEM= DIRECT\n\
         KIND_TURB_MODEL= NONE\n\
         RESTART_SOL= NO\n\
         % Work in SI units, so the output needs no de-non-dimensionalisation.\n\
         REF_DIMENSIONALIZATION= DIMENSIONAL\n\
         GAMMA_VALUE= {GAMMA}\n\
         GAS_CONSTANT= 287.058\n\
         MACH_NUMBER= {MACH}\n\
         AOA= 0.0\n\
         SIDESLIP_ANGLE= 0.0\n\
         FREESTREAM_PRESSURE= {FREESTREAM_PRESSURE_PA}\n\
         FREESTREAM_TEMPERATURE= {FREESTREAM_TEMPERATURE_K}\n\
         FREESTREAM_TEMPERATURE_VE= {FREESTREAM_TEMPERATURE_K}\n\
         MARKER_EULER= ( ramp, floor, top )\n\
         MARKER_FAR= ( inlet, outlet )\n\
         MARKER_PLOTTING= ( ramp )\n\
         MARKER_MONITORING= ( ramp )\n\
         NUM_METHOD_GRAD= WEIGHTED_LEAST_SQUARES\n\
         CONV_NUM_METHOD_FLOW= ROE\n\
         CFL_NUMBER= {CFL}\n\
         ITER= {ITERATIONS}\n\
         CONV_RESIDUAL_MINVAL= -10\n\
         SCREEN_OUTPUT= (INNER_ITER, RMS_DENSITY)\n\
         OUTPUT_FILES= (RESTART_ASCII, SURFACE_CSV)\n\
         VOLUME_OUTPUT= (PRIMITIVE)\n\
         MESH_FILENAME= ramp.su2\n\
         MESH_FORMAT= SU2\n\
         CONV_FILENAME= history\n\
         RESTART_FILENAME= restart\n\
         SURFACE_FILENAME= surface\n"
    )
}

/// Build the mesh, run `SU2_CFD` and compare the ramp pressure with the exact shock relation.
pub fn run_ramp_benchmark(timeout: Duration) -> Result<Su2Benchmark, String> {
    let (executable, version) =
        available().ok_or("SU2 is not installed: put SU2_CFD on PATH or set ATLAS_SU2")?;
    let beta = shock_angle()?;
    let exact_ratio = exact_pressure_ratio(beta);
    let mesh = mesh();
    let config = config_text();

    let started = Instant::now();
    let workspace = env::temp_dir().join(format!(
        "atlas-su2-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    fs::write(workspace.join("ramp.su2"), &mesh.text)
        .map_err(|error| format!("cannot write the mesh: {error}"))?;
    fs::write(workspace.join("ramp.cfg"), &config)
        .map_err(|error| format!("cannot write the configuration: {error}"))?;

    run_solver(&executable, &workspace, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let restart = fs::read_to_string(workspace.join("restart.csv"))
        .map_err(|error| format!("SU2 wrote no restart.csv: {error}"))?;
    let solution = parse_restart(&restart)?;
    if solution.is_empty() {
        return Err("SU2's restart.csv holds no nodes".to_string());
    }

    let mut samples = Vec::new();
    let mut sampled_pressures = Vec::new();
    for (x, y, pressure) in &solution {
        if *x > WINDOW_START_M && *x < WINDOW_END_M && (*y - floor_height(*x)).abs() < 1e-6 {
            samples.push(*pressure);
            sampled_pressures.push(format!("{pressure:.6}"));
        }
    }
    if samples.len() < 10 {
        return Err(format!(
            "only {} ramp nodes fall in the {WINDOW_START_M}–{WINDOW_END_M} m window",
            samples.len()
        ));
    }
    let simulated_pressure_pa = samples.iter().sum::<f64>() / samples.len() as f64;
    let simulated_ratio = simulated_pressure_pa / FREESTREAM_PRESSURE_PA;
    let error_percent = (simulated_ratio - exact_ratio).abs() / exact_ratio * 100.0;

    let mut digests: Vec<&[u8]> = vec![config.as_bytes(), mesh.text.as_bytes()];
    for value in &sampled_pressures {
        digests.push(value.as_bytes());
    }

    let benchmark = Su2Benchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        mesh_nodes: mesh.nodes,
        mesh_cells: mesh.cells,
        mach: MACH,
        ramp_angle_deg: RAMP_ANGLE_DEG,
        duct_height_m: DUCT_HEIGHT_M,
        freestream_pressure_pa: FREESTREAM_PRESSURE_PA,
        freestream_temperature_k: FREESTREAM_TEMPERATURE_K,
        iterations: ITERATIONS,
        cfl_number: CFL,
        shock_angle_deg: beta.to_degrees(),
        normal_mach: MACH * beta.sin(),
        sampled_nodes: samples.len(),
        simulated_pressure_pa,
        simulated_pressure_ratio: simulated_ratio,
        exact_pressure_ratio: exact_ratio,
        error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&digests),
    };
    let _ = fs::remove_dir_all(&workspace);
    Ok(benchmark)
}

/// Largest result file the digest reads; a huge solution file is not hashed.
const MAX_HASHED_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// One file a run left behind.
#[derive(Debug, Clone, Serialize)]
pub struct RunArtifact {
    pub name: String,
    pub bytes: u64,
}

/// What one run of a caller-supplied SU2 configuration produced.
///
/// `exit_code` is `SU2_CFD`'s own: a configuration the solver rejects exits non-zero and its error
/// text is in `log`. `history_rows` is the number of iterations SU2 recorded in `history.csv`, so a
/// caller can see the run actually advanced.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigRun {
    pub solver_version: String,
    pub executable: String,
    pub exit_code: Option<i32>,
    pub log: String,
    /// The mesh file name the configuration asked for, echoed back.
    pub mesh_filename: String,
    pub history_rows: usize,
    /// Every file the run left behind, sorted by name.
    pub artifacts: Vec<RunArtifact>,
    pub elapsed_ms: u64,
    /// FNV-1a over the configuration, the mesh and `history.csv`.
    pub provenance_hash: String,
}

/// File name a configuration points SU2 at: the first token of its `MESH_FILENAME` entry.
pub fn mesh_filename(config: &str) -> Option<String> {
    for line in config.lines() {
        // SU2 comments start with `%`, and a configuration is `KEY= value` per line.
        let line = line.split('%').next().unwrap_or_default();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("MESH_FILENAME") {
            continue;
        }
        let token = value.split_whitespace().next()?.trim_matches('"');
        if !token.is_empty() {
            return Some(token.to_string());
        }
    }
    None
}

/// Whether `name` is a bare file name that stays inside the job directory.
///
/// The name comes from the caller's configuration, so it is checked before it is joined to a
/// directory: `../` or an absolute path would otherwise write outside the run's own workdir.
#[must_use]
pub fn is_local_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.eq_ignore_ascii_case("job.cfg")
}

/// Run a caller-supplied configuration and mesh through `SU2_CFD` and return what it wrote.
///
/// The configuration is written verbatim as `job.cfg` and run as `SU2_CFD job.cfg`, exactly as it
/// would be by hand; the mesh is written under the name the configuration itself names. A
/// configuration SU2 rejects is still a completed run, so its non-zero exit code is returned rather
/// than turned into an error; only a missing binary or an unstartable process returns `Err`.
pub fn run_config(
    config: &str,
    mesh: &str,
    mesh_filename: &str,
    timeout: Duration,
) -> Result<ConfigRun, String> {
    if !is_local_filename(mesh_filename) {
        return Err(format!(
            "the configuration's MESH_FILENAME `{mesh_filename}` is not a bare file name"
        ));
    }
    let (executable, version) =
        available().ok_or("SU2 is not installed: put SU2_CFD on PATH or set ATLAS_SU2")?;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let workspace = env::temp_dir().join(format!("atlas-su2-job-{}-{unique}", std::process::id()));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    fs::write(workspace.join("job.cfg"), config)
        .map_err(|error| format!("cannot write the configuration: {error}"))?;
    fs::write(workspace.join(mesh_filename), mesh)
        .map_err(|error| format!("cannot write the mesh: {error}"))?;

    let started = Instant::now();
    let exit_code = match run_case(&executable, &workspace, timeout) {
        Ok(exit_code) => exit_code,
        Err(error) => {
            let _ = fs::remove_dir_all(&workspace);
            return Err(error);
        }
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let log = fs::read_to_string(workspace.join("log.SU2_CFD")).unwrap_or_default();
    let mut artifacts: Vec<RunArtifact> = Vec::new();
    let mut history = Vec::new();
    if let Ok(entries) = fs::read_dir(&workspace) {
        for entry in entries.filter_map(Result::ok) {
            if !entry.path().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "job.cfg" || name == mesh_filename || name == "log.SU2_CFD" {
                continue;
            }
            let bytes = entry.metadata().map_or(0, |metadata| metadata.len());
            if name == "history.csv"
                && bytes <= MAX_HASHED_FILE_BYTES
                && let Ok(contents) = fs::read(entry.path())
            {
                history = contents;
            }
            artifacts.push(RunArtifact { name, bytes });
        }
    }
    artifacts.sort_by(|left, right| left.name.cmp(&right.name));
    let history_rows = String::from_utf8_lossy(&history)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
        .saturating_sub(1);
    let _ = fs::remove_dir_all(&workspace);

    Ok(ConfigRun {
        solver_version: version,
        executable: executable.display().to_string(),
        exit_code,
        log,
        mesh_filename: mesh_filename.to_string(),
        history_rows,
        artifacts,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[config.as_bytes(), mesh.as_bytes(), &history]),
    })
}

/// Run `SU2_CFD job.cfg` in `case`, returning the solver's exit code.
///
/// The output goes to a file rather than a pipe: SU2 prints a line per iteration, which would fill
/// a pipe buffer and stall the solver before it finished.
fn run_case(executable: &Path, case: &Path, timeout: Duration) -> Result<Option<i32>, String> {
    let log_path = case.join("log.SU2_CFD");
    let log =
        fs::File::create(&log_path).map_err(|error| format!("cannot create SU2's log: {error}"))?;
    let errors = log
        .try_clone()
        .map_err(|error| format!("cannot duplicate SU2's log handle: {error}"))?;

    let mut command = Command::new(executable);
    command.arg("job.cfg").current_dir(case);
    if let Some(directory) = executable.parent() {
        let mut search = directory.as_os_str().to_owned();
        if let Some(existing) = env::var_os("PATH") {
            search.push(":");
            search.push(existing);
        }
        command.env("PATH", search);
    }
    let mut child = command
        .stdout(log)
        .stderr(errors)
        .spawn()
        .map_err(|error| format!("cannot start SU2_CFD: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code()),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("SU2_CFD exceeded {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(format!("cannot wait for SU2_CFD: {error}")),
        }
    }
}

/// Run `SU2_CFD` in the case directory, writing its output to `log.SU2_CFD`.
///
/// The log goes to a file rather than a pipe: SU2 prints a line per iteration, which fills a pipe
/// buffer and would stall the solver before it finished.
fn run_solver(executable: &Path, case: &Path, timeout: Duration) -> Result<(), String> {
    let log_path = case.join("log.SU2_CFD");
    let log =
        fs::File::create(&log_path).map_err(|error| format!("cannot create SU2's log: {error}"))?;
    let errors = log
        .try_clone()
        .map_err(|error| format!("cannot duplicate SU2's log handle: {error}"))?;

    let mut command = Command::new(executable);
    command.arg("ramp.cfg").current_dir(case);
    if let Some(directory) = executable.parent() {
        let mut search = directory.as_os_str().to_owned();
        if let Some(existing) = env::var_os("PATH") {
            search.push(":");
            search.push(existing);
        }
        command.env("PATH", search);
    }
    let mut child = command
        .stdout(log)
        .stderr(errors)
        .spawn()
        .map_err(|error| format!("cannot start SU2_CFD: {error}"))?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("SU2_CFD exceeded {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(format!("cannot wait for SU2_CFD: {error}")),
        }
    };
    if status.success() {
        return Ok(());
    }
    let text = fs::read_to_string(&log_path).unwrap_or_default();
    let message = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty() && !line.contains("MPI_ABORT"))
        .unwrap_or("no output")
        .to_string();
    Err(format!("SU2_CFD failed with {status}: {message}"))
}

/// Parse SU2's `restart.csv`: `PointID, x, y, Density, Momentum_x, Momentum_y, Energy`.
///
/// The file holds the conservative variables, so the static pressure follows from the ideal-gas
/// relation `p = (γ−1)(E − |m|² / 2ρ)`.
fn parse_restart(text: &str) -> Result<Vec<(f64, f64, f64)>, String> {
    let mut lines = text.lines();
    let header = lines
        .next()
        .ok_or("SU2's restart.csv is empty")?
        .to_ascii_lowercase();
    let columns: Vec<&str> = header
        .split(',')
        .map(|column| column.trim().trim_matches('"'))
        .collect();
    let index_of = |name: &str| {
        columns
            .iter()
            .position(|column| *column == name)
            .ok_or_else(|| format!("SU2's restart.csv has no {name} column"))
    };
    let (x_column, y_column) = (index_of("x")?, index_of("y")?);
    let density_column = index_of("density")?;
    let momentum_x_column = index_of("momentum_x")?;
    let momentum_y_column = index_of("momentum_y")?;
    let energy_column = index_of("energy")?;

    let mut out = Vec::new();
    for (number, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        let value = |column: usize, name: &str| -> Result<f64, String> {
            fields
                .get(column)
                .ok_or_else(|| format!("row {} has no {name}", number + 2))?
                .trim()
                .parse::<f64>()
                .map_err(|error| format!("row {} has a bad {name}: {error}", number + 2))
        };
        let density = value(density_column, "density")?;
        let momentum_x = value(momentum_x_column, "momentum_x")?;
        let momentum_y = value(momentum_y_column, "momentum_y")?;
        let energy = value(energy_column, "energy")?;
        let kinetic = (momentum_x * momentum_x + momentum_y * momentum_y) / density;
        let pressure = (GAMMA - 1.0) * (energy - 0.5 * kinetic);
        out.push((value(x_column, "x")?, value(y_column, "y")?, pressure));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest case this adapter can run: a unit square split into four triangles.
    const PROBE_MESH: &str = "NDIME= 2\n\
        NPOIN= 6\n\
        0.0 0.0 0\n1.0 0.0 1\n1.0 1.0 2\n0.0 1.0 3\n0.5 0.5 4\n0.5 0.0 5\n\
        NELEM= 4\n\
        5 0 5 1 0\n5 5 2 1 1\n5 2 3 4 2\n5 0 4 3 3\n\
        NMARK= 4\n\
        MARKER_TAG= inlet\nMARKER_ELEM= 1\n3 0 3\n\
        MARKER_TAG= outlet\nMARKER_ELEM= 1\n3 1 2\n\
        MARKER_TAG= wall\nMARKER_ELEM= 2\n3 0 1\n3 2 3\n\
        MARKER_TAG= far\nMARKER_ELEM= 1\n3 4 2\n";

    fn probe_config(iterations: u64) -> String {
        format!(
            "SOLVER= EULER\n\
             MATH_PROBLEM= DIRECT\n\
             KIND_TURB_MODEL= NONE\n\
             RESTART_SOL= NO\n\
             REF_DIMENSIONALIZATION= DIMENSIONAL\n\
             GAMMA_VALUE= 1.4\n\
             GAS_CONSTANT= 287.058\n\
             MACH_NUMBER= 0.5\n\
             AOA= 0.0\n\
             SIDESLIP_ANGLE= 0.0\n\
             FREESTREAM_PRESSURE= 101325.0\n\
             FREESTREAM_TEMPERATURE= 288.15\n\
             FREESTREAM_TEMPERATURE_VE= 288.15\n\
             MARKER_EULER= ( wall )\n\
             MARKER_FAR= ( far, inlet, outlet )\n\
             MARKER_MONITORING= ( wall )\n\
             CONV_NUM_METHOD_FLOW= ROE\n\
             CFL_NUMBER= 5.0\n\
             ITER= {iterations}\n\
             CONV_RESIDUAL_MINVAL= -12\n\
             MESH_FILENAME= mesh.su2\n\
             MESH_FORMAT= SU2\n\
             CONV_FILENAME= history\n\
             OUTPUT_FILES= (RESTART_ASCII, SURFACE_CSV)\n\
             SURFACE_FILENAME= surface\n\
             RESTART_FILENAME= restart\n"
        )
    }

    #[test]
    fn the_mesh_name_comes_from_the_configuration_and_stays_local() -> Result<(), String> {
        assert_eq!(
            mesh_filename("SOLVER= EULER\nMESH_FILENAME= mesh.su2\n"),
            Some("mesh.su2".to_string())
        );
        // SU2 comments start with `%`; a commented-out entry must not be read.
        assert_eq!(mesh_filename("%MESH_FILENAME= old.su2\n"), None);
        assert_eq!(
            mesh_filename("mesh_filename = \"part.su2\"\n"),
            Some("part.su2".to_string())
        );
        assert_eq!(mesh_filename("SOLVER= EULER\n"), None);

        assert!(is_local_filename("mesh.su2"));
        assert!(!is_local_filename("../escape.su2"));
        assert!(!is_local_filename("sub/mesh.su2"));
        assert!(!is_local_filename("/etc/passwd"));
        assert!(!is_local_filename("job.cfg"));
        assert!(!is_local_filename(""));
        Ok(())
    }

    #[test]
    fn a_submitted_configuration_runs_when_su2_is_installed() -> Result<(), String> {
        if discover_executable().is_none() {
            eprintln!("SKIP: SU2_CFD is not installed in this environment");
            return Ok(());
        }
        let config = probe_config(10);
        let run = run_config(&config, PROBE_MESH, "mesh.su2", Duration::from_secs(120))?;
        assert_eq!(run.exit_code, Some(0));
        assert_eq!(run.mesh_filename, "mesh.su2");
        assert!(run.history_rows >= 10, "history rows: {}", run.history_rows);
        let names: Vec<&str> = run.artifacts.iter().map(|a| a.name.as_str()).collect();
        assert!(names.contains(&"history.csv"), "artifacts: {names:?}");
        assert!(run.provenance_hash.starts_with("fnv1a64-"));
        // SU2's CSV output is deterministic, so the digest must not move between two identical
        // runs; the log carries iteration timings and is therefore not hashed.
        let again = run_config(&config, PROBE_MESH, "mesh.su2", Duration::from_secs(120))?;
        assert_eq!(again.provenance_hash, run.provenance_hash);
        Ok(())
    }

    #[test]
    fn a_configuration_su2_rejects_reports_its_exit_code() -> Result<(), String> {
        if discover_executable().is_none() {
            eprintln!("SKIP: SU2_CFD is not installed in this environment");
            return Ok(());
        }
        // Euler solvers only accept slip walls; a heat-flux wall is refused before any iteration.
        let config = probe_config(5).replace("MARKER_EULER= ( wall )", "MARKER_HEATFLUX= ( wall )");
        let run = run_config(&config, PROBE_MESH, "mesh.su2", Duration::from_secs(120))?;
        assert_eq!(run.exit_code, Some(1));
        assert!(
            run.log.contains("slip walls"),
            "the log should carry SU2's own error text: {}",
            &run.log[..run.log.len().min(400)]
        );
        Ok(())
    }

    #[test]
    fn the_shock_relations_reproduce_the_published_tables() -> Result<(), Box<dyn std::error::Error>>
    {
        // Standard oblique-shock table for M = 2 and θ = 10°: β = 39.31°, p2/p1 = 1.7066.
        let beta = shock_angle().map_err(std::io::Error::other)?;
        assert!(
            (beta.to_degrees() - 39.31).abs() < 0.01,
            "β = {:.3}°",
            beta.to_degrees()
        );
        let ratio = exact_pressure_ratio(beta);
        assert!((ratio - 1.7066).abs() < 5e-4, "p2/p1 = {ratio:.5}");
        assert!((MACH * beta.sin() - 1.267).abs() < 5e-3);
        Ok(())
    }

    #[test]
    fn the_mesh_writer_emits_a_consistent_su2_file() -> Result<(), Box<dyn std::error::Error>> {
        let mesh = mesh();
        assert_eq!(mesh.nodes, ((CELLS_X + 1) * (CELLS_Y + 1)) as u64);
        assert_eq!(mesh.cells, (2 * CELLS_X * CELLS_Y) as u64);
        let mut lines = mesh.text.lines();
        assert_eq!(lines.next(), Some("NDIME= 2"));
        let elements: usize = lines
            .next()
            .and_then(|line| line.strip_prefix("NELEM= "))
            .and_then(|value| value.parse().ok())
            .ok_or("no NELEM")?;
        for _ in 0..elements {
            let line = lines.next().ok_or("truncated element block")?;
            let tokens: Vec<&str> = line.split(' ').collect();
            assert_eq!(tokens.len(), 4, "element line {line:?}");
            assert_eq!(tokens[0], "5", "volume elements are VTK triangles");
            for token in &tokens[1..] {
                assert!(token.parse::<usize>().is_ok(), "bad node id {token:?}");
            }
        }
        let points: usize = lines
            .next()
            .and_then(|line| line.strip_prefix("NPOIN= "))
            .and_then(|value| value.parse().ok())
            .ok_or("no NPOIN")?;
        for _ in 0..points {
            let line = lines.next().ok_or("truncated point block")?;
            let tokens: Vec<&str> = line.split(' ').collect();
            assert_eq!(
                tokens.len(),
                2,
                "point line {line:?} must be a bare x y pair"
            );
            assert!(tokens[0].parse::<f64>().is_ok());
            assert!(tokens[1].parse::<f64>().is_ok());
        }
        assert!(mesh.text.contains("MARKER_TAG= ramp"));
        // The reflected shock from the ceiling reaches the ramp at RAMP_START + DUCT_HEIGHT/tanβ,
        // which must be past the sampled window for the comparison to mean anything.
        let beta = shock_angle().map_err(std::io::Error::other)?;
        let reflection = RAMP_START_M + DUCT_HEIGHT_M / beta.tan();
        assert!(
            reflection > WINDOW_END_M,
            "the reflection lands at {reflection:.2} m"
        );
        Ok(())
    }

    #[test]
    fn the_restart_parser_applies_the_ideal_gas_relation() -> Result<(), Box<dyn std::error::Error>>
    {
        // One node of still air at 101325 Pa: E = p/(γ−1) = 253312.5 J/kg.
        let csv = "\"PointID\",\"x\",\"y\",\"Density\",\"Momentum_x\",\"Momentum_y\",\"Energy\"\n\
                   0, 0.0, 0.0, 1.222500, 0.0, 0.0, 253312.5\n";
        let parsed = parse_restart(csv).map_err(std::io::Error::other)?;
        assert_eq!(parsed.len(), 1);
        assert!((parsed[0].2 - FREESTREAM_PRESSURE_PA).abs() < 1.0);
        assert!(parse_restart("").is_err());
        Ok(())
    }

    #[test]
    fn benchmark_runs_when_su2_is_installed() -> Result<(), Box<dyn std::error::Error>> {
        if available().is_none() {
            eprintln!("SKIP: SU2 is not installed in this environment");
            return Ok(());
        }
        let result = run_ramp_benchmark(Duration::from_secs(600)).map_err(std::io::Error::other)?;
        assert!(
            result.error_percent < 1.0,
            "the ramp pressure is {:.3}% from the oblique-shock relation",
            result.error_percent
        );
        assert!(
            result.simulated_pressure_ratio > 1.5 && result.simulated_pressure_ratio < 1.9,
            "ratio {:.4}",
            result.simulated_pressure_ratio
        );
        assert!(result.sampled_nodes >= 10);
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        assert!(!result.solver_version.is_empty());
        Ok(())
    }
}
