use std::path::Path;

use anyhow::{bail, Context, Result};
use glam::{Mat3, Mat4, Vec3};

const MAX_MODEL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_VERTICES: usize = 1_000_000;

pub struct Model {
    pub vertices: Vec<f32>,
}

impl Model {
    pub fn load(path: &str) -> Result<Self> {
        let path = Path::new(path);
        if !path.is_absolute() {
            bail!("mascot model path must be absolute");
        }
        let metadata = std::fs::metadata(path).context("cannot inspect mascot model")?;
        if !metadata.is_file() || metadata.len() > MAX_MODEL_BYTES {
            bail!("mascot model must be a regular file no larger than 32 MiB");
        }
        let bytes = std::fs::read(path).context("cannot read mascot model")?;
        let gltf = gltf::Gltf::from_slice(&bytes).context("invalid mascot GLB")?;
        let blob = gltf
            .blob
            .as_deref()
            .context("mascot must be a binary GLB")?;
        let scene = gltf
            .default_scene()
            .or_else(|| gltf.scenes().next())
            .context("mascot model has no scene")?;
        let mut vertices = Vec::new();
        for node in scene.nodes() {
            append_node(node, Mat4::IDENTITY, blob, &mut vertices, 0)?;
        }
        if vertices.is_empty() {
            bail!("mascot model has no triangles");
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for vertex in vertices.chunks_exact(9) {
            let point = Vec3::from_slice(&vertex[..3]);
            min = min.min(point);
            max = max.max(point);
        }
        let extent = (max - min).max_element();
        if !extent.is_finite() || extent <= f32::EPSILON {
            bail!("mascot model has invalid bounds");
        }
        let center = (min + max) * 0.5;
        for vertex in vertices.chunks_exact_mut(9) {
            let point = (Vec3::from_slice(&vertex[..3]) - center) * (1.7 / extent);
            vertex[..3].copy_from_slice(&point.to_array());
        }
        Ok(Self { vertices })
    }
}

fn append_node(
    node: gltf::Node<'_>,
    parent: Mat4,
    blob: &[u8],
    vertices: &mut Vec<f32>,
    depth: usize,
) -> Result<()> {
    if depth > 64 {
        bail!("mascot scene is nested too deeply");
    }
    let transform = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    let normal_matrix = Mat3::from_mat4(transform).inverse().transpose();
    if !transform.is_finite() || !normal_matrix.is_finite() {
        bail!("mascot node has an invalid transform");
    }
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                bail!("mascot mesh must use triangles");
            }
            let position_count = primitive
                .get(&gltf::Semantic::Positions)
                .context("mascot positions missing")?
                .count();
            let normal_count = primitive
                .get(&gltf::Semantic::Normals)
                .context("mascot normals missing")?
                .count();
            let index_count = primitive
                .indices()
                .map_or(position_count, |indices| indices.count());
            if position_count > MAX_VERTICES
                || normal_count != position_count
                || index_count % 3 != 0
                || index_count > MAX_VERTICES.saturating_sub(vertices.len() / 9)
            {
                bail!("mascot has invalid or too many triangles");
            }
            if primitive
                .material()
                .pbr_metallic_roughness()
                .base_color_texture()
                .is_some()
            {
                bail!("textured mascot materials are not supported");
            }
            let reader = primitive.reader(|buffer| match buffer.source() {
                gltf::buffer::Source::Bin => Some(blob),
                gltf::buffer::Source::Uri(_) => None,
            });
            let positions: Vec<_> = reader
                .read_positions()
                .context("mascot positions missing")?
                .collect();
            let normals: Vec<_> = reader
                .read_normals()
                .context("mascot normals missing")?
                .collect();
            if positions.len() != normals.len() {
                bail!("mascot position and normal counts differ");
            }
            let indices: Vec<u32> = match reader.read_indices() {
                Some(indices) => indices.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };
            if indices.len() % 3 != 0 || vertices.len() / 9 + indices.len() > MAX_VERTICES {
                bail!("mascot has invalid or too many triangles");
            }
            let color = primitive
                .material()
                .pbr_metallic_roughness()
                .base_color_factor();
            if color[3] != 1.0 {
                bail!("transparent mascot materials are not supported");
            }
            for index in indices {
                let i = index as usize;
                let position = positions.get(i).context("mascot index out of bounds")?;
                let normal = normals.get(i).context("mascot index out of bounds")?;
                let point = transform.transform_point3(Vec3::from_array(*position));
                let normal = (normal_matrix * Vec3::from_array(*normal)).normalize_or_zero();
                if !point.is_finite() || !normal.is_finite() {
                    bail!("mascot has non-finite geometry");
                }
                vertices.extend_from_slice(&point.to_array());
                vertices.extend_from_slice(&normal.to_array());
                vertices.extend_from_slice(&color[..3]);
            }
        }
    }
    for child in node.children() {
        append_node(child, transform, blob, vertices, depth + 1)?;
    }
    Ok(())
}

pub fn pose(seconds: f32, viewport: (u32, u32)) -> (f32, f32, f32, f32) {
    let size = (viewport.0.min(viewport.1) as f32 * 0.3)
        .clamp(32.0, 220.0)
        .min(viewport.0.min(viewport.1) as f32);
    let x = (viewport.0 as f32 - size) * (0.5 + 0.4 * (seconds * 0.18).sin());
    let y = (viewport.1 as f32 - size) * (0.5 + 0.3 * (seconds * 0.23).sin());
    (x, y, size, (seconds * 0.7).sin() * 0.45)
}

#[cfg(test)]
pub(crate) fn test_model() -> Vec<u8> {
    let mut json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":72}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]},{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"material":0}]}],"materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#.to_vec();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let mut glb = Vec::new();
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&((12 + 8 + json.len() + 8 + 72) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&72u32.to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    for value in [
        -1.0f32, -1.0, 0.0, 1.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        1.0,
    ] {
        glb.extend_from_slice(&value.to_le_bytes());
    }
    glb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_stays_in_the_viewport_and_moves() {
        let initial = pose(0.0, (800, 600));
        let later = pose(3.0, (800, 600));
        assert_ne!(initial, later);
        for step in 0..1000 {
            let (x, y, size, _) = pose(step as f32, (800, 600));
            assert!(x >= 0.0 && y >= 0.0 && x + size <= 800.0 && y + size <= 600.0);
        }
    }

    #[test]
    fn invalid_model_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.glb");
        std::fs::write(&path, b"not glb").unwrap();
        assert!(Model::load(path.to_str().unwrap()).is_err());
        assert!(Model::load("relative.glb").is_err());
    }

    #[test]
    fn loads_model_and_optional_real_asset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("triangle.glb");
        std::fs::write(&path, test_model()).unwrap();
        assert_eq!(
            Model::load(path.to_str().unwrap()).unwrap().vertices.len(),
            27
        );
        if let Some(path) = std::env::var_os("ZELLIJ_TEST_MASCOT") {
            let model = Model::load(path.to_str().unwrap()).unwrap();
            assert!(!model.vertices.is_empty());
        }
    }
}
