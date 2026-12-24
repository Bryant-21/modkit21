use std::sync::Mutex;

static RECORDS: Mutex<Vec<(log::Level, String)>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        RECORDS.lock().unwrap().push((record.level(), record.args().to_string()));
    }
    fn flush(&self) {}
}

#[test]
fn tracing_events_reach_the_log_facade() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    tracing::warn!("mod_manager bridge check");
    let records = RECORDS.lock().unwrap();
    assert!(records.iter().any(|(level, text)| *level == log::Level::Warn && text.contains("mod_manager bridge check")), "{records:?}");
}
