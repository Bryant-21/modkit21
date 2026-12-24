//! `creation_lib.inspection.collision.collision_report` over NIF bytes read from a loose file or archive.

use crate::commands::nif::report::collision_report_value;
use nif_core_native::model::NifFile;
use serde_json::Value;

pub(super) fn collision_report_bytes(data: &[u8]) -> Result<Value, String> {
    NifFile::from_bytes(data, None).map(|nif| collision_report_value(&nif)).map_err(|e| e.to_string())
}
