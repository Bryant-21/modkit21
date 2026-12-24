//! `ui/materials/preview.py`: the live material sphere.
use std::f32::consts::TAU;

use glam::{Mat4, Vec3};
use renderer::lighting::ScenePreset;
use renderer::nif::prepare::compute_tangents;
use renderer::scene::{VertexStreams, interleave_vertex_data};
use renderer::{
    AssetContext, GameId, Gpu, LightingSetup, Material, Mesh, OrbitCamera, SceneNode,
    SceneRenderer, TextureCache,
};
use serde_json::{Map, Value};

use crate::document::FileType;

const FO76_BGSM_VERSION: i32 = 20;
pub const BG_COLOR: [f32; 3] = [0.11, 0.12, 0.14];

/// The shading family and why it was chosen.
pub fn preview_game(active_game: &str, file_type: FileType, version: i32) -> (GameId, String) {
    if file_type == FileType::Bgsm && version >= FO76_BGSM_VERSION {
        return (
            GameId::Fo76,
            format!("BGSM version {version} selects FO76 shading"),
        );
    }
    match active_game {
        "skyrimse" => (
            GameId::SkyrimSe,
            "Active game selects Skyrim SE shading".into(),
        ),
        "fo76" => (GameId::Fo76, "Active game selects FO76 shading".into()),
        _ => (GameId::Fo4, "Active game selects FO4 shading".into()),
    }
}

fn game_label(game: GameId) -> &'static str {
    match game {
        GameId::SkyrimSe => "SKYRIMSE",
        GameId::Fo76 => "FO76",
        _ => "FO4",
    }
}

/// UV sphere of radius 1 around +Z, as interleaved vertices plus indices.
fn sphere(lat: usize, lon: usize) -> (Vec<f32>, Vec<u32>, renderer::scene::VertexLayout) {
    let (mut pos, mut uvs) = (Vec::new(), Vec::new());
    for y in 0..=lat {
        let v = y as f64 / lat as f64;
        let (st, ct) = (v * std::f64::consts::PI).sin_cos();
        for x in 0..=lon {
            let u = x as f64 / lon as f64;
            let (sp, cp) = (u * std::f64::consts::TAU).sin_cos();
            pos.push([(st * cp) as f32, (st * sp) as f32, ct as f32]);
            uvs.push([u as f32, (1.0 - v) as f32]);
        }
    }
    let row = (lon + 1) as u32;
    let mut indices = Vec::new();
    for y in 0..lat as u32 {
        for x in 0..lon as u32 {
            let i0 = y * row + x;
            let (i1, i2) = (i0 + 1, i0 + row);
            indices.extend([i0, i2, i1, i1, i2, i2 + 1]);
        }
    }
    let tris: Vec<[u32; 3]> = indices.chunks(3).map(|t| [t[0], t[1], t[2]]).collect();
    let (tangents, bitangents) = compute_tangents(&pos, &pos, &uvs, &tris);
    let uv2 = vec![[0.0f32; 2]; pos.len()];
    let colors = vec![[1.0f32; 4]; pos.len()];
    let streams = VertexStreams {
        uv2: Some(&uv2),
        colors: Some(&colors),
        tangents: Some(&tangents),
        bitangents: Some(&bitangents),
    };
    let (data, layout) = interleave_vertex_data(&pos, &pos, &uvs, streams);
    (data, indices, layout)
}

fn vec3(value: Option<&Value>) -> [f32; 3] {
    match value {
        Some(Value::Array(a)) if a.len() >= 3 => {
            [0, 1, 2].map(|i| a[i].as_f64().unwrap_or(0.0) as f32)
        }
        _ => [1.0; 3],
    }
}

/// `float(fields.get(key, default) or 0.0)`.
fn float(fields: &Map<String, Value>, key: &str, default: f32) -> f32 {
    match fields.get(key) {
        None => default,
        Some(Value::Bool(b)) => f32::from(u8::from(*b)),
        Some(v) => v.as_f64().unwrap_or(0.0) as f32,
    }
}

fn truthy(fields: &Map<String, Value>, key: &str) -> bool {
    crate::widgets::truthy(fields.get(key))
}

fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> &'a str {
    fields.get(key).and_then(Value::as_str).unwrap_or("")
}

pub struct MaterialPreview {
    pub camera: OrbitCamera,
    pub lighting: LightingSetup,
    pub status_lines: Vec<String>,
    textures: TextureCache,
    sphere: Option<Mesh>,
}

impl Default for MaterialPreview {
    fn default() -> Self {
        let mut camera = OrbitCamera::default();
        (camera.distance, camera.azimuth, camera.elevation) = (3.1, 35.0, 18.0);
        let mut lighting = LightingSetup::default();
        lighting.set_preset(ScenePreset::Studio);
        lighting.skylight = true;
        Self {
            camera,
            lighting,
            status_lines: Vec::new(),
            textures: TextureCache::default(),
            sphere: None,
        }
    }
}

impl MaterialPreview {
    /// Puts the sphere with this material in `renderer`; `spin` is in radians.
    /// `assets` lists the active game's texture dirs; its game is replaced by the preview family.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        renderer: &mut SceneRenderer,
        active_game: &str,
        file_type: FileType,
        version: i32,
        fields: &Map<String, Value>,
        assets: &AssetContext,
        spin: f32,
    ) {
        let (game, reason) = preview_game(active_game, file_type, version);
        let assets = AssetContext {
            game,
            ..assets.clone()
        };
        renderer.bg_color = BG_COLOR;
        renderer.grid_visible = false;
        renderer.toggles.vertex_colors = false;
        renderer.ensure_game_backend(gpu, game);
        renderer.update_default_env(gpu, &assets);

        let mesh = self.sphere.get_or_insert_with(|| {
            let (data, indices, layout) = sphere(40, 64);
            Mesh::from_interleaved(gpu, &data, &indices, layout, Material::default())
        });
        let mut mesh = mesh.clone();
        mesh.material = self.build_material(gpu, &assets, file_type, version, fields, &reason);
        let model =
            Mat4::from_rotation_z(spin % TAU) * Mat4::from_rotation_x((-18.0f32).to_radians());
        let mut node = SceneNode::new("PreviewSphere", None, "");
        (node.transform, node.world) = (model, model);
        (node.bound_center, node.bound_radius) = (Vec3::ZERO, 1.0);
        node.meshes.push(mesh);
        renderer.scene_root = Some(node);
    }

    fn build_material(
        &mut self,
        gpu: &Gpu,
        assets: &AssetContext,
        file_type: FileType,
        version: i32,
        f: &Map<String, Value>,
        reason: &str,
    ) -> Material {
        let mut mat = Material {
            double_sided: truthy(f, "two_sided"),
            uv_scale_offset: [
                float(f, "u_scale", 1.0),
                float(f, "v_scale", 1.0),
                float(f, "u_offset", 0.0),
                float(f, "v_offset", 0.0),
            ],
            alpha_threshold: float(f, "alpha_test_ref", 128.0) / 255.0,
            ..Default::default()
        };
        if truthy(f, "alpha_test") {
            mat.alpha_flags |= 1;
        }
        if float(f, "alpha", 1.0) < 0.999 || float(f, "alpha_blend_mode0", 0.0) as i64 > 1 {
            mat.alpha_flags |= 8;
        }
        let mut status = vec![
            format!(
                "Preview shader: {} (BGSM/BGEM v{version})",
                game_label(assets.game)
            ),
            reason.to_owned(),
        ];
        let mut missing: Vec<String> = Vec::new();
        let mut load = |mat: &mut Material, slot: &str, path: &str| {
            if path.is_empty() {
                return;
            }
            match self.textures.load_texture_path(gpu, assets, path) {
                Ok(tex) => {
                    mat.textures.insert(slot.into(), tex);
                }
                Err(_) => missing.push(path.to_owned()),
            }
        };

        let base_path;
        if file_type == FileType::Bgsm {
            base_path = text(f, "DiffuseTexture");
            let spec_path = text(
                f,
                if version > 2 {
                    "SpecularTexture"
                } else {
                    "SmoothSpecTexture"
                },
            );
            let env_path = text(f, "EnvmapTexture");
            mat.spec_color = vec3(f.get("SpecularColor"));
            mat.spec_strength =
                if f.contains_key("SpecularEnabled") && !truthy(f, "SpecularEnabled") {
                    0.0
                } else {
                    float(f, "SpecularMult", 1.0)
                };
            mat.glossiness = float(f, "Smoothness", 0.5);
            mat.fresnel_power = float(f, "FresnelPower", 5.0);
            mat.has_emit = truthy(f, "EmitEnabled");
            mat.glow_color = vec3(f.get("EmittanceColor"));
            mat.glow_mult = float(f, "EmittanceMult", 1.0);
            mat.has_env_map = !env_path.is_empty() || truthy(f, "env_mapping");
            mat.env_map_scale = Some(float(f, "env_mapping_mask_scale", 1.0))
                .filter(|v| *v != 0.0)
                .unwrap_or(1.0);
            mat.has_palette = truthy(f, "grayscale_to_palette_color");
            mat.palette_scale = float(f, "GrayscaleToPaletteScale", 1.0);
            load(&mut mat, "diffuse", base_path);
            load(&mut mat, "normal", text(f, "NormalTexture"));
            load(&mut mat, "specular", spec_path);
            load(&mut mat, "glow", text(f, "GlowTexture"));
            load(&mut mat, "cubemap", env_path);
            load(&mut mat, "greyscale", text(f, "GreyscaleTexture"));
        } else {
            base_path = text(f, "BaseTexture");
            let env_path = text(f, "EnvmapTexture");
            mat.is_effect_shader = true;
            mat.has_source_texture = !base_path.is_empty();
            load(&mut mat, "diffuse", base_path);
            load(&mut mat, "normal", text(f, "NormalTexture"));
            load(&mut mat, "cubemap", env_path);
            load(&mut mat, "envmask", text(f, "EnvmapMaskTexture"));
            load(&mut mat, "specular", text(f, "SpecularTexture"));
            load(&mut mat, "glow", text(f, "GlowTexture"));
            load(&mut mat, "greyscale", text(f, "GrayscaleTexture"));
            // Same mapping as the scene's BGEM path (renderer `material::fo4::apply_bgem`).
            let [r, g, b] = vec3(f.get("BaseColor"));
            mat.emissive_color = [r, g, b, float(f, "alpha", 1.0)];
            if truthy(f, "alpha_blend_mode0") {
                mat.alpha_flags |= 8;
                mat.blend_src = float(f, "alpha_blend_mode1", 0.0) as u32;
                mat.blend_dst = float(f, "alpha_blend_mode2", 0.0) as u32;
            }
            mat.emissive_mult = float(f, "BaseColorScale", 1.0).max(0.001);
            if truthy(f, "EffectLightingEnabled") {
                mat.lighting_influence = float(f, "LightingInfluence", 1.0);
            }
            mat.use_falloff = truthy(f, "FalloffEnabled");
            mat.has_rgb_falloff = truthy(f, "FalloffColorEnabled");
            mat.has_env_map = truthy(f, "EnvironmentMapping") || !env_path.is_empty();
            mat.env_reflection = Some(float(f, "EnvironmentMappingMaskScale", 1.0))
                .filter(|v| *v != 0.0)
                .unwrap_or(1.0);
        }
        mat.has_glow_map = mat.textures.contains_key("glow");
        status.push(format!(
            "Base: {}",
            if base_path.is_empty() {
                "(none)"
            } else {
                base_path
            }
        ));
        if assets.game == GameId::Fo76 {
            mat.material_model = renderer::material::MODEL_SPEC_GLOSS.into();
        }
        status.push(match assets.texture_dirs.first() {
            Some(dir) => format!("Assets: {}", dir.display()),
            None => "Assets: no configured game data path".into(),
        });
        if let Some(first) = missing.first() {
            status.push(format!("Missing: {first}"));
        }
        self.status_lines = status;
        mat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sphere_matches_baseline_layout() {
        let (data, indices, layout) = sphere(40, 64);
        assert_eq!(layout.stride, 20 * 4);
        assert_eq!(data.len(), 41 * 65 * 20);
        assert_eq!(indices.len(), 40 * 64 * 6);
        assert_eq!(&indices[..6], &[0, 65, 1, 1, 65, 66]);
    }

    #[test]
    fn fo76_shading_for_new_bgsm_versions() {
        assert_eq!(preview_game("fo4", FileType::Bgsm, 22).0, GameId::Fo76);
        assert_eq!(preview_game("fo4", FileType::Bgem, 22).0, GameId::Fo4);
        assert_eq!(
            preview_game("skyrimse", FileType::Bgsm, 2).0,
            GameId::SkyrimSe
        );
    }
}
