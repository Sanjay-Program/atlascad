//! Real Gmsh (`gmsh`) process adapter.
//!
//! This module does not guess at results: it writes a deterministic `.geo` description of a
//! 10 x 10 x 10 mm cube, runs the installed `gmsh` binary in batch mode on a single thread, parses
//! the MSH 2.2 file it wrote, and sums the signed volumes of the tetrahedra. The sum must equal the
//! analytic cube volume, so a passing run proves the process, the file format and the parser agree.
//! It exercises meshing only; it is not a mesh-quality or convergence study. If `gmsh` is absent
//! the caller gets an error and no metrics.
//!
//! The executable is discovered from `ATLAS_GMSH`, then `gmsh` on `PATH`. A rootless installation
//! on Linux needs no package manager: the official `gmsh-4.13.1-Linux64.tgz` from `gmsh.info`
//! extracts to a directory that runs as-is (`conda-forge` also packages it).
//!
//! [`mesh_document_with_geometry`] is the second path: it meshes the active document's own STL
//! surface at the element size the caller asks for, and the tetrahedra it returns are the ones a
//! structural solver runs on.

use crate::process::{output_with_timeout, provenance};
use serde::Serialize;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Cube edge length in mm; the analytic volume is `EDGE_MM^3`.
const EDGE_MM: f64 = 10.0;
/// Target element size bounds in mm. Fixed values keep the generated mesh deterministic.
const ELEMENT_SIZE_MIN_MM: f64 = 2.0;
const ELEMENT_SIZE_MAX_MM: f64 = 4.0;
/// Deepest surface subdivision applied before a requested size is left unmet: 2^6 = 64.
const MAX_REFINE_LEVEL: u32 = 6;

/// Verified result of meshing one document through `gmsh`.
#[derive(Debug, Clone, Serialize)]
pub struct DocumentMesh {
    pub solver_version: String,
    pub executable: String,
    pub nodes: usize,
    pub elements: usize,
    pub tetrahedra: usize,
    pub document_volume_mm3: f64,
    pub mesh_volume_mm3: f64,
    /// `|mesh_volume - document_volume| / document_volume` in percent.
    pub volume_error_percent: f64,
    pub max_dimension_mm: f64,
    pub target_element_mm: f64,
    /// Triangles the surface was subdivided into before meshing.
    pub refined_triangles: usize,
    pub elapsed_ms: u64,
    /// FNV-1a over the document STL and the mesh Gmsh wrote.
    pub provenance_hash: String,
}

/// Tetrahedral volume mesh handed to a downstream solver.
#[derive(Debug, Clone)]
pub struct VolumeMesh {
    /// Node coordinates in millimetres, indexed by the element connectivity below.
    pub coordinates: Vec<[f64; 3]>,
    /// Four node indices per tetrahedron, into `coordinates`.
    pub tetrahedra: Vec<[usize; 4]>,
}

/// Verified result of one real `gmsh` run.
#[derive(Debug, Clone, Serialize)]
pub struct GmshBenchmark {
    pub solver_version: String,
    pub executable: String,
    pub nodes: usize,
    pub elements: usize,
    pub tetrahedra: usize,
    /// Sum of the tetrahedron volumes the solver wrote, in mm^3.
    pub mesh_volume_mm3: f64,
    pub analytic_volume_mm3: f64,
    pub min_tet_volume_mm3: f64,
    pub max_tet_volume_mm3: f64,
    /// `|mesh_volume - analytic_volume| / analytic_volume` in percent.
    pub volume_error_percent: f64,
    /// `1 - volume_error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the `.geo` input and the `.msh` file Gmsh wrote.
    pub provenance_hash: String,
}

/// Find the solver binary: `ATLAS_GMSH` first, then `gmsh` on `PATH`.
#[must_use]
pub fn discover_executable() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_GMSH") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join("gmsh"))
        .find(|candidate| candidate.is_file())
}

/// Detected `gmsh` version, or an error when the solver is absent or does not answer.
pub fn probe_version() -> Result<String, String> {
    let executable =
        discover_executable().ok_or("Gmsh is not installed: put gmsh on PATH or set ATLAS_GMSH")?;
    solver_version(&executable, Duration::from_secs(10))
}

/// Mesh the benchmark cube through the installed solver and check the enclosed volume.
pub fn run_cube_mesh_benchmark(timeout: Duration) -> Result<GmshBenchmark, String> {
    let executable =
        discover_executable().ok_or("Gmsh is not installed: put gmsh on PATH or set ATLAS_GMSH")?;
    let version = solver_version(&executable, timeout)?;
    let geo = cube_geo();

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let workdir = env::temp_dir().join(format!("atlas-gmsh-{}-{unique}", std::process::id()));
    fs::create_dir_all(&workdir)
        .map_err(|error| format!("cannot create the solver workdir: {error}"))?;

    let started = Instant::now();
    let result = run_in_workdir(&executable, &workdir, "cube.geo", "cube.msh", &geo, timeout);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let parsed = result.and_then(|()| {
        let msh = fs::read_to_string(workdir.join("cube.msh"))
            .map_err(|error| format!("Gmsh wrote no mesh file: {error}"))?;
        parse_msh(&msh).ok_or_else(|| "Gmsh's MSH file has no readable tetrahedra".to_string())
    });
    let output = fs::read(workdir.join("cube.msh")).unwrap_or_default();
    let _ = fs::remove_dir_all(&workdir);
    let mesh = parsed?;

    let volumes: Vec<f64> = mesh
        .tetrahedra
        .iter()
        .map(|tet| tet_volume(&mesh, *tet))
        .collect();
    let mesh_volume_mm3: f64 = volumes.iter().sum();
    let analytic_volume_mm3 = EDGE_MM * EDGE_MM * EDGE_MM;
    let volume_error_percent =
        (mesh_volume_mm3 - analytic_volume_mm3).abs() / analytic_volume_mm3 * 100.0;
    let min_tet_volume_mm3 = volumes.iter().copied().fold(f64::INFINITY, f64::min);
    let max_tet_volume_mm3 = volumes.iter().copied().fold(f64::NEG_INFINITY, f64::max);

    Ok(GmshBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        nodes: mesh.nodes,
        elements: mesh.element_count,
        tetrahedra: mesh.tetrahedra.len(),
        mesh_volume_mm3,
        analytic_volume_mm3,
        min_tet_volume_mm3,
        max_tet_volume_mm3,
        volume_error_percent,
        accuracy_score: (1.0 - volume_error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[geo.as_bytes(), output.as_slice()]),
    })
}

/// Node and element counts read from a mesh file, split by dimension.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct MshCounts {
    pub nodes: usize,
    pub elements: usize,
    /// Elements of MSH type 4, the four-node tetrahedra a structural solver can use.
    pub tetrahedra: usize,
}

/// What one run of a caller-supplied `.geo` script produced.
///
/// `exit_code` is `gmsh`'s own: a script with an error exits non-zero, and Gmsh may still write a
/// partial mesh in that case, so the caller must read the exit code rather than the file's presence.
/// `log` is Gmsh's console output, which carries wall-clock timings and is therefore not hashed.
#[derive(Debug, Clone, Serialize)]
pub struct GeoMeshRun {
    pub solver_version: String,
    pub executable: String,
    pub exit_code: Option<i32>,
    pub log: String,
    /// Counts read from the written mesh, or `None` when Gmsh wrote no mesh this parser reads.
    pub counts: Option<MshCounts>,
    pub mesh_bytes: u64,
    pub elapsed_ms: u64,
    /// FNV-1a over the submitted script and the mesh Gmsh wrote.
    pub provenance_hash: String,
}

/// Mesh a caller-supplied `.geo` script with the installed `gmsh` and return what it wrote.
///
/// The script is written to a private work directory as `job.geo` and run as
/// `gmsh -nt 1 -3 -format msh2 -o job.msh job.geo`, exactly as it would be by hand: nothing in the
/// script is interpreted or rewritten. A script Gmsh rejects is still a completed run, so its
/// non-zero exit code is returned instead of being turned into an error; only a missing binary, an
/// unstartable process or a timeout return `Err`.
pub fn run_geo_script(geo: &str, timeout: Duration) -> Result<GeoMeshRun, String> {
    let executable =
        discover_executable().ok_or("Gmsh is not installed: put gmsh on PATH or set ATLAS_GMSH")?;
    let version = solver_version(&executable, timeout)?;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let workdir = env::temp_dir().join(format!("atlas-gmsh-job-{}-{unique}", std::process::id()));
    fs::create_dir_all(&workdir)
        .map_err(|error| format!("cannot create the solver workdir: {error}"))?;

    let stem = "job";
    fs::write(workdir.join(format!("{stem}.geo")), geo)
        .map_err(|error| format!("cannot write the solver geometry: {error}"))?;
    let mut command = Command::new(&executable);
    command
        .arg("-nt")
        .arg("1")
        .arg("-3")
        .arg("-format")
        .arg("msh2")
        .arg("-o")
        .arg(format!("{stem}.msh"))
        .arg(format!("{stem}.geo"))
        .current_dir(&workdir);

    let started = Instant::now();
    let outcome = match output_with_timeout(command, timeout) {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = fs::remove_dir_all(&workdir);
            return Err(error);
        }
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&outcome.stdout),
        String::from_utf8_lossy(&outcome.stderr)
    );
    let mesh = fs::read(workdir.join(format!("{stem}.msh"))).unwrap_or_default();
    let counts = count_msh(&String::from_utf8_lossy(&mesh));
    let _ = fs::remove_dir_all(&workdir);

    Ok(GeoMeshRun {
        solver_version: version,
        executable: executable.display().to_string(),
        exit_code: outcome.status.code(),
        log,
        counts,
        mesh_bytes: mesh.len() as u64,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[geo.as_bytes(), mesh.as_slice()]),
    })
}

/// Count nodes and elements in an MSH 2.2 file, or `None` when it is another format.
///
/// A caller's script can raise `Mesh.MshFileVersion`, so the mesh may not be the 2.2 file this run
/// asked for. Reporting no counts is honest; guessing them from a different layout would not be.
#[must_use]
pub fn count_msh(text: &str) -> Option<MshCounts> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "$MeshFormat" {
        return None;
    }
    if lines.next()?.trim() != "2.2 0 8" {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut counts = MshCounts::default();
    let mut index = 0usize;
    while index < lines.len() {
        match lines[index].trim() {
            "$Nodes" => {
                counts.nodes = lines.get(index + 1)?.trim().parse::<usize>().ok()?;
                index += 2 + counts.nodes;
            }
            "$Elements" => {
                counts.elements = lines.get(index + 1)?.trim().parse::<usize>().ok()?;
                for line in lines.iter().skip(index + 2).take(counts.elements) {
                    if line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|kind| kind.parse().ok())
                        == Some(4)
                    {
                        counts.tetrahedra += 1;
                    }
                }
                index += 2 + counts.elements;
            }
            _ => index += 1,
        }
    }
    Some(counts)
}

fn run_in_workdir(
    executable: &PathBuf,
    workdir: &PathBuf,
    geo_name: &str,
    msh_name: &str,
    geo: &str,
    timeout: Duration,
) -> Result<(), String> {
    fs::write(workdir.join(geo_name), geo)
        .map_err(|error| format!("cannot write the solver geometry: {error}"))?;
    let mut command = Command::new(executable);
    command
        .arg("-nt")
        .arg("1")
        .arg("-3")
        .arg("-format")
        .arg("msh2")
        .arg("-o")
        .arg(msh_name)
        .arg(geo_name)
        .current_dir(workdir);
    let outcome = output_with_timeout(command, timeout)?;
    if !outcome.status.success() {
        return Err(format!(
            "Gmsh failed with {}: {} | {}",
            outcome.status,
            String::from_utf8_lossy(&outcome.stderr).trim(),
            String::from_utf8_lossy(&outcome.stdout).trim()
        ));
    }
    Ok(())
}

/// Mesh a document's exported STL in the solver and compare the enclosed volume with the model.
///
/// The STL is the document's own tessellation, so this is a real geometry-to-mesher binding: the
/// element size follows the model's bounding box and the returned volume is checked against the
/// model volume rather than a fixed reference case. It meshes; it does not solve.
pub fn run_document_mesh(
    stl: &[u8],
    document_volume_mm3: f64,
    target_element_mm: Option<f64>,
    timeout: Duration,
) -> Result<DocumentMesh, String> {
    mesh_document_with_geometry(stl, document_volume_mm3, target_element_mm, timeout)
        .map(|(summary, _)| summary)
}

/// Mesh a document and also return the elements, so a structural solver can run on them.
///
/// This is the same run as [`run_document_mesh`]; the returned [`VolumeMesh`] is exactly the
/// tetrahedra whose summed volume was checked against the model volume.
pub fn mesh_document_with_geometry(
    stl: &[u8],
    document_volume_mm3: f64,
    target_element_mm: Option<f64>,
    timeout: Duration,
) -> Result<(DocumentMesh, VolumeMesh), String> {
    if !document_volume_mm3.is_finite() || document_volume_mm3 <= 0.0 {
        return Err("the document has no positive volume to mesh".to_string());
    }
    let executable =
        discover_executable().ok_or("Gmsh is not installed: put gmsh on PATH or set ATLAS_GMSH")?;
    let version = solver_version(&executable, timeout)?;
    let max_dimension_mm =
        stl_max_dimension(stl).ok_or("the exported STL is not a readable binary STL")?;
    // A caller that names an element size gets exactly that size; otherwise twelve divisions
    // across the largest extent is fine enough to fill the volume with a useful number of
    // tetrahedra without making a large model's meshing time unpredictable. Either way the size
    // used is reported back in `DocumentMesh::target_element_mm`.
    let target_element_mm = match target_element_mm {
        Some(size) if size.is_finite() && size > 0.0 => size,
        Some(_) => {
            return Err(
                "the requested element size must be a positive number of millimetres".to_string(),
            );
        }
        None => (max_dimension_mm / 12.0).max(0.5),
    };
    let geo = document_geo(target_element_mm);

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let workdir = env::temp_dir().join(format!("atlas-gmsh-doc-{}-{unique}", std::process::id()));
    fs::create_dir_all(&workdir)
        .map_err(|error| format!("cannot create the solver workdir: {error}"))?;
    // Gmsh tetrahedralises the STL surface it is given without adding surface points, so a coarse
    // document tessellation would produce a handful of tetrahedra. Subdividing the planar triangles
    // keeps the geometry identical (the volume stays exact) while giving the mesher a usable
    // surface resolution.
    let refined = refine_stl(stl, target_element_mm, 200_000)?;
    let refined_triangles = refined.len();
    fs::write(workdir.join("part.stl"), write_stl(&refined))
        .map_err(|error| format!("cannot write the document STL: {error}"))?;

    let started = Instant::now();
    let result = run_in_workdir(&executable, &workdir, "part.geo", "part.msh", &geo, timeout);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let parsed = result.and_then(|()| {
        let msh = fs::read_to_string(workdir.join("part.msh"))
            .map_err(|error| format!("Gmsh wrote no mesh file: {error}"))?;
        parse_msh(&msh).ok_or_else(|| {
            "Gmsh could not build a volume from the document surface; the model may be open or \
             non-manifold"
                .to_string()
        })
    });
    let output = fs::read(workdir.join("part.msh")).unwrap_or_default();
    let _ = fs::remove_dir_all(&workdir);
    let mesh = parsed?;

    let volumes: Vec<f64> = mesh
        .tetrahedra
        .iter()
        .map(|tet| tet_volume(&mesh, *tet))
        .collect();
    let mesh_volume_mm3: f64 = volumes.iter().sum();
    let volume_error_percent =
        (mesh_volume_mm3 - document_volume_mm3).abs() / document_volume_mm3 * 100.0;

    let summary = DocumentMesh {
        solver_version: version,
        executable: executable.display().to_string(),
        nodes: mesh.nodes,
        elements: mesh.element_count,
        tetrahedra: mesh.tetrahedra.len(),
        document_volume_mm3,
        mesh_volume_mm3,
        volume_error_percent,
        max_dimension_mm,
        target_element_mm,
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash: provenance(&[stl, output.as_slice()]),
        refined_triangles,
    };
    let geometry = VolumeMesh {
        coordinates: mesh.coordinates,
        tetrahedra: mesh.tetrahedra,
    };
    Ok((summary, geometry))
}

#[derive(Clone, Copy, Debug)]
struct Triangle {
    vertices: [[f32; 3]; 3],
}

/// Read the triangles of a binary STL. Normals and attributes are dropped; only geometry matters.
fn read_stl(bytes: &[u8]) -> Result<Vec<Triangle>, String> {
    if bytes.len() < 84 {
        return Err("the exported STL is too short to be binary STL".to_string());
    }
    let count = u32::from_le_bytes(
        bytes[80..84]
            .try_into()
            .map_err(|_| "the STL triangle count is unreadable".to_string())?,
    ) as usize;
    let needed = 84usize
        .checked_add(
            count
                .checked_mul(50)
                .ok_or("the STL triangle count overflows")?,
        )
        .ok_or("the STL triangle count overflows")?;
    if bytes.len() < needed {
        return Err(format!(
            "the STL declares {count} triangles but is only {} bytes",
            bytes.len()
        ));
    }
    let mut triangles = Vec::with_capacity(count);
    for index in 0..count {
        let base = 84 + index * 50 + 12;
        let mut vertices = [[0.0f32; 3]; 3];
        for (corner, vertex) in vertices.iter_mut().enumerate() {
            for (axis, coordinate) in vertex.iter_mut().enumerate() {
                let offset = base + corner * 12 + axis * 4;
                let raw = bytes
                    .get(offset..offset + 4)
                    .ok_or("the STL ends inside a triangle")?;
                *coordinate = f32::from_le_bytes(
                    raw.try_into()
                        .map_err(|_| "the STL coordinate is unreadable".to_string())?,
                );
                if !coordinate.is_finite() {
                    return Err("the STL contains a non-finite coordinate".to_string());
                }
            }
        }
        triangles.push(Triangle { vertices });
    }
    if triangles.is_empty() {
        return Err("the STL contains no triangles".to_string());
    }
    Ok(triangles)
}

/// Serialise triangles as a binary STL with zero normals (Gmsh recomputes what it needs).
fn write_stl(triangles: &[Triangle]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(84 + triangles.len() * 50);
    let mut header = [0u8; 80];
    let label = b"AtlasCAD surface subdivided for Gmsh";
    header[..label.len()].copy_from_slice(label);
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
    for triangle in triangles {
        bytes.extend_from_slice(&[0u8; 12]);
        for vertex in triangle.vertices {
            for coordinate in vertex {
                bytes.extend_from_slice(&coordinate.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    bytes
}

/// Split planar triangles until no edge exceeds `max_edge_mm`, up to `cap` triangles.
///
/// Splitting a triangle at its edge midpoints keeps the surface geometrically identical, so a
/// volume computed from the resulting tetrahedra is unchanged; only the resolution improves.
///
/// The subdivision level is chosen once for the whole surface and applied to every triangle.
/// Splitting each triangle on its own would leave T-junctions wherever one triangle halves an edge
/// its neighbour keeps whole: the surface stops being watertight and Gmsh rejects it
/// (`PLC Error: A segment and a facet intersect`). A uniform level halves every shared edge on
/// both of its triangles, so the subdivided surface still closes the same volume.
fn refine_stl(stl: &[u8], max_edge_mm: f64, cap: usize) -> Result<Vec<Triangle>, String> {
    let triangles = read_stl(stl)?;
    let longest = triangles
        .iter()
        .flat_map(|triangle| {
            let [a, b, c] = triangle.vertices;
            [edge_length(a, b), edge_length(b, c), edge_length(c, a)]
        })
        .fold(0.0_f64, f64::max);
    // Each level halves the longest edge, so the level that reaches `max_edge_mm` follows directly
    // from the surface's longest edge. Levels stop at six (a 64-fold reduction) or where the next
    // level would exceed `cap` triangles, leaving the mesher a coarser surface rather than an
    // unbounded allocation.
    let mut level = 0u32;
    while level < MAX_REFINE_LEVEL && longest / 2f64.powi(level as i32) > max_edge_mm {
        let next = level + 1;
        let growing = triangles.len().saturating_mul(4usize.pow(next));
        if growing > cap {
            break;
        }
        level = next;
    }
    let mut refined = Vec::with_capacity(
        triangles
            .len()
            .checked_mul(4usize.pow(level))
            .unwrap_or(cap),
    );
    for triangle in &triangles {
        subdivide_uniform(*triangle, level, &mut refined);
    }
    Ok(refined)
}

/// Split a triangle into four at its edge midpoints, `level` times over.
fn subdivide_uniform(triangle: Triangle, level: u32, out: &mut Vec<Triangle>) {
    if level == 0 {
        out.push(triangle);
        return;
    }
    let [a, b, c] = triangle.vertices;
    let ab = midpoint(a, b);
    let bc = midpoint(b, c);
    let ca = midpoint(c, a);
    for child in [
        Triangle {
            vertices: [a, ab, ca],
        },
        Triangle {
            vertices: [ab, b, bc],
        },
        Triangle {
            vertices: [ca, bc, c],
        },
        Triangle {
            vertices: [ab, bc, ca],
        },
    ] {
        subdivide_uniform(child, level - 1, out);
    }
}

fn edge_length(a: [f32; 3], b: [f32; 3]) -> f64 {
    let dx = f64::from(b[0] - a[0]);
    let dy = f64::from(b[1] - a[1]);
    let dz = f64::from(b[2] - a[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn midpoint(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        (a[0] + b[0]) / 2.0,
        (a[1] + b[1]) / 2.0,
        (a[2] + b[2]) / 2.0,
    ]
}

/// Largest axis-aligned extent of a binary STL, in the file's units (millimetres here).
fn stl_max_dimension(bytes: &[u8]) -> Option<f64> {
    if bytes.len() < 84 {
        return None;
    }
    let triangles = u32::from_le_bytes(bytes.get(80..84)?.try_into().ok()?) as usize;
    if bytes.len() < 84 + triangles.checked_mul(50)? {
        return None;
    }
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for triangle in 0..triangles {
        let base = 84 + triangle * 50 + 12;
        for corner in 0..3 {
            for axis in 0..3 {
                let offset = base + corner * 12 + axis * 4;
                let raw = bytes.get(offset..offset + 4)?;
                let value = f32::from_le_bytes(raw.try_into().ok()?) as f64;
                if !value.is_finite() {
                    return None;
                }
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
    }
    let extent = (0..3)
        .map(|axis| max[axis] - min[axis])
        .fold(0.0_f64, f64::max);
    (extent > 0.0).then_some(extent)
}

fn solver_version(executable: &PathBuf, timeout: Duration) -> Result<String, String> {
    let mut command = Command::new(executable);
    command.arg("--version");
    let outcome = output_with_timeout(command, timeout)?;
    let version = String::from_utf8_lossy(&outcome.stdout).trim().to_string();
    if version.is_empty() {
        return Err("cannot read the Gmsh version".to_string());
    }
    Ok(version)
}

struct Mesh {
    /// Coordinates indexed by the order the node ids first appeared.
    coordinates: Vec<[f64; 3]>,
    /// Tetrahedra as indices into `coordinates`.
    tetrahedra: Vec<[usize; 4]>,
    /// Node count as written by Gmsh.
    nodes: usize,
    /// Total element count including boundary entities.
    element_count: usize,
}

/// Parse the MSH 2.2 sections this adapter needs: `$Nodes` and `$Elements`.
fn parse_msh(text: &str) -> Option<Mesh> {
    let lines: Vec<&str> = text.lines().collect();
    let mut coordinates = Vec::new();
    let mut node_index: HashMap<u64, usize> = HashMap::new();
    let mut tetrahedra = Vec::new();
    let mut element_count = 0usize;

    let mut index = 0usize;
    while index < lines.len() {
        match lines[index].trim() {
            "$Nodes" => {
                let count = lines.get(index + 1)?.trim().parse::<usize>().ok()?;
                for line in lines.iter().skip(index + 2).take(count) {
                    let mut columns = line.split_whitespace();
                    let id = columns.next()?.parse::<u64>().ok()?;
                    let x = columns.next()?.parse::<f64>().ok()?;
                    let y = columns.next()?.parse::<f64>().ok()?;
                    let z = columns.next()?.parse::<f64>().ok()?;
                    node_index.insert(id, coordinates.len());
                    coordinates.push([x, y, z]);
                }
                index += 2 + count;
            }
            "$Elements" => {
                let count = lines.get(index + 1)?.trim().parse::<usize>().ok()?;
                element_count = count;
                for line in lines.iter().skip(index + 2).take(count) {
                    let mut columns = line.split_whitespace();
                    let _id = columns.next()?.parse::<u64>().ok()?;
                    let kind = columns.next()?.parse::<u32>().ok()?;
                    let tags = columns.next()?.parse::<usize>().ok()?;
                    for _ in 0..tags {
                        columns.next()?;
                    }
                    if kind != 4 {
                        continue;
                    }
                    let mut corners = [0usize; 4];
                    for corner in &mut corners {
                        let id = columns.next()?.parse::<u64>().ok()?;
                        *corner = *node_index.get(&id)?;
                    }
                    tetrahedra.push(corners);
                }
                index += 2 + count;
            }
            _ => index += 1,
        }
    }

    let nodes = coordinates.len();
    (!tetrahedra.is_empty()).then_some(Mesh {
        coordinates,
        tetrahedra,
        nodes,
        element_count,
    })
}

/// Absolute volume of a tetrahedron from its four corner coordinates, in mm^3.
fn tet_volume(mesh: &Mesh, tet: [usize; 4]) -> f64 {
    let [a, b, c, d] = tet.map(|corner| mesh.coordinates[corner]);
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let w = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cross = [
        v[1] * w[2] - v[2] * w[1],
        v[2] * w[0] - v[0] * w[2],
        v[0] * w[1] - v[1] * w[0],
    ];
    (u[0] * cross[0] + u[1] * cross[1] + u[2] * cross[2]).abs() / 6.0
}

fn document_geo(target_element_mm: f64) -> String {
    format!(
        "// AtlasCAD Gmsh document meshing\n\
         Merge \"part.stl\";\n\
         Surface Loop(1) = Surface{{:}};\n\
         Volume(1) = {{1}};\n\
         Mesh.CharacteristicLengthMax = {target_element_mm};\n\
         Mesh 3;\n"
    )
}

fn cube_geo() -> String {
    format!(
        "// AtlasCAD Gmsh cube meshing benchmark\n\
         SetFactory(\"OpenCASCADE\");\n\
         Box(1) = {{0, 0, 0, {EDGE_MM}, {EDGE_MM}, {EDGE_MM}}};\n\
         Mesh.CharacteristicLengthMin = {ELEMENT_SIZE_MIN_MM};\n\
         Mesh.CharacteristicLengthMax = {ELEMENT_SIZE_MAX_MM};\n\
         Mesh 3;\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_runs_when_gmsh_is_installed() -> Result<(), Box<dyn std::error::Error>> {
        if discover_executable().is_none() {
            eprintln!("SKIP: gmsh is not installed in this environment");
            return Ok(());
        }
        let result =
            run_cube_mesh_benchmark(Duration::from_secs(60)).map_err(std::io::Error::other)?;
        assert!(!result.solver_version.is_empty());
        assert!(result.nodes > 0);
        assert!(result.tetrahedra > 0);
        assert!(
            result.volume_error_percent < 0.01,
            "meshed volume {} differs from {} by {:.6}%",
            result.mesh_volume_mm3,
            result.analytic_volume_mm3,
            result.volume_error_percent
        );
        assert!(result.min_tet_volume_mm3 > 0.0);
        assert!(result.provenance_hash.starts_with("fnv1a64-"));
        Ok(())
    }

    #[test]
    fn binary_stl_bounds_are_read() -> Result<(), Box<dyn std::error::Error>> {
        let mut stl = vec![0u8; 80];
        stl.extend_from_slice(&1u32.to_le_bytes());
        stl.extend_from_slice(&[0u8; 12]);
        for point in [[0.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]] {
            for coordinate in point {
                stl.extend_from_slice(&coordinate.to_le_bytes());
            }
        }
        stl.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(stl.len(), 134);
        assert_eq!(stl_max_dimension(&stl), Some(10.0));
        assert_eq!(stl_max_dimension(&stl[..100]), None);
        Ok(())
    }

    #[test]
    fn refinement_splits_long_triangles_and_keeps_the_surface()
    -> Result<(), Box<dyn std::error::Error>> {
        let triangle = Triangle {
            vertices: [[0.0, 0.0, 0.0], [12.0, 0.0, 0.0], [0.0, 12.0, 0.0]],
        };
        let stl = write_stl(&[triangle]);
        let refined = refine_stl(&stl, 6.0, 100).map_err(std::io::Error::other)?;
        assert!(refined.len() >= 4, "the 12 mm triangle must be split");
        let longest = refined
            .iter()
            .flat_map(|t| {
                let [a, b, c] = t.vertices;
                [edge_length(a, b), edge_length(b, c), edge_length(c, a)]
            })
            .fold(0.0_f64, f64::max);
        assert!(
            longest <= 6.0 + 1e-6,
            "longest refined edge is {longest} mm"
        );
        let area = |triangles: &[Triangle]| -> f64 {
            triangles
                .iter()
                .map(|t| {
                    let [a, b, c] = t.vertices;
                    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let cross = [
                        ab[1] * ac[2] - ab[2] * ac[1],
                        ab[2] * ac[0] - ab[0] * ac[2],
                        ab[0] * ac[1] - ab[1] * ac[0],
                    ];
                    f64::from(cross[0])
                        .hypot(f64::from(cross[1]))
                        .hypot(f64::from(cross[2]))
                        / 2.0
                })
                .sum()
        };
        assert!((area(&[triangle]) - area(&refined)).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn parser_computes_a_unit_tetrahedron() -> Result<(), Box<dyn std::error::Error>> {
        let msh = "$MeshFormat\n2.2 0 8\n$EndMeshFormat\n\
                   $Nodes\n4\n\
                   1 0 0 0\n2 1 0 0\n3 0 1 0\n4 0 0 1\n$EndNodes\n\
                   $Elements\n1\n1 4 2 0 1 1 2 3 4\n$EndElements\n";
        let mesh = parse_msh(msh).ok_or("the MSH file was not parsed")?;
        assert_eq!(mesh.nodes, 4);
        assert_eq!(mesh.element_count, 1);
        assert_eq!(mesh.tetrahedra.len(), 1);
        let volume = tet_volume(&mesh, mesh.tetrahedra[0]);
        assert!((volume - 1.0 / 6.0).abs() < 1e-12, "volume = {volume}");
        Ok(())
    }

    #[test]
    fn counts_are_read_from_a_mesh_and_another_format_is_not_guessed()
    -> Result<(), Box<dyn std::error::Error>> {
        let msh = "$MeshFormat\n2.2 0 8\n$EndMeshFormat\n\
                   $Nodes\n4\n\
                   1 0 0 0\n2 1 0 0\n3 0 1 0\n4 0 0 1\n$EndNodes\n\
                   $Elements\n2\n\
                   1 4 2 0 1 1 2 3 4\n2 2 2 0 1 1 2\n$EndElements\n";
        let counts = count_msh(msh).ok_or("the MSH 2.2 counts were not read")?;
        assert_eq!(counts.nodes, 4);
        assert_eq!(counts.elements, 2);
        assert_eq!(counts.tetrahedra, 1);
        // MSH 4.1 stores nodes in blocks; reporting 2.2 counts from it would be a guess.
        assert_eq!(count_msh("$MeshFormat\n4.1 0 8\n$EndMeshFormat\n"), None);
        Ok(())
    }

    #[test]
    fn a_submitted_geo_script_meshes_when_gmsh_is_installed()
    -> Result<(), Box<dyn std::error::Error>> {
        if discover_executable().is_none() {
            eprintln!("SKIP: gmsh is not installed in this environment");
            return Ok(());
        }
        let geo = "SetFactory(\"OpenCASCADE\");\nBox(1) = {0, 0, 0, 10, 10, 10};\n\
                   Mesh.CharacteristicLengthMax = 4;\nMesh 3;\n";
        let run = run_geo_script(geo, Duration::from_secs(60)).map_err(std::io::Error::other)?;
        assert_eq!(run.exit_code, Some(0));
        let counts = run.counts.ok_or("gmsh wrote no MSH 2.2 mesh")?;
        assert!(counts.nodes > 0);
        assert!(counts.tetrahedra > 0);
        assert!(run.mesh_bytes > 0);
        assert!(run.provenance_hash.starts_with("fnv1a64-"));
        // Gmsh's console log carries wall-clock times, so the digest must not include it: the same
        // script has to hash the same on a second run.
        let again = run_geo_script(geo, Duration::from_secs(60)).map_err(std::io::Error::other)?;
        assert_eq!(again.provenance_hash, run.provenance_hash);
        Ok(())
    }

    /// Twelve outward-wound triangles of the benchmark cube, as a binary STL.
    fn cube_stl(edge_mm: f32) -> Vec<u8> {
        let p = |x: f32, y: f32, z: f32| [x * edge_mm, y * edge_mm, z * edge_mm];
        let corners = [
            p(0.0, 0.0, 0.0),
            p(1.0, 0.0, 0.0),
            p(1.0, 1.0, 0.0),
            p(0.0, 1.0, 0.0),
            p(0.0, 0.0, 1.0),
            p(1.0, 0.0, 1.0),
            p(1.0, 1.0, 1.0),
            p(0.0, 1.0, 1.0),
        ];
        let faces = [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        let triangles: Vec<Triangle> = faces
            .iter()
            .map(|face| Triangle {
                vertices: [corners[face[0]], corners[face[1]], corners[face[2]]],
            })
            .collect();
        write_stl(&triangles)
    }

    #[test]
    fn document_meshing_honours_the_requested_element_size()
    -> Result<(), Box<dyn std::error::Error>> {
        if discover_executable().is_none() {
            eprintln!("SKIP: gmsh is not installed in this environment");
            return Ok(());
        }
        let stl = cube_stl(10.0);
        let volume_mm3 = 1000.0;
        let coarse =
            mesh_document_with_geometry(&stl, volume_mm3, Some(4.0), Duration::from_secs(120))
                .map_err(std::io::Error::other)?
                .0;
        let fine =
            mesh_document_with_geometry(&stl, volume_mm3, Some(1.5), Duration::from_secs(120))
                .map_err(std::io::Error::other)?
                .0;

        // The size the caller asked for is reported back, not silently replaced.
        assert_eq!(coarse.target_element_mm, 4.0);
        assert_eq!(fine.target_element_mm, 1.5);
        // A finer requested size must produce strictly more tetrahedra, otherwise the argument is
        // being ignored and the reported size would be a false claim.
        assert!(
            fine.tetrahedra > coarse.tetrahedra,
            "1.5 mm gave {} tetrahedra, 4.0 mm gave {}",
            fine.tetrahedra,
            coarse.tetrahedra
        );
        for mesh in [&coarse, &fine] {
            assert!(mesh.nodes > 0);
            assert!(mesh.tetrahedra > 0);
            assert!(
                mesh.volume_error_percent < 1.0,
                "meshed volume {} against the model's {volume_mm3} is off by {:.4}%",
                mesh.mesh_volume_mm3,
                mesh.volume_error_percent
            );
            assert!(mesh.refined_triangles >= 12);
            assert!(mesh.provenance_hash.starts_with("fnv1a64-"));
        }
        assert!((coarse.document_volume_mm3 - volume_mm3).abs() < 1e-9);

        // A nonsensical size is refused by the adapter rather than quietly substituted.
        let refused =
            mesh_document_with_geometry(&stl, volume_mm3, Some(0.0), Duration::from_secs(5));
        assert!(refused.is_err(), "a zero element size must be refused");
        // A model with no positive volume cannot be meshed and says so.
        let empty = mesh_document_with_geometry(&stl, 0.0, None, Duration::from_secs(5));
        assert!(empty.is_err(), "a zero-volume document must be refused");
        Ok(())
    }

    #[test]
    fn a_broken_geo_script_reports_its_exit_code() -> Result<(), Box<dyn std::error::Error>> {
        if discover_executable().is_none() {
            eprintln!("SKIP: gmsh is not installed in this environment");
            return Ok(());
        }
        // A surface over an unknown curve loop: Gmsh reports the error and exits non-zero.
        let geo = "Point(1) = {0, 0, 0, 1};\nSurface(1) = {1};\n";
        let run = run_geo_script(geo, Duration::from_secs(60)).map_err(std::io::Error::other)?;
        assert_eq!(run.exit_code, Some(1));
        assert!(
            run.log.contains("Error") || run.log.contains("error"),
            "the log should carry Gmsh's error text: {}",
            run.log
        );
        Ok(())
    }
}
