use super::{emit, leaf_args};
use crate::{error::CliError, output::Ctx};
use clap::Parser;
use havok_native::convert::creature_ragdoll::{
    CreatureRagdollIr, lower_primitive_shapes_to_fo4_convex_hulls,
    reconstruct_fo4_native_creature_ragdoll_packfile,
};
use nif_core_native::creature_ragdoll::{
    install_fo4_creature_controller_with_origin, install_fo4_creature_ragdoll_collision,
};
use nif_core_native::model::NifFile;
use serde_json::json;
use std::{fs, path::PathBuf};

#[derive(Parser)]
pub(super) struct Args {
    skeleton: PathBuf,
    specification: PathBuf,
    #[arg(long)]
    output_nif: PathBuf,
    #[arg(long)]
    output_hkx: PathBuf,
    #[arg(long)]
    controller_height: f32,
    #[arg(long)]
    controller_radius: f32,
    #[arg(long)]
    controller_base_at_root: bool,
}

pub(super) fn build(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let a: Args = leaf_args("creature-ragdoll", rest)?;
    let ir: CreatureRagdollIr =
        serde_json::from_slice(&fs::read(&a.specification).map_err(CliError::io)?)
            .map_err(|e| CliError::usage(e.to_string()))?;
    let ir = lower_primitive_shapes_to_fo4_convex_hulls(&ir, 12)
        .map_err(|e| CliError::failed(e.to_string()))?;
    let mut nif = NifFile::load(&a.skeleton).map_err(|e| CliError::failed(e.to_string()))?;
    let count = install_fo4_creature_ragdoll_collision(&mut nif, &ir)
        .map_err(|e| CliError::failed(e.to_string()))?;
    install_fo4_creature_controller_with_origin(
        &mut nif,
        a.controller_height,
        a.controller_radius,
        [0.0, 0.0, 1.0],
        if a.controller_base_at_root { a.controller_height * 0.5 } else { 0.0 },
    )
    .map_err(|e| CliError::failed(e.to_string()))?;
    let hkx = reconstruct_fo4_native_creature_ragdoll_packfile(&ir)
        .map_err(|e| CliError::failed(e.to_string()))?;
    let bytes = nif
        .to_bytes()
        .map_err(|e| CliError::failed(e.to_string()))?;
    NifFile::from_bytes(&bytes, None).map_err(|e| CliError::failed(e.to_string()))?;
    fs::write(a.output_hkx, hkx).map_err(CliError::io)?;
    fs::write(a.output_nif, bytes).map_err(CliError::io)?;
    emit(
        json!({"bodies": count, "constraints": ir.constraints.len()}),
        ctx,
    )
}
