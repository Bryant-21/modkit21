use std::collections::HashMap;
use std::path::{Path, PathBuf};

use audio_native::extract::{decode_fuz, decode_xwm};
use sha1::{Digest, Sha1};
use tool_window::job::BackgroundJob;

use crate::archive_io;
use crate::archive_model::{ArchiveDocument, thousands};

/// `(archive path, member path)`.
pub type Key = (String, String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub enum ArchiveJobResult {
    Opened(ArchiveDocument),
    ExtractedFile { file: String, written: PathBuf },
    ExtractedArchive { output_dir: PathBuf, file_count: usize },
}

/// The inner `Result` carries the plain error text; the outer one only a panic.
type Job<T> = BackgroundJob<Result<T, String>>;

fn sha1_16(text: &str) -> String {
    Sha1::digest(text.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn audio_cache_id(archive: &str, member: &str) -> String {
    sha1_16(&format!("{archive}|{member}"))
}

pub fn texture_cache_id(archive: &str, member: &str) -> String {
    sha1_16(&format!("dds|{archive}|{member}"))
}

pub fn member_name(member: &str) -> String {
    Path::new(member).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn xwm_to_wav(xwm: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let wav = out_dir.join(format!("{}.wav", stem(xwm)));
    if wav.is_file() {
        return Ok(wav);
    }
    decode_xwm(xwm, &wav)
}

/// Extracts into `<root>/<cache id>/`, then converts `.xwm`/`.fuz` to `.wav`.
pub fn prepare_audio_preview(root: &Path, archive: &str, member: &str) -> Result<PathBuf, String> {
    let target = root.join(audio_cache_id(archive, member));
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    let written = archive_io::extract_member(archive, member, &target).map_err(|e| e.to_string())?;
    if !written.is_file() {
        return Err(format!("Archive extract did not produce a file for {member}"));
    }
    match written.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("xwm") => xwm_to_wav(&written, &target),
        Some("fuz") => {
            let wav = target.join(format!("{}.wav", stem(&written)));
            if wav.is_file() {
                return Ok(wav);
            }
            let tmp = tempfile::Builder::new().prefix("modbox_bsa_fuz_").tempdir().map_err(|e| e.to_string())?;
            let xwm = decode_fuz(&written, tmp.path(), false)?;
            xwm_to_wav(&xwm, &target)
        }
        _ => Ok(written),
    }
}

pub fn decode_texture(path: &Path) -> Result<TextureImage, String> {
    let img = directxtex_native::read_dds_rgba_image(path)?;
    Ok(TextureImage { width: img.width, height: img.height, rgba: img.rgba })
}

pub fn prepare_texture_preview(root: &Path, archive: &str, member: &str) -> Result<(PathBuf, TextureImage), String> {
    let target = root.join(texture_cache_id(archive, member));
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    let written = archive_io::extract_member(archive, member, &target).map_err(|e| e.to_string())?;
    if !written.is_file() {
        return Err(format!("Archive extract did not produce a DDS file for {member}"));
    }
    let image = decode_texture(&written)?;
    Ok((written, image))
}

#[derive(Debug, Default)]
pub struct Polled {
    pub opened: Option<ArchiveDocument>,
    /// `(key, playable file, autoplay)`; the caller loads it, then calls [`PreviewJobs::audio_load_finished`].
    pub audio_ready: Option<(Key, PathBuf, bool)>,
}

pub struct PreviewJobs {
    archive_job: Option<Job<ArchiveJobResult>>,
    pub job_label: String,
    pub status_msg: String,
    pub result_msg: String,
    pub error_msg: String,

    audio_jobs: Vec<(Key, Job<PathBuf>)>,
    pub audio_label: String,
    pub audio_pending: Option<Key>,
    audio_autoplay: Option<Key>,
    pub audio_loaded: Option<Key>,
    pub audio_result_msg: String,
    pub audio_error_msg: String,
    audio_cache: HashMap<Key, PathBuf>,

    texture_jobs: Vec<(Key, Job<(PathBuf, TextureImage)>)>,
    pub texture_label: String,
    pub texture_pending: Option<Key>,
    pub texture_loaded: Option<Key>,
    pub texture_result_msg: String,
    pub texture_error_msg: String,
    texture_cache: HashMap<Key, PathBuf>,
    pub texture: Option<TextureImage>,
    pub texture_revision: u64,

    audio_root: Option<tempfile::TempDir>,
    texture_root: Option<tempfile::TempDir>,
}

impl Default for PreviewJobs {
    fn default() -> Self {
        Self::new()
    }
}

/// Creates the preview cache folder on first use so an unwritable temp dir is a UI error, not a startup panic.
fn temp_root(slot: &mut Option<tempfile::TempDir>, prefix: &str) -> Result<PathBuf, String> {
    if slot.is_none() {
        let dir = tempfile::Builder::new().prefix(prefix).tempdir().map_err(|e| format!("cannot create the preview cache folder: {e}"))?;
        *slot = Some(dir);
    }
    Ok(slot.as_ref().map(|d| d.path().to_path_buf()).unwrap_or_default())
}

impl PreviewJobs {
    pub fn new() -> Self {
        Self {
            archive_job: None,
            job_label: String::new(),
            status_msg: "Open a BSA or BA2 archive to browse its contents.".into(),
            result_msg: String::new(),
            error_msg: String::new(),
            audio_jobs: Vec::new(),
            audio_label: String::new(),
            audio_pending: None,
            audio_autoplay: None,
            audio_loaded: None,
            audio_result_msg: String::new(),
            audio_error_msg: String::new(),
            audio_cache: HashMap::new(),
            texture_jobs: Vec::new(),
            texture_label: String::new(),
            texture_pending: None,
            texture_loaded: None,
            texture_result_msg: String::new(),
            texture_error_msg: String::new(),
            texture_cache: HashMap::new(),
            texture: None,
            texture_revision: 0,
            audio_root: None,
            texture_root: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.archive_job.is_some()
    }

    pub fn audio_busy(&self) -> bool {
        !self.audio_jobs.is_empty()
    }

    pub fn texture_busy(&self) -> bool {
        !self.texture_jobs.is_empty()
    }

    fn start_job(&mut self, label: String, work: impl FnOnce() -> Result<ArchiveJobResult, String> + Send + 'static) {
        if self.is_busy() {
            self.status_msg = "Archive viewer is already busy.".into();
            return;
        }
        self.archive_job = Some(BackgroundJob::spawn(&label, move |_| Ok(work())));
        self.job_label = label;
        self.error_msg.clear();
        self.result_msg.clear();
    }

    /// `path` is already normalized.
    pub fn open_archive(&mut self, path: &str) {
        let path = path.to_owned();
        let label = format!("Opening {}", member_name(&path));
        self.start_job(label, move || archive_io::read_archive(&path).map(ArchiveJobResult::Opened).map_err(|e| e.to_string()));
    }

    pub fn extract_file(&mut self, archive: &str, member: &str, target_dir: &Path) {
        let (archive, member, dir) = (archive.to_owned(), member.to_owned(), target_dir.to_path_buf());
        self.start_job(format!("Extracting {}", member_name(&member)), move || {
            let written = archive_io::extract_member(&archive, &member, &dir).map_err(|e| e.to_string())?;
            Ok(ArchiveJobResult::ExtractedFile { file: member, written })
        });
    }

    pub fn extract_archive(&mut self, archive: &ArchiveDocument, target_dir: &Path) {
        let (path, dir) = (archive.path.clone(), target_dir.to_path_buf());
        self.start_job(format!("Extracting {}", archive.archive_name), move || {
            let (output_dir, file_count) = archive_io::extract_archive(&path, &dir).map_err(|e| e.to_string())?;
            Ok(ArchiveJobResult::ExtractedArchive { output_dir, file_count })
        });
    }

    /// Returns the cached file to load, else starts preparing it with autoplay on.
    pub fn request_audio(&mut self, key: Key) -> Option<PathBuf> {
        if let Some(path) = self.audio_cache.get(&key).filter(|p| p.is_file()) {
            return Some(path.clone());
        }
        if self.audio_busy() && self.audio_pending.as_ref() == Some(&key) {
            return None;
        }
        let root = match temp_root(&mut self.audio_root, "modbox_bsa_audio_") {
            Ok(root) => root,
            Err(e) => {
                self.audio_error_msg = e;
                return None;
            }
        };
        self.audio_autoplay = Some(key.clone());
        self.audio_label = format!("Preparing audio preview for {}", member_name(&key.1));
        self.audio_pending = Some(key.clone());
        self.audio_error_msg.clear();
        self.audio_result_msg.clear();
        let (archive, member) = key.clone();
        let label = self.audio_label.clone();
        self.audio_jobs.push((key, BackgroundJob::spawn(&label, move |_| Ok(prepare_audio_preview(&root, &archive, &member)))));
        None
    }

    /// Called after the caller tried to load `key` into the player.
    pub fn audio_load_finished(&mut self, key: Key, result: Result<(), String>) {
        match result {
            Err(e) => {
                self.audio_error_msg = e;
                self.audio_result_msg.clear();
            }
            Ok(()) => {
                self.audio_result_msg = format!("Preview ready for {}.", member_name(&key.1));
                self.audio_error_msg.clear();
                self.audio_loaded = Some(key);
            }
        }
    }

    pub fn sync_texture(&mut self, selected: Option<Key>) {
        let Some(key) = selected else {
            self.clear_texture(true);
            return;
        };
        if self.texture_loaded.as_ref() == Some(&key) && self.texture.is_some() {
            return;
        }
        if let Some(path) = self.texture_cache.get(&key).filter(|p| p.is_file()).cloned() {
            match decode_texture(&path) {
                Ok(image) => self.set_texture(key, image),
                Err(e) => {
                    self.clear_texture(true);
                    self.texture_error_msg = e;
                    self.texture_result_msg.clear();
                }
            }
            return;
        }
        if self.texture_busy() && self.texture_pending.as_ref() == Some(&key) {
            return;
        }
        let root = match temp_root(&mut self.texture_root, "modbox_bsa_dds_") {
            Ok(root) => root,
            Err(e) => {
                self.texture_error_msg = e;
                return;
            }
        };
        self.texture_label = format!("Preparing DDS preview for {}", member_name(&key.1));
        self.texture_pending = Some(key.clone());
        self.texture_error_msg.clear();
        self.texture_result_msg.clear();
        let (archive, member) = key.clone();
        let label = self.texture_label.clone();
        self.texture_jobs.push((key, BackgroundJob::spawn(&label, move |_| Ok(prepare_texture_preview(&root, &archive, &member)))));
    }

    fn set_texture(&mut self, key: Key, image: TextureImage) {
        self.texture_result_msg = format!("Preview ready for {}.", member_name(&key.1));
        self.texture_error_msg.clear();
        self.texture = Some(image);
        self.texture_revision += 1;
        self.texture_loaded = Some(key);
    }

    pub fn clear_texture(&mut self, release_cache_state: bool) {
        if self.texture.take().is_some() {
            self.texture_revision += 1;
        }
        if release_cache_state {
            self.texture_loaded = None;
        }
    }

    /// Called once per frame.
    pub fn poll(&mut self, archives: &[ArchiveDocument], selected_texture: Option<&Key>) -> Polled {
        let mut polled = Polled::default();
        let is_open = |path: &str| archives.iter().any(|a| a.path == path);

        if let Some(result) = self.archive_job.as_mut().and_then(BackgroundJob::take_result) {
            self.archive_job = None;
            self.job_label.clear();
            match result.and_then(|r| r) {
                Err(e) => {
                    self.error_msg = e;
                    self.status_msg.clear();
                }
                Ok(ArchiveJobResult::Opened(doc)) => {
                    self.status_msg = format!("Opened {}.", doc.archive_name);
                    self.result_msg = format!("Loaded {} file(s) from {}.", thousands(doc.file_count), doc.archive_name);
                    polled.opened = Some(doc);
                }
                Ok(ArchiveJobResult::ExtractedFile { file, written }) => {
                    self.status_msg = format!("Extracted {file}");
                    self.result_msg = format!("Wrote {}", written.display());
                }
                Ok(ArchiveJobResult::ExtractedArchive { output_dir, file_count }) => {
                    self.status_msg = format!("Extracted {} file(s).", thousands(file_count));
                    self.result_msg = format!("Wrote archive contents to {}", output_dir.display());
                }
            }
        }

        let mut processed = false;
        for (key, result) in take_finished(&mut self.audio_jobs) {
            processed = true;
            match result {
                Err(e) => {
                    if self.audio_pending.as_ref() == Some(&key) {
                        self.audio_error_msg = e;
                        self.audio_result_msg.clear();
                        self.audio_pending = None;
                        self.audio_autoplay = None;
                    }
                }
                Ok(path) => {
                    let autoplay = self.audio_autoplay.as_ref() == Some(&key);
                    self.audio_pending = None;
                    self.audio_autoplay = None;
                    if is_open(&key.0) {
                        self.audio_cache.insert(key.clone(), path.clone());
                        polled.audio_ready = Some((key, path, autoplay));
                    }
                }
            }
        }
        if processed {
            self.audio_label.clear();
        }

        let mut processed = false;
        for (key, result) in take_finished(&mut self.texture_jobs) {
            processed = true;
            match result {
                Err(e) => {
                    if self.texture_pending.as_ref() == Some(&key) {
                        self.texture_error_msg = e;
                        self.texture_result_msg.clear();
                        self.texture_pending = None;
                    }
                }
                Ok((path, image)) => {
                    self.texture_pending = None;
                    if !is_open(&key.0) {
                        continue;
                    }
                    self.texture_cache.insert(key.clone(), path);
                    if selected_texture == Some(&key) {
                        self.clear_texture(false);
                        self.set_texture(key, image);
                    }
                }
            }
        }
        if processed {
            self.texture_label.clear();
        }
        polled
    }

    /// Returns true when the loaded audio belonged to the archive, so the caller clears the player.
    pub fn drop_archive(&mut self, archive_path: &str) -> bool {
        self.audio_cache.retain(|k, _| k.0 != archive_path);
        self.texture_cache.retain(|k, _| k.0 != archive_path);
        let audio_loaded_here = self.audio_loaded.as_ref().is_some_and(|k| k.0 == archive_path);
        if audio_loaded_here {
            self.audio_loaded = None;
            self.audio_result_msg.clear();
            self.audio_error_msg.clear();
        }
        if self.audio_pending.as_ref().is_some_and(|k| k.0 == archive_path) {
            self.audio_pending = None;
            self.audio_autoplay = None;
            self.audio_label.clear();
        }
        if self.texture_loaded.as_ref().is_some_and(|k| k.0 == archive_path) {
            self.clear_texture(true);
            self.texture_result_msg.clear();
            self.texture_error_msg.clear();
        }
        if self.texture_pending.as_ref().is_some_and(|k| k.0 == archive_path) {
            self.texture_pending = None;
            self.texture_label.clear();
        }
        audio_loaded_here
    }

    /// Close All's cache reset; the caller clears the player.
    pub fn clear_all(&mut self) {
        self.audio_cache.clear();
        self.audio_loaded = None;
        self.audio_pending = None;
        self.audio_autoplay = None;
        self.audio_result_msg.clear();
        self.audio_error_msg.clear();
        self.texture_cache.clear();
        self.texture_loaded = None;
        self.texture_pending = None;
        self.texture_result_msg.clear();
        self.texture_error_msg.clear();
        self.clear_texture(true);
    }

    pub fn remove_temp_roots(&mut self) {
        self.audio_root = None;
        self.texture_root = None;
    }

    pub fn temp_roots(&self) -> [Option<&Path>; 2] {
        [self.audio_root.as_ref().map(|d| d.path()), self.texture_root.as_ref().map(|d| d.path())]
    }
}

/// Removes finished jobs and returns their flattened outcomes, oldest first.
fn take_finished<T>(jobs: &mut Vec<(Key, Job<T>)>) -> Vec<(Key, Result<T, String>)> {
    let mut done = Vec::new();
    let mut i = 0;
    while i < jobs.len() {
        match jobs[i].1.take_result() {
            Some(result) => {
                let (key, _job) = jobs.remove(i);
                done.push((key, result.and_then(|r| r)));
            }
            None => i += 1,
        }
    }
    done
}
