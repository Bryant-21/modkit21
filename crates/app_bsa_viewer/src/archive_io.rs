use std::path::{Path, PathBuf};

use anyhow::anyhow;
use bsarchive_native::archive_api::{archive_info, extract_archive_impl, extract_one_impl, list_archive_files};

use crate::archive_model::{ArchiveDocument, archive_format_for_path, build_file_entries, safe_member_output_path};

/// `path` is already normalized.
pub fn read_archive(path: &str) -> anyhow::Result<ArchiveDocument> {
    log::info!("Reading archive: {path}");
    let files = list_archive_files(Path::new(path)).map_err(|e| anyhow!(e))?;
    let info = archive_info(Path::new(path)).map_err(|e| anyhow!(e))?;
    Ok(document_from_listing(path, &files, Some(info.format), Some(info.version), info.file_count))
}

pub fn document_from_listing(path: &str, files: &[String], format: Option<&str>, version: Option<u32>, file_count: usize) -> ArchiveDocument {
    ArchiveDocument {
        path: path.into(),
        archive_name: Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        format: format.unwrap_or_else(|| archive_format_for_path(path)).into(),
        version,
        file_count: if file_count == 0 { files.len() } else { file_count },
        backend: "native".into(),
        files: build_file_entries(files),
    }
}

pub fn extract_member(archive: &str, member: &str, out_dir: &Path) -> anyhow::Result<PathBuf> {
    log::info!("Extracting archive member: {member} -> {}", out_dir.display());
    let data = extract_one_impl(Path::new(archive), member).map_err(|e| anyhow!("Archive member not found: {member} ({e})"))?;
    let written = safe_member_output_path(out_dir, member)?;
    if let Some(parent) = written.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&written, data)?;
    Ok(written)
}

/// Returns `(absolute output dir, file count)`. Extraction uses every core.
pub fn extract_archive(archive: &str, out_dir: &Path) -> anyhow::Result<(PathBuf, usize)> {
    log::info!("Extracting archive: {archive} -> {}", out_dir.display());
    let out = std::path::absolute(out_dir)?;
    std::fs::create_dir_all(&out)?;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let count = extract_archive_impl(Path::new(archive), &out, workers, None).map_err(|e| anyhow!(e))?;
    Ok((out, count))
}
