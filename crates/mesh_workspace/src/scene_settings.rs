//! `ui/mesh_workspace/scene_settings.py`: background, grid, lighting and navigation shared by mesh workspaces.
use renderer::camera::NavStyle;
use renderer::lighting::{LightType, ScenePreset};
use renderer::{LightingSetup, OrbitCamera, SceneRenderer};
use serde_json::{Map, Value, json};

const DEFAULT_BG: [f64; 3] = [0.18, 0.18, 0.20];

#[derive(Debug, Clone, PartialEq)]
pub struct SceneSettings {
    pub bg_color: Vec<f64>,
    pub grid_visible: bool,
    pub lighting_preset: String,
    pub light_type: String,
    pub nav_style: String,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            bg_color: DEFAULT_BG.to_vec(),
            grid_visible: true,
            lighting_preset: "studio".into(),
            light_type: "standard".into(),
            nav_style: "3dsmax".into(),
        }
    }
}

pub fn nav_style_from_name(name: &str) -> Option<NavStyle> {
    match name {
        "default" => Some(NavStyle::Default),
        "blender" => Some(NavStyle::Blender),
        "3dsmax" => Some(NavStyle::ThreeDsMax),
        _ => None,
    }
}

impl SceneSettings {
    pub fn to_dict(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "bg_color": self.bg_color,
            "grid_visible": self.grid_visible,
            "lighting_preset": self.lighting_preset,
            "light_type": self.light_type,
            "nav_style": self.nav_style,
        }) else {
            unreachable!()
        };
        map
    }

    /// Missing or mistyped keys fall back to the defaults.
    pub fn from_dict(data: &Map<String, Value>) -> Self {
        let d = Self::default();
        let text = |key: &str, default: String| {
            data.get(key)
                .and_then(Value::as_str)
                .map_or(default, str::to_owned)
        };
        Self {
            bg_color: data
                .get("bg_color")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_f64).collect())
                .unwrap_or(d.bg_color),
            grid_visible: data
                .get("grid_visible")
                .and_then(Value::as_bool)
                .unwrap_or(d.grid_visible),
            lighting_preset: text("lighting_preset", d.lighting_preset),
            light_type: text("light_type", d.light_type),
            nav_style: text("nav_style", d.nav_style),
        }
    }

    /// Pushes the settings into whichever live pieces the workspace has; unknown names are skipped.
    pub fn apply_to(
        &self,
        lighting: Option<&mut LightingSetup>,
        renderer: Option<&mut SceneRenderer>,
        camera: Option<&mut OrbitCamera>,
    ) {
        if let Some(lighting) = lighting {
            if let Some(preset) = ScenePreset::from_name(&self.lighting_preset) {
                lighting.set_preset(preset);
            }
            if let Some(light_type) = LightType::from_name(&self.light_type) {
                lighting.set_light_type(light_type);
            }
        }
        if let Some(renderer) = renderer {
            renderer.grid_visible = self.grid_visible;
            if let [r, g, b, ..] = self.bg_color[..] {
                renderer.bg_color = [r as f32, g as f32, b as f32];
            }
        }
        if let Some(camera) = camera
            && let Some(style) = nav_style_from_name(&self.nav_style)
        {
            camera.nav_style = style;
        }
    }
}
