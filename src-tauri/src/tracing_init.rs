use crate::shared::paths;
use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// Daily-rolling file writer for local logs: files named
/// `activity-watch.log.<date>` inside `log_dir`. Shared by [`init_tracing`]
/// and by the tests that prove logs reach a local file.
pub(crate) fn log_file_writer(
    log_dir: &Path,
) -> (tracing_appender::non_blocking::NonBlocking, WorkerGuard) {
    let appender = tracing_appender::rolling::daily(log_dir, "activity-watch.log");
    tracing_appender::non_blocking(appender)
}

pub fn init_tracing() -> WorkerGuard {
    let log_dir = paths::get_exe_dir(None).join("logs");

    let (file_writer, guard) = log_file_writer(&log_dir);

    // Console layer
    let console_layer = fmt::layer().pretty().with_target(false);

    // File layer
    let file_layer = fmt::layer()
        .with_writer(file_writer)
        .with_ansi(false)
        .with_target(true);

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("debug")))
        .with(console_layer)
        .with(file_layer)
        .init();

    tracing::info!(
        "Tracing initialized for console and file. Log path: {}",
        log_dir.display()
    );

    guard
}

#[cfg(test)]
mod tests {
    use super::log_file_writer;
    use std::fs;
    use tracing_subscriber::layer::SubscriberExt;

    /// Logs must land in a local file: build the same daily-rolling file
    /// layer the app installs, log a message through a scoped subscriber (no
    /// global init, so this is safe in a test process), and prove it reached
    /// disk.
    #[test]
    fn logs_are_written_to_a_local_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let (writer, guard) = log_file_writer(dir.path());
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("injected collector failure");
        });
        drop(guard); // join the non-blocking worker so everything is flushed.

        let mut found = false;
        for entry in fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            assert!(
                name.starts_with("activity-watch.log"),
                "unexpected file in log dir: {name}"
            );
            if fs::read_to_string(&path)
                .unwrap()
                .contains("injected collector failure")
            {
                found = true;
            }
        }
        assert!(found, "the logged error must appear in a local log file");
    }
}
