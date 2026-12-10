use std::time::{Duration, Instant};

use tracing::Span;

#[cfg(feature = "telemetry")]
mod otel;
#[cfg(feature = "telemetry")]
use otel::record_operation_duration;
#[cfg(all(test, feature = "telemetry"))]
use otel::{Instruments, instruments, record_interaction_with, resource, service_name_configured};
#[cfg(feature = "telemetry")]
pub use otel::{
    TelemetryGuard, init, record_error, record_interaction, record_pipeline, record_render,
};

#[cfg(not(feature = "telemetry"))]
pub struct TelemetryGuard;
#[cfg(not(feature = "telemetry"))]
impl TelemetryGuard {
    pub fn shutdown(self) {}
}
#[cfg(not(feature = "telemetry"))]
pub fn init(_service_name: &str) -> TelemetryGuard {
    use tracing_subscriber::layer::SubscriberExt;
    let subscriber =
        tracing_subscriber::Registry::default().with(crate::task_log::TaskLogLayer::global());
    if let Err(error) = tracing::subscriber::set_global_default(subscriber) {
        eprintln!("WARN: tracing subscriber disabled: {error}");
    }
    TelemetryGuard
}
#[cfg(not(feature = "telemetry"))]
pub fn record_interaction(_operation: &'static str) {}
#[cfg(not(feature = "telemetry"))]
pub fn record_render(_duration: Duration, _screen: &'static str) {}
#[cfg(not(feature = "telemetry"))]
pub fn record_pipeline(_duration: Duration, _stage: &'static str, _outcome: &'static str) {}
#[cfg(not(feature = "telemetry"))]
pub fn record_error(_component: &'static str, _operation: &'static str) {}
#[cfg(not(feature = "telemetry"))]
fn record_operation_duration(
    _duration: Duration,
    _component: &'static str,
    _operation: &'static str,
    _outcome: &'static str,
) {
}

#[cfg(feature = "telemetry")]
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(any(test, feature = "telemetry"))]
type ShutdownTask = (
    &'static str,
    Box<dyn FnOnce() -> Result<(), String> + Send + 'static>,
);

#[cfg(any(test, feature = "telemetry"))]
fn shutdown_all_with_deadline(timeout: Duration, tasks: Vec<ShutdownTask>) {
    if tasks.is_empty() {
        return;
    }
    let deadline = Instant::now() + timeout;
    let receivers: Vec<(&'static str, std::sync::mpsc::Receiver<Result<(), String>>)> = tasks
        .into_iter()
        .map(|(signal, shutdown)| {
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(shutdown());
            });
            (signal, receiver)
        })
        .collect();
    for (signal, receiver) in receivers {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("WARN: OpenTelemetry {signal} shutdown failed: {error}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                eprintln!("WARN: OpenTelemetry {signal} shutdown timed out")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                eprintln!("WARN: OpenTelemetry {signal} shutdown worker failed")
            }
        }
    }
}

#[cfg(any(test, feature = "telemetry"))]
fn exporter_requested(generic: Option<&str>, signal: Option<&str>, disabled: bool) -> bool {
    !disabled
        && signal
            .or(generic)
            .is_some_and(|value| !value.trim().is_empty())
}

pub fn record_action(operation: &'static str) {
    tracing::info!(operation, "user_action");
    record_interaction(operation);
}

pub fn observe_pipeline<T>(
    stage: &'static str,
    task: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let span = tracing::info_span!("pipeline", stage);
    let started = Instant::now();
    let result = span.in_scope(task);
    let outcome = if result.is_ok() { "ok" } else { "error" };
    record_pipeline(started.elapsed(), stage, outcome);
    if result.is_err() {
        record_error("pipeline", stage);
        span.in_scope(|| tracing::error!(error.type = "pipeline", "pipeline_failed"));
    }
    result
}

pub fn spawn_blocking<T, F>(operation: &'static str, task: F) -> tokio::task::JoinHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let span = tracing::info_span!("background_task", operation);
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    tokio::task::spawn_blocking(move || run_background_task(operation, span, dispatch, task))
}

pub fn spawn_blocking_observed<T, F, O>(
    operation: &'static str,
    task: F,
    outcome: O,
) -> tokio::task::JoinHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    O: FnOnce(&T) -> &'static str + Send + 'static,
{
    let span = tracing::info_span!("background_task", operation);
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&dispatch, || span.in_scope(task))
        }));
        match result {
            Ok(value) => {
                let outcome = outcome(&value);
                record_operation_duration(started.elapsed(), "background_task", operation, outcome);
                if outcome == "error" {
                    record_error("background_task", operation);
                    tracing::dispatcher::with_default(&dispatch, || {
                        span.in_scope(
                            || tracing::error!(error.type = "operation", "operation_failed"),
                        )
                    });
                }
                value
            }
            Err(payload) => {
                record_operation_duration(started.elapsed(), "background_task", operation, "panic");
                record_error("background_task", operation);
                tracing::dispatcher::with_default(&dispatch, || {
                    span.in_scope(|| tracing::error!(error.type = "panic", "operation_panicked"))
                });
                std::panic::resume_unwind(payload)
            }
        }
    })
}

pub fn spawn_thread<T, F>(operation: &'static str, task: F) -> std::thread::JoinHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let span = tracing::info_span!("background_task", operation);
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    std::thread::spawn(move || run_background_task(operation, span, dispatch, task))
}

fn run_background_task<T>(
    operation: &'static str,
    span: Span,
    dispatch: tracing::Dispatch,
    task: impl FnOnce() -> T,
) -> T {
    let started = Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tracing::dispatcher::with_default(&dispatch, || span.in_scope(task))
    }));
    match result {
        Ok(value) => {
            record_operation_duration(started.elapsed(), "background_task", operation, "completed");
            value
        }
        Err(payload) => {
            record_operation_duration(started.elapsed(), "background_task", operation, "panic");
            record_error("background_task", operation);
            tracing::dispatcher::with_default(&dispatch, || {
                span.in_scope(|| tracing::error!(error.type = "panic", "operation_panicked"))
            });
            std::panic::resume_unwind(payload)
        }
    }
}

pub fn spawn_blocking_result<T, F>(
    operation: &'static str,
    task: F,
) -> tokio::task::JoinHandle<anyhow::Result<T>>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    let span = tracing::info_span!("background_task", operation);
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&dispatch, || span.in_scope(task))
        }));
        let result = match result {
            Ok(result) => result,
            Err(payload) => {
                record_operation_duration(started.elapsed(), "background_task", operation, "panic");
                record_error("background_task", operation);
                tracing::dispatcher::with_default(&dispatch, || {
                    span.in_scope(|| tracing::error!(error.type = "panic", "operation_panicked"))
                });
                std::panic::resume_unwind(payload)
            }
        };
        let outcome = if result.is_ok() { "ok" } else { "error" };
        record_operation_duration(started.elapsed(), "background_task", operation, outcome);
        if result.is_err() {
            record_error("background_task", operation);
            tracing::dispatcher::with_default(&dispatch, || {
                span.in_scope(|| tracing::error!(error.type = "operation", "operation_failed"))
            });
        }
        result
    })
}

pub fn command_status(
    operation: &'static str,
    command: &mut std::process::Command,
) -> std::io::Result<std::process::ExitStatus> {
    let span = tracing::info_span!("external_command", operation);
    let started = Instant::now();
    let result = span.in_scope(|| command.status());
    let outcome = match &result {
        Ok(status) if status.success() => "ok",
        Ok(_) => "nonzero",
        Err(_) => "spawn_error",
    };
    record_operation_duration(started.elapsed(), "external_command", operation, outcome);
    match &result {
        Ok(status) => span.in_scope(|| {
            tracing::info!(exit_code = status.code(), "command_completed");
        }),
        Err(error) => {
            record_error("external_command", operation);
            span.in_scope(|| {
                tracing::error!(error.type = ?error.kind(), "command_failed");
            });
        }
    }
    result
}

pub fn record_join_error(operation: &'static str, error: &tokio::task::JoinError) {
    if join_error_needs_counter(error) {
        record_error("background_task", operation);
    }
    tracing::error!(
        operation,
        error.type = if error.is_panic() { "panic" } else { "cancelled" },
        "task_join_failed"
    );
}

fn join_error_needs_counter(error: &tokio::task::JoinError) -> bool {
    !error.is_panic()
}

pub fn with_current_context<T>(
    operation: &'static str,
    task: impl FnOnce() -> T,
) -> impl FnOnce() -> T {
    let span = tracing::info_span!("scoped_task", operation);
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    move || run_background_task(operation, span, dispatch, task)
}

pub fn session_span(local_mode: bool) -> Span {
    tracing::info_span!(
        "rui.session",
        mode = if local_mode { "local" } else { "github" },
        version = env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {

    #[cfg(feature = "telemetry")]
    #[test]
    fn telemetry_resource_uses_the_application_service_name() {
        if super::service_name_configured() {
            return;
        }
        let resource = super::resource("application");
        assert_eq!(
            resource
                .get(&opentelemetry::Key::new("service.name"))
                .unwrap()
                .to_string(),
            "application"
        );
    }
    use std::sync::{Arc, Mutex};

    use super::exporter_requested;
    #[cfg(feature = "telemetry")]
    use super::instruments;
    use tracing::Subscriber;
    use tracing::field::{Field, Visit};
    use tracing_subscriber::Layer;

    #[derive(Clone)]
    struct EventCapture(Arc<Mutex<Vec<String>>>);

    impl<S: Subscriber> Layer<S> for EventCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut visitor = FieldCapture(String::new());
            event.record(&mut visitor);
            self.0.lock().unwrap().push(visitor.0);
        }
    }

    struct FieldCapture(String);

    impl Visit for FieldCapture {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            use std::fmt::Write as _;
            let _ = write!(self.0, "{}={value:?};", field.name());
        }
    }

    type SpanParents = Arc<Mutex<Vec<(String, Option<String>)>>>;

    #[derive(Clone)]
    struct ParentCapture(SpanParents);

    impl<S> Layer<S> for ParentCapture
    where
        S: Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
    {
        fn on_new_span(
            &self,
            _attributes: &tracing::span::Attributes<'_>,
            id: &tracing::span::Id,
            context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let Some(span) = context.span(id) else {
                return;
            };
            let parent = span.parent().map(|parent| parent.name().to_string());
            self.0
                .lock()
                .unwrap()
                .push((span.name().to_string(), parent));
        }
    }

    #[test]
    fn signal_endpoint_enables_export_without_generic_endpoint() {
        assert!(exporter_requested(
            None,
            Some("http://collector:4317"),
            false
        ));
    }

    #[test]
    fn disabled_sdk_and_blank_endpoints_do_not_export() {
        assert!(!exporter_requested(
            Some("http://collector:4317"),
            None,
            true
        ));
        assert!(!exporter_requested(Some("  "), None, false));
    }

    #[tokio::test]
    async fn blocking_task_enters_its_operation_span() {
        let handle =
            tracing::subscriber::with_default(tracing_subscriber::Registry::default(), || {
                super::spawn_blocking("test_operation", || {
                    tracing::Span::current()
                        .metadata()
                        .map(|metadata| metadata.name().to_string())
                })
            });

        assert_eq!(handle.await.unwrap().as_deref(), Some("background_task"));
    }

    #[cfg(feature = "telemetry")]
    #[test]
    fn recording_before_init_does_not_bind_noop_instruments() {
        super::record_action("before_init");

        assert!(instruments().is_none());
    }

    #[test]
    fn scoped_thread_keeps_the_parent_span() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let spans = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::Registry::default().with(ParentCapture(spans.clone()));
        tracing::subscriber::with_default(subscriber, || {
            let parent = tracing::info_span!("parent_operation");
            parent.in_scope(|| {
                std::thread::scope(|scope| {
                    scope
                        .spawn(super::with_current_context("test_scoped_task", || {}))
                        .join()
                        .unwrap()
                })
            })
        });

        assert!(spans.lock().unwrap().iter().any(|(name, parent)| {
            name == "scoped_task" && parent.as_deref() == Some("parent_operation")
        }));
    }

    #[cfg(feature = "telemetry")]
    #[test]
    fn scoped_thread_exports_parent_and_child_in_one_trace() {
        use opentelemetry::trace::TracerProvider as _;
        use tracing_subscriber::layer::SubscriberExt as _;

        let exporter = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::Registry::default()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("rui-test")));
        tracing::subscriber::with_default(subscriber, || {
            let parent = tracing::info_span!("parent_operation");
            parent.in_scope(|| {
                std::thread::scope(|scope| {
                    scope
                        .spawn(super::with_current_context("test_scoped_task", || {}))
                        .join()
                        .unwrap();
                });
            });
        });
        provider.force_flush().unwrap();

        let spans = exporter.get_finished_spans().unwrap();
        let parent = spans
            .iter()
            .find(|span| span.name == "parent_operation")
            .unwrap();
        let child = spans
            .iter()
            .find(|span| span.name == "scoped_task")
            .unwrap();
        assert_eq!(
            child.span_context.trace_id(),
            parent.span_context.trace_id()
        );
        assert_eq!(child.parent_span_id, parent.span_context.span_id());
    }

    #[tokio::test]
    async fn blocking_task_panic_remains_a_join_error() {
        let handle = super::spawn_blocking("panicking_operation", || -> () {
            panic!("sensitive panic payload");
        });

        let error = handle.await.unwrap_err();
        assert!(error.is_panic());
        assert!(!super::join_error_needs_counter(&error));
    }

    #[tokio::test]
    async fn result_error_event_does_not_export_the_error_payload() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::Registry::default().with(EventCapture(events.clone()));
        let handle = tracing::subscriber::with_default(subscriber, || {
            super::spawn_blocking_result("private_failure", || -> anyhow::Result<()> {
                anyhow::bail!("https://example.test/file?token=secret-value")
            })
        });

        assert!(handle.await.unwrap().is_err());
        let exported = events.lock().unwrap().join("\n");
        assert!(exported.contains("operation_failed"));
        assert!(!exported.contains("secret-value"));
        assert!(!exported.contains("example.test"));
    }

    #[test]
    fn semantic_action_emits_its_bounded_name() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::Registry::default().with(EventCapture(events.clone()));
        tracing::subscriber::with_default(subscriber, || {
            super::record_action("toggle_diff_view_mode");
        });

        let exported = events.lock().unwrap().join("\n");
        assert!(exported.contains("toggle_diff_view_mode"));
        assert!(exported.contains("user_action"));
    }

    #[cfg(feature = "telemetry")]
    #[test]
    fn semantic_action_metric_exports_bounded_attributes() {
        use opentelemetry::metrics::MeterProvider as _;
        use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        let instruments = super::Instruments::new(&provider.meter("rui-test"));
        super::record_interaction_with(&instruments, "toggle_diff_view_mode");
        provider.force_flush().unwrap();

        let metrics = exporter.get_finished_metrics().unwrap();
        let operation_count = metrics
            .iter()
            .flat_map(|resource| resource.scope_metrics())
            .flat_map(|scope| scope.metrics())
            .find(|metric| metric.name() == "rui.operation.count")
            .unwrap();
        let AggregatedMetrics::U64(MetricData::Sum(sum)) = operation_count.data() else {
            panic!("operation count must export as a u64 sum");
        };
        let point = sum.data_points().next().unwrap();
        assert_eq!(point.value(), 1);
        assert!(point.attributes().any(|attribute| {
            attribute.key.as_str() == "operation"
                && attribute.value.to_string() == "toggle_diff_view_mode"
        }));
    }

    #[test]
    fn shutdown_deadline_does_not_wait_for_stuck_exporters() {
        let started = std::time::Instant::now();
        super::shutdown_all_with_deadline(
            std::time::Duration::from_millis(20),
            vec![
                (
                    "metrics",
                    Box::new(|| {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        Ok(())
                    }),
                ),
                (
                    "traces",
                    Box::new(|| {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        Ok(())
                    }),
                ),
            ],
        );

        assert!(started.elapsed() < std::time::Duration::from_millis(200));
    }

    #[cfg(feature = "telemetry")]
    #[test]
    fn shutdown_deadline_flushes_and_stops_a_trace_provider() {
        let exporter = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        super::shutdown_all_with_deadline(
            std::time::Duration::from_millis(200),
            vec![(
                "test",
                Box::new(move || provider.shutdown().map_err(|error| error.to_string())),
            )],
        );

        assert!(exporter.is_shutdown_called());
    }

    #[cfg(feature = "telemetry")]
    #[tokio::test]
    async fn shutdown_does_not_wait_for_running_background_tasks() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let handle = super::spawn_blocking("slow_background_task", move || {
            let _ = started_tx.send(());
            let _ = wait.recv();
        });
        started_rx.recv().unwrap();

        let span_exporter = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let tracer_provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_simple_exporter(span_exporter.clone())
            .build();
        let metric_exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let meter_provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(metric_exporter)
            .build();
        let guard =
            super::TelemetryGuard::from_providers(Some(tracer_provider), Some(meter_provider));

        let started = std::time::Instant::now();
        guard.shutdown();
        let elapsed = started.elapsed();

        let _ = release.send(());
        handle.await.unwrap();

        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "shutdown waited {elapsed:?} for a background task"
        );
        assert!(span_exporter.is_shutdown_called());
    }
}
