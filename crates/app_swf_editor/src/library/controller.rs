//! Catalog queries and personal-library writes run on one executor thread; previews, geometry and imports on
//! one worker thread, dropped when their epoch is stale.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use swf_native::shapes::ShapeDef;

use super::catalog::{Asset, CANCELLED, Catalog, Entry, Filters, PAGE_SIZE, Page, add_personal};
use super::worker::{canonical_asset, import_file, preview};
use crate::commands::group_digits;

pub const MAX_PAGES: usize = 8;
pub const MAX_PREVIEWS: usize = 6;
pub const MAX_PIXELS_BYTES: usize = 16 * 1024 * 1024;
const MAX_WORK: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Preview = 0,
    Content = 1,
    Import = 2,
}

enum Job {
    Preview { asset: Asset, size: u32, cache: PathBuf },
    Content { asset: Asset },
    Import { filename: PathBuf, threshold: u8 },
}

struct Request {
    id: u64,
    kind: Kind,
    epoch: u64,
    job: Job,
}

enum Outcome {
    Stale,
    Preview(Result<(Vec<u8>, String, bool), String>),
    Content(Result<(ShapeDef, Vec<u8>, String), String>),
    Import(Result<(Vec<Entry>, Vec<String>), String>),
}

struct Response {
    id: u64,
    outcome: Outcome,
}

struct Worker {
    requests: SyncSender<Request>,
    results: Receiver<Response>,
    stopped: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

type Epochs = Arc<[AtomicU64; 3]>;

fn run_worker(requests: Receiver<Request>, results: Sender<Response>, stopped: Arc<AtomicBool>, epochs: Epochs) {
    while !stopped.load(Ordering::Relaxed) {
        let request = match requests.recv_timeout(Duration::from_millis(100)) {
            Ok(r) => r,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        let outcome = if request.epoch != epochs[request.kind as usize].load(Ordering::Relaxed) {
            Outcome::Stale
        } else {
            match request.job {
                Job::Preview { asset, size, cache } => Outcome::Preview(preview(&asset, size, &cache)),
                Job::Content { asset } => Outcome::Content(canonical_asset(&asset).map(|(s, g, w, _)| (s, g, w))),
                Job::Import { filename, threshold } => Outcome::Import(import_file(&filename, threshold)),
            }
        };
        if results.send(Response { id: request.id, outcome }).is_err() {
            break;
        }
    }
}

struct Executor {
    jobs: Option<Sender<Box<dyn FnOnce() + Send>>>,
    handle: Option<JoinHandle<()>>,
}

impl Executor {
    fn new() -> Self {
        let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
        let handle = std::thread::Builder::new()
            .name("swf-library-catalog".into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .ok();
        Self { jobs: Some(tx), handle }
    }

    fn submit<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
        let (tx, rx) = channel();
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Box::new(move || {
                let _ = tx.send(f());
            }));
        }
        rx
    }

    /// Drops queued work; a running job finishes on its own (results are then ignored).
    fn shutdown(&mut self) {
        self.jobs = None;
        self.handle.take();
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Metrics {
    pub previews: usize,
    pub disk_hits: usize,
    pub stale_results: usize,
}

pub struct LibraryController {
    catalog: Arc<Mutex<Catalog>>,
    sources: (Option<PathBuf>, PathBuf, PathBuf, String),
    pub cache_dir: PathBuf,
    pub filters: Filters,
    pub pages: IndexMap<usize, Vec<Asset>>,
    pub total: usize,
    pub categories: Vec<String>,
    pub sources_list: Vec<String>,
    pub error: String,
    pub status: String,
    pub selection: Option<Asset>,
    pub geometry: Option<Vec<u8>>,
    pub shape: Option<ShapeDef>,
    pub selection_error: String,
    pub pixels: IndexMap<(String, u32), Vec<u8>>,
    pub errors: IndexMap<(String, u32), String>,
    pub warnings: IndexMap<String, String>,
    pub import_status: String,
    pub metrics: Metrics,
    executor: Executor,
    future: Option<(u64, Receiver<Result<Page, String>>)>,
    cancel: Arc<AtomicBool>,
    generation: u64,
    page_requests: VecDeque<usize>,
    revision: String,
    check_at: Instant,
    worker: Option<Worker>,
    epochs: Epochs,
    serial: u64,
    work: HashMap<u64, (Kind, u64, Option<(String, u32)>)>,
    wanted: Vec<(Asset, u32)>,
    selection_request: Option<u64>,
    import_request: Option<u64>,
    deferred_import: Option<(PathBuf, u8)>,
    write_future: Option<Receiver<Result<usize, String>>>,
    import_cancel: Arc<AtomicBool>,
    import_game: String,
    import_warnings: Vec<String>,
    closed: bool,
}

impl LibraryController {
    pub fn new(base: Option<&Path>, personal: &Path, cache_dir: &Path, game: &str) -> Self {
        let catalogs = cache_dir.join("catalogs");
        let catalog = Catalog::new(base, personal, &catalogs, game);
        let revision = catalog.revision();
        let mut controller = Self {
            sources: (catalog.base.clone(), catalog.personal.clone(), catalog.cache_dir.clone(), game.into()),
            catalog: Arc::new(Mutex::new(catalog)),
            cache_dir: cache_dir.to_path_buf(),
            filters: Filters::default(),
            pages: IndexMap::new(),
            total: 0,
            categories: Vec::new(),
            sources_list: Vec::new(),
            error: String::new(),
            status: "Loading library metadata…".into(),
            selection: None,
            geometry: None,
            shape: None,
            selection_error: String::new(),
            pixels: IndexMap::new(),
            errors: IndexMap::new(),
            warnings: IndexMap::new(),
            import_status: String::new(),
            metrics: Metrics::default(),
            executor: Executor::new(),
            future: None,
            cancel: Arc::new(AtomicBool::new(false)),
            generation: 0,
            page_requests: VecDeque::new(),
            revision,
            check_at: Instant::now(),
            worker: None,
            epochs: Arc::new([AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)]),
            serial: 0,
            work: HashMap::new(),
            wanted: Vec::new(),
            selection_request: None,
            import_request: None,
            deferred_import: None,
            write_future: None,
            import_cancel: Arc::new(AtomicBool::new(false)),
            import_game: game.into(),
            import_warnings: Vec::new(),
            closed: false,
        };
        controller.search(None, false);
        controller
    }

    pub fn game(&self) -> &str {
        &self.sources.3
    }

    pub fn personal(&self) -> &Path {
        &self.sources.1
    }

    pub fn loading(&self) -> bool {
        self.future.is_some()
    }

    pub fn importing(&self) -> bool {
        self.import_request.is_some() || self.deferred_import.is_some() || self.write_future.is_some()
    }

    pub fn worker_running(&self) -> bool {
        self.worker.is_some()
    }

    pub fn wanted_len(&self) -> usize {
        self.wanted.len()
    }

    fn epoch(&self, kind: Kind) -> u64 {
        self.epochs[kind as usize].load(Ordering::Relaxed)
    }

    fn bump(&self, kind: Kind) {
        self.epochs[kind as usize].fetch_add(1, Ordering::Relaxed);
    }

    fn current_revision(&self) -> String {
        let (base, personal, cache, game) = &self.sources;
        Catalog::new(base.as_deref(), personal, cache, game).revision()
    }

    pub fn search(&mut self, filters: Option<Filters>, reset_selection: bool) {
        if self.closed {
            return;
        }
        if let Some(f) = filters {
            self.filters = f;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.generation += 1;
        self.cancel = Arc::new(AtomicBool::new(false));
        self.pages.clear();
        self.page_requests.clear();
        self.total = 0;
        self.error.clear();
        self.status = "Loading library metadata…".into();
        self.pause();
        if reset_selection {
            self.select(None);
        }
        self.query(0);
    }

    pub fn set_source(&mut self, base: Option<&Path>, game: &str) {
        let (_, personal, cache, _) = self.sources.clone();
        let catalog = Catalog::new(base, &personal, &cache, game);
        self.sources = (catalog.base.clone(), personal, cache, game.into());
        self.revision = catalog.revision();
        self.catalog = Arc::new(Mutex::new(catalog));
        self.categories.clear();
        self.sources_list.clear();
        self.search(Some(Filters::default()), true);
    }

    fn query(&mut self, offset: usize) {
        let (catalog, filters, cancel) = (self.catalog.clone(), self.filters.clone(), self.cancel.clone());
        let rx = self.executor.submit(move || {
            let mut catalog = catalog.lock().unwrap_or_else(|e| e.into_inner());
            catalog.query(&filters, offset, PAGE_SIZE, Some(&cancel))
        });
        self.future = Some((self.generation, rx));
    }

    pub fn asset_at(&mut self, index: usize) -> Option<Asset> {
        let offset = index / PAGE_SIZE * PAGE_SIZE;
        if let Some(i) = self.pages.get_index_of(&offset) {
            let last = self.pages.len() - 1;
            self.pages.move_index(i, last);
            return self.pages[last].get(index - offset).cloned();
        }
        if !self.page_requests.contains(&offset) && self.page_requests.len() < MAX_PAGES {
            self.page_requests.push_back(offset);
        }
        None
    }

    pub fn select(&mut self, asset: Option<Asset>) {
        if self.selection == asset {
            return;
        }
        self.bump(Kind::Content);
        (self.selection, self.geometry, self.shape) = (asset, None, None);
        self.selection_error.clear();
        self.selection_request = None;
    }

    pub fn want_previews(&mut self, assets: &[Asset], size: u32) {
        let same = assets.len() == self.wanted.len() && assets.iter().zip(&self.wanted).all(|(a, (w, s))| a.key == w.key && *s == size);
        if !same {
            self.bump(Kind::Preview);
            self.wanted = assets.iter().map(|a| (a.clone(), size)).collect();
        }
    }

    pub fn pause(&mut self) {
        self.wanted.clear();
        self.bump(Kind::Preview);
    }

    fn ensure_worker(&mut self) -> &Worker {
        if self.worker.is_none() {
            let (req_tx, req_rx) = sync_channel(8);
            let (res_tx, res_rx) = channel();
            let stopped = Arc::new(AtomicBool::new(false));
            let (s, e) = (stopped.clone(), self.epochs.clone());
            let handle = std::thread::Builder::new()
                .name("swf-library-preview".into())
                .spawn(move || run_worker(req_rx, res_tx, s, e))
                .ok();
            self.worker = Some(Worker { requests: req_tx, results: res_rx, stopped, handle });
        }
        self.worker.as_ref().unwrap()
    }

    fn submit(&mut self, kind: Kind, job: Job, key: Option<(String, u32)>) -> Option<u64> {
        if self.work.len() >= MAX_WORK {
            return None;
        }
        let id = self.serial + 1;
        let epoch = self.epoch(kind);
        match self.ensure_worker().requests.try_send(Request { id, kind, epoch, job }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return None,
            Err(TrySendError::Disconnected(_)) => {
                self.helper_exited();
                return None;
            }
        }
        self.serial = id;
        self.work.insert(id, (kind, epoch, key));
        Some(id)
    }

    pub fn request_import(&mut self, filename: &Path, threshold: u8) -> bool {
        if self.importing() {
            return false;
        }
        self.import_cancel = Arc::new(AtomicBool::new(false));
        self.import_game = self.game().to_string();
        self.import_warnings.clear();
        self.bump(Kind::Import);
        self.deferred_import = Some((filename.to_path_buf(), threshold));
        self.import_status = "Reading and validating copied assets…".into();
        true
    }

    pub fn save_assets(&mut self, entries: Vec<Entry>) -> bool {
        if self.importing() {
            return false;
        }
        self.import_cancel = Arc::new(AtomicBool::new(false));
        self.import_warnings.clear();
        let game = self.game().to_string();
        self.write(entries, game);
        true
    }

    fn write(&mut self, entries: Vec<Entry>, game: String) {
        self.import_status = "Saving copied assets to your library…".into();
        let (personal, cancel) = (self.personal().to_path_buf(), self.import_cancel.clone());
        self.write_future = Some(self.executor.submit(move || add_personal(&personal, &game, &entries, &|| cancel.load(Ordering::Relaxed))));
    }

    /// A thread cannot be killed mid-import: the running import finishes and its stale result is dropped.
    pub fn cancel_import(&mut self) {
        self.import_cancel.store(true, Ordering::Relaxed);
        self.bump(Kind::Import);
        self.import_request = None;
        self.deferred_import = None;
        self.write_future = None;
        self.import_status = "Import cancelled.".into();
    }

    fn helper_exited(&mut self) {
        self.selection_error = "Preview helper exited. Select again or retry.".into();
        self.error = "Library preview helper exited. Retry the library to restart it.".into();
        if self.import_request.is_some() {
            self.import_status = "Import failed: preview helper exited.".into();
        }
        self.import_request = None;
        self.selection_request = None;
        self.close_worker();
    }

    pub fn poll(&mut self) {
        if self.closed {
            return;
        }
        if let Some((generation, rx)) = &self.future {
            let generation = *generation;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.future = None;
                    match result {
                        Ok(Ok(page)) if generation == self.generation => {
                            self.pages.insert(page.offset, page.assets);
                            while self.pages.len() > MAX_PAGES {
                                self.pages.shift_remove_index(0);
                            }
                            (self.total, self.revision) = (page.total, page.revision);
                            if page.offset == 0 {
                                (self.categories, self.sources_list) = (page.categories, page.sources);
                            }
                            self.status = format!("{} assets", group_digits(self.total));
                        }
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) if e.starts_with(CANCELLED) => {
                            if generation == self.generation {
                                self.search(None, true);
                            }
                        }
                        Ok(Err(e)) => (self.error, self.status) = (e, "Library unavailable".into()),
                        Err(_) => (self.error, self.status) = ("Library catalog thread stopped".into(), "Library unavailable".into()),
                    }
                }
            }
        }
        if self.future.is_none() && self.error.is_empty() {
            if let Some(offset) = self.page_requests.pop_front() {
                if !self.pages.contains_key(&offset) {
                    self.query(offset);
                }
            }
        }
        if Instant::now() >= self.check_at {
            self.check_at = Instant::now() + Duration::from_secs(1);
            let revision = self.current_revision();
            if revision != self.revision && self.write_future.is_none() {
                self.revision = revision;
                self.search(None, true);
            }
        }
        if let Some(rx) = &self.write_future {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.write_future = None;
                    match result {
                        Ok(Ok(count)) => {
                            self.import_status = format!("Added {} copied assets.", group_digits(count));
                            if let Some(first) = self.import_warnings.first() {
                                self.import_status += &format!(" Skipped {} unsupported definitions: {first}", self.import_warnings.len());
                            }
                            self.search(None, true);
                        }
                        Ok(Err(e)) if e.starts_with(CANCELLED) => self.import_status = "Import cancelled; no assets added.".into(),
                        Ok(Err(e)) => self.import_status = format!("Import failed: {e}"),
                        Err(_) => self.import_status = "Import cancelled; no assets added.".into(),
                    }
                }
            }
        }
        self.drain_results();
        while self.pixels.len() > 128 || self.pixels.values().map(Vec::len).sum::<usize>() > MAX_PIXELS_BYTES {
            self.pixels.shift_remove_index(0);
        }
        while self.errors.len() > 512 {
            self.errors.shift_remove_index(0);
        }
        while self.warnings.len() > 512 {
            self.warnings.shift_remove_index(0);
        }
        if !self.error.is_empty() {
            return;
        }
        if let Some((filename, threshold)) = self.deferred_import.clone() {
            if let Some(id) = self.submit(Kind::Import, Job::Import { filename, threshold }, None) {
                (self.import_request, self.deferred_import) = (Some(id), None);
            }
        }
        if let Some(asset) = self.selection.clone() {
            if self.geometry.is_none() && self.selection_error.is_empty() && self.selection_request.is_none() {
                self.selection_request = self.submit(Kind::Content, Job::Content { asset }, None);
            }
        }
        let preview_epoch = self.epoch(Kind::Preview);
        let pending: HashSet<(String, u32)> =
            self.work.values().filter(|(k, e, _)| *k == Kind::Preview && *e == preview_epoch).filter_map(|(_, _, key)| key.clone()).collect();
        for (asset, size) in self.wanted.clone() {
            let key = (asset.key.clone(), size);
            if let Some(i) = self.pixels.get_index_of(&key) {
                let last = self.pixels.len() - 1;
                self.pixels.move_index(i, last);
                continue;
            }
            if self.errors.contains_key(&key) || pending.contains(&key) {
                continue;
            }
            if self.work.values().filter(|(k, _, _)| *k == Kind::Preview).count() >= MAX_PREVIEWS {
                break;
            }
            let cache = self.cache_dir.join("previews");
            if self.submit(Kind::Preview, Job::Preview { asset, size, cache }, Some(key)).is_none() {
                break;
            }
        }
    }

    fn drain_results(&mut self) {
        for _ in 0..8 {
            let Some(worker) = &self.worker else { return };
            let response = match worker.results.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => return self.helper_exited(),
            };
            let Some((kind, epoch, key)) = self.work.remove(&response.id) else { continue };
            if matches!(response.outcome, Outcome::Stale) || epoch != self.epoch(kind) {
                self.metrics.stale_results += 1;
                continue;
            }
            match response.outcome {
                Outcome::Content(result) if Some(response.id) == self.selection_request => match result {
                    Ok((shape, geometry, warning)) => {
                        (self.shape, self.geometry) = (Some(shape), Some(geometry));
                        if let (false, Some(asset)) = (warning.is_empty(), &self.selection) {
                            self.warnings.insert(asset.key.clone(), warning);
                        }
                    }
                    Err(e) => self.selection_error = e,
                },
                Outcome::Import(result) if Some(response.id) == self.import_request => {
                    self.import_request = None;
                    match result {
                        Ok((entries, warnings)) => {
                            self.import_warnings = warnings;
                            let game = self.import_game.clone();
                            self.write(entries, game);
                        }
                        Err(e) => self.import_status = format!("Import failed: {e}"),
                    }
                }
                Outcome::Preview(result) => {
                    let Some(key) = key else { continue };
                    match result {
                        Ok((pixels, warning, disk_hit)) => {
                            self.pixels.insert(key.clone(), pixels);
                            self.metrics.previews += 1;
                            self.metrics.disk_hits += usize::from(disk_hit);
                            if !warning.is_empty() {
                                self.warnings.insert(key.0, warning);
                            }
                        }
                        Err(e) => {
                            self.errors.insert(key, e);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn retry(&mut self) {
        self.errors.clear();
        self.selection_error.clear();
        self.selection_request = None;
        self.search(None, false);
    }

    fn close_worker(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stopped.store(true, Ordering::Relaxed);
            // The thread exits within its 100 ms poll or after the current job; it is not joined here.
            worker.handle.take();
        }
        self.work.clear();
        self.selection_request = None;
    }

    pub fn close(&mut self) {
        if self.closed {
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel_import();
        self.close_worker();
        self.closed = true;
        self.executor.shutdown();
        self.future = None;
        self.pages.clear();
        self.pixels.clear();
    }
}

impl Drop for LibraryController {
    fn drop(&mut self) {
        self.close();
    }
}
