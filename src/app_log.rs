//! The layer that writes `app.log`.

use tracing::Subscriber;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Layer, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::EnvFilter;

/// The formatting layer `app.log` is written through.
pub fn layer<S, W>(writer: W) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
}

/// Install [`layer`] as this process's subscriber, at `filter`. Records
/// sent through the `log` crate, the store client's among them, are
/// bridged in.
pub fn init<W>(writer: W, filter: EnvFilter)
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    tracing_subscriber::registry()
        .with(filter)
        .with(layer(writer))
        .init();
    log_panics();
}

/// Write every panic to the log before the default hook runs. The board and
/// the pane renderers own the alternate screen, so what the default hook
/// prints to stderr is drawn over by the next frame.
pub fn log_panics() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a payload that is not text".to_string());
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_default();
            let thread = std::thread::current();
            tracing::error!(
                location,
                thread = thread.name().unwrap_or("unnamed"),
                backtrace = %std::backtrace::Backtrace::capture(),
                "panic: {message}"
            );
            default_hook(info);
        }));
    });
}

/// Wait for `handle` and log why it ended without a value: a panic (whose
/// message and place [`log_panics`] already wrote) or a cancel.
pub async fn join_logged<T>(handle: tokio::task::JoinHandle<T>, what: &str) -> Option<T> {
    match handle.await {
        Ok(value) => Some(value),
        Err(e) if e.is_panic() => {
            tracing::error!(task = what, "a task panicked; its panic is logged above");
            None
        }
        Err(_) => {
            tracing::warn!(task = what, "a task was cancelled before it finished");
            None
        }
    }
}

#[cfg(test)]
mod tests;
