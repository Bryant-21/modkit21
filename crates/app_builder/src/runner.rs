//! Progress lines stream back over a channel, drained once per frame; a failed action adds an `ERROR:
//! <message>` line and exits with code 1.

use std::sync::mpsc::{Receiver, channel};

use tool_window::job::BackgroundJob;

/// The action body: gets an `on_progress` sink, returns `Err(message)` on failure.
pub type Work = Box<dyn FnOnce(&mut (dyn FnMut(&str) + Send)) -> Result<(), String> + Send>;

pub struct FnRunner {
    job: BackgroundJob<Result<(), String>>,
    lines: Receiver<String>,
    pending: Vec<String>,
    exit_code: Option<i32>,
}

impl FnRunner {
    pub fn start(work: Work) -> Self {
        let (tx, lines) = channel();
        let job = BackgroundJob::spawn("Mod Builder action", move |_ctx| {
            let mut emit = |line: &str| {
                let _ = tx.send(line.to_string());
            };
            let result = work(&mut emit);
            if let Err(message) = &result {
                emit(&format!("ERROR: {message}"));
            }
            Ok(result)
        });
        Self { job, lines, pending: Vec::new(), exit_code: None }
    }

    pub fn drain(&mut self) -> Vec<String> {
        let mut lines: Vec<String> = self.lines.try_iter().collect();
        lines.append(&mut self.pending);
        lines
    }

    /// `Some(exit code)` once the work has returned; drain once more afterwards for the last lines.
    pub fn finished(&mut self) -> Option<i32> {
        if self.exit_code.is_none() && !self.job.is_running() {
            self.exit_code = Some(match self.job.take_result() {
                Some(Ok(Ok(()))) => 0,
                Some(Ok(Err(_))) | None => 1,
                Some(Err(panic)) => {
                    self.pending.push(format!("ERROR: {panic}"));
                    1
                }
            });
        }
        self.exit_code
    }

    pub fn cancel(&self) {
        self.job.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(runner: &mut FnRunner) -> (Vec<String>, i32) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut lines = Vec::new();
        loop {
            lines.extend(runner.drain());
            if let Some(code) = runner.finished() {
                lines.extend(runner.drain());
                return (lines, code);
            }
            assert!(Instant::now() < deadline, "runner hung");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn streams_lines_and_reports_success() {
        let mut runner = FnRunner::start(Box::new(|emit| {
            emit("[1/2] one");
            emit("two");
            Ok(())
        }));
        assert_eq!(wait(&mut runner), (vec!["[1/2] one".to_string(), "two".to_string()], 0));
    }

    #[test]
    fn panic_is_exit_one() {
        let mut runner = FnRunner::start(Box::new(|_| panic!("bad")));
        assert_eq!(wait(&mut runner).1, 1);
    }
}
