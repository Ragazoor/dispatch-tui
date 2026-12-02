//! The layer that writes `app.log`, and the one store-client record it leaves
//! out (`observability.allium`: `TheStoreClientsCloseEchoIsNotLogged`).

use std::fmt;

use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Filter, Layer, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::EnvFilter;

const STORE_CLIENT_TARGET: &str = "spacetimedb_sdk::websocket";
const CLOSE_ECHO_HEAD: &str = "Unexpected WebSocket message Close(";
/// The target `tracing-log` gives a record bridged from the `log` crate.
const LOG_BRIDGE_TARGET: &str = "log";

/// The formatting layer `app.log` is written through.
pub fn layer<S, W>(writer: W) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_filter(DropCloseEcho)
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
}

struct DropCloseEcho;

impl<S> Filter<S> for DropCloseEcho {
    fn enabled(&self, _meta: &Metadata<'_>, _cx: &Context<'_, S>) -> bool {
        true
    }

    fn event_enabled(&self, event: &Event<'_>, _cx: &Context<'_, S>) -> bool {
        !is_close_echo(event)
    }
}

fn is_close_echo(event: &Event<'_>) -> bool {
    let own_target = event.metadata().target();
    if own_target != STORE_CLIENT_TARGET && own_target != LOG_BRIDGE_TARGET {
        return false;
    }
    let mut fields = Fields::default();
    event.record(&mut fields);
    // A record bridged from the `log` crate carries its target as a field.
    let target = fields.log_target.as_deref().unwrap_or(own_target);
    target == STORE_CLIENT_TARGET && fields.message.starts_with(CLOSE_ECHO_HEAD)
}

#[derive(Default)]
struct Fields {
    message: String,
    log_target: Option<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message = value.to_string(),
            "log.target" => self.log_target = Some(value.to_string()),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }
}

#[cfg(test)]
mod tests;
