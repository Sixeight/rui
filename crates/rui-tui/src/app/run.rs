use super::multiplexer::{PaneRequest, resolve_for_split, resolve_for_window};
use super::run_support::{
    annotation_jobs_per_redraw, apply_refresh_metadata_to_pr, should_skip_automatic_local_diff,
};
use super::run_tasks::BgTasks;
use super::*;
use std::ffi::OsString;
use std::io::Write;

/// Which buffer `$EDITOR` was opened for. Only the comment posts itself on
/// return; the other two hand their text back to the popup that is waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorTarget {
    Submit,
    Merge,
    Comment,
}

const FAST_TICK_RATE: std::time::Duration = std::time::Duration::from_millis(80);
const IDLE_TICK_RATE: std::time::Duration = std::time::Duration::from_secs(1);
const AGENT_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);
const MAX_KEYS_PER_REDRAW: usize = 32;

#[derive(Default)]
struct AgentFramePacer {
    last_draw: Option<std::time::Instant>,
    pending_redraw: bool,
}

impl AgentFramePacer {
    fn on_output(
        &mut self,
        now: std::time::Instant,
        hold_deadline: Option<std::time::Instant>,
    ) -> (bool, Option<std::time::Instant>) {
        self.pending_redraw = true;
        if let Some(deadline) = hold_deadline {
            return (false, Some(deadline));
        }
        if let Some(last_draw) = self.last_draw {
            let next_frame = last_draw + AGENT_FRAME_INTERVAL;
            if now < next_frame {
                return (false, Some(next_frame));
            }
        }
        self.pending_redraw = false;
        (true, None)
    }

    fn on_deadline(
        &mut self,
        now: std::time::Instant,
        hold_deadline: Option<std::time::Instant>,
    ) -> (bool, Option<std::time::Instant>) {
        if !self.pending_redraw {
            return (false, None);
        }
        if let Some(deadline) = hold_deadline
            && now < deadline
        {
            return (false, Some(deadline));
        }
        self.pending_redraw = false;
        (true, None)
    }

    fn record_draw(&mut self, now: std::time::Instant) {
        self.last_draw = Some(now);
        self.pending_redraw = false;
    }
}

#[derive(Default)]
struct KeyBatch {
    processed: usize,
}

impl KeyBatch {
    fn new() -> Self {
        Self::default()
    }

    fn can_take_next(&self) -> bool {
        self.processed < MAX_KEYS_PER_REDRAW
    }

    fn record_key(&mut self) {
        self.processed += 1;
    }
}

fn screen_name(screen: &Screen) -> &'static str {
    match screen {
        Screen::List => "list",
        Screen::Review(_) => "review",
    }
}

fn draw_synchronized<W: Write>(
    terminal: &mut BufferedTerminal<W>,
    clear: bool,
    draw: impl FnOnce(&mut ratatui::Frame),
) -> std::io::Result<()> {
    use crossterm::{
        QueueableCommand,
        terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
    };
    use ratatui::backend::{Backend, ClearType};

    terminal.begin_frame();
    let mut draw_result = terminal
        .backend_mut()
        .queue(BeginSynchronizedUpdate)
        .map(|_| ());
    if draw_result.is_ok() && clear {
        // Avoid `Terminal::clear()`, which queries cursor position via stdin
        // (DSR) in ratatui 0.30 and races with crossterm's EventStream.
        draw_result = terminal.backend_mut().clear_region(ClearType::All);
        if draw_result.is_ok() {
            terminal.swap_buffers();
            terminal.swap_buffers();
        }
    }
    if draw_result.is_ok() {
        draw_result = terminal.draw(draw).map(|_| ());
    }
    let end_queue_result = terminal
        .backend_mut()
        .queue(EndSynchronizedUpdate)
        .map(|_| ());
    let flush_result = terminal.finish_frame();

    match draw_result {
        Ok(()) => {
            end_queue_result?;
            flush_result?;
            Ok(())
        }
        Err(error) => {
            let _ = end_queue_result;
            let _ = flush_result;
            Err(error)
        }
    }
}

struct CleanupGuard<F: FnOnce()> {
    cleanup: Option<F>,
}

impl<F: FnOnce()> CleanupGuard<F> {
    fn new(cleanup: F) -> Self {
        Self {
            cleanup: Some(cleanup),
        }
    }
}

impl<F: FnOnce()> Drop for CleanupGuard<F> {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

/// Scratch file handed to `$EDITOR`, holding `initial_text`.
///
/// Created exclusively under a random name with mode 0600, so another user
/// cannot pre-plant a symlink at a guessable path or read the draft, and two
/// rui processes never share a buffer. The `.md` suffix makes editors pick
/// markdown mode. The file is deleted when the handle drops, so it must stay
/// alive until the editor has exited and the content has been read back.
fn editor_scratch_file(initial_text: &str) -> std::io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix("rui_comment.")
        .suffix(".md")
        .tempfile()?;
    file.write_all(initial_text.as_bytes())?;
    file.flush()?;
    Ok(file)
}

fn startup_pending_action(
    local_mode: bool,
    pending_action: Option<PendingAction>,
) -> Option<PendingAction> {
    pending_action.or({
        if local_mode {
            Some(PendingAction::LocalReload)
        } else {
            Some(PendingAction::RefreshPrList)
        }
    })
}

fn should_stage_file_list_preparation(
    file_count: usize,
    cache_ready: bool,
    deps_sort: bool,
) -> bool {
    !cache_ready && (file_count >= 1_000 || (deps_sort && file_count >= 250))
}

#[cfg(test)]
#[test]
fn file_list_preparation_stage_requires_a_cold_large_list() {
    assert!(should_stage_file_list_preparation(1_000, false, false));
    assert!(should_stage_file_list_preparation(250, false, true));
    assert!(!should_stage_file_list_preparation(249, false, true));
    assert!(!should_stage_file_list_preparation(1_000, true, true));
}

fn should_apply_fetched_files(
    has_fetched_files: bool,
    local_worktree_diff_active: bool,
    local_worktree_diff_loading: bool,
) -> bool {
    has_fetched_files && !local_worktree_diff_active && !local_worktree_diff_loading
}

fn inactive_diff_files(
    fetched_files: Vec<DiffFile>,
    fetched_moved: MovedCodeMap,
    fetched_head: &str,
    cached: Option<&DiffCacheEntry>,
) -> Option<(Vec<DiffFile>, MovedCodeMap)> {
    if !fetched_files.is_empty() {
        return Some((fetched_files, fetched_moved));
    }
    cached
        .filter(|cached| cached.matches_head(fetched_head))
        .map(|cached| (cached.files.clone(), cached.moved_code.clone()))
}

impl App {
    pub(super) fn restore_diff_position_after_fetch(&mut self, cache_key: &(String, String, u64)) {
        if let Some(pos) = self.diff_position_cache.get(cache_key) {
            self.diff_file_index = pos.file_index.min(self.diff_files.len().saturating_sub(1));
            self.diff_scroll = pos.scroll;
            self.diff_cursor = pos.cursor;
            self.diff_h_scroll = pos.h_scroll;
        } else if let Some(session) = self
            .session_key()
            .and_then(|key| self.session_store.get(&key))
        {
            self.diff_file_index = session
                .file_index
                .min(self.diff_files.len().saturating_sub(1));
            self.diff_scroll = session.scroll;
            self.diff_cursor = session.cursor;
            rui_core::review::restore_viewed_files(&mut self.diff_files, &session.viewed_files);
        } else {
            self.diff_file_index = 0;
            self.reset_diff_scroll();
        }
    }
}

fn should_keep_diff_loading_after_fetch(
    fetched_current_pr: bool,
    local_worktree_diff_loading: bool,
    current_loading: bool,
) -> bool {
    if fetched_current_pr {
        local_worktree_diff_loading
    } else {
        current_loading
    }
}

fn should_schedule_local_checkout(
    has_local_worktree: bool,
    local_worktree_diff_active: bool,
    local_worktree_diff_loading: bool,
    has_fetched_files: bool,
    skip_automatic_local_diff: bool,
) -> bool {
    has_local_worktree
        && !local_worktree_diff_active
        && !local_worktree_diff_loading
        && has_fetched_files
        && !skip_automatic_local_diff
}

fn overlay_transition_requires_clear(
    previous: Option<OverlayState>,
    current: Option<OverlayState>,
) -> bool {
    previous.is_some() && previous != current
}

async fn next_ready_bg_annotation(
    annotations: &mut Vec<(
        tokio::task::JoinHandle<super::run_tasks::AnnotationResult>,
        AnnotatedDiffKey,
    )>,
) -> (
    AnnotatedDiffKey,
    Result<super::run_tasks::AnnotationResult, tokio::task::JoinError>,
) {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::Poll;

    std::future::poll_fn(|cx| {
        for idx in 0..annotations.len() {
            if let Poll::Ready(result) = Pin::new(&mut annotations[idx].0).poll(cx) {
                let (_, key) = annotations.swap_remove(idx);
                return Poll::Ready((key, result));
            }
        }
        Poll::Pending
    })
    .await
}

const MAX_CONCURRENT_IMAGE_FETCHES: usize = 8;

impl App {
    fn spawn_queued_image_fetches(&mut self, bg_tasks: &mut BgTasks) {
        if !matches!(&self.images.picker, Some(Some(_))) {
            return;
        }
        let available = MAX_CONCURRENT_IMAGE_FETCHES.saturating_sub(bg_tasks.images.len());
        for request in self.drain_image_fetch_queue(available) {
            let fetched = request.url.clone();
            let repo_context = request.repo_context;
            bg_tasks.images.push((
                request.url,
                crate::telemetry::spawn_blocking_result("fetch_remote_media", move || {
                    crate::media::fetch_remote_media(
                        &fetched,
                        repo_context
                            .as_ref()
                            .map(|(owner, repo)| (owner.as_str(), repo.as_str())),
                    )
                }),
            ));
        }
    }

    fn spawn_queued_bg_annotations(
        &mut self,
        bg_tasks: &mut BgTasks,
        annotation_jobs_limit: usize,
    ) {
        let mut reqs = self.drain_bg_annotation_queue();
        if reqs.len() > annotation_jobs_limit {
            let remaining = reqs.split_off(annotation_jobs_limit);
            self.bg_annotation_queue.extend(remaining);
        }
        for req in reqs {
            let key = req.key.clone();
            let handle =
                crate::telemetry::spawn_blocking_result("annotate_diff", move || req.compute());
            bg_tasks.annotations.push((handle, key));
        }
    }

    fn prepare_pending_action(&mut self, bg_tasks: &mut BgTasks) -> bool {
        self.release_deferred_diff_action(bg_tasks);
        if let Some(action) = self.pending_action.take() {
            self.handle_pending_action(action, bg_tasks);
            return true;
        }
        false
    }

    fn new_event_handler(&self) -> EventHandler {
        let mut events = EventHandler::new(80);
        if let Some(watcher) = self.local_file_watcher.as_ref() {
            events.set_local_change_notify(watcher.notification());
        }
        events.set_agent_terminal_notify(Arc::clone(&self.agent_terminal_notify));
        events.set_shutdown_notify(Arc::clone(&self.shutdown_notify));
        events
    }

    pub(super) fn local_reload_is_blocked(&self, bg_tasks: &BgTasks) -> bool {
        self.active_operation.is_some()
            || bg_tasks.local_reload.is_some()
            || bg_tasks.local_checkout.is_some()
            || bg_tasks.background_agent.is_some()
            || bg_tasks.commit_diff.is_some()
            || bg_tasks.diff.is_some()
    }

    fn event_tick_rate(&self, bg_tasks: &BgTasks) -> std::time::Duration {
        let active = self.background_agent_animation_visible()
            || self.agent_terminal.borrow().is_some()
            || self.agent_list_busy()
            || self.one_shot_repo_agent_running
            || bg_tasks.has_pending()
            || self.loading
            || self.diff_loading
            || self.bg_refreshing
            || self.active_operation.is_some()
            || self.line_commit_loading
            || self.raw_diff_loading
            || self.flash_message.is_some()
            || self.pending_action.is_some()
            || !self.annotation_computing.borrow().is_empty()
            || self.fold_preview_waiting();
        if active {
            FAST_TICK_RATE
        } else {
            IDLE_TICK_RATE
        }
    }

    pub async fn run(&mut self) -> Result<()> {
        // Decided before raw mode: this shells out to tmux, and a hang here
        // must stay interruptible on the normal screen.
        let graphics_query_allowed = super::state_view::terminal_graphics_query_allowed();

        #[cfg(unix)]
        if let Err(error) = crate::event::forward_termination_signals(
            Arc::clone(&self.shutdown_notify),
            Arc::clone(&self.terminated_by_signal),
        ) {
            tracing::warn!(
                error = &error as &dyn std::error::Error,
                "signal_handler_unavailable"
            );
        }
        install_terminal_panic_hook();
        let emit_rex_status = crate::rex_status::is_enabled(self.config.multiplexer.program_status);
        crate::rex_status::set_enabled(emit_rex_status);
        let _cleanup = CleanupGuard::new(leave_terminal);
        let mut terminal = enter_terminal()?;
        let in_tmux = std::env::var_os("TMUX").is_some();

        // Detect light/dark terminal background before the event loop or image
        // picker query starts reading stdin.
        if crate::ui::theme::should_probe_terminal(self.config.ui.theme)
            && let Some(detected) = crate::ui::theme::probe_terminal_theme_mode()
        {
            self.apply_theme_mode(detected);
        }

        // Query terminal graphics support before the event reader owns stdin:
        // the query's reply would otherwise be consumed by crossterm, leaving
        // ratatui-image's detached reader thread blocked on stdin forever and
        // splitting every later keystroke with the event loop.
        self.init_image_picker(graphics_query_allowed);

        let mut events = self.new_event_handler();

        if !self.local_mode
            && let Some(cache) =
                github::client::load_pr_cache(&self.local_repo.owner, &self.local_repo.repo)
        {
            tracing::info!(
                operation = "load_pr_cache",
                pr_count = cache.prs.len(),
                "cache_loaded"
            );
            self.restore_pr_cache(cache);
        }

        self.pending_action = startup_pending_action(self.local_mode, self.pending_action.take());
        if !self.local_mode {
            self.control_socket = rui_core::remote_control::control_socket_path(
                &self.local_repo.owner,
                &self.local_repo.repo,
            )
            .and_then(super::remote_control::ControlSocket::bind);
        }

        let mut bg_tasks = BgTasks::default();
        self.refresh_background_agent_status(&mut bg_tasks).await;
        let mut needs_redraw = true;
        let mut clear_before_draw = false;
        let mut agent_pacer = AgentFramePacer::default();
        let mut last_screen_disc = std::mem::discriminant(&self.screen);
        let mut last_overlay = self.active_overlay();
        let annotation_jobs_limit = annotation_jobs_per_redraw(
            self.config.ui.review.performance_mode,
            self.config.ui.review.annotation_budget_ms,
        );
        while self.running {
            self.spawn_queued_bg_annotations(&mut bg_tasks, annotation_jobs_limit);
            self.spawn_queued_image_fetches(&mut bg_tasks);
            if self.reveal_pending_prefix_if_due(std::time::Instant::now()) {
                needs_redraw = true;
            }
            if needs_redraw {
                let cur_disc = std::mem::discriminant(&self.screen);
                let cur_overlay = self.active_overlay();
                if cur_disc != last_screen_disc
                    || overlay_transition_requires_clear(last_overlay, cur_overlay)
                {
                    tracing::info!(
                        screen = screen_name(&self.screen),
                        overlay = ?cur_overlay,
                        "view_changed"
                    );
                    clear_before_draw = true;
                    self.release_all_image_protocols();
                    last_screen_disc = cur_disc;
                }
                last_overlay = cur_overlay;
                if matches!(self.screen, Screen::Review(_))
                    && self.review_sidebar_open
                    && self.images.viewer_url.is_none()
                    && !self.task_log.open
                {
                    let cache_ready =
                        self.cached_visible_files
                            .borrow()
                            .as_ref()
                            .is_some_and(|c| {
                                c.file_version == self.versions.files()
                                    && c.file_sort_key == self.file_sort_key
                                    && c.file_sort_dir == self.file_sort_dir
                                    && c.file_list_view_mode == self.file_list_view_mode
                            });
                    if should_stage_file_list_preparation(
                        self.diff_files().len(),
                        cache_ready,
                        self.file_sort_key == FileSortKey::Deps,
                    ) {
                        let terminal_size = terminal.size()?;
                        let file_list_visible = crate::ui::review_view::review_pane_visibility(
                            self.content_area(ratatui::layout::Rect::new(
                                0,
                                0,
                                terminal_size.width,
                                terminal_size.height,
                            ))
                            .width,
                            self.review_sidebar_open,
                            self.diff_focus,
                        )
                        .0;
                        if file_list_visible {
                            self.file_list_preparing.set(true);
                            draw_synchronized(
                                &mut terminal,
                                std::mem::take(&mut clear_before_draw),
                                |frame| self.draw(frame),
                            )?;
                            self.file_list_preparing.set(false);
                        }
                    }
                }
                let draw_started = std::time::Instant::now();
                draw_synchronized(
                    &mut terminal,
                    std::mem::take(&mut clear_before_draw),
                    |frame| self.draw(frame),
                )?;
                let draw_finished = std::time::Instant::now();
                let draw_elapsed = draw_finished.duration_since(draw_started);
                agent_pacer.record_draw(draw_finished);
                events.set_agent_redraw_deadline(None);
                if emit_rex_status {
                    self.emit_rex_status_if_changed(&mut std::io::stdout().lock(), in_tmux);
                }
                self.emit_rex_resume_if_changed(&mut std::io::stdout().lock());
                let screen = screen_name(&self.screen);
                crate::telemetry::record_render(draw_elapsed, screen);
                if draw_elapsed >= std::time::Duration::from_millis(50) {
                    tracing::warn!(
                        screen,
                        duration_ms = draw_elapsed.as_secs_f64() * 1_000.0,
                        "slow_render"
                    );
                }
                needs_redraw = matches!(self.screen, Screen::Review(_))
                    && self.reconcile_diff_scroll_after_draw();
                // Process image fetch requests queued during draw, bounded to
                // avoid flooding remote hosts or thread pools on badge-heavy PRs.
                self.spawn_queued_image_fetches(&mut bg_tasks);
                // Process snippet fetch requests queued during draw
                for url in self.drain_snippet_fetch_queue() {
                    let u = url.clone();
                    bg_tasks
                        .snippets
                        .push(crate::telemetry::spawn_blocking_observed(
                            "fetch_snippet",
                            move || {
                                let result = crate::github::client::fetch_blob_content(&u);
                                (url, result)
                            },
                            |(_, result)| if result.is_ok() { "ok" } else { "error" },
                        ));
                }
                for batch in crate::markdown::drain_pr_title_fetch_queue() {
                    let owner = batch.owner;
                    let repo = batch.repo;
                    let numbers = batch.numbers;
                    let fetch_owner = owner.clone();
                    let fetch_repo = repo.clone();
                    bg_tasks
                        .pr_titles
                        .push(crate::telemetry::spawn_blocking_observed(
                            "fetch_pr_titles",
                            move || {
                                let result = github::client::fetch_pr_titles(
                                    &fetch_owner,
                                    &fetch_repo,
                                    &numbers,
                                );
                                (owner, repo, result)
                            },
                            |(_, _, result)| if result.is_ok() { "ok" } else { "error" },
                        ));
                }
                for request in self.drain_ci_log_fetch_queue() {
                    bg_tasks
                        .ci_logs
                        .push(crate::telemetry::spawn_blocking_observed(
                            "fetch_ci_log",
                            move || {
                                let result = github::client::fetch_ci_log(
                                    &request.owner,
                                    &request.repo,
                                    &request.details_url,
                                    &request.check_name,
                                );
                                (request.key, result)
                            },
                            |(_, result)| if result.is_ok() { "ok" } else { "error" },
                        ));
                }
                // Process background annotation requests queued during draw
                self.spawn_queued_bg_annotations(&mut bg_tasks, annotation_jobs_limit);
            }

            if self.launch_editor {
                self.launch_editor = false;
                // Same precedence as `active_overlay`, so the buffer edited is
                // the one whose Alt+E was the key that got here.
                let target = if self.comment_editing {
                    EditorTarget::Comment
                } else if self.merge_state.open {
                    EditorTarget::Merge
                } else if self.submit_state.open {
                    EditorTarget::Submit
                } else {
                    EditorTarget::Comment
                };
                let initial_text = match target {
                    EditorTarget::Submit => textarea_text(&self.submit_state.body),
                    EditorTarget::Merge => textarea_text(&self.merge_state.body),
                    EditorTarget::Comment => textarea_text(&self.comment),
                };
                let (editor_program, editor_base_args) =
                    match resolve_editor_command(&self.config.tools.editor, None) {
                        Ok(command) => command,
                        Err(e) => {
                            self.set_error_flash_message(format!("Editor config error: {e:#}"));
                            needs_redraw = true;
                            continue;
                        }
                    };
                events.pause();
                leave_terminal();
                match editor_scratch_file(&initial_text) {
                    Ok(scratch) => {
                        let args = editor_scratch_args(&editor_base_args, scratch.path());
                        let status = crate::telemetry::command_status(
                            "edit_comment",
                            std::process::Command::new(&editor_program)
                                .args(&args)
                                .env_remove(crate::rex_resume::TOKEN_ENV),
                        );
                        if let Ok(s) = status
                            && s.success()
                            && let Ok(content) = std::fs::read_to_string(scratch.path())
                        {
                            let content = content.trim_end().to_string();
                            match target {
                                EditorTarget::Submit => {
                                    textarea_set(&mut self.submit_state.body, &content)
                                }
                                EditorTarget::Merge => {
                                    textarea_set(&mut self.merge_state.body, &content)
                                }
                                EditorTarget::Comment => {
                                    if !content.is_empty() && content != initial_text.trim_end() {
                                        // Unchanged text means the editor exited
                                        // without saving; posting it would be a
                                        // comment the user never confirmed.
                                        textarea_set(&mut self.comment, &content);
                                        if self.editing_pending_comment.is_some() {
                                            self.submit_comment_input();
                                        } else {
                                            self.pending_action = Some(PendingAction::PostComment);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        // Losing the draft here would be worse than not editing.
                        self.set_error_flash_message(format!(
                            "Could not open the editor scratch file: {e}"
                        ));
                    }
                }
                terminal = enter_terminal()?;
                self.release_all_image_protocols();
                drain_stale_events();
                events = self.new_event_handler();
                if self.comment_editing && self.pending_action.is_none() {
                    // Editor was closed without saving or content was empty
                }
                needs_redraw = true;
                continue;
            }

            if let Some(identity) = self.attach_background_agent.take() {
                if self.reuse_agent_terminal(&identity) {
                    self.finish_agent_switch(None);
                    needs_redraw = true;
                    continue;
                }
                let agent = self.agent_backend();
                let in_window = std::mem::take(&mut self.background_agent_window_requested);
                let opened_window_identity = in_window.then(|| identity.clone());
                let result = if !in_window {
                    let size = terminal.size()?;
                    let area = super::agent_terminal_view::effective_panel_area(
                        ratatui::layout::Rect::new(0, 0, size.width, size.height),
                        false,
                    );
                    let inner = super::agent_terminal_view::inner_area(area);
                    agent
                        .embedded_attach_spec(&identity, &self.config.multiplexer.strip_env)
                        .and_then(|spec| {
                            let agent = super::agent_terminal::AgentTerminal::start_from_spec(
                                spec,
                                identity,
                                inner.width,
                                inner.height,
                                Arc::clone(&self.agent_terminal_notify),
                            )?;
                            self.install_agent_terminal(agent);
                            Ok(())
                        })
                } else if let Some(mux) = resolve_for_window(&self.config.multiplexer) {
                    agent.open_window(&identity, &mux)
                } else {
                    events.pause();
                    leave_terminal();
                    let result = agent.attach(&identity);
                    terminal = enter_terminal()?;
                    self.release_all_image_protocols();
                    drain_stale_events();
                    events = self.new_event_handler();
                    result
                };
                if let Err(error) = result {
                    let message = format!("Could not open agent: {error:#}");
                    self.finish_agent_switch(Some(message.clone()));
                    self.set_error_flash_message(message);
                } else {
                    if let Some(window_identity) = opened_window_identity {
                        self.mark_background_agent_window_state(&window_identity, true);
                    }
                    self.finish_agent_switch(None);
                }
                needs_redraw = true;
                continue;
            }

            if let Some(identity) = self.detach_background_agent.take() {
                let agent = self.agent_backend();
                let mux = resolve_for_window(&self.config.multiplexer);
                match agent.detach_window(&identity, mux.as_ref()) {
                    Ok(true) => {
                        self.mark_background_agent_window_state(&identity, false);
                        self.set_flash_message("Detached Agent to background".into());
                    }
                    Ok(false) => {
                        self.mark_background_agent_window_state(&identity, false);
                        self.set_flash_message("Agent is already in background".into());
                    }
                    Err(error) => {
                        self.set_error_flash_message(format!("Could not detach agent: {error:#}"));
                    }
                }
                needs_redraw = true;
                continue;
            }

            if self.launch_agent {
                self.launch_agent = false;
                let pr = match self.screen {
                    Screen::Review(idx) => self.pull_requests.get(idx),
                    Screen::List => self.pull_requests.get(self.selected_index),
                };
                if let Some(pr) = pr {
                    let branch = pr.head_ref_name.clone();
                    let waku_agent = if self.config.tools.agent.is_empty() {
                        match local::configured_tool_command(&self.local_repo.root, "agent") {
                            Ok(command) => command,
                            Err(e) => {
                                self.set_error_flash_message(format!("Agent config error: {e:#}"));
                                needs_redraw = true;
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    let ai_command = resolve_agent_command(&self.config.tools.agent, waku_agent);

                    match local::ensure_worktree(&self.local_repo, &branch, &|_| {}) {
                        Ok(wt) => {
                            self.editor_file_path = None;
                            if let Some(mux) = resolve_for_split(&self.config.multiplexer) {
                                let command: Vec<OsString> = std::iter::once(&ai_command.0)
                                    .chain(ai_command.1.iter())
                                    .map(OsString::from)
                                    .collect();
                                if let Err(error) = mux.split_pane(&PaneRequest {
                                    cwd: Some(&wt),
                                    title: Some(&branch),
                                    command: &command,
                                }) {
                                    self.set_error_flash_message(format!(
                                        "Multiplexer error: {error:#}"
                                    ));
                                }
                            } else {
                                events.pause();
                                leave_terminal();
                                let mut command = std::process::Command::new(&ai_command.0);
                                command
                                    .args(&ai_command.1)
                                    .current_dir(&wt)
                                    .env_remove(crate::rex_resume::TOKEN_ENV);
                                let _ =
                                    crate::telemetry::command_status("launch_agent", &mut command);
                                terminal = enter_terminal()?;
                                self.release_all_image_protocols();
                                drain_stale_events();
                                events = self.new_event_handler();
                            }
                        }
                        Err(e) => {
                            self.set_error_flash_message(format!("Worktree error: {e:#}"));
                        }
                    }
                    needs_redraw = true;
                    continue;
                }
            }

            if self.launch_editor_in_worktree {
                self.launch_editor_in_worktree = false;
                let pr = match self.screen {
                    Screen::Review(idx) => self.pull_requests.get(idx),
                    Screen::List => self.pull_requests.get(self.selected_index),
                };
                if let Some(pr) = pr {
                    let branch = pr.head_ref_name.clone();
                    let waku_editor = if self.config.tools.editor.is_empty() {
                        match local::configured_tool_command(&self.local_repo.root, "editor") {
                            Ok(command) => command,
                            Err(e) => {
                                self.set_error_flash_message(format!("Editor config error: {e:#}"));
                                needs_redraw = true;
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    let editor_command =
                        match resolve_editor_command(&self.config.tools.editor, waku_editor) {
                            Ok(command) => command,
                            Err(e) => {
                                self.set_error_flash_message(format!("Editor config error: {e:#}"));
                                needs_redraw = true;
                                continue;
                            }
                        };
                    match local::ensure_worktree(&self.local_repo, &branch, &|_| {}) {
                        Ok(wt) => {
                            if let Some(mux) = resolve_for_split(&self.config.multiplexer) {
                                let command: Vec<OsString> = std::iter::once(&editor_command.0)
                                    .chain(editor_command.1.iter())
                                    .map(OsString::from)
                                    .collect();
                                if let Err(error) = mux.split_pane(&PaneRequest {
                                    cwd: Some(&wt),
                                    title: Some(&branch),
                                    command: &command,
                                }) {
                                    self.set_error_flash_message(format!(
                                        "Multiplexer error: {error:#}"
                                    ));
                                }
                            } else {
                                events.pause();
                                leave_terminal();
                                let _ = crate::telemetry::command_status(
                                    "launch_editor",
                                    std::process::Command::new(&editor_command.0)
                                        .args(&editor_command.1)
                                        .current_dir(&wt)
                                        .env_remove(crate::rex_resume::TOKEN_ENV),
                                );
                                terminal = enter_terminal()?;
                                self.release_all_image_protocols();
                                drain_stale_events();
                                events = self.new_event_handler();
                            }
                        }
                        Err(e) => {
                            self.set_error_flash_message(format!("Worktree error: {e:#}"));
                        }
                    }
                    needs_redraw = true;
                    continue;
                }
            }

            if self.launch_shell_in_worktree {
                self.launch_shell_in_worktree = false;
                let pr = match self.screen {
                    Screen::Review(idx) => self.pull_requests.get(idx),
                    Screen::List => self.pull_requests.get(self.selected_index),
                };
                if let Some(pr) = pr {
                    let branch = pr.head_ref_name.clone();
                    match local::ensure_worktree(&self.local_repo, &branch, &|_| {}) {
                        Ok(wt) => {
                            if let Some(mux) = resolve_for_split(&self.config.multiplexer) {
                                if let Err(error) = mux.split_pane(&PaneRequest {
                                    cwd: Some(&wt),
                                    title: Some(&branch),
                                    command: &[],
                                }) {
                                    self.set_error_flash_message(format!(
                                        "Multiplexer error: {error:#}"
                                    ));
                                }
                            } else {
                                let shell = std::env::var("SHELL")
                                    .unwrap_or_else(|_| "/bin/sh".to_string());
                                events.pause();
                                leave_terminal();
                                let _ = crate::telemetry::command_status(
                                    "launch_shell",
                                    std::process::Command::new(&shell)
                                        .current_dir(&wt)
                                        .env_remove(crate::rex_resume::TOKEN_ENV),
                                );
                                terminal = enter_terminal()?;
                                self.release_all_image_protocols();
                                drain_stale_events();
                                events = self.new_event_handler();
                            }
                        }
                        Err(e) => {
                            self.set_error_flash_message(format!("Worktree error: {e:#}"));
                        }
                    }
                    needs_redraw = true;
                    continue;
                }
            }

            if let Some((file_path, line)) = self.editor_file_path.take() {
                let (editor_program, editor_base_args) =
                    match resolve_editor_command(&self.config.tools.editor, None) {
                        Ok(command) => command,
                        Err(e) => {
                            self.set_error_flash_message(format!("Editor config error: {e:#}"));
                            needs_redraw = true;
                            continue;
                        }
                    };
                let editor_args =
                    editor_file_open_args(&editor_program, &editor_base_args, &file_path, line);
                let pane_title = match self.screen {
                    Screen::Review(idx) => self
                        .pull_requests
                        .get(idx)
                        .map(|pr| pr.head_ref_name.clone())
                        .unwrap_or_default(),
                    Screen::List => self
                        .pull_requests
                        .get(self.selected_index)
                        .map(|pr| pr.head_ref_name.clone())
                        .unwrap_or_default(),
                };
                if let Some(mux) = resolve_for_split(&self.config.multiplexer) {
                    let cwd = std::env::current_dir().ok();
                    let mut command = Vec::with_capacity(1 + editor_args.len());
                    command.push(OsString::from(&editor_program));
                    command.extend(editor_args);
                    if let Err(error) = mux.split_pane(&PaneRequest {
                        cwd: cwd.as_deref(),
                        title: Some(&pane_title),
                        command: &command,
                    }) {
                        self.set_error_flash_message(format!("Multiplexer error: {error:#}"));
                    }
                } else {
                    events.pause();
                    leave_terminal();
                    let _ = crate::telemetry::command_status(
                        "open_file_in_editor",
                        std::process::Command::new(&editor_program)
                            .args(&editor_args)
                            .env_remove(crate::rex_resume::TOKEN_ENV),
                    );
                    terminal = enter_terminal()?;
                    self.release_all_image_protocols();
                    drain_stale_events();
                    events = self.new_event_handler();
                }
                needs_redraw = true;
                continue;
            }

            if self.prepare_pending_action(&mut bg_tasks) {
                needs_redraw = true;
                continue;
            }

            self.schedule_list_prefetch(&mut bg_tasks);
            self.schedule_repo_labels_fetch(&mut bg_tasks);
            events.set_tick_rate(self.event_tick_rate(&bg_tasks));
            events.set_which_key_deadline(
                self.which_key_deadline()
                    .map(tokio::time::Instant::from_std),
            );

            let event = if let Some((ref mut handle, ref cache_key)) = bg_tasks.diff {
                let cache_key = cache_key.clone();
                tokio::select! {
                    result = handle => {
                        let result = match result {
                            Ok(result) => result,
                            Err(error) => {
                                crate::telemetry::record_join_error("diff_task", &error);
                                Err(anyhow::anyhow!("{error}"))
                            }
                        };
                        let has_fetched_files = result
                            .as_ref()
                            .is_ok_and(|(data, _, _)| !data.files.is_empty());
                        match result {
                            Ok((data, moved, moved_deferred)) => {
                                tracing::info!(
                                    operation = "diff_task",
                                    file_count = data.files.len(),
                                    additions = data.additions,
                                    deletions = data.deletions,
                                    comment_thread_count = data.comments.len(),
                                    moved_deferred,
                                    "diff_loaded"
                                );
                                if self.is_current_pr(&cache_key) {
                                if let Screen::Review(idx) = self.screen
                                    && let Some(pr) = self.pull_requests.get_mut(idx) {
                                        apply_refresh_metadata_to_pr(pr, &data);
                                    }
                                let has_new_files = should_apply_fetched_files(
                                    !data.files.is_empty(),
                                    self.worktree_path.is_some(),
                                    self.local_checkout_for_current_pr_loading(),
                                );
                                if has_new_files {
                                    self.diff_files = data.files;
                                    if moved_deferred {
                                        self.moved_code = MovedCodeMap::empty();
                                        let files_for_moved = self.diff_files.clone();
                                        let moved_cache_key = cache_key.clone();
                                        bg_tasks.moved = Some((
                                            crate::telemetry::spawn_blocking("detect_moved_code", move || detect_moved_code(&files_for_moved, 3)),
                                            moved_cache_key,
                                        ));
                                    } else {
                                        self.moved_code = moved;
                                    }
                                    self.restore_diff_position_after_fetch(&cache_key);
                                }
                                self.diff_comments = Arc::new(data.comments);
                                self.rebuild_comment_index();
                                self.versions.bump_comments();
                                self.pr_comments = Arc::new(data.pr_comments);
                                self.comments_loaded = true;
                                self.sync_unresolved_count_from_review_threads();
                                if !data.head_sha.is_empty() {
                                    self.review.head_sha = Some(data.head_sha.clone());
                                    // Spawn CI annotation fetch in the background
                                    let owner = match self.screen {
                                        Screen::Review(idx) => {
                                            self.pull_requests.get(idx).map(|pr| {
                                                (pr.owner.clone(), pr.repo.clone())
                                            })
                                        }
                                        _ => None,
                                    };
                                    if self.open_review_has_no_failed_checks() {
                                        bg_tasks.ci_annotations = None;
                                        self.apply_ci_annotations(Some(Vec::new()));
                                    } else if let Some((owner, repo)) = owner {
                                        let sha = data.head_sha.clone();
                                        let key = (owner.clone(), repo.clone(), sha.clone());
                                        let replace = match &bg_tasks.ci_annotations {
                                            None => true,
                                            Some((_, pending)) => pending != &key,
                                        };
                                        if replace {
                                            bg_tasks.ci_annotations = Some((
                                                crate::telemetry::spawn_blocking("fetch_check_annotations", move || {
                                                    github::client::fetch_check_annotations(
                                                        &owner, &repo, &sha,
                                                    )
                                                }),
                                                key,
                                            ));
                                        }
                                    }
                                }
                                if !data.base_sha.is_empty() {
                                    self.base_sha = Some(data.base_sha);
                                }
                                if !data.commits.is_empty() {
                                    self.pr_commits = data.commits;
                                }
                                self.last_review_sha = data.last_review_sha;
                                if let Some(etag) = data.comment_etag.clone() {
                                    self.comment_etag = Some(etag);
                                    self.last_etag_check = self.tick_count;
                                }
                                if let Some((node_id, viewed_map)) = data.viewed {
                                    self.pr_node_id = Some(node_id);
                                    rui_core::review::apply_viewed_files(&mut self.diff_files, &viewed_map, has_new_files);
                                }
                                if has_new_files {
                                    self.generated_patterns = data.generated_patterns;
                                    self.documentation_patterns = data.documentation_patterns;
                                    super::state_helpers::apply_file_flags(
                                        &mut self.diff_files,
                                        &self.generated_patterns,
                                        &self.documentation_patterns,
                                        &self.config.files.auto_generated,
                                        &self.config.files.tests,
                                    );
                                }
                                // Update full cache
                                self.diff_cache.insert(cache_key.clone(), DiffCacheEntry {
                                    files: self.diff_files.clone(),
                                    moved_code: self.moved_code.clone(),
                                    comments: self.diff_comments.clone(),
                                    pr_comments: self.pr_comments.clone(),
                                    comments_loaded: true,
                                    head_sha: self.review.head_sha.clone().unwrap_or_default(),
                                    pr_node_id: self.pr_node_id.clone(),
                                    ci_annotation_map: self.ci_annotation_map.clone(),
                                });
                                self.versions.bump_files();
                                self.build_timeline();
                                self.clamp_selection();
                                } else {
                                    // Diff loaded for a different PR — cache only, don't update UI
                                    let cache_contents = inactive_diff_files(
                                        data.files,
                                        moved,
                                        &data.head_sha,
                                        self.diff_cache.peek(&cache_key),
                                    );
                                    if let Some((mut files, moved)) = cache_contents {
                                        super::state_helpers::apply_file_flags(
                                            &mut files,
                                            &data.generated_patterns,
                                            &data.documentation_patterns,
                                            &self.config.files.auto_generated,
                                            &self.config.files.tests,
                                        );
                                        self.diff_cache.insert(cache_key.clone(), DiffCacheEntry {
                                            files,
                                            moved_code: moved,
                                            comments: Arc::new(data.comments),
                                            pr_comments: Arc::new(data.pr_comments),
                                            comments_loaded: true,
                                            head_sha: data.head_sha,
                                            pr_node_id: None,
                                            ci_annotation_map: HashMap::new(),
                                        });
                                    }
                                }
                            }
                            Err(e) => {
                                self.versions.bump_files();
                                self.set_error_message(format!("{e:#}"));
                            }
                        }
                        self.diff_loading = should_keep_diff_loading_after_fetch(
                            self.is_current_pr(&cache_key),
                            self.local_checkout_for_current_pr_loading(),
                            self.diff_loading,
                        );
                        self.bg_refreshing = false;
                        self.prime_review_annotations_for_active_panel();
                        let completed_github_operation = self
                            .active_operation
                            .is_some_and(ActiveOperation::completes_with_diff);
                        if completed_github_operation {
                            self.consume_comment_post_flash_message();
                            self.schedule_or_defer_pr_list_refresh();
                        } else if self.pending_action.is_none()
                            && let Screen::Review(idx) = self.screen
                            && let Some(pr) = self.pull_requests.get(idx)
                                && should_schedule_local_checkout(
                                    self.has_local_worktree(&pr.head_ref_name),
                                    self.worktree_path.is_some(),
                                    self.local_checkout_loading(),
                                    has_fetched_files,
                                    should_skip_automatic_local_diff(&self.config, pr),
                                )
                        {
                            self.pending_action = Some(PendingAction::LocalCheckout);
                        }
                        self.comment_post_flash_pending = false;
                        if completed_github_operation {
                            self.active_operation = None;
                        }
                        bg_tasks.diff = None;
                        needs_redraw = true;
                        continue;
                    }
                    (key, result) = next_ready_bg_annotation(&mut bg_tasks.annotations), if !bg_tasks.annotations.is_empty() => {
                        self.apply_completed_annotation(key, result);
                        needs_redraw = true;
                        continue;
                    }
                    event = events.next() => Some(event?),
                }
            } else if !bg_tasks.annotations.is_empty() {
                tokio::select! {
                    (key, result) = next_ready_bg_annotation(&mut bg_tasks.annotations) => {
                        self.apply_completed_annotation(key, result);
                        needs_redraw = true;
                        continue;
                    }
                    event = events.next() => Some(event?),
                }
            } else {
                Some(events.next().await?)
            };

            if let Some(event) = event {
                match event {
                    Event::Key(key_event) => {
                        let mut batch = KeyBatch::new();
                        let mut input_changed = self.handle_key_for_loop(key_event);
                        batch.record_key();
                        while batch.can_take_next() && self.pending_action.is_none() {
                            let Some(key) = events.try_next_key() else {
                                break;
                            };
                            input_changed |= self.handle_key_for_loop(key);
                            batch.record_key();
                        }
                        needs_redraw |= input_changed;
                    }
                    Event::Paste(text) => {
                        needs_redraw |= self.handle_paste_for_loop(&text);
                    }
                    Event::Mouse(mouse_event) => {
                        let mut batch = KeyBatch::new();
                        let mut input_changed = self.handle_mouse_for_loop(mouse_event);
                        batch.record_key();
                        while batch.can_take_next() {
                            let Some(mouse) = events.try_next_mouse() else {
                                break;
                            };
                            input_changed |= self.handle_mouse_for_loop(mouse);
                            batch.record_key();
                        }
                        needs_redraw |= input_changed;
                    }
                    Event::Resize => {
                        self.clear_cached_terminal_size();
                        self.refresh_image_picker_font_size();
                        clear_before_draw = true;
                        self.release_all_image_protocols();
                        needs_redraw = true;
                    }
                    Event::LocalFileChanged => {
                        let changed = self
                            .local_file_watcher
                            .as_mut()
                            .is_some_and(|watcher| watcher.take_pending());
                        if changed {
                            let reload_already_pending =
                                matches!(self.pending_action, Some(PendingAction::LocalReload));
                            if !reload_already_pending {
                                if self.local_reload_is_blocked(&bg_tasks)
                                    || self.pending_action.is_some()
                                {
                                    self.local_reload_requested = true;
                                } else {
                                    self.pending_action = Some(PendingAction::LocalReload);
                                }
                            }
                            needs_redraw = true;
                        }
                    }
                    Event::AgentTerminalOutput => {
                        if self.poll_agent_terminal() {
                            let now = std::time::Instant::now();
                            let hold_deadline = self.agent_terminal_render_hold_deadline(now);
                            let (draw_now, deadline) = agent_pacer.on_output(now, hold_deadline);
                            needs_redraw |= draw_now;
                            events.set_agent_redraw_deadline(
                                deadline.map(tokio::time::Instant::from_std),
                            );
                        }
                    }
                    Event::AgentTerminalRedraw => {
                        let polled = self.poll_agent_terminal();
                        let now = std::time::Instant::now();
                        let hold_deadline = self.agent_terminal_render_hold_deadline(now);
                        let (draw_now, deadline) = if polled {
                            agent_pacer.on_output(now, hold_deadline)
                        } else {
                            agent_pacer.on_deadline(now, hold_deadline)
                        };
                        needs_redraw |= draw_now;
                        events.set_agent_redraw_deadline(
                            deadline.map(tokio::time::Instant::from_std),
                        );
                    }
                    Event::WhichKeyReady => {
                        if self.reveal_pending_prefix_if_due(std::time::Instant::now()) {
                            needs_redraw = true;
                        }
                    }
                    Event::Shutdown => {
                        self.terminated_by_signal
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        self.running = false;
                    }
                    Event::Tick(elapsed_ticks) => {
                        if self.poll_agent_terminal() {
                            let now = std::time::Instant::now();
                            let hold_deadline = self.agent_terminal_render_hold_deadline(now);
                            let (draw_now, deadline) = agent_pacer.on_output(now, hold_deadline);
                            needs_redraw |= draw_now;
                            events.set_agent_redraw_deadline(
                                deadline.map(tokio::time::Instant::from_std),
                            );
                        }
                        needs_redraw |= self.poll_agent_list().await;
                        needs_redraw |= self.drain_remote_commands(&mut bg_tasks);
                        let alert = self.take_terminal_alerts(in_tmux);
                        if !alert.is_empty() {
                            let backend = terminal.backend_mut();
                            let _ = backend.write_all(&alert).and_then(|()| backend.flush());
                        }
                        if self
                            .handle_tick_event_elapsed(&mut bg_tasks, elapsed_ticks)
                            .await
                        {
                            needs_redraw = true;
                        }
                        if self.refresh_background_agent_status(&mut bg_tasks).await {
                            needs_redraw = true;
                        }
                    }
                }
            }
        }

        if !self
            .terminated_by_signal
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            self.clear_rex_resume(&mut std::io::stdout().lock());
        }

        Ok(())
    }
}

struct LogoPreviewState {
    tick: usize,
    paused: bool,
    theme: crate::ui::theme::ThemeMode,
    repository: String,
}

impl LogoPreviewState {
    fn new(theme: crate::ui::theme::ThemeMode, repository: String) -> Self {
        Self {
            tick: 0,
            paused: false,
            theme,
            repository,
        }
    }

    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return false;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
            return true;
        }
        match key.code {
            KeyCode::Char('q' | 'Q') | KeyCode::Esc => true,
            KeyCode::Char('t') => {
                self.theme = match self.theme {
                    crate::ui::theme::ThemeMode::Dark => crate::ui::theme::ThemeMode::Light,
                    crate::ui::theme::ThemeMode::Light => crate::ui::theme::ThemeMode::Dark,
                };
                false
            }
            KeyCode::Char(' ') => {
                self.paused = !self.paused;
                false
            }
            KeyCode::Char('l' | 'n') | KeyCode::Right => {
                self.paused = true;
                self.tick = self.tick.wrapping_add(1);
                false
            }
            KeyCode::Char('h' | 'p') | KeyCode::Left => {
                self.paused = true;
                self.tick = self.tick.wrapping_sub(1);
                false
            }
            _ => false,
        }
    }

    fn on_tick(&mut self) {
        if !self.paused {
            self.tick = self.tick.wrapping_add(1);
        }
    }

    fn draw(&self, frame: &mut ratatui::Frame) {
        use ratatui::{
            layout::{Alignment, Constraint, Layout},
            style::Style,
            text::{Line, Span},
            widgets::{Clear, Paragraph},
        };

        let root = frame.area();
        frame.render_widget(Clear, root);
        let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(root);
        let spinner = super::getters_support::spinner_frame(self.tick);
        crate::ui::list::draw_startup_splash_content(
            frame,
            chunks[0],
            self.tick,
            &self.repository,
            spinner,
        );

        let footer = chunks[1];
        if footer.width == 0 || footer.height == 0 {
            return;
        }
        let pause_label = if self.paused { "play" } else { "pause" };
        let left = crate::ui::help_line(vec![
            crate::ui::hk("t", "theme"),
            crate::ui::hk("Space", pause_label),
            crate::ui::hk("h/l", "step"),
            crate::ui::hk("q", "quit"),
        ]);
        let theme_label = match self.theme {
            crate::ui::theme::ThemeMode::Dark => "dark",
            crate::ui::theme::ThemeMode::Light => "light",
        };
        let mut right_spans = Vec::new();
        if self.paused {
            right_spans.push(Span::styled(
                "paused",
                Style::default().fg(crate::ui::theme::yellow()),
            ));
            right_spans.push(Span::styled(
                crate::ui::theme::VERTICAL_SEPARATOR,
                crate::ui::theme::separator(),
            ));
        }
        right_spans.push(Span::styled(theme_label, crate::ui::theme::muted()));
        right_spans.push(Span::styled(
            crate::ui::theme::VERTICAL_SEPARATOR,
            crate::ui::theme::separator(),
        ));
        right_spans.push(Span::styled(
            format!("tick {} ", self.tick),
            crate::ui::theme::muted(),
        ));
        let right = Line::from(right_spans);
        let right_width = (right.width() as u16).min(footer.width);
        let cols = Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_width)])
            .split(footer);
        frame.render_widget(Paragraph::new(left), cols[0]);
        if right_width > 0 {
            frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), cols[1]);
        }
    }
}

pub fn run_logo_preview() -> Result<()> {
    let config = Config::load();
    let initial_theme = crate::ui::theme::resolve_non_interactive_mode(config.ui.theme);
    crate::ui::theme::set_mode(initial_theme);

    let repository = local::detect_local_repo()
        .ok()
        .flatten()
        .map(|repo| format!("{}/{}", repo.owner, repo.repo))
        .unwrap_or_else(|| "Sixeight/rui".to_string());

    install_terminal_panic_hook();
    let _cleanup = CleanupGuard::new(leave_terminal);
    let mut terminal = enter_terminal()?;

    let active_theme = if crate::ui::theme::should_probe_terminal(config.ui.theme)
        && let Some(detected) = crate::ui::theme::probe_terminal_theme_mode()
    {
        crate::ui::theme::set_mode(detected);
        detected
    } else {
        initial_theme
    };

    let mut state = LogoPreviewState::new(active_theme, repository);
    let mut last_tick = std::time::Instant::now();
    let mut needs_redraw = true;

    loop {
        if needs_redraw {
            crate::ui::theme::set_mode(state.theme);
            draw_synchronized(&mut terminal, false, |frame| state.draw(frame))?;
            needs_redraw = false;
        }

        let wait = FAST_TICK_RATE.saturating_sub(last_tick.elapsed());
        if crossterm::event::poll(wait)? {
            match crossterm::event::read()? {
                crossterm::event::Event::Key(key) => {
                    if state.handle_key(key) {
                        break;
                    }
                    needs_redraw = true;
                }
                crossterm::event::Event::Resize(_, _) => {
                    needs_redraw = true;
                }
                _ => {}
            }
        }

        if last_tick.elapsed() >= FAST_TICK_RATE {
            last_tick = std::time::Instant::now();
            if !state.paused {
                state.on_tick();
                needs_redraw = true;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_batch_yields_before_draining_an_unbounded_input_queue() {
        let mut batch = KeyBatch::new();
        assert!(batch.can_take_next());
        for _ in 0..MAX_KEYS_PER_REDRAW {
            batch.record_key();
        }
        assert!(!batch.can_take_next());
    }

    #[test]
    fn agent_frame_pacer_draws_immediately_when_idle_and_coalesces_bursts() {
        let mut pacer = AgentFramePacer::default();
        let t0 = std::time::Instant::now();

        // First output after idle draws immediately with zero delay.
        assert_eq!(pacer.on_output(t0, None), (true, None));
        pacer.record_draw(t0);

        // Burst output arriving 2ms later defers until t0 + AGENT_FRAME_INTERVAL.
        let t1 = t0 + std::time::Duration::from_millis(2);
        let expected_deadline = t0 + AGENT_FRAME_INTERVAL;
        assert_eq!(pacer.on_output(t1, None), (false, Some(expected_deadline)));

        // Synchronized output hold defers until the hold deadline.
        let hold_deadline = t1 + std::time::Duration::from_millis(40);
        assert_eq!(
            pacer.on_output(t1, Some(hold_deadline)),
            (false, Some(hold_deadline))
        );

        // Once the deadline arrives with no active hold, the pending frame draws.
        assert_eq!(pacer.on_deadline(expected_deadline, None), (true, None));
        assert_eq!(pacer.on_deadline(expected_deadline, None), (false, None));
    }

    #[test]
    fn cached_diff_requests_a_frame_before_waiting_for_metadata_or_input() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (started, ready) = std::sync::mpsc::channel();
        let blocker = runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = wait.recv();
        });
        ready.recv().unwrap();
        let entered = runtime.enter();
        let mut app = idle_test_app();
        let mut pr = PullRequest::for_test("Sixeight", "rui", 1);
        pr.head_oid = "head".into();
        app.pull_requests.push(pr);
        app.screen = Screen::Review(0);
        app.diff_loading = true;
        app.diff_cache.insert(
            ("Sixeight".into(), "rui".into(), 1),
            DiffCacheEntry {
                files: vec![DiffFile::from_status("src/lib.rs", "modified")],
                moved_code: MovedCodeMap::empty(),
                comments: Arc::new(HashMap::new()),
                pr_comments: Arc::new(Vec::new()),
                comments_loaded: true,
                head_sha: "head".into(),
                pr_node_id: None,
                ci_annotation_map: HashMap::new(),
            },
        );
        app.pending_action = Some(PendingAction::FetchDiff(0));
        let mut tasks = BgTasks::default();

        let redraw = app.prepare_pending_action(&mut tasks);
        let files = app
            .diff_files
            .iter()
            .map(|file| file.path.clone())
            .collect::<Vec<_>>();
        let metadata_pending = tasks
            .diff
            .as_ref()
            .is_some_and(|(handle, _)| !handle.is_finished());
        if let Some((handle, _)) = tasks.diff.take() {
            handle.abort();
        }
        if let Some((handle, _)) = tasks.checks.take() {
            handle.abort();
        }
        drop(entered);
        drop(release);
        runtime.block_on(blocker).unwrap();

        assert_eq!(files, vec!["src/lib.rs"]);
        assert!(metadata_pending);
        assert!(
            redraw,
            "cached content must render without waiting for the next tick"
        );
        assert!(!app.prepare_pending_action(&mut tasks));
    }

    fn idle_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/rui-test"),
            owner: "Sixeight".to_string(),
            repo: "rui".to_string(),
        });
        app.loading = false;
        app
    }

    #[test]
    fn event_tick_rate_slows_down_while_idle() {
        let app = idle_test_app();
        assert_eq!(app.event_tick_rate(&BgTasks::default()), IDLE_TICK_RATE);
    }

    #[test]
    fn event_tick_rate_stays_fast_for_visible_activity() {
        let mut app = idle_test_app();
        app.flash_message = Some(("done".to_string(), 1));
        assert_eq!(app.event_tick_rate(&BgTasks::default()), FAST_TICK_RATE);
    }

    #[tokio::test]
    async fn working_agents_keep_ticks_fast_and_request_animation_redraws() {
        let mut app = idle_test_app();
        app.local_mode = true;
        app.agent_list.open = true;
        app.agent_list
            .sessions
            .push(super::super::background_agent::AgentSession {
                identity: "agent".into(),
                cwd: "/tmp/auth".into(),
                state: "working".into(),
                started_at: 0,
                in_window: false,
            });
        let mut tasks = BgTasks::default();
        assert_eq!(app.event_tick_rate(&tasks), FAST_TICK_RATE);
        assert!(app.handle_tick_event_elapsed(&mut tasks, 2).await);
        for state in ["blocked", "done"] {
            app.agent_list.sessions[0].state = state.into();
            assert_eq!(app.event_tick_rate(&BgTasks::default()), IDLE_TICK_RATE);
        }
        app.agent_list.open = false;
        app.local_mode = false;
        app.pull_requests
            .push(crate::types::PullRequest::for_test("Sixeight", "rui", 1));
        app.versions.bump_prs();
        let identity = "rui-agent-Sixeight/rui-1".to_string();
        app.available_background_agents.insert(identity.clone());
        app.background_agent_states
            .insert(identity.clone(), "working".into());
        for screen in [Screen::List, Screen::Review(0)] {
            app.screen = screen;
            assert_eq!(app.event_tick_rate(&BgTasks::default()), FAST_TICK_RATE);
        }
        app.background_agent_states.insert(identity, "done".into());
        assert_eq!(app.event_tick_rate(&BgTasks::default()), IDLE_TICK_RATE);
    }

    #[test]
    fn closing_or_switching_overlay_requires_terminal_clear() {
        assert!(overlay_transition_requires_clear(
            Some(OverlayState::CiPopup),
            None
        ));
        assert!(overlay_transition_requires_clear(
            Some(OverlayState::CiPopup),
            Some(OverlayState::Help)
        ));
        assert!(!overlay_transition_requires_clear(
            None,
            Some(OverlayState::CiPopup)
        ));
        assert!(!overlay_transition_requires_clear(
            Some(OverlayState::CiPopup),
            Some(OverlayState::CiPopup)
        ));
    }

    #[test]
    fn editor_scratch_file_is_private_markdown_holding_the_draft() {
        use std::os::unix::fs::PermissionsExt;

        let file = editor_scratch_file("draft body").unwrap();
        let other = editor_scratch_file("").unwrap();

        assert_eq!(
            file.path().extension().and_then(|ext| ext.to_str()),
            Some("md")
        );
        let mode = std::fs::metadata(file.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), "draft body");
        assert_ne!(file.path(), other.path());

        let path = file.path().to_path_buf();
        drop(file);
        assert!(!path.exists(), "scratch file outlived its handle");
    }

    #[test]
    fn cleanup_guard_runs_when_scope_exits_early() {
        let mut cleaned = false;
        {
            let _guard = CleanupGuard::new(|| cleaned = true);
        }
        assert!(cleaned);
    }

    #[test]
    fn synchronized_draw_wraps_the_complete_frame() {
        use std::sync::{Arc, Mutex};

        use ratatui::{TerminalOptions, Viewport, layout::Rect, widgets::Paragraph};

        #[derive(Clone, Default)]
        struct RecordingWriter(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for RecordingWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let writer = RecordingWriter::default();
        let output = Arc::clone(&writer.0);
        let mut terminal = BufferedTerminal::with_options(
            writer,
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 8, 1)),
            },
        )
        .unwrap();

        for clear in [false, true] {
            output.lock().unwrap().clear();
            draw_synchronized(&mut terminal, clear, |frame| {
                frame.render_widget(Paragraph::new("frame"), frame.area());
            })
            .unwrap();

            let output = output.lock().unwrap().clone();
            assert!(output.starts_with(b"\x1b[?2026h"), "clear={clear}");
            assert!(output.ends_with(b"\x1b[?2026l"), "clear={clear}");
            let clears_screen = output.windows(4).any(|seq| seq == b"\x1b[2J");
            assert_eq!(clears_screen, clear);
            if clear {
                assert!(
                    output.windows(5).any(|seq| seq == b"frame"),
                    "clear=true must reset buffers and redraw unchanged cells"
                );
            }
        }
    }

    #[test]
    fn synchronized_draw_flushes_complete_frame_atomically() {
        use std::sync::{Arc, Mutex};

        use ratatui::{TerminalOptions, Viewport, layout::Rect, widgets::Paragraph};

        #[derive(Default)]
        struct WriteLog {
            writes: Vec<Vec<u8>>,
            flushes: usize,
        }

        #[derive(Clone, Default)]
        struct CountingWriter(Arc<Mutex<WriteLog>>);

        impl std::io::Write for CountingWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().writes.push(bytes.to_vec());
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                self.0.lock().unwrap().flushes += 1;
                Ok(())
            }
        }

        let writer = CountingWriter::default();
        let log = Arc::clone(&writer.0);
        let mut terminal = BufferedTerminal::with_options(
            writer,
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 8, 1)),
            },
        )
        .unwrap();

        for clear in [false, true] {
            {
                let mut guard = log.lock().unwrap();
                guard.writes.clear();
                guard.flushes = 0;
            }
            draw_synchronized(&mut terminal, clear, |frame| {
                frame.render_widget(Paragraph::new("frame"), frame.area());
            })
            .unwrap();

            let (writes, flushes) = {
                let guard = log.lock().unwrap();
                (guard.writes.clone(), guard.flushes)
            };
            assert_eq!(
                writes.len(),
                1,
                "clear={clear}: frame must be written in a single write call"
            );
            assert_eq!(
                flushes, 1,
                "clear={clear}: frame must be flushed once after EndSynchronizedUpdate"
            );
            assert!(writes[0].starts_with(b"\x1b[?2026h"), "clear={clear}");
            assert!(writes[0].ends_with(b"\x1b[?2026l"), "clear={clear}");
        }
    }

    #[test]
    fn startup_pending_action_defaults_to_refresh_for_remote_mode() {
        assert!(matches!(
            startup_pending_action(false, None),
            Some(PendingAction::RefreshPrList)
        ));
    }

    #[test]
    fn startup_pending_action_preserves_existing_action() {
        let existing = PendingAction::FetchPrByUrl("octo".to_string(), "demo".to_string(), 42);

        assert!(matches!(
            startup_pending_action(false, Some(existing)),
            Some(PendingAction::FetchPrByUrl(owner, repo, 42))
                if owner == "octo" && repo == "demo"
        ));
    }

    #[test]
    fn startup_pending_action_uses_local_reload_in_local_mode() {
        assert!(matches!(
            startup_pending_action(true, None),
            Some(PendingAction::LocalReload)
        ));
    }

    #[test]
    fn fetched_files_do_not_replace_an_active_local_worktree_diff() {
        assert!(!should_apply_fetched_files(true, true, false));
        assert!(should_apply_fetched_files(true, false, false));
    }

    #[test]
    fn inactive_metadata_refresh_preserves_prefetched_files() {
        let cached = DiffCacheEntry {
            files: vec![DiffFile::from_status("src/lib.rs", "modified")],
            moved_code: MovedCodeMap::empty(),
            comments: Arc::new(HashMap::new()),
            pr_comments: Arc::new(Vec::new()),
            comments_loaded: true,
            head_sha: "current-head".to_string(),
            pr_node_id: None,
            ci_annotation_map: HashMap::new(),
        };

        let (files, _) = inactive_diff_files(
            Vec::new(),
            MovedCodeMap::empty(),
            "current-head",
            Some(&cached),
        )
        .unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "src/lib.rs");
    }

    #[test]
    fn inactive_full_fetch_replaces_prefetched_files() {
        let cached = DiffCacheEntry {
            files: vec![DiffFile::from_status("stale.rs", "modified")],
            moved_code: MovedCodeMap::empty(),
            comments: Arc::new(HashMap::new()),
            pr_comments: Arc::new(Vec::new()),
            comments_loaded: true,
            head_sha: "current-head".to_string(),
            pr_node_id: None,
            ci_annotation_map: HashMap::new(),
        };
        let fresh = DiffFile::from_status("fresh.rs", "modified");

        let (files, _) = inactive_diff_files(
            vec![fresh],
            MovedCodeMap::empty(),
            "current-head",
            Some(&cached),
        )
        .unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "fresh.rs");
    }

    #[test]
    fn inactive_empty_fetch_without_cache_stays_empty() {
        let files = inactive_diff_files(Vec::new(), MovedCodeMap::empty(), "current-head", None);

        assert!(files.is_none());
    }

    #[test]
    fn inactive_metadata_refresh_does_not_relabel_stale_files_with_a_new_head() {
        let cached = DiffCacheEntry {
            files: vec![DiffFile::from_status("stale.rs", "modified")],
            moved_code: MovedCodeMap::empty(),
            comments: Arc::new(HashMap::new()),
            pr_comments: Arc::new(Vec::new()),
            comments_loaded: true,
            head_sha: "previous-head".to_string(),
            pr_node_id: None,
            ci_annotation_map: HashMap::new(),
        };

        let files = inactive_diff_files(
            Vec::new(),
            MovedCodeMap::empty(),
            "current-head",
            Some(&cached),
        );

        assert!(files.is_none());
    }

    #[test]
    fn fetched_diff_keeps_the_initial_file_list_cursor_position() {
        let mut app = idle_test_app();
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 1)];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "modified")];

        app.restore_diff_position_after_fetch(&("Sixeight".to_string(), "rui".to_string(), 1));

        assert_eq!(app.pr_panel_view, PrPanelView::Conversation);
    }

    #[test]
    fn fetched_files_do_not_replace_a_local_worktree_diff_while_it_is_loading() {
        assert!(!should_apply_fetched_files(true, false, true));
    }

    #[test]
    fn fetch_completion_keeps_loading_until_local_worktree_diff_is_ready() {
        assert!(should_keep_diff_loading_after_fetch(true, true, false));
        assert!(!should_keep_diff_loading_after_fetch(true, false, true));
        assert!(should_keep_diff_loading_after_fetch(false, false, true));
        assert!(!should_keep_diff_loading_after_fetch(false, false, false));
    }

    #[test]
    fn local_checkout_for_current_pr_loading_ignores_background_agent_worktree_prep() {
        let mut app = idle_test_app();
        app.pull_requests = vec![
            PullRequest::for_test("Sixeight", "rui", 1),
            PullRequest::for_test("Sixeight", "rui", 2),
        ];
        app.screen = Screen::Review(0);

        app.local_checkout_operation = Some(ActiveOperation::PreparingLaunchWorktree);
        app.local_checkout_pr = None;
        assert!(app.local_checkout_loading());
        assert!(!app.local_checkout_for_current_pr_loading());

        app.local_checkout_operation = Some(ActiveOperation::PreparingWorktree);
        app.local_checkout_pr = Some(("Sixeight".into(), "rui".into(), 2));
        assert!(!app.local_checkout_for_current_pr_loading());

        app.local_checkout_pr = Some(("Sixeight".into(), "rui".into(), 1));
        assert!(app.local_checkout_for_current_pr_loading());
    }

    #[test]
    fn fetched_diff_prepares_local_worktree_only_after_metadata_is_ready() {
        assert!(!should_schedule_local_checkout(
            true, true, false, true, false
        ));
        assert!(!should_schedule_local_checkout(
            true, false, true, true, false
        ));
        assert!(should_schedule_local_checkout(
            true, false, false, true, false
        ));
        assert!(!should_schedule_local_checkout(
            true, false, false, false, true
        ));
        assert!(!should_schedule_local_checkout(
            true, false, false, false, false
        ));
    }

    #[tokio::test]
    async fn next_ready_bg_annotation_wakes_immediately_on_completion() {
        let mut app = idle_test_app();
        app.set_diff_files_for_test(vec![DiffFile::from_status("src/lib.rs", "modified")]);
        app.request_bg_annotation(0);
        let mut bg_tasks = BgTasks::default();
        app.spawn_queued_bg_annotations(&mut bg_tasks, 4);
        assert_eq!(bg_tasks.annotations.len(), 1);
        assert!(app.is_annotation_computing(0));

        let (key, result) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            next_ready_bg_annotation(&mut bg_tasks.annotations),
        )
        .await
        .expect("annotation should wake immediately without waiting for tick");
        app.apply_completed_annotation(key, result);

        assert!(bg_tasks.annotations.is_empty());
        assert!(!app.is_annotation_computing(0));
        assert!(
            app.get_cached_annotated_diff(0, false, true, true, false, true)
                .is_some()
        );
    }

    #[test]
    fn logo_preview_toggles_theme_pause_and_steps_ticks() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut state = LogoPreviewState::new(
            crate::ui::theme::ThemeMode::Dark,
            "Sixeight/rui".to_string(),
        );
        state.on_tick();
        assert_eq!(state.tick, 1);

        assert!(!state.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)));
        assert_eq!(state.theme, crate::ui::theme::ThemeMode::Light);

        assert!(!state.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)));
        assert!(state.paused);
        state.on_tick();
        assert_eq!(state.tick, 1);

        assert!(!state.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)));
        assert_eq!(state.tick, 2);
        assert!(!state.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)));
        assert_eq!(state.tick, 1);

        assert!(state.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)));
        assert!(state.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }

    #[test]
    fn logo_preview_renders_splash_and_controls_footer() {
        use ratatui::{Terminal, backend::TestBackend};

        let state = LogoPreviewState::new(
            crate::ui::theme::ThemeMode::Dark,
            "Sixeight/rui".to_string(),
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| state.draw(frame)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        let last_row: String = (0..80)
            .map(|x| terminal.backend().buffer().cell((x, 23)).unwrap().symbol())
            .collect();

        assert!(rendered.contains("Sixeight/rui"));
        assert!(rendered.contains("fetching pull requests"));
        assert!(rendered.contains('━'));
        assert!(last_row.contains("t theme"));
        assert!(last_row.contains("Space pause"));
        assert!(last_row.contains("q quit"));
        assert!(last_row.contains("dark"));
    }
}
