//! Particle systems: each `NiParticleSystem` becomes a scene node (a non-rendering marker mesh in Max, its shader
//! the node's material through the usual material path); its own settings, `NiPSysData`, modifiers,
//! emitters and colliders are the node's `nif_fields` prop (blocks as in `nif_controllers`, emitter
//! and collider objects named by node). `BSMasterParticleSystem` is a NiNode and keeps its
//! particle-system list the same way. The controllers driving them are ordinary controller chains.

use nif_core_native::model::NifBlock;

/// Node prop: the block's own fields beyond the node writer's, plus the blocks they reference.
pub(crate) const FIELDS: &str = "nif_fields";
pub(crate) const SYSTEM_TYPES: [&str; 1] = ["NiParticleSystem"];
pub(crate) const NODE_TYPES: [&str; 2] = ["NiParticleSystem", "BSMasterParticleSystem"];
/// Fields the node writer already writes (or, for shaders, the material path).
const WRITTEN: [&str; 13] = [
    "Name",
    "Num Extra Data List",
    "Extra Data List",
    "Controller",
    "Flags",
    "Translation",
    "Rotation",
    "Scale",
    "Collision Object",
    "Shader Property",
    "Alpha Property",
    "Num Children",
    "Children",
];

/// Mesh-emitter source shapes keep their particle copy of the mesh (the shape writer doesn't write it).
const SHAPE_PARTICLE_FIELDS: [&str; 4] = ["Particle Data Size", "Particle Vertices", "Particle Normals", "Particle Triangles"];

/// Which fields of `block` go into `FIELDS`: all but the node writer's for particle nodes, the
/// particle mesh copy for shapes that have one; None when the block keeps nothing there.
pub(crate) fn kept_fields(block: &NifBlock) -> Option<fn(&str) -> bool> {
    if NODE_TYPES.contains(&block.type_name.as_str()) {
        return Some(|field| !WRITTEN.contains(&field));
    }
    let has_particles = crate::nif_import::number(block.get_field("Particle Data Size"), 0.0) != 0.0;
    has_particles.then_some(|field| SHAPE_PARTICLE_FIELDS.contains(&field))
}
