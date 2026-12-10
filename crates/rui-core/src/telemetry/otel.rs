use super::{SHUTDOWN_TIMEOUT, ShutdownTask, exporter_requested, shutdown_all_with_deadline};
use opentelemetry::metrics::{Counter, Histogram};
use opentelemetry::{KeyValue, global};
use opentelemetry_sdk::{metrics::SdkMeterProvider, trace::SdkTracerProvider};
use std::{sync::OnceLock, time::Duration};
pub struct TelemetryGuard {
    tracer_provider: Option<SdkTracerProvider>,
    meter_provider: Option<SdkMeterProvider>,
}

impl TelemetryGuard {
    #[cfg(test)]
    pub(super) fn from_providers(
        tracer_provider: Option<SdkTracerProvider>,
        meter_provider: Option<SdkMeterProvider>,
    ) -> Self {
        Self {
            tracer_provider,
            meter_provider,
        }
    }

    pub fn shutdown(self) {
        let mut tasks: Vec<ShutdownTask> = Vec::new();
        if let Some(provider) = self.meter_provider {
            tasks.push((
                "metrics",
                Box::new(move || {
                    provider
                        .shutdown_with_timeout(SHUTDOWN_TIMEOUT)
                        .map_err(|error| error.to_string())
                }),
            ));
        }
        if let Some(provider) = self.tracer_provider {
            tasks.push((
                "traces",
                Box::new(move || {
                    provider
                        .shutdown_with_timeout(SHUTDOWN_TIMEOUT)
                        .map_err(|error| error.to_string())
                }),
            ));
        }
        shutdown_all_with_deadline(SHUTDOWN_TIMEOUT, tasks);
    }
}

pub fn init(service_name: &str) -> TelemetryGuard {
    use opentelemetry::trace::TracerProvider as _;
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;

    let disabled = std::env::var("OTEL_SDK_DISABLED")
        .ok()
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    let generic_endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").ok();
    let traces_endpoint = std::env::var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT").ok();
    let metrics_endpoint = std::env::var("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT").ok();
    let resource = resource(service_name);

    let tracer_provider = exporter_requested(
        generic_endpoint.as_deref(),
        traces_endpoint.as_deref(),
        disabled,
    )
    .then(|| {
        opentelemetry_otlp::SpanExporter::builder()
            .with_tonic()
            .build()
            .map(|exporter| {
                SdkTracerProvider::builder()
                    .with_batch_exporter(exporter)
                    .with_resource(resource.clone())
                    .build()
            })
    })
    .transpose()
    .unwrap_or_else(|error| {
        eprintln!("WARN: OpenTelemetry trace exporter disabled: {error}");
        None
    });

    let meter_provider = exporter_requested(
        generic_endpoint.as_deref(),
        metrics_endpoint.as_deref(),
        disabled,
    )
    .then(|| {
        opentelemetry_otlp::MetricExporter::builder()
            .with_tonic()
            .build()
            .map(|exporter| {
                SdkMeterProvider::builder()
                    .with_periodic_exporter(exporter)
                    .with_resource(resource)
                    .build()
            })
    })
    .transpose()
    .unwrap_or_else(|error| {
        eprintln!("WARN: OpenTelemetry metrics exporter disabled: {error}");
        None
    });

    if let Some(provider) = &meter_provider {
        global::set_meter_provider(provider.clone());
    }
    init_instruments();

    let otel_layer = tracer_provider.as_ref().map(|provider| {
        tracing_opentelemetry::layer()
            .with_tracer(provider.tracer("rui"))
            .with_filter(tracing_subscriber::filter::LevelFilter::INFO)
    });
    let subscriber = tracing_subscriber::Registry::default()
        .with(otel_layer)
        .with(crate::task_log::TaskLogLayer::global());
    if let Err(error) = tracing::subscriber::set_global_default(subscriber) {
        eprintln!("WARN: OpenTelemetry subscriber disabled: {error}");
    }

    TelemetryGuard {
        tracer_provider,
        meter_provider,
    }
}

pub(super) fn resource(service_name: &str) -> opentelemetry_sdk::Resource {
    let resource_builder = opentelemetry_sdk::Resource::builder().with_attributes([
        KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
        KeyValue::new("process.pid", std::process::id() as i64),
        KeyValue::new("os.type", std::env::consts::OS),
        KeyValue::new("host.arch", std::env::consts::ARCH),
    ]);
    if service_name_configured() {
        resource_builder.build()
    } else {
        resource_builder
            .with_service_name(service_name.to_owned())
            .build()
    }
}

pub(super) fn service_name_configured() -> bool {
    std::env::var("OTEL_SERVICE_NAME")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
        || std::env::var("OTEL_RESOURCE_ATTRIBUTES")
            .ok()
            .is_some_and(|attributes| {
                attributes.split(',').any(|attribute| {
                    attribute.split_once('=').is_some_and(|(key, value)| {
                        key.trim() == "service.name" && !value.trim().is_empty()
                    })
                })
            })
}

pub(super) struct Instruments {
    operation_count: Counter<u64>,
    operation_duration: Histogram<f64>,
    render_duration: Histogram<f64>,
    pipeline_duration: Histogram<f64>,
    error_count: Counter<u64>,
}

impl Instruments {
    pub(super) fn new(meter: &opentelemetry::metrics::Meter) -> Self {
        Self {
            operation_count: meter
                .u64_counter("rui.operation.count")
                .with_description("Application operations by component and outcome")
                .build(),
            operation_duration: meter
                .f64_histogram("rui.operation.duration")
                .with_unit("ms")
                .with_description("Application operation duration")
                .build(),
            render_duration: meter
                .f64_histogram("rui.ui.render.duration")
                .with_unit("ms")
                .with_description("TUI render duration")
                .build(),
            pipeline_duration: meter
                .f64_histogram("rui.pipeline.duration")
                .with_unit("ms")
                .with_description("Diff pipeline stage duration")
                .build(),
            error_count: meter
                .u64_counter("rui.error.count")
                .with_description("Errors by component and operation")
                .build(),
        }
    }
}

fn init_instruments() {
    INSTRUMENTS.get_or_init(|| {
        let meter = global::meter("rui");
        Instruments::new(&meter)
    });
}

pub(super) fn instruments() -> Option<&'static Instruments> {
    INSTRUMENTS.get()
}

pub fn record_interaction(operation: &'static str) {
    let Some(instruments) = instruments() else {
        return;
    };
    record_interaction_with(instruments, operation);
}

pub(super) fn record_interaction_with(instruments: &Instruments, operation: &'static str) {
    instruments.operation_count.add(
        1,
        &[
            KeyValue::new("component", "action"),
            KeyValue::new("operation", operation),
            KeyValue::new("outcome", "started"),
        ],
    );
}

pub fn record_render(duration: Duration, screen: &'static str) {
    let Some(instruments) = instruments() else {
        return;
    };
    instruments.render_duration.record(
        duration.as_secs_f64() * 1_000.0,
        &[KeyValue::new("screen", screen)],
    );
}

pub fn record_pipeline(duration: Duration, stage: &'static str, outcome: &'static str) {
    let Some(instruments) = instruments() else {
        return;
    };
    instruments.pipeline_duration.record(
        duration.as_secs_f64() * 1_000.0,
        &[
            KeyValue::new("stage", stage),
            KeyValue::new("outcome", outcome),
        ],
    );
}

pub fn record_error(component: &'static str, operation: &'static str) {
    let Some(instruments) = instruments() else {
        return;
    };
    instruments.error_count.add(
        1,
        &[
            KeyValue::new("component", component),
            KeyValue::new("operation", operation),
        ],
    );
}

pub(super) fn record_operation_duration(
    duration: Duration,
    component: &'static str,
    operation: &'static str,
    outcome: &'static str,
) {
    let attributes = [
        KeyValue::new("component", component),
        KeyValue::new("operation", operation),
        KeyValue::new("outcome", outcome),
    ];
    let Some(instruments) = instruments() else {
        return;
    };
    instruments.operation_count.add(1, &attributes);
    instruments
        .operation_duration
        .record(duration.as_secs_f64() * 1_000.0, &attributes);
}

static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
