use anyhow::Result;
use crossterm::event::{
    Event as CrosstermEvent, EventStream, KeyEvent, KeyEventKind, MouseButton, MouseEvent,
    MouseEventKind,
};
use futures_util::{FutureExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize,
    LocalFileChanged,
    AgentTerminalOutput,
    AgentTerminalRedraw,
    WhichKeyReady,
    Tick(usize),
    /// The process was asked to terminate (SIGTERM / SIGHUP).
    Shutdown,
}

const BASE_TICK: Duration = Duration::from_millis(80);
const RETRY_DELAY_INITIAL: Duration = Duration::from_millis(10);
const RETRY_DELAY_MAX: Duration = Duration::from_secs(1);
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(16);
/// Unparseable sequences in a row before treating the stream itself as broken.
const ERRORS_BEFORE_RESET: u32 = 8;

/// Tells noise apart from a broken stream.
///
/// The terminal answers rui's own escape sequences on the same channel it
/// sends keys, and crossterm cannot parse those replies — image protocol
/// acknowledgements and capability answers both surface as stream errors. They
/// have to be skipped, not recovered from: rebuilding the stream drops whatever
/// was typed behind them.
#[derive(Default)]
struct ErrorPolicy {
    consecutive: u32,
}

impl ErrorPolicy {
    /// Whether this error means the stream itself needs restarting.
    fn on_error(&mut self) -> bool {
        self.consecutive += 1;
        if self.consecutive >= ERRORS_BEFORE_RESET {
            self.consecutive = 0;
            return true;
        }
        false
    }

    fn on_event(&mut self) {
        self.consecutive = 0;
    }
}

/// Stream rebuilds in a row before giving up on the terminal.
const RESTARTS_BEFORE_GIVING_UP: u32 = 8;

/// Tells a terminal that is gone from one that hiccuped.
///
/// A hung-up tty never yields another event: every read fails or the stream
/// ends, and rebuilding it fails the same way. Without a limit an orphaned
/// rui would spin on rebuilds forever instead of exiting.
#[derive(Default)]
struct RestartPolicy {
    consecutive: u32,
}

impl RestartPolicy {
    /// Records a stream rebuild; whether the terminal should be given up on.
    fn on_restart(&mut self) -> bool {
        self.consecutive += 1;
        self.consecutive >= RESTARTS_BEFORE_GIVING_UP
    }

    fn on_event(&mut self) {
        self.consecutive = 0;
    }
}

fn elapsed_tick_count_with_remainder(elapsed: Duration, remainder: Duration) -> (usize, Duration) {
    let total = elapsed + remainder;
    let base_nanos = BASE_TICK.as_nanos();
    let complete_ticks = total.as_nanos() / base_nanos;
    if complete_ticks == 0 {
        return (1, Duration::ZERO);
    }
    (
        complete_ticks as usize,
        Duration::from_nanos((total.as_nanos() % base_nanos) as u64),
    )
}

#[derive(Default)]
struct ResizeDebounce {
    deadline: Option<tokio::time::Instant>,
}

impl ResizeDebounce {
    fn observe(&mut self, now: tokio::time::Instant) {
        self.deadline = Some(now + RESIZE_DEBOUNCE);
    }

    fn deadline(&self) -> tokio::time::Instant {
        self.deadline.expect("resize debounce must be armed")
    }
}

pub struct EventHandler {
    stream: Option<EventStream>,
    tick: tokio::time::Interval,
    tick_rate: Duration,
    last_tick: tokio::time::Instant,
    tick_remainder: Duration,
    retry_delay: Duration,
    errors: ErrorPolicy,
    restarts: RestartPolicy,
    pending_event: Option<Event>,
    local_change_notify: Option<Arc<Notify>>,
    agent_terminal_notify: Option<Arc<Notify>>,
    agent_redraw_deadline: Option<tokio::time::Instant>,
    which_key_deadline: Option<tokio::time::Instant>,
    shutdown_notify: Option<Arc<Notify>>,
}

impl EventHandler {
    pub fn new(tick_rate_ms: u64) -> Self {
        Self::with_stream(tick_rate_ms, Some(EventStream::new()))
    }

    #[cfg(test)]
    fn new_headless(tick_rate_ms: u64) -> Self {
        Self::with_stream(tick_rate_ms, None)
    }

    fn with_stream(tick_rate_ms: u64, stream: Option<EventStream>) -> Self {
        let tick_rate = Duration::from_millis(tick_rate_ms);
        let now = tokio::time::Instant::now();
        Self {
            stream,
            tick: tokio::time::interval_at(now + tick_rate, tick_rate),
            tick_rate,
            last_tick: now,
            tick_remainder: Duration::ZERO,
            retry_delay: RETRY_DELAY_INITIAL,
            errors: ErrorPolicy::default(),
            restarts: RestartPolicy::default(),
            pending_event: None,
            local_change_notify: None,
            agent_terminal_notify: None,
            agent_redraw_deadline: None,
            which_key_deadline: None,
            shutdown_notify: None,
        }
    }

    pub fn set_local_change_notify(&mut self, notify: Arc<Notify>) {
        self.local_change_notify = Some(notify);
    }

    pub fn set_agent_terminal_notify(&mut self, notify: Arc<Notify>) {
        self.agent_terminal_notify = Some(notify);
    }

    pub fn set_agent_redraw_deadline(&mut self, deadline: Option<tokio::time::Instant>) {
        self.agent_redraw_deadline = deadline;
    }

    pub fn set_which_key_deadline(&mut self, deadline: Option<tokio::time::Instant>) {
        self.which_key_deadline = deadline;
    }

    pub fn set_shutdown_notify(&mut self, notify: Arc<Notify>) {
        self.shutdown_notify = Some(notify);
    }

    /// Only for a stream that is actually broken: wait, then start a new one.
    async fn back_off(&mut self) -> Result<()> {
        tokio::time::sleep(self.retry_delay).await;
        self.retry_delay = (self.retry_delay * 2).min(RETRY_DELAY_MAX);
        self.rebuild_stream()
    }

    fn rebuild_stream(&mut self) -> Result<()> {
        if self.restarts.on_restart() {
            anyhow::bail!("terminal input stream did not recover");
        }
        self.stream = Some(EventStream::new());
        Ok(())
    }

    fn on_stream_event(&mut self) {
        self.errors.on_event();
        self.restarts.on_event();
    }

    pub fn pause(&mut self) {
        self.stream = None;
    }

    pub async fn next(&mut self) -> Result<Event> {
        if let Some(event) = self.pending_event.take() {
            return Ok(event);
        }
        // A request stored while nothing waited wins over input already queued.
        if take_stored_notification(self.shutdown_notify.as_ref()) {
            return Ok(Event::Shutdown);
        }
        loop {
            let local_change_notify = self.local_change_notify.clone();
            let agent_terminal_notify = self.agent_terminal_notify.clone();
            let agent_redraw_deadline = self.agent_redraw_deadline;
            let which_key_deadline = self.which_key_deadline;
            let shutdown_notify = self.shutdown_notify.clone();
            tokio::select! {
                biased;
                shutdown = wait_for_notification(shutdown_notify) => {
                    if shutdown.is_some() {
                        return Ok(Event::Shutdown);
                    }
                }
                event = next_stream_event(self.stream.as_mut()) => {
                    match event {
                        Some(Ok(event)) => {
                            self.on_stream_event();
                            if let Some(mapped_event) = map_crossterm_event(event) {
                                self.retry_delay = RETRY_DELAY_INITIAL;
                                if matches!(mapped_event, Event::Resize) {
                                    self.debounce_resize().await;
                                }
                                return Ok(mapped_event);
                            }
                        }
                        // A sequence crossterm cannot parse is noise, not a
                        // broken terminal: image protocol replies and terminal
                        // query answers both land here. Skip it and keep
                        // reading — sleeping and rebuilding the stream would
                        // throw away the keystrokes buffered behind it, which
                        // is what made typing feel dead for up to a second.
                        Some(Err(error)) => {
                            if self.errors.on_error() {
                                crate::telemetry::record_error("terminal", "event_stream");
                                tracing::warn!(
                                    error = &error as &dyn std::error::Error,
                                    retry_delay_ms = self.retry_delay.as_millis() as u64,
                                    "terminal_event_stream_restarting"
                                );
                                self.back_off().await?;
                            }
                        }
                        None => {
                            crate::telemetry::record_error("terminal", "event_stream_closed");
                            tracing::warn!(
                                retry_delay_ms = self.retry_delay.as_millis() as u64,
                                "terminal_event_stream_closed"
                            );
                            self.back_off().await?;
                        }
                    }
                }
                local_change = wait_for_notification(local_change_notify) => {
                    if local_change.is_some() {
                        return Ok(Event::LocalFileChanged);
                    }
                }
                agent_output = wait_for_notification(agent_terminal_notify) => {
                    if agent_output.is_some() {
                        return Ok(Event::AgentTerminalOutput);
                    }
                }
                _ = wait_until(agent_redraw_deadline) => {
                    self.agent_redraw_deadline = None;
                    return Ok(Event::AgentTerminalRedraw);
                }
                _ = wait_until(which_key_deadline) => {
                    self.which_key_deadline = None;
                    return Ok(Event::WhichKeyReady);
                }
                _ = self.tick.tick() => return Ok(Event::Tick(self.take_elapsed_ticks())),
            }
        }
    }

    pub fn try_next_key(&mut self) -> Option<KeyEvent> {
        self.try_next_key_with(poll_crossterm_event_nonblocking)
    }

    fn try_next_key_with(
        &mut self,
        poll_event: impl FnMut() -> std::io::Result<Option<CrosstermEvent>>,
    ) -> Option<KeyEvent> {
        self.try_next_matching(
            |event| match event {
                Event::Key(key) => Ok(key),
                other => Err(other),
            },
            poll_event,
        )
    }

    pub fn try_next_mouse(&mut self) -> Option<MouseEvent> {
        self.try_next_matching(
            |event| match event {
                Event::Mouse(mouse) => Ok(mouse),
                other => Err(other),
            },
            poll_crossterm_event_nonblocking,
        )
    }

    fn try_next_matching<T>(
        &mut self,
        extract: impl Fn(Event) -> std::result::Result<T, Event>,
        mut poll_event: impl FnMut() -> std::io::Result<Option<CrosstermEvent>>,
    ) -> Option<T> {
        if let Some(event) = self.pending_event.take() {
            return match extract(event) {
                Ok(matched) => Some(matched),
                Err(other) => {
                    self.pending_event = Some(other);
                    None
                }
            };
        }

        loop {
            match poll_event() {
                Ok(Some(event)) => {
                    // Both read paths share the counter, so both have to clear
                    // it: otherwise scattered noise accumulates across a whole
                    // session and eventually restarts the stream anyway.
                    self.on_stream_event();
                    match map_crossterm_event(event) {
                        Some(mapped) => match extract(mapped) {
                            Ok(matched) => return Some(matched),
                            Err(other) => {
                                self.pending_event = Some(other);
                                return None;
                            }
                        },
                        None => continue,
                    }
                }
                Ok(None) => return None,
                // As above: noise between two keystrokes must not cost us the
                // keystrokes.
                Err(error) => {
                    if self.errors.on_error() {
                        crate::telemetry::record_error("terminal", "event_stream");
                        tracing::warn!(
                            error = &error as &dyn std::error::Error,
                            "terminal_event_stream_restarting"
                        );
                        // Giving up is left to `next`, which can report it.
                        let _ = self.rebuild_stream();
                        return None;
                    }
                }
            }
        }
    }

    pub fn set_tick_rate(&mut self, tick_rate: Duration) {
        if tick_rate == self.tick_rate {
            return;
        }
        self.tick_rate = tick_rate;
        self.tick = tokio::time::interval_at(tokio::time::Instant::now() + tick_rate, tick_rate);
    }

    fn take_elapsed_ticks(&mut self) -> usize {
        let now = tokio::time::Instant::now();
        let (ticks, remainder) = elapsed_tick_count_with_remainder(
            now.duration_since(self.last_tick),
            self.tick_remainder,
        );
        self.last_tick = now;
        self.tick_remainder = remainder;
        ticks
    }

    async fn debounce_resize(&mut self) {
        let mut debounce = ResizeDebounce::default();
        debounce.observe(tokio::time::Instant::now());

        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(debounce.deadline()) => return,
                event = next_stream_event(self.stream.as_mut()) => {
                    match event {
                        Some(Ok(event)) => {
                            self.on_stream_event();
                            if let Some(mapped_event) = map_crossterm_event(event) {
                                self.retry_delay = RETRY_DELAY_INITIAL;
                                if matches!(mapped_event, Event::Resize) {
                                    debounce.observe(tokio::time::Instant::now());
                                } else {
                                    self.pending_event = Some(mapped_event);
                                    return;
                                }
                            }
                        }
                        Some(Err(_)) | None => {
                            let _ = self.rebuild_stream();
                            return;
                        }
                    }
                }
                _ = self.tick.tick() => {
                    self.pending_event = Some(Event::Tick(self.take_elapsed_ticks()));
                    return;
                }
            }
        }
    }
}

/// Turns SIGTERM and SIGHUP into a shutdown request instead of the default
/// immediate exit, which would leave the terminal raw, on the alternate
/// screen, and with mouse capture and keyboard flags still enabled.
///
/// SIGINT is left alone: in raw mode Ctrl+C arrives as a key, and while
/// `$EDITOR` runs it is meant for the editor, not rui.
#[cfg(unix)]
pub fn forward_termination_signals(
    notify: Arc<Notify>,
    terminated: Arc<std::sync::atomic::AtomicBool>,
) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(()) = terminate.recv() => {}
                Some(()) = hangup.recv() => {}
                else => return,
            }
            terminated.store(true, std::sync::atomic::Ordering::SeqCst);
            notify.notify_one();
        }
    });
    Ok(())
}

/// Consumes a notification sent while nothing was waiting, without blocking.
fn take_stored_notification(notify: Option<&Arc<Notify>>) -> bool {
    notify.is_some_and(|notify| notify.notified().now_or_never().is_some())
}

async fn next_stream_event(
    stream: Option<&mut EventStream>,
) -> Option<std::io::Result<CrosstermEvent>> {
    match stream {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

async fn wait_for_notification(notify: Option<Arc<Notify>>) -> Option<()> {
    match notify {
        Some(notify) => {
            notify.notified().await;
            Some(())
        }
        None => std::future::pending().await,
    }
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn poll_crossterm_event_nonblocking() -> std::io::Result<Option<CrosstermEvent>> {
    if crossterm::event::poll(Duration::ZERO)? {
        crossterm::event::read().map(Some)
    } else {
        Ok(None)
    }
}

fn map_crossterm_event(event: CrosstermEvent) -> Option<Event> {
    match event {
        // Kitty/Ghostty/WezTerm send Repeat while a key is held. Ignoring it
        // makes hold-to-scroll (and sometimes rapid taps) look dead.
        CrosstermEvent::Key(key)
            if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
        {
            Some(Event::Key(key))
        }
        CrosstermEvent::Mouse(mouse)
            if matches!(
                mouse.kind,
                MouseEventKind::Down(MouseButton::Left)
                    | MouseEventKind::ScrollUp
                    | MouseEventKind::ScrollDown
            ) =>
        {
            Some(Event::Mouse(mouse))
        }
        CrosstermEvent::Paste(text) => Some(Event::Paste(text)),
        CrosstermEvent::Resize(_, _) => Some(Event::Resize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The terminal replies to rui's own escape sequences on the input channel
    /// and crossterm cannot parse those replies. Restarting the stream for each
    /// one throws away the keys buffered behind it — which reads as a keyboard
    /// that stops responding for a moment.
    #[test]
    fn error_policy_forgets_noise_that_an_event_interrupts() {
        let mut policy = ErrorPolicy::default();

        for round in 0..3 {
            for step in 0..7 {
                assert!(
                    !policy.on_error(),
                    "round {round} restarted at error {step}"
                );
            }
            policy.on_event();
        }
    }

    #[test]
    fn error_policy_restarts_only_on_an_unbroken_run_of_errors() {
        let mut policy = ErrorPolicy::default();

        for step in 0..7 {
            assert!(!policy.on_error(), "restarted early at error {step}");
        }
        assert!(policy.on_error(), "an unbroken run of 8 did not restart");

        // The count starts over, so the next run has to reach eight as well.
        for step in 0..7 {
            assert!(
                !policy.on_error(),
                "restarted early at error {step} of the second run"
            );
        }
        assert!(policy.on_error());
    }

    #[test]
    fn restart_policy_gives_up_on_a_stream_that_never_recovers() {
        let mut policy = RestartPolicy::default();

        for step in 0..RESTARTS_BEFORE_GIVING_UP - 1 {
            assert!(!policy.on_restart(), "gave up early at restart {step}");
        }
        assert!(policy.on_restart(), "kept rebuilding a dead stream");
    }

    #[test]
    fn restart_policy_forgets_restarts_that_an_event_interrupts() {
        let mut policy = RestartPolicy::default();

        for round in 0..3 {
            for step in 0..RESTARTS_BEFORE_GIVING_UP - 1 {
                assert!(
                    !policy.on_restart(),
                    "round {round} gave up at restart {step}"
                );
            }
            policy.on_event();
        }
    }

    #[test]
    fn test_retry_delay_initial_value() {
        assert_eq!(RETRY_DELAY_INITIAL, Duration::from_millis(10));
    }

    #[test]
    fn test_retry_delay_doubles() {
        let mut delay = RETRY_DELAY_INITIAL;
        assert_eq!(delay, Duration::from_millis(10));

        delay = (delay * 2).min(RETRY_DELAY_MAX);
        assert_eq!(delay, Duration::from_millis(20));

        delay = (delay * 2).min(RETRY_DELAY_MAX);
        assert_eq!(delay, Duration::from_millis(40));

        delay = (delay * 2).min(RETRY_DELAY_MAX);
        assert_eq!(delay, Duration::from_millis(80));
    }

    #[test]
    fn test_retry_delay_caps_at_max() {
        let mut delay = Duration::from_millis(512);

        delay = (delay * 2).min(RETRY_DELAY_MAX);
        assert_eq!(delay, Duration::from_secs(1));

        // Should stay at max
        delay = (delay * 2).min(RETRY_DELAY_MAX);
        assert_eq!(delay, Duration::from_secs(1));
    }

    #[test]
    fn test_retry_delay_full_escalation_and_reset() {
        let mut delay = RETRY_DELAY_INITIAL;
        // Escalate through multiple doublings
        let expected = [20, 40, 80, 160, 320, 640, 1000, 1000];
        for &ms in &expected {
            delay = (delay * 2).min(RETRY_DELAY_MAX);
            assert_eq!(delay, Duration::from_millis(ms));
        }
        // Simulate success: reset
        delay = RETRY_DELAY_INITIAL;
        assert_eq!(delay, Duration::from_millis(10));
    }

    #[test]
    fn test_resize_event_is_forwarded() {
        let mapped = map_crossterm_event(CrosstermEvent::Resize(120, 40));
        assert!(matches!(mapped, Some(Event::Resize)));
    }

    #[test]
    fn key_press_and_repeat_are_forwarded_release_is_ignored() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let press = CrosstermEvent::Key(KeyEvent::new_with_kind(
            KeyCode::Char('j'),
            KeyModifiers::NONE,
            KeyEventKind::Press,
        ));
        let repeat = CrosstermEvent::Key(KeyEvent::new_with_kind(
            KeyCode::Char('j'),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ));
        let release = CrosstermEvent::Key(KeyEvent::new_with_kind(
            KeyCode::Char('j'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));

        assert!(matches!(
            map_crossterm_event(press),
            Some(Event::Key(key)) if key.code == KeyCode::Char('j') && key.kind == KeyEventKind::Press
        ));
        assert!(matches!(
            map_crossterm_event(repeat),
            Some(Event::Key(key)) if key.code == KeyCode::Char('j') && key.kind == KeyEventKind::Repeat
        ));
        assert!(map_crossterm_event(release).is_none());
    }

    #[test]
    fn map_crossterm_event_forwards_left_click_and_scroll_but_drops_hover_and_release() {
        use crossterm::event::{KeyModifiers, MouseButton};

        let make = |kind| {
            CrosstermEvent::Mouse(MouseEvent {
                kind,
                column: 12,
                row: 4,
                modifiers: KeyModifiers::NONE,
            })
        };

        assert!(matches!(
            map_crossterm_event(make(MouseEventKind::Down(MouseButton::Left))),
            Some(Event::Mouse(mouse))
                if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                    && mouse.column == 12
                    && mouse.row == 4
        ));
        assert!(matches!(
            map_crossterm_event(make(MouseEventKind::ScrollUp)),
            Some(Event::Mouse(mouse)) if mouse.kind == MouseEventKind::ScrollUp
        ));
        assert!(matches!(
            map_crossterm_event(make(MouseEventKind::ScrollDown)),
            Some(Event::Mouse(mouse)) if mouse.kind == MouseEventKind::ScrollDown
        ));
        assert!(map_crossterm_event(make(MouseEventKind::Up(MouseButton::Left))).is_none());
        assert!(map_crossterm_event(make(MouseEventKind::Moved)).is_none());
        assert!(map_crossterm_event(make(MouseEventKind::Drag(MouseButton::Left))).is_none());
        assert!(map_crossterm_event(make(MouseEventKind::Down(MouseButton::Right))).is_none());
    }

    #[test]
    fn resize_debounce_extends_until_the_latest_resize() {
        let start = tokio::time::Instant::now();
        let mut debounce = ResizeDebounce::default();

        debounce.observe(start);
        assert_eq!(debounce.deadline(), start + RESIZE_DEBOUNCE);

        let later = start + Duration::from_millis(10);
        debounce.observe(later);
        assert_eq!(debounce.deadline(), later + RESIZE_DEBOUNCE);
    }

    #[test]
    fn shutdown_sent_while_nothing_waits_is_taken_once() {
        let shutdown = Arc::new(Notify::new());
        assert!(!take_stored_notification(Some(&shutdown)));

        // As when a signal arrives while `$EDITOR` holds the terminal.
        shutdown.notify_one();

        assert!(take_stored_notification(Some(&shutdown)));
        assert!(!take_stored_notification(Some(&shutdown)));
        assert!(!take_stored_notification(None));
    }

    #[tokio::test]
    async fn local_change_notification_wakes_waiter() {
        let notify = Arc::new(Notify::new());
        let waiter = wait_for_notification(Some(Arc::clone(&notify)));
        notify.notify_one();

        assert_eq!(waiter.await, Some(()));
    }

    #[test]
    fn elapsed_tick_count_preserves_wall_clock_time_at_slow_cadence() {
        assert_eq!(
            elapsed_tick_count_with_remainder(Duration::from_millis(79), Duration::ZERO).0,
            1
        );
        assert_eq!(
            elapsed_tick_count_with_remainder(Duration::from_millis(80), Duration::ZERO).0,
            1
        );
        assert_eq!(
            elapsed_tick_count_with_remainder(Duration::from_millis(1_000), Duration::ZERO).0,
            12
        );
    }

    #[test]
    fn elapsed_tick_count_carries_fractional_base_ticks() {
        let (first, remainder) =
            elapsed_tick_count_with_remainder(Duration::from_secs(1), Duration::ZERO);
        let (second, remainder) =
            elapsed_tick_count_with_remainder(Duration::from_secs(1), remainder);

        assert_eq!((first, second, remainder), (12, 13, Duration::ZERO));
    }

    #[tokio::test]
    async fn try_next_mouse_returns_pending_mouse_and_preserves_non_mouse_event() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut handler = EventHandler::new_headless(80);
        let scroll = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        handler.pending_event = Some(Event::Mouse(scroll));
        assert_eq!(handler.try_next_mouse(), Some(scroll));

        let key = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        handler.pending_event = Some(Event::Key(key));
        assert_eq!(handler.try_next_mouse(), None);
        assert!(matches!(handler.pending_event, Some(Event::Key(k)) if k == key));
    }

    #[tokio::test]
    async fn try_next_key_drains_ready_keys_synchronously_and_preserves_non_key_event() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
        use std::collections::VecDeque;

        let mut handler = EventHandler::new_headless(80);
        let first = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        let release = KeyEvent::new_with_kind(
            KeyCode::Char('j'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        let second = KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE);
        let scroll = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 1,
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        let mut queue: VecDeque<std::io::Result<Option<CrosstermEvent>>> = VecDeque::from([
            Ok(Some(CrosstermEvent::Key(first))),
            Ok(Some(CrosstermEvent::Key(release))),
            Err(std::io::Error::other("terminal reply noise")),
            Ok(Some(CrosstermEvent::Key(second))),
            Ok(Some(CrosstermEvent::Mouse(scroll))),
            Ok(None),
        ]);
        let mut poll = || queue.pop_front().unwrap_or(Ok(None));

        assert_eq!(handler.try_next_key_with(&mut poll), Some(first));
        assert_eq!(handler.try_next_key_with(&mut poll), Some(second));
        assert_eq!(handler.try_next_key_with(&mut poll), None);
        assert!(matches!(handler.pending_event, Some(Event::Mouse(m)) if m == scroll));
        assert_eq!(handler.try_next_mouse(), Some(scroll));
        assert_eq!(handler.try_next_key_with(&mut poll), None);
    }

    #[tokio::test]
    async fn agent_terminal_notify_and_redraw_deadline_wake_event_loop_promptly() {
        let notify = Arc::new(Notify::new());
        let mut handler = EventHandler::new_headless(1_000);
        handler.set_agent_terminal_notify(Arc::clone(&notify));

        notify.notify_one();
        let start = std::time::Instant::now();
        let event = handler.next().await.unwrap();
        assert!(matches!(event, Event::AgentTerminalOutput));
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "PTY notification should not wait for tick"
        );

        let deadline = tokio::time::Instant::now() + Duration::from_millis(10);
        handler.set_agent_redraw_deadline(Some(deadline));
        let event = handler.next().await.unwrap();
        assert!(matches!(event, Event::AgentTerminalRedraw));
        assert!(handler.agent_redraw_deadline.is_none());
    }

    #[tokio::test]
    async fn which_key_deadline_wakes_event_loop_promptly() {
        let mut handler = EventHandler::new_headless(1_000);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(10);
        handler.set_which_key_deadline(Some(deadline));

        let start = std::time::Instant::now();
        let event = handler.next().await.unwrap();
        assert!(matches!(event, Event::WhichKeyReady));
        assert!(handler.which_key_deadline.is_none());
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "which-key deadline should wake without waiting for idle tick"
        );
    }
}
