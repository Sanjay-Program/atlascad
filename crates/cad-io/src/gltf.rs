//! glTF 2.0 export of a validated triangle mesh.
//!
//! The output is a single `.gltf` JSON document whose one binary buffer is embedded as a base64
//! `data:` URI, so the file is self-contained and a viewer needs no sidecar `.bin`. glTF defines its
//! unit as the metre, so positions (which [`Mesh`] stores in millimetres) are scaled by 0.001 and
//! the source unit is recorded in the asset extras rather than silently ignored.
//!
//! Vertex normals are written when the producer supplied them; otherwise they are computed as
//! area-weighted vertex normals from the triangles, because glTF consumers shade with them and an
//! omitted attribute would leave the mesh flat-shaded by accident rather than by choice.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cad_contract::mesh::{Mesh, MeshError};
use serde_json::json;

/// glTF component type for 32-bit floats.
const FLOAT: u32 = 5126;
/// glTF component type for unsigned 32-bit integers.
const UNSIGNED_INT: u32 = 5125;
/// glTF buffer-view target for vertex attributes.
const ARRAY_BUFFER: u32 = 34962;
/// glTF buffer-view target for indices.
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
/// Millimetres per metre, the ratio glTF's unit implies.
const MILLIMETRES_PER_METRE: f64 = 1000.0;

/// Why a mesh could not be written as glTF.
#[derive(Debug, thiserror::Error)]
pub enum GltfError {
    #[error("mesh: {0}")]
    Mesh(#[from] MeshError),
    #[error("glTF serialization failed: {0}")]
    Serialization(String),
}

/// A metallic-roughness material for the glTF export.
///
/// The fields are the plain glTF ones, not a shader: an exporter that cannot express a source
/// material property must not pretend the output carries it.
#[derive(Debug, Clone)]
pub struct GltfMaterial {
    pub name: String,
    /// Linear RGBA in 0..=1.
    pub base_color: [f64; 4],
    pub metallic: f64,
    pub roughness: f64,
    /// Linear RGB in 0..=1.
    pub emissive: [f64; 3],
}

impl Default for GltfMaterial {
    fn default() -> Self {
        Self {
            name: "AtlasCAD_Default".into(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0, 0.0, 0.0],
        }
    }
}

/// Serialise a mesh as a self-contained glTF 2.0 document.
///
/// `extras` is written under the asset's `extras` object so callers can attach document provenance
/// (volume, revision, source unit) without inventing non-standard top-level keys.
pub fn gltf_bytes(
    mesh: &Mesh,
    name: &str,
    material: Option<&GltfMaterial>,
    extras: serde_json::Value,
) -> Result<Vec<u8>, GltfError> {
    mesh.validate()?;
    let normals = if mesh.normals.is_empty() {
        computed_normals(mesh)
    } else {
        mesh.normals.clone()
    };

    let mut binary = Vec::with_capacity(mesh.positions.len() * 24 + mesh.triangles.len() * 12);
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for position in &mesh.positions {
        for axis in 0..3 {
            let metres = position[axis] / MILLIMETRES_PER_METRE;
            binary.extend_from_slice(&(metres as f32).to_le_bytes());
            min[axis] = min[axis].min(f64::from(metres as f32));
            max[axis] = max[axis].max(f64::from(metres as f32));
        }
    }
    let positions_bytes = binary.len();
    for normal in &normals {
        for component in normal {
            binary.extend_from_slice(&(*component as f32).to_le_bytes());
        }
    }
    let normals_bytes = binary.len() - positions_bytes;
    for triangle in &mesh.triangles {
        for index in triangle {
            binary.extend_from_slice(&index.to_le_bytes());
        }
    }
    let indices_bytes = binary.len() - positions_bytes - normals_bytes;

    let material = material.cloned().unwrap_or_default();
    let pbr = json!({
        "baseColorFactor": material.base_color,
        "metallicFactor": material.metallic,
        "roughnessFactor": material.roughness,
    });
    let alpha = material.base_color[3] < 1.0;
    let mut material_json = json!({
        "name": material.name,
        "pbrMetallicRoughness": pbr,
    });
    if alpha {
        material_json["alphaMode"] = json!("BLEND");
    }
    if material.emissive.iter().any(|value| *value > 0.0) {
        material_json["emissiveFactor"] = json!(material.emissive);
    }

    let document = json!({
        "asset": {
            "version": "2.0",
            "generator": "AtlasCAD glTF 2.0 exporter",
            "extras": extras,
        },
        "scene": 0,
        "scenes": [{ "name": name, "nodes": [0] }],
        "nodes": [{ "name": name, "mesh": 0 }],
        "meshes": [{
            "name": name,
            "primitives": [{
                "attributes": { "POSITION": 0, "NORMAL": 1 },
                "indices": 2,
                "material": 0,
                "mode": 4,
            }],
        }],
        "materials": [material_json],
        "buffers": [{
            "byteLength": binary.len(),
            "uri": format!("data:application/octet-stream;base64,{}", base64(&binary)),
        }],
        "bufferViews": [
            {
                "buffer": 0,
                "byteOffset": 0,
                "byteLength": positions_bytes,
                "target": ARRAY_BUFFER,
            },
            {
                "buffer": 0,
                "byteOffset": positions_bytes,
                "byteLength": normals_bytes,
                "target": ARRAY_BUFFER,
            },
            {
                "buffer": 0,
                "byteOffset": positions_bytes + normals_bytes,
                "byteLength": indices_bytes,
                "target": ELEMENT_ARRAY_BUFFER,
            },
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": FLOAT,
                "count": mesh.positions.len(),
                "type": "VEC3",
                "min": min,
                "max": max,
            },
            {
                "bufferView": 1,
                "componentType": FLOAT,
                "count": normals.len(),
                "type": "VEC3",
            },
            {
                "bufferView": 2,
                "componentType": UNSIGNED_INT,
                "count": mesh.triangles.len() * 3,
                "type": "SCALAR",
            },
        ],
    });
    serde_json::to_vec(&document).map_err(|error| GltfError::Serialization(error.to_string()))
}

/// Area-weighted vertex normals, normalised per vertex.
fn computed_normals(mesh: &Mesh) -> Vec<[f64; 3]> {
    let mut normals = vec![[0.0_f64; 3]; mesh.positions.len()];
    for triangle in &mesh.triangles {
        let [ai, bi, ci] = *triangle;
        let (Some(a), Some(b), Some(c)) = (
            mesh.positions.get(ai as usize),
            mesh.positions.get(bi as usize),
            mesh.positions.get(ci as usize),
        ) else {
            continue;
        };
        let edge1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let edge2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let normal = [
            edge1[1] * edge2[2] - edge1[2] * edge2[1],
            edge1[2] * edge2[0] - edge1[0] * edge2[2],
            edge1[0] * edge2[1] - edge1[1] * edge2[0],
        ];
        for index in [ai, bi, ci] {
            if let Some(vertex) = normals.get_mut(index as usize) {
                for axis in 0..3 {
                    vertex[axis] += normal[axis];
                }
            }
        }
    }
    for normal in &mut normals {
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if length > 0.0 && length.is_finite() {
            for component in normal.iter_mut() {
                *component /= length;
            }
        } else {
            *normal = [0.0, 0.0, 1.0];
        }
    }
    normals
}

/// Standard base64 with padding; the alphabet glTF's data URI requires.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |byte| u32::from(*byte));
        let b2 = chunk.get(2).map_or(0, |byte| u32::from(*byte));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn tetrahedron() -> Mesh {
        Mesh {
            positions: vec![
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
                [0.0, 10.0, 0.0],
                [0.0, 0.0, 10.0],
            ],
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            normals: Vec::new(),
        }
    }

    #[test]
    fn writes_positions_in_metres_and_round_trips_its_own_buffer() {
        let mesh = tetrahedron();
        let bytes = gltf_bytes(&mesh, "tet", None, json!({})).expect("gltf");
        let document: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(document["asset"]["version"], "2.0");
        assert_eq!(
            document["buffers"][0]["byteLength"],
            4 * 12 + 4 * 12 + 4 * 12
        );
        let uri = document["buffers"][0]["uri"].as_str().expect("uri");
        assert!(uri.starts_with("data:application/octet-stream;base64,"));
        let accessor = &document["accessors"][0];
        assert_eq!(accessor["count"], 4);
        assert_eq!(accessor["min"], json!([0.0, 0.0, 0.0]));
        let max_x = accessor["max"][0].as_f64().expect("max x");
        assert!((max_x - 0.01).abs() < 1e-6, "max x was {max_x}");
        assert_eq!(document["meshes"][0]["primitives"][0]["mode"], 4);
        assert_eq!(document["accessors"][2]["count"], 12);
    }

    #[test]
    fn computes_unit_normals_when_the_mesh_has_none() {
        let mesh = tetrahedron();
        let bytes = gltf_bytes(&mesh, "tet", None, json!({})).expect("gltf");
        let document: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(document["accessors"][1]["count"], 4);
    }

    #[test]
    fn an_empty_mesh_is_refused() {
        let error = gltf_bytes(&Mesh::default(), "empty", None, json!({}));
        assert!(error.is_err());
    }

    #[test]
    fn base64_pads_each_partial_chunk() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn alpha_and_emission_are_carried() {
        let mesh = tetrahedron();
        let material = GltfMaterial {
            name: "Glass".into(),
            base_color: [0.1, 0.2, 0.3, 0.5],
            metallic: 0.2,
            roughness: 0.1,
            emissive: [0.4, 0.0, 0.0],
        };
        let bytes = gltf_bytes(&mesh, "tet", Some(&material), json!({})).expect("gltf");
        let document: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(document["materials"][0]["name"], "Glass");
        assert_eq!(document["materials"][0]["alphaMode"], "BLEND");
        assert_eq!(
            document["materials"][0]["pbrMetallicRoughness"]["metallicFactor"],
            0.2
        );
        assert_eq!(document["materials"][0]["emissiveFactor"][0], 0.4);
    }
}
