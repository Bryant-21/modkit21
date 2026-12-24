use std::path::{Path, PathBuf};

use mk_core::paths::AppPaths;
use tool_window::chrome;
use tool_window::job::{BackgroundJob, JobContext};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::{FileFilter, pick_file, pick_folder};
use ui_kit::widgets::{action_button, form_row_label, path_row, scaled};

/// What a worker leaves for the UI: the green result and/or the red error line.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Outcome {
    pub result: String,
    pub error: String,
}

impl Outcome {
    pub fn result(text: impl Into<String>) -> Self {
        Self { result: text.into(), error: String::new() }
    }
    pub fn error(text: impl Into<String>) -> Self {
        Self { result: String::new(), error: text.into() }
    }
}

#[derive(Default)]
pub struct Batch {
    pub error: String,
    pub result: String,
    job: Option<BackgroundJob<Outcome>>,
}

impl Batch {
    pub fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.is_running())
    }

    pub fn start<F>(&mut self, label: &str, work: F)
    where
        F: FnOnce(&JobContext) -> Result<Outcome, String> + Send + 'static,
    {
        if self.running() {
            return;
        }
        self.error.clear();
        self.result.clear();
        self.job = Some(BackgroundJob::spawn(label, work));
    }

    /// Moves a finished job's outcome into `result` / `error`; call once per frame.
    pub fn poll(&mut self) {
        let Some(job) = self.job.as_mut().filter(|j| !j.is_running()) else { return };
        match job.take_result() {
            Some(Ok(outcome)) => {
                self.result = outcome.result;
                if !outcome.error.is_empty() {
                    self.error = outcome.error;
                }
            }
            Some(Err(e)) => self.error = format!("Error: {e}"),
            None => {}
        }
        self.job = None;
    }

    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }

    pub fn footer(&mut self, ui: &Ui) {
        chrome::draw_footer(ui, &mut self.error, &self.result, self.job.as_ref());
    }

    pub fn cleanup(&mut self) {
        self.job = None;
    }

    /// Blocks until the job ends, then polls (tests and headless callers).
    pub fn wait(&mut self) {
        while self.running() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.poll();
    }
}

/// Run while idle, Cancel while running; true when Run was clicked.
pub fn run_or_cancel(ui: &Ui, batch: &Batch) -> bool {
    if batch.running() {
        if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
            batch.cancel();
        }
        false
    } else {
        ui.button_with_size("Run", [scaled(ui, 120.0), 0.0])
    }
}

pub fn run_cancel_buttons(ui: &Ui, batch: &Batch, can_run: bool) -> bool {
    let running = batch.running();
    let run = action_button(ui, "Run", true, scaled(ui, 120.0), 0.0, "", can_run && !running);
    if running {
        if ui.content_region_avail()[0] >= scaled(ui, 250.0) {
            ui.same_line();
        }
        if action_button(ui, "Cancel", false, scaled(ui, 120.0), 0.0, "", true) {
            batch.cancel();
        }
    }
    run
}

pub fn text_field(ui: &Ui, label: &str, value: &mut String) -> bool {
    form_row_label(ui, label);
    ui.set_next_item_width(-1.0);
    ui.input_text(format!("##{label}"), value).build()
}

pub fn int_field(ui: &Ui, label: &str, value: &mut i32, min: Option<i32>, max: Option<i32>) -> bool {
    form_row_label(ui, label);
    ui.set_next_item_width(-1.0);
    let changed = ui.input_int_config(format!("##{label}")).step(1).step_fast(10).build(value);
    *value = clamp_opt(*value, min, max);
    changed
}

pub fn float_field(ui: &Ui, label: &str, value: &mut f32, min: Option<f32>, max: Option<f32>) -> bool {
    form_row_label(ui, label);
    ui.set_next_item_width(-1.0);
    let changed = ui.input_float_config(format!("##{label}")).step(0.1).step_fast(1.0).build(value);
    *value = clamp_opt(*value, min, max);
    changed
}

fn clamp_opt<T: PartialOrd>(mut v: T, min: Option<T>, max: Option<T>) -> T {
    if let Some(min) = min.filter(|m| v < *m) {
        v = min;
    }
    if let Some(max) = max.filter(|m| v > *m) {
        v = max;
    }
    v
}

/// Path row with a folder picker; true when the path changed (typed or picked).
pub fn folder_row(ui: &Ui, label: &str, path: &mut String, title: &str) -> bool {
    let before = path.clone();
    if path_row(ui, label, path)
        && let Some(picked) = pick_folder(title, path)
    {
        *path = picked.display().to_string();
    }
    *path != before
}

pub fn file_row(ui: &Ui, label: &str, path: &mut String, title: &str, filters: &[FileFilter]) -> bool {
    let before = path.clone();
    if path_row(ui, label, path)
        && let Some(picked) = pick_file(title, filters, path)
    {
        *path = picked.display().to_string();
    }
    *path != before
}

/// Path row whose Browse tries a folder first, then a file.
pub fn folder_or_file_row(ui: &Ui, label: &str, path: &mut String, title: &str, filters: &[FileFilter]) -> bool {
    let before = path.clone();
    if path_row(ui, label, path)
        && let Some(picked) = pick_folder(title, path).or_else(|| pick_file(title, filters, path))
    {
        *path = picked.display().to_string();
    }
    *path != before
}

/// `<parent>/<name><suffix>` for a source folder, the default output when none is set.
pub fn sibling_output(src: &str, suffix: &str) -> Option<String> {
    let src = Path::new(src.trim_end_matches(['/', '\\']));
    let name = src.file_name()?.to_string_lossy();
    Some(src.with_file_name(format!("{name}{suffix}")).display().to_string())
}

/// Source + Output folder rows; a new valid Source fills an empty Output with `<src><suffix>`.
pub fn source_output_rows(ui: &Ui, src: &mut String, out: &mut String, suffix: &str, src_title: &str, out_title: &str) {
    if folder_row(ui, "Source", src, src_title) && out.is_empty() && Path::new(src.as_str()).is_dir() {
        *out = sibling_output(src, suffix).unwrap_or_default();
    }
    if path_row(ui, "Output", out)
        && let Some(picked) = pick_folder(out_title, out)
    {
        *out = picked.display().to_string();
    }
}

/// Source WAV + Output Dir rows; a new existing WAV fills an empty Output Dir with its folder.
pub fn wav_source_rows(ui: &Ui, wav: &mut String, out: &mut String) {
    if file_row(ui, "Source WAV", wav, "Select single-shot WAV", &[("WAV files", "*.wav")])
        && out.is_empty()
        && Path::new(wav.as_str()).is_file()
    {
        *out = Path::new(wav.as_str()).parent().map(|p| p.display().to_string()).unwrap_or_default();
    }
    if path_row(ui, "Output Dir", out)
        && let Some(picked) = pick_folder("Select output directory", out)
    {
        *out = picked.display().to_string();
    }
}

/// Digit-only tokens of a `,`/`;` list, in order (`"300; 450, x"` -> `[300, 450]`).
pub fn parse_int_csv(text: &str) -> Vec<u32> {
    text.replace(';', ",")
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|t| t.parse().ok())
        .collect()
}

/// `(absolute path, relative dir)` for a file (`None`) or a folder walk.
pub fn collect_files(input: &Path, filter: impl Fn(&Path) -> bool, include_subdirs: bool) -> Vec<(PathBuf, Option<String>)> {
    let input = std::path::absolute(input).unwrap_or_else(|_| input.to_path_buf());
    if input.is_file() {
        return if filter(&input) { vec![(input, None)] } else { Vec::new() };
    }
    let mut out = Vec::new();
    walk(&input, "", &filter, include_subdirs, &mut out);
    out
}

fn walk(dir: &Path, rel: &str, filter: &impl Fn(&Path) -> bool, recurse: bool, out: &mut Vec<(PathBuf, Option<String>)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let mut subdirs = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(entry.file_name());
        } else if filter(&path) {
            out.push((path, Some(rel.to_owned())));
        }
    }
    if recurse {
        for name in subdirs {
            let name = name.to_string_lossy();
            let child_rel = if rel.is_empty() { name.to_string() } else { format!("{rel}{}{name}", std::path::MAIN_SEPARATOR) };
            walk(&dir.join(name.as_ref()), &child_rel, filter, recurse, out);
        }
    }
}

pub fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// `resource/<subdir>/<name>`, `resource/<name>`, then PATH; `None` if absent.
pub fn find_resource_tool(name: &str, subdir: &str) -> Option<PathBuf> {
    let res = AppPaths::discover().resource_dir();
    let mut candidates = Vec::new();
    if !subdir.is_empty() {
        candidates.push(res.join(subdir).join(name));
    }
    candidates.push(res.join(name));
    candidates.into_iter().find(|c| c.is_file()).or_else(|| {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .map(|dir| dir.join(name))
            .find(|c| c.is_file())
    })
}

pub fn thousands(n: impl Into<i128>) -> String {
    let n: i128 = n.into();
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// Half the CPUs (2 when unknown), at least 1.
pub fn half_cpus() -> usize {
    (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2) / 2).max(1)
}

/// Runs `work` over `items` on `workers` threads; `on_result` runs on the calling thread in completion order;
/// workers stop taking items once `stop()` is true.
pub fn run_pool<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    stop: &(dyn Fn() -> bool + Sync),
    work: &(dyn Fn(&T) -> R + Sync),
    on_result: &mut dyn FnMut(R),
) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..workers.max(1) {
            let (tx, next) = (tx.clone(), &next);
            scope.spawn(move || {
                while !stop() {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(item) = items.get(index) else { break };
                    if tx.send(work(item)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        rx.into_iter().for_each(on_result);
    });
}

/// Newlines become CRLF on Windows.
pub fn write_text_py(path: &Path, text: &str) -> std::io::Result<()> {
    if cfg!(windows) { std::fs::write(path, text.replace('\n', "\r\n")) } else { std::fs::write(path, text) }
}

/// UTF-8 with universal newlines.
pub fn read_text_py(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Fails if `dest` exists.
pub fn copy_tree(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() { copy_tree(&entry.path(), &to)? } else { std::fs::copy(entry.path(), &to).map(drop)? }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_files_file_and_tree() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        for f in ["b.dds", "a.dds", "x.txt", "sub/c.DDS"] {
            std::fs::write(dir.path().join(f), b"").unwrap();
        }
        let dds = |p: &Path| has_ext(p, &["dds"]);
        let all = collect_files(dir.path(), dds, true);
        let names: Vec<_> = all.iter().map(|(p, r)| (p.file_name().unwrap().to_string_lossy().into_owned(), r.clone().unwrap())).collect();
        assert_eq!(names, [("a.dds".into(), String::new()), ("b.dds".into(), String::new()), ("c.DDS".into(), "sub".into())]);
        assert_eq!(collect_files(dir.path(), dds, false).len(), 2);
        assert_eq!(collect_files(&dir.path().join("a.dds"), dds, true)[0].1, None);
        assert!(collect_files(&dir.path().join("x.txt"), dds, true).is_empty());
    }

    #[test]
    fn batch_runs_and_reports() {
        let mut batch = Batch::default();
        batch.start("t", |ctx| {
            ctx.report(1, 2, "");
            Ok(Outcome { result: "done".into(), error: "1 failed".into() })
        });
        batch.wait();
        assert_eq!((batch.result.as_str(), batch.error.as_str()), ("done", "1 failed"));
        batch.start("t", |_| Err("boom".into()));
        batch.wait();
        assert_eq!(batch.error, "Error: t failed: boom");
        assert!(batch.result.is_empty());
    }
}
