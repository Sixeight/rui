//! In-memory log of background work, filled by the tracing subscriber.
//!
//! A task span (`background_task`, `pipeline`, …) names the work the user is
//! waiting on. Client calls nested under that span are the same work, so they
//! stay out of the log. A client call with no task span above it — a
//! `tokio::spawn` that never entered one — is recorded on its own.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Subscriber, span};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

const CAPACITY: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskLogKind {
    Ok,
    Err,
    Warn,
    Error,
    Info,
}

impl TaskLogKind {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Err => "err",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Info => "info",
        }
    }

    fn collapses(self) -> bool {
        matches!(self, Self::Warn | Self::Error | Self::Info)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskLogLine {
    pub at: SystemTime,
    pub kind: TaskLogKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningTask {
    pub label: String,
    pub elapsed: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskLogSnapshot {
    pub running: Vec<RunningTask>,
    pub lines: Vec<TaskLogLine>,
}

struct OpenTask {
    id: u64,
    label: String,
    started: Instant,
}

struct Inner {
    open: Vec<OpenTask>,
    lines: VecDeque<TaskLogLine>,
}

impl Inner {
    fn push(&mut self, line: TaskLogLine) {
        if line.text.is_empty() {
            return;
        }
        if line.kind.collapses()
            && self
                .lines
                .back()
                .is_some_and(|last| last.kind == line.kind && last.text == line.text)
        {
            return;
        }
        if self.lines.len() >= CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

pub struct TaskLog {
    inner: Mutex<Inner>,
}

impl Default for TaskLog {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                open: Vec::new(),
                lines: VecDeque::new(),
            }),
        }
    }
}

impl TaskLog {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn start(&self, id: u64, label: String) {
        let _gate = Gate::enter();
        let mut inner = self.lock();
        if let Some(task) = inner.open.iter_mut().find(|task| task.id == id) {
            task.label = label;
            return;
        }
        inner.open.push(OpenTask {
            id,
            label,
            started: Instant::now(),
        });
    }

    fn finish(&self, id: u64, failed: bool) {
        let _gate = Gate::enter();
        let mut inner = self.lock();
        let Some(index) = inner.open.iter().position(|task| task.id == id) else {
            return;
        };
        let task = inner.open.remove(index);
        let text = format!(
            "{}  {}",
            task.label,
            format_duration(task.started.elapsed())
        );
        inner.push(TaskLogLine {
            at: SystemTime::now(),
            kind: if failed {
                TaskLogKind::Err
            } else {
                TaskLogKind::Ok
            },
            text,
        });
    }

    pub fn push_note(&self, kind: TaskLogKind, text: impl Into<String>) {
        let _gate = Gate::enter();
        self.lock().push(TaskLogLine {
            at: SystemTime::now(),
            kind,
            text: text.into(),
        });
    }

    pub fn snapshot(&self) -> TaskLogSnapshot {
        let _gate = Gate::enter();
        let inner = self.lock();
        TaskLogSnapshot {
            running: inner
                .open
                .iter()
                .map(|task| RunningTask {
                    label: task.label.clone(),
                    elapsed: task.started.elapsed(),
                })
                .collect(),
            lines: inner.lines.iter().cloned().collect(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn clear_assuming_gate(&self) {
        let mut inner = self.lock();
        inner.open.clear();
        inner.lines.clear();
    }
}

fn shared() -> &'static Arc<TaskLog> {
    static LOG: OnceLock<Arc<TaskLog>> = OnceLock::new();
    LOG.get_or_init(|| Arc::new(TaskLog::default()))
}

pub fn global() -> &'static TaskLog {
    shared().as_ref()
}

/// Serializes log writers so a test can freeze the buffer while other tests
/// record errors. Re-entrant on the thread that already holds it.
struct Gate;

thread_local! {
    static GATE_DEPTH: Cell<usize> = const { Cell::new(0) };
    static GATE_GUARD: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
}

static GATE: Mutex<()> = Mutex::new(());

impl Gate {
    fn enter() -> Self {
        GATE_DEPTH.with(|depth| {
            if depth.get() == 0 {
                let guard = GATE.lock().unwrap_or_else(|error| error.into_inner());
                GATE_GUARD.with(|slot| {
                    *slot.borrow_mut() = Some(guard);
                });
            }
            depth.set(depth.get().saturating_add(1));
        });
        Self
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        GATE_DEPTH.with(|depth| {
            let next = depth.get().saturating_sub(1);
            depth.set(next);
            if next == 0 {
                GATE_GUARD.with(|slot| {
                    *slot.borrow_mut() = None;
                });
            }
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn with_test_log(test: impl FnOnce()) {
    struct ClearOnDrop;
    impl Drop for ClearOnDrop {
        fn drop(&mut self) {
            global().clear_assuming_gate();
        }
    }

    let _gate = Gate::enter();
    global().clear_assuming_gate();
    let _clear = ClearOnDrop;
    test();
}

pub fn format_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis < 1_000 {
        format!("{millis}ms")
    } else if millis < 10_000 {
        format!("{:.1}s", duration.as_secs_f64())
    } else {
        format!("{}s", millis / 1_000)
    }
}

pub fn format_clock(at: SystemTime) -> String {
    let time = time::OffsetDateTime::from(at).to_offset(local_offset());
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

fn local_offset() -> time::UtcOffset {
    static OFFSET: OnceLock<time::UtcOffset> = OnceLock::new();
    *OFFSET.get_or_init(|| time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC))
}

pub fn format_line(line: &TaskLogLine) -> String {
    format!(
        "{}  {:<5} {}",
        format_clock(line.at),
        line.kind.tag(),
        line.text
    )
}

struct TaskSpanMark {
    failed: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct TaskLogLayer {
    log: Arc<TaskLog>,
}

impl TaskLogLayer {
    pub(crate) fn global() -> Self {
        Self {
            log: Arc::clone(shared()),
        }
    }

    #[cfg(test)]
    fn new(log: Arc<TaskLog>) -> Self {
        Self { log }
    }
}

fn is_task_span(name: &str) -> bool {
    matches!(
        name,
        "background_task" | "external_command" | "pipeline" | "scoped_task"
    )
}

fn is_client_span(target: &str) -> bool {
    target.starts_with("rui::github::client")
}

fn has_recorded_ancestor<S>(ctx: &Context<'_, S>, id: &Id) -> bool
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    let Some(span) = ctx.span(id) else {
        return false;
    };
    let mut parent = span.parent();
    while let Some(span) = parent {
        if span.extensions().get::<TaskSpanMark>().is_some() {
            return true;
        }
        parent = span.parent();
    }
    false
}

fn span_label(attrs: &Attributes<'_>) -> String {
    let mut visitor = LabelVisitor { label: None };
    attrs.record(&mut visitor);
    visitor
        .label
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| attrs.metadata().name().to_string())
}

struct LabelVisitor {
    label: Option<String>,
}

impl Visit for LabelVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "operation" || field.name() == "stage" {
            self.label = Some(value.to_string());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if self.label.is_none() && (field.name() == "operation" || field.name() == "stage") {
            self.label = Some(format!("{value:?}").trim_matches('"').to_string());
        }
    }
}

struct EventText {
    message: String,
    fields: String,
}

impl EventText {
    fn push(&mut self, name: &str, value: &str) {
        if name == "message" {
            if self.message.is_empty() {
                self.message = value.to_string();
            }
            return;
        }
        if !self.fields.is_empty() {
            self.fields.push(' ');
        }
        self.fields.push_str(name);
        self.fields.push('=');
        self.fields.push_str(value);
    }

    fn text(self) -> String {
        if self.fields.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.fields
        } else {
            format!("{}  {}", self.message, self.fields)
        }
    }
}

impl Visit for EventText {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.push(field.name(), value);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let rendered = format!("{value:?}");
        self.push(field.name(), rendered.trim_matches('"'));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.push(field.name(), &value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.push(field.name(), &value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.push(field.name(), if value { "true" } else { "false" });
    }
}

fn mark_failed<S>(ctx: &Context<'_, S>)
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    let Some(span) = ctx.lookup_current() else {
        return;
    };
    let mut current = Some(span);
    while let Some(span) = current {
        if let Some(mark) = span.extensions().get::<TaskSpanMark>() {
            mark.failed.store(true, Ordering::Relaxed);
            return;
        }
        current = span.parent();
    }
}

fn in_recorded_span<S>(ctx: &Context<'_, S>) -> bool
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    let Some(span) = ctx.lookup_current() else {
        return false;
    };
    let mut current = Some(span);
    while let Some(span) = current {
        if span.extensions().get::<TaskSpanMark>().is_some() {
            return true;
        }
        current = span.parent();
    }
    false
}

impl<S> Layer<S> for TaskLogLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let name = attrs.metadata().name();
        let task_span = is_task_span(name);
        let client_span = is_client_span(attrs.metadata().target());
        if !task_span && !client_span {
            return;
        }
        // Nested client calls sit inside a task span that already names the work.
        if !task_span && has_recorded_ancestor(&ctx, id) {
            return;
        }
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(TaskSpanMark {
                failed: AtomicBool::new(false),
            });
        }
        self.log.start(id.into_u64(), span_label(attrs));
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let failed = ctx.span(&id).and_then(|span| {
            span.extensions()
                .get::<TaskSpanMark>()
                .map(|mark| mark.failed.load(Ordering::Relaxed))
        });
        let Some(failed) = failed else {
            return;
        };
        self.log.finish(id.into_u64(), failed);
    }

    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        // `Level`'s order is ERROR < WARN < INFO < DEBUG < TRACE.
        let level = *event.metadata().level();
        if level > tracing::Level::INFO {
            return;
        }
        let mut visitor = EventText {
            message: String::new(),
            fields: String::new(),
        };
        event.record(&mut visitor);
        if matches!(
            visitor.message.as_str(),
            "user_action" | "view_changed" | "key_event"
        ) {
            return;
        }
        if level == tracing::Level::INFO && in_recorded_span(&ctx) {
            return;
        }
        if level == tracing::Level::ERROR {
            mark_failed(&ctx);
        }
        let kind = match level {
            tracing::Level::ERROR => TaskLogKind::Error,
            tracing::Level::WARN => TaskLogKind::Warn,
            _ => TaskLogKind::Info,
        };
        self.log.push_note(kind, visitor.text());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tracing::Level;
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::{
        CAPACITY, TaskLog, TaskLogKind, TaskLogLayer, format_duration, global, with_test_log,
    };

    fn texts(log: &TaskLog) -> Vec<(TaskLogKind, String)> {
        log.snapshot()
            .lines
            .into_iter()
            .map(|line| (line.kind, line.text))
            .collect()
    }

    fn capture(log: Arc<TaskLog>, body: impl FnOnce()) {
        let subscriber = tracing_subscriber::Registry::default().with(TaskLogLayer::new(log));
        tracing::subscriber::with_default(subscriber, body);
    }

    #[test]
    fn task_log_records_a_background_task_without_nested_client_calls() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            let task = tracing::info_span!("background_task", operation = "refresh_pr_list");
            task.in_scope(|| {
                let fetch = tracing::info_span!(
                    target: "rui::github::client::fetch",
                    "fetch_review_requests"
                );
                fetch.in_scope(|| {
                    let page = tracing::info_span!(
                        target: "rui::github::client::fetch",
                        "fetch_all_open_pr_list"
                    );
                    let _entered = page.enter();
                });
            });
        });

        let lines = texts(&log);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0, TaskLogKind::Ok);
        assert!(
            lines[0].1.starts_with("refresh_pr_list  "),
            "line was {}",
            lines[0].1
        );
        assert!(log.snapshot().running.is_empty());
    }

    #[test]
    fn task_log_records_an_outermost_client_call() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            let fetch = tracing::info_span!(
                target: "rui::github::client::comments",
                "fetch_comments"
            );
            fetch.in_scope(|| {
                let page = tracing::info_span!(
                    target: "rui::github::client::comments",
                    "fetch_comment_page"
                );
                let _entered = page.enter();
            });
        });

        let lines = texts(&log);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].1.starts_with("fetch_comments  "));
    }

    #[test]
    fn task_log_ignores_local_spans_outside_a_task() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            let span = tracing::info_span!(target: "rui::local", "current_branch");
            span.in_scope(|| {});
        });

        assert!(texts(&log).is_empty());
    }

    #[test]
    fn task_log_marks_a_failed_task_and_keeps_the_error() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            let task = tracing::info_span!("background_task", operation = "fetch_diff");
            task.in_scope(|| {
                tracing::error!(error.type = "operation", "operation_failed");
            });
        });

        let lines = texts(&log);
        assert!(
            lines.iter().any(
                |(kind, text)| *kind == TaskLogKind::Error && text.contains("operation_failed")
            ),
            "lines: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|(kind, text)| *kind == TaskLogKind::Err && text.starts_with("fetch_diff  "))
        );
    }

    #[test]
    fn task_log_keeps_info_events_and_drops_user_actions() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            tracing::info!(operation = "shortcut", "user_action");
            tracing::info!(screen = "list", "view_changed");
            tracing::info!(
                operation = "refresh_pr_list",
                pr_count = 3u64,
                "pr_list_refreshed"
            );
            tracing::warn!("comment_etag_check_failed");
            let task = tracing::info_span!("external_command", operation = "launch_editor");
            task.in_scope(|| {
                tracing::info!(exit_code = 0i64, "command_completed");
            });
        });

        let lines = texts(&log);
        assert!(lines.iter().any(|(kind, text)| {
            *kind == TaskLogKind::Info
                && text.contains("pr_list_refreshed")
                && text.contains("pr_count=3")
        }));
        assert!(
            lines.iter().any(|(kind, text)| *kind == TaskLogKind::Warn
                && text.contains("comment_etag_check_failed")),
            "lines: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|(kind, text)| *kind == TaskLogKind::Ok
                    && text.starts_with("launch_editor  "))
        );
        assert!(
            !lines
                .iter()
                .any(|(_, text)| text.contains("user_action") || text.contains("command_completed"))
        );
    }

    #[test]
    fn task_log_shows_a_task_while_it_is_running() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            let task = tracing::info_span!("background_task", operation = "reload_local_diff");
            let _entered = task.enter();
            let running = log.snapshot().running;
            assert_eq!(running.len(), 1);
            assert_eq!(running[0].label, "reload_local_diff");
            assert!(log.snapshot().lines.is_empty());
            drop(_entered);
        });

        assert!(log.snapshot().running.is_empty());
        assert_eq!(texts(&log).len(), 1);
    }

    #[test]
    fn task_log_drops_the_oldest_line_at_capacity() {
        let log = TaskLog::default();
        for index in 0..=CAPACITY {
            log.push_note(TaskLogKind::Info, format!("line {index}"));
        }

        let lines = log.snapshot().lines;
        assert_eq!(lines.len(), CAPACITY);
        assert_eq!(lines.first().map(|line| line.text.as_str()), Some("line 1"));
        assert_eq!(
            lines.last().map(|line| line.text.as_str()),
            Some(format!("line {CAPACITY}").as_str())
        );
    }

    #[test]
    fn task_log_collapses_consecutive_identical_notes() {
        let log = TaskLog::default();
        log.push_note(TaskLogKind::Error, "same failure");
        log.push_note(TaskLogKind::Error, "same failure");
        log.push_note(TaskLogKind::Error, "other failure");
        log.push_note(TaskLogKind::Error, "same failure");

        let texts: Vec<_> = log
            .snapshot()
            .lines
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(
            texts,
            vec![
                "same failure".to_string(),
                "other failure".to_string(),
                "same failure".to_string()
            ]
        );
    }

    #[test]
    fn format_duration_switches_units() {
        assert_eq!(format_duration(Duration::from_millis(840)), "840ms");
        assert_eq!(format_duration(Duration::from_millis(1_500)), "1.5s");
        assert_eq!(format_duration(Duration::from_secs(12)), "12s");
    }

    #[test]
    fn task_log_level_filter_ignores_debug() {
        let log = Arc::new(TaskLog::default());
        capture(Arc::clone(&log), || {
            tracing::event!(Level::DEBUG, "debug_noise");
        });
        assert!(texts(&log).is_empty());
    }

    #[test]
    fn with_test_log_isolates_the_global_buffer() {
        global().push_note(TaskLogKind::Info, "left by another test");
        with_test_log(|| {
            assert!(global().snapshot().lines.is_empty());
            global().push_note(TaskLogKind::Info, "inside");
            assert_eq!(global().snapshot().lines.len(), 1);
        });
        assert!(
            !global()
                .snapshot()
                .lines
                .iter()
                .any(|line| line.text == "inside")
        );
    }
}
