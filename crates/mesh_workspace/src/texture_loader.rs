//! `ui/mesh_workspace/texture_loader.py`: the diffuse texture of one shape (BGSM/BGEM, effect source
//! texture or texture-set slot 0), or `None` when it does not resolve.
use std::sync::Arc;

use nif_core::model::{NifBlock, NifFile};
use renderer::material::{MaterialCache, build_material};
use renderer::texture::Texture2d;
use renderer::{AssetContext, Gpu, TextureCache};

// shortcut: builds the whole material and keeps its diffuse slot; the renderer's resolver
// replaces a path walk (same candidates, plus archives).
pub fn resolve_diffuse_for_shape(
    gpu: &Gpu,
    textures: &mut TextureCache,
    materials: &mut MaterialCache,
    assets: &AssetContext,
    nif: &NifFile,
    shape: &NifBlock,
) -> Option<Arc<Texture2d>> {
    build_material(gpu, textures, materials, assets, nif, shape)
        .textures
        .remove("diffuse")
}
