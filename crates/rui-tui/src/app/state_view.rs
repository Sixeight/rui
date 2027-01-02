use super::state_helpers::select_editor_root_path;
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ImageFetchRequest {
    pub(super) url: String,
    pub(super) repo_context: Option<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TmuxPassthrough {
    NotInTmux,
    Enabled,
    Disabled,
}

/// Whether the terminal can answer the graphics-capability query.
///
/// `Picker::from_query_stdio()` writes escape queries to stdout and reads the
/// replies on a detached thread that blocks in `read()` until it sees the
/// terminating DSR. Its timeout only frees the *caller* — a reply that never
/// comes leaves that thread alive for the rest of the process, stealing
/// keystrokes from the crossterm event reader. So never query unless a reply
/// is actually possible. This rules out the cases we can name; a terminal that
/// accepts the query and never answers still leaks that thread, and `RUI_IMAGES=0`
/// is the only way out of it.
pub(super) fn should_query_terminal_graphics(
    enabled: bool,
    stdin_is_tty: bool,
    stdout_is_tty: bool,
    tmux: TmuxPassthrough,
) -> bool {
    enabled && stdin_is_tty && stdout_is_tty && tmux != TmuxPassthrough::Disabled
}

/// Escape hatch for terminals that accept the query but never answer it.
fn images_enabled() -> bool {
    !std::env::var("RUI_IMAGES").is_ok_and(|value| value == "0")
}

fn tmux_passthrough_state() -> TmuxPassthrough {
    // Mirror ratatui-image's own detection: with any other TERM it does not
    // wrap the query in passthrough at all, and tmux answers it directly.
    let in_tmux = std::env::var("TERM").is_ok_and(|term| term.starts_with("tmux"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "tmux");
    if !in_tmux {
        return TmuxPassthrough::NotInTmux;
    }

    // ratatui-image turns passthrough on for the pane itself before querying,
    // so do the same and judge the state it will actually run under. A failure
    // here means tmux is too old to know the option — the query would be
    // swallowed and its reader thread would never be released.
    let enabled = std::process::Command::new("tmux")
        .args(["set", "-p", "allow-passthrough", "on"])
        .output()
        .is_ok_and(|output| output.status.success());
    if !enabled {
        return TmuxPassthrough::Disabled;
    }

    // `-A` resolves the pane's inherited value; passthrough is a pane option.
    match std::process::Command::new("tmux")
        .args(["show", "-Apv", "allow-passthrough"])
        .output()
    {
        Ok(output) if output.status.success() => {
            match String::from_utf8_lossy(&output.stdout).trim() {
                "on" | "all" => TmuxPassthrough::Enabled,
                _ => TmuxPassthrough::Disabled,
            }
        }
        _ => TmuxPassthrough::Disabled,
    }
}

/// Decide whether the graphics-capability query may run. Call this *before*
/// entering raw mode: it shells out to tmux, and a wedged tmux server would
/// otherwise hang on a blank alternate screen with Ctrl-C disabled.
pub(super) fn terminal_graphics_query_allowed() -> bool {
    use std::io::IsTerminal;
    // Before anything else: `RUI_IMAGES=0` is the way out of a terminal or a
    // tmux that hangs the query, so it must not itself run `tmux set`, which
    // an unresponsive tmux server would never return from.
    if !images_enabled() {
        return false;
    }
    should_query_terminal_graphics(
        images_enabled(),
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
        tmux_passthrough_state(),
    )
}

impl App {
    /// Query the terminal for graphics support. Runs exactly once, from `run`,
    /// after `enter_terminal` (the query thread restores the termios it finds,
    /// which must already be raw) and before the crossterm event reader takes
    /// over stdin.
    pub(super) fn init_image_picker(&mut self, query_allowed: bool) {
        if self.images.picker.is_some() {
            return;
        }
        let picker = if images_enabled() && crate::rich::is_rex_terminal() {
            if let Some((fw, fh)) = crate::rich::terminal_font_size_for_picker() {
                #[allow(deprecated)]
                let mut p = Picker::from_fontsize((fw, fh).into());
                p.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
                Some(p)
            } else if query_allowed {
                Picker::from_query_stdio().ok().or_else(|| {
                    #[allow(deprecated)]
                    let mut p = Picker::from_fontsize((8, 16).into());
                    p.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
                    Some(p)
                })
            } else {
                #[allow(deprecated)]
                let mut p = Picker::from_fontsize((8, 16).into());
                p.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
                Some(p)
            }
        } else if query_allowed {
            Picker::from_query_stdio().ok()
        } else {
            None
        };
        let has_graphics = picker.as_ref().is_some_and(|p| {
            !matches!(
                p.protocol_type(),
                ratatui_image::picker::ProtocolType::Halfblocks
            )
        });
        crate::rich::set_mermaid_images_enabled(has_graphics);
        self.images.picker = Some(picker);
    }

    /// Refresh Kitty `Picker` cell pixel metrics after terminal resize or font
    /// size changes (e.g. `Cmd+` / `Cmd-` in Rex) so inline images keep exact
    /// aspect ratio.
    pub(super) fn refresh_image_picker_font_size(&mut self) {
        if let Some((fw, fh)) = crate::rich::terminal_font_size_for_picker() {
            self.refresh_image_picker_font_size_with((fw, fh));
        }
    }

    pub(super) fn refresh_image_picker_font_size_with(&mut self, next_font: (u16, u16)) {
        let Some(Some(existing)) = self.images.picker.as_ref() else {
            return;
        };
        if existing.protocol_type() != ratatui_image::picker::ProtocolType::Kitty {
            return;
        }
        let cur = existing.font_size();
        if (cur.width, cur.height) == next_font {
            return;
        }
        #[allow(deprecated)]
        let mut updated = Picker::from_fontsize(next_font.into());
        updated.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        self.images.picker = Some(Some(updated));
    }

    #[cfg(test)]
    pub(crate) fn set_image_picker(&mut self, picker: Picker) {
        self.images.picker = Some(Some(picker));
    }

    /// Fetches already spent on `url`.
    pub(crate) fn image_fetch_attempts(&self, url: &str) -> u8 {
        self.images
            .fetch_attempts
            .borrow()
            .get(url)
            .copied()
            .unwrap_or(0)
    }

    pub fn request_image_fetch(&self, url: &str) {
        let key = url.to_string();
        // Locally rendered Mermaid diagrams resolve synchronously from memory with zero network I/O.
        if let Some(mermaid_img) = crate::rich::mermaid::resolve_mermaid_url(url) {
            let protected = self.images.protected.borrow();
            let mut cache = self.images.cache.borrow_mut();
            if !matches!(cache.peek(&key), Some(ImageState::Loaded(_))) {
                cache.insert_protecting(
                    key,
                    ImageState::Loaded(Box::new(LoadedImage::new(mermaid_img))),
                    &protected,
                );
            }
            return;
        }
        // `None` = not queried yet (still allow queueing; picker init happens in `run`).
        // `Some(None)` = queried and unsupported, so record the failure once and
        // let the renderer show the alt text instead of re-asking every draw.
        if matches!(&self.images.picker, Some(None)) {
            self.images
                .fetch_attempts
                .borrow_mut()
                .insert(key.clone(), MAX_IMAGE_FETCH_ATTEMPTS);
            let protected = self.images.protected.borrow();
            let mut cache = self.images.cache.borrow_mut();
            if !cache.contains_key(&key) {
                cache.insert_protecting(
                    key,
                    ImageState::Failed {
                        retry_after: usize::MAX,
                    },
                    &protected,
                );
            }
            return;
        }

        if self.images.in_flight.borrow().contains(&key) {
            return;
        }

        // A fetch that failed once is retried a few times: a transient network
        // error must not leave the image missing for the rest of the session.
        // The count comes from outside the cache, whose entry can be evicted
        // between the attempts.
        let attempts = self.image_fetch_attempts(&key);
        if attempts >= MAX_IMAGE_FETCH_ATTEMPTS {
            return;
        }

        let protected = self.images.protected.borrow();
        let mut cache = self.images.cache.borrow_mut();
        match cache.peek(&key) {
            // Evicted while it was failing: the attempt count is what stops it.
            None => {}
            Some(ImageState::Failed { retry_after }) if self.tick_count >= *retry_after => {}
            Some(_) => return,
        }
        cache.insert_protecting(key.clone(), ImageState::Loading { attempts }, &protected);
        drop(cache);
        drop(protected);
        self.images.in_flight.borrow_mut().insert(key.clone());
        let repo_context = self.current_pr_key().map(|(owner, repo, _)| (owner, repo));
        self.images
            .fetch_queue
            .borrow_mut()
            .push(ImageFetchRequest {
                url: key,
                repo_context,
            });
    }

    /// Queue a fetch unless the image is offscreen and the cache is already at
    /// budget, preventing offscreen images from thrashing visible ones.
    pub fn request_image_fetch_for_viewport(&self, url: &str, near_viewport: bool) {
        if !near_viewport && self.images.cache.borrow().is_at_budget() {
            return;
        }
        self.request_image_fetch(url);
    }

    pub(super) fn drain_image_fetch_queue(&mut self, max_count: usize) -> Vec<ImageFetchRequest> {
        if max_count == 0 {
            return Vec::new();
        }
        let mut queue = self.images.fetch_queue.borrow_mut();
        if queue.is_empty() {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        queue.retain(|request| seen.insert(request.url.clone()));
        let take = queue.len().min(max_count);
        queue.drain(..take).collect()
    }

    /// Whether this frame has already drawn the image somewhere.
    pub(crate) fn image_already_rendered(&self, url: &str) -> bool {
        self.images.rendered.borrow().contains(url)
    }

    /// Pin an image laid out in the current frame so later inserts in the same
    /// frame cannot evict it before overlay rendering runs.
    pub(crate) fn protect_image_for_frame(&self, url: &str) {
        self.images.protected.borrow_mut().insert(url.to_string());
    }

    /// Record that this frame drew the image, so it keeps its transmitted state
    /// and stays protected from eviction.
    pub(crate) fn mark_image_rendered(&self, url: &str) {
        let key = url.to_string();
        self.images.protected.borrow_mut().insert(key.clone());
        self.images.rendered.borrow_mut().insert(key);
    }

    pub(super) fn begin_image_frame(&self) {
        let mut rendered = self.images.rendered.borrow_mut();
        let mut protected = self.images.protected.borrow_mut();
        protected.clear();
        protected.extend(rendered.drain());
    }

    /// Release the protocol of every image this frame did not draw. The
    /// terminal drops an image once its placeholders are gone, so the next
    /// render has to transmit the pixels again.
    pub(super) fn release_offscreen_image_protocols(&self) {
        let rendered = self.images.rendered.borrow();
        let mut cache = self.images.cache.borrow_mut();
        for (url, state) in cache.iter_mut() {
            if let ImageState::Loaded(loaded) = state
                && !rendered.contains(url)
            {
                loaded.release();
            }
        }
        cache.evict_unprotected(&rendered);
        drop(cache);
        let mut protected = self.images.protected.borrow_mut();
        protected.clear();
        protected.extend(rendered.iter().cloned());
    }

    /// Force every cached image to be transmitted again — after a screen clear
    /// or a resize the terminal has thrown the pixels away.
    pub(crate) fn release_all_image_protocols(&self) {
        let mut cache = self.images.cache.borrow_mut();
        for (_, state) in cache.iter_mut() {
            if let ImageState::Loaded(loaded) = state {
                loaded.release_all();
            }
        }
    }

    pub fn request_snippet_fetch(&self, url: &str) {
        if self.snippet_cache.borrow().contains_key(&url.to_string()) {
            return;
        }
        self.snippet_fetch_queue.borrow_mut().push(url.to_string());
    }

    pub(super) fn drain_snippet_fetch_queue(&mut self) -> Vec<String> {
        let urls = std::mem::take(&mut *self.snippet_fetch_queue.borrow_mut());
        for url in &urls {
            let mut cache = self.snippet_cache.borrow_mut();
            if !cache.contains_key(url) {
                cache.insert(url.clone(), SnippetState::Loading);
            }
        }
        urls
    }

    pub(super) fn request_ci_log_fetch(&self, request: CiLogRequest) {
        let mut cache = self.ci_popup.log_cache.borrow_mut();
        if matches!(
            cache.get(&request.key),
            Some(CiLogState::Loading | CiLogState::Loaded(_))
        ) {
            return;
        }
        if let Some(evicted) = cache.insert(request.key.clone(), CiLogState::Loading) {
            drop(cache);
            self.ci_popup.log_fold.borrow_mut().remove(&evicted);
            self.ci_popup
                .log_document_cache
                .borrow_mut()
                .remove(&evicted);
            self.ci_popup
                .log_autoscroll_pending
                .borrow_mut()
                .remove(&evicted);
            self.invalidate_ci_log_render_cache_for(&evicted);
        } else {
            drop(cache);
        }
        self.ci_popup.detail_max_scroll_index.set(usize::MAX);
        self.invalidate_ci_log_render_cache_for(&request.key);
        self.ci_popup.log_fetch_queue.borrow_mut().push(request);
    }

    pub(super) fn drain_ci_log_fetch_queue(&mut self) -> Vec<CiLogRequest> {
        std::mem::take(&mut *self.ci_popup.log_fetch_queue.borrow_mut())
    }

    pub fn ci_log_state(&self, details_url: &str) -> Option<CiLogState> {
        self.ci_popup
            .log_cache
            .borrow_mut()
            .get(&details_url.to_string())
            .cloned()
    }

    pub(crate) fn cache_ci_log(&self, key: String, state: CiLogState) {
        self.ci_popup.log_fold.borrow_mut().remove(&key);
        self.ci_popup.log_document_cache.borrow_mut().remove(&key);
        self.invalidate_ci_log_render_cache_for(&key);
        let mark_autoscroll = matches!(state, CiLogState::Loaded(_));
        if let Some(evicted) = self
            .ci_popup
            .log_cache
            .borrow_mut()
            .insert(key.clone(), state)
        {
            self.ci_popup.log_fold.borrow_mut().remove(&evicted);
            self.ci_popup
                .log_document_cache
                .borrow_mut()
                .remove(&evicted);
            self.ci_popup
                .log_autoscroll_pending
                .borrow_mut()
                .remove(&evicted);
            self.invalidate_ci_log_render_cache_for(&evicted);
        }
        if mark_autoscroll {
            self.ci_popup
                .log_autoscroll_pending
                .borrow_mut()
                .insert(key);
        } else {
            self.ci_popup
                .log_autoscroll_pending
                .borrow_mut()
                .remove(&key);
        }
        self.ci_popup.detail_max_scroll_index.set(usize::MAX);
    }

    /// Forgets a log whose check has run again, so opening it refetches.
    pub(super) fn evict_ci_log(&self, key: &str) {
        let key = key.to_string();
        if self.ci_popup.log_cache.borrow_mut().remove(&key).is_none() {
            return;
        }
        self.ci_popup.log_fold.borrow_mut().remove(&key);
        self.ci_popup.log_document_cache.borrow_mut().remove(&key);
        self.ci_popup
            .log_autoscroll_pending
            .borrow_mut()
            .remove(&key);
        self.invalidate_ci_log_render_cache_for(&key);
    }

    pub(crate) fn get_or_parse_ci_log_document(
        &self,
        details_url: &str,
        body: &str,
    ) -> Arc<crate::ui::review_view::ci_log::CiLogDocument> {
        if let Some(doc) = self
            .ci_popup
            .log_document_cache
            .borrow_mut()
            .get(&details_url.to_string())
            .cloned()
        {
            return doc;
        }
        let doc = Arc::new(crate::ui::review_view::ci_log::parse_ci_log_document(body));
        let _ = self
            .ci_popup
            .log_document_cache
            .borrow_mut()
            .insert(details_url.to_string(), Arc::clone(&doc));
        doc
    }

    pub(crate) fn get_or_render_ci_log(
        &self,
        details_url: &str,
        body: &str,
        width: usize,
        prefix: &ratatui::text::Span<'static>,
        fold: &crate::ui::review_view::ci_log::CiLogFoldState,
    ) -> std::cell::Ref<'_, crate::ui::review_view::ci_log::CiLogRender> {
        let hit = self
            .ci_popup
            .log_render_cache
            .borrow()
            .as_ref()
            .is_some_and(|cache| {
                cache.details_url == details_url && cache.width == width && &cache.fold == fold
            });
        if !hit {
            let doc = self.get_or_parse_ci_log_document(details_url, body);
            // Cursor highlight is applied later in the popup draw path; skip focus
            // during render so scroll does not bust the cache every keystroke.
            let render = crate::ui::review_view::ci_log::render_ci_log_document_owned(
                &doc, width, prefix, fold, None,
            );
            *self.ci_popup.log_render_cache.borrow_mut() =
                Some(crate::ui::review_view::ci_log::CiLogRenderCache {
                    details_url: details_url.to_string(),
                    width,
                    fold: fold.clone(),
                    render,
                });
        }
        std::cell::Ref::map(self.ci_popup.log_render_cache.borrow(), |cache| {
            &cache
                .as_ref()
                .expect("ci log render cache populated")
                .render
        })
    }

    fn invalidate_ci_log_render_cache_for(&self, details_url: &str) {
        let mut cache = self.ci_popup.log_render_cache.borrow_mut();
        if cache
            .as_ref()
            .is_some_and(|entry| entry.details_url == details_url)
        {
            *cache = None;
        }
    }

    pub(crate) fn clear_ci_log_render_meta(&self) {
        self.ci_popup.log_line_meta.set(Vec::new());
        self.ci_popup
            .log_smart_expanded
            .set(std::collections::HashSet::new());
        self.ci_popup
            .log_all_group_ids
            .set(std::collections::HashSet::new());
    }

    pub(crate) fn ci_log_line_meta(&self) -> Vec<crate::ui::review_view::ci_log::CiLogLineMeta> {
        let meta = self.ci_popup.log_line_meta.take();
        let clone = meta.clone();
        self.ci_popup.log_line_meta.set(meta);
        clone
    }

    pub(crate) fn take_ci_log_autoscroll_pending(&self, details_url: &str) -> bool {
        self.ci_popup
            .log_autoscroll_pending
            .borrow_mut()
            .remove(details_url)
    }

    pub(crate) fn request_ci_detail_scroll(&self, scroll: usize) {
        self.ci_popup.detail_end_offset.set(None);
        self.ci_popup.detail_pending_scroll.set(Some(scroll));
    }

    pub(crate) fn ci_detail_cursor(&self) -> usize {
        self.ci_popup.detail_cursor.get()
    }

    pub(crate) fn set_ci_detail_cursor(&self, cursor: usize) {
        self.ci_popup.detail_cursor.set(cursor);
    }

    pub(crate) fn request_ci_detail_focus_group(&self, group_id: u32) {
        self.ci_popup.detail_pending_focus_group.set(Some(group_id));
    }

    pub(crate) fn take_ci_detail_pending_focus_group(&self) -> Option<u32> {
        self.ci_popup.detail_pending_focus_group.take()
    }

    pub(crate) fn ci_log_fold_state(
        &self,
        details_url: &str,
    ) -> crate::ui::review_view::ci_log::CiLogFoldState {
        self.ci_popup
            .log_fold
            .borrow()
            .get(details_url)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn set_ci_log_fold_state(
        &self,
        details_url: &str,
        state: crate::ui::review_view::ci_log::CiLogFoldState,
    ) {
        self.ci_popup
            .log_fold
            .borrow_mut()
            .insert(details_url.to_string(), state);
        self.invalidate_ci_log_render_cache_for(details_url);
        self.ci_popup.detail_max_scroll_index.set(usize::MAX);
    }

    pub(crate) fn set_ci_log_render_meta(
        &self,
        meta: Vec<crate::ui::review_view::ci_log::CiLogLineMeta>,
        smart_expanded: std::collections::HashSet<u32>,
        all_group_ids: std::collections::HashSet<u32>,
    ) {
        self.ci_popup.log_line_meta.set(meta);
        self.ci_popup.log_smart_expanded.set(smart_expanded);
        self.ci_popup.log_all_group_ids.set(all_group_ids);
    }

    fn is_actionable_pr_comment(comment: &PrComment) -> bool {
        match &comment.comment_type {
            crate::types::PrCommentType::IssueComment => !comment.body.trim().is_empty(),
            crate::types::PrCommentType::ReviewSummary(state) => {
                !comment.body.trim().is_empty()
                    || matches!(
                        state.as_str(),
                        "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
                    )
            }
        }
    }

    fn compare_comment_list_tiebreak(
        a: &CommentListItem<'_>,
        b: &CommentListItem<'_>,
    ) -> std::cmp::Ordering {
        match (a, b) {
            (CommentListItem::Thread(ta), CommentListItem::Thread(tb)) => a
                .creation_id()
                .cmp(&b.creation_id())
                .then_with(|| ta.path.cmp(&tb.path))
                .then_with(|| {
                    ta.line
                        .or(ta.original_line)
                        .cmp(&tb.line.or(tb.original_line))
                })
                .then_with(|| ta.node_id.cmp(&tb.node_id)),
            (CommentListItem::PrComment(ca), CommentListItem::PrComment(cb)) => ca
                .id
                .cmp(&cb.id)
                .then_with(|| ca.review_id.cmp(&cb.review_id))
                .then_with(|| ca.author.cmp(&cb.author))
                .then_with(|| ca.node_id.cmp(&cb.node_id)),
            (CommentListItem::PrComment(_), CommentListItem::Thread(_)) => std::cmp::Ordering::Less,
            (CommentListItem::Thread(_), CommentListItem::PrComment(_)) => {
                std::cmp::Ordering::Greater
            }
        }
    }

    fn comment_list_items_filtered(&self, include_hidden: bool) -> Vec<CommentListItem<'_>> {
        let mut items: Vec<CommentListItem<'_>> = Vec::new();
        let include_inline = matches!(
            self.comment_list.filter,
            CommentListFilter::All | CommentListFilter::Inline
        );
        let include_pr = matches!(
            self.comment_list.filter,
            CommentListFilter::All | CommentListFilter::Pr | CommentListFilter::Reviews
        );
        let reviews_only = self.comment_list.filter == CommentListFilter::Reviews;

        if include_inline {
            for file_threads in self.diff_comments.values() {
                for thread in file_threads {
                    let minimized = !thread.comments.is_empty()
                        && thread.comments.iter().all(|c| c.is_minimized);
                    if !include_hidden
                        && self.hide_resolved_comments
                        && (thread.is_resolved || minimized)
                    {
                        continue;
                    }
                    items.push(CommentListItem::Thread(thread));
                }
            }
        }

        if include_pr {
            for comment in self.pr_comments.iter() {
                if reviews_only
                    && !matches!(
                        comment.comment_type,
                        crate::types::PrCommentType::ReviewSummary(_)
                    )
                {
                    continue;
                }
                if !Self::is_actionable_pr_comment(comment) {
                    continue;
                }
                if !include_hidden && self.hide_resolved_comments && comment.is_minimized {
                    continue;
                }
                items.push(CommentListItem::PrComment(comment));
            }
        }

        let sort_key = self.comment_list.sort_key;
        let desc = self.comment_list.sort_dir == SortDir::Desc;
        items.sort_by(|a, b| match sort_key {
            CommentSortKey::Created => {
                let ord = a
                    .timestamp()
                    .cmp(b.timestamp())
                    .then_with(|| a.updated_at().cmp(b.updated_at()))
                    .then_with(|| Self::compare_comment_list_tiebreak(a, b));
                if desc { ord.reverse() } else { ord }
            }
            CommentSortKey::Updated => {
                let ord = a
                    .updated_at()
                    .cmp(b.updated_at())
                    .then_with(|| a.timestamp().cmp(b.timestamp()))
                    .then_with(|| match (a, b) {
                        (CommentListItem::Thread(_), CommentListItem::Thread(_)) => {
                            a.latest_id().cmp(&b.latest_id())
                        }
                        _ => std::cmp::Ordering::Equal,
                    })
                    .then_with(|| Self::compare_comment_list_tiebreak(a, b));
                if desc { ord.reverse() } else { ord }
            }
            CommentSortKey::Path => match (a, b) {
                (CommentListItem::Thread(ta), CommentListItem::Thread(tb)) => {
                    let ord = ta
                        .path
                        .cmp(&tb.path)
                        .then_with(|| {
                            ta.line
                                .or(ta.original_line)
                                .cmp(&tb.line.or(tb.original_line))
                        })
                        .then_with(|| a.timestamp().cmp(b.timestamp()))
                        .then_with(|| a.creation_id().cmp(&b.creation_id()))
                        .then_with(|| ta.node_id.cmp(&tb.node_id));
                    if desc { ord.reverse() } else { ord }
                }
                (CommentListItem::Thread(_), CommentListItem::PrComment(_)) => {
                    std::cmp::Ordering::Less
                }
                (CommentListItem::PrComment(_), CommentListItem::Thread(_)) => {
                    std::cmp::Ordering::Greater
                }
                (CommentListItem::PrComment(_), CommentListItem::PrComment(_)) => {
                    let ord = a
                        .timestamp()
                        .cmp(b.timestamp())
                        .then_with(|| a.updated_at().cmp(b.updated_at()))
                        .then_with(|| Self::compare_comment_list_tiebreak(a, b));
                    if desc { ord.reverse() } else { ord }
                }
            },
            CommentSortKey::Unresolved => {
                let ord = a
                    .unresolved_rank()
                    .cmp(&b.unresolved_rank())
                    .then_with(|| a.updated_at().cmp(b.updated_at()))
                    .then_with(|| a.timestamp().cmp(b.timestamp()))
                    .then_with(|| Self::compare_comment_list_tiebreak(a, b));
                if desc { ord.reverse() } else { ord }
            }
        });
        items
    }

    pub fn comment_list_items(&self) -> Vec<CommentListItem<'_>> {
        self.comment_list_items_filtered(false)
    }

    pub fn total_comment_list_count_for_filter(&self) -> usize {
        self.comment_list_items_filtered(true).len()
    }

    pub fn total_comment_count(&self) -> usize {
        let threads = self.total_comment_thread_count();
        let pr_comments = self
            .pr_comments
            .iter()
            .filter(|c| Self::is_actionable_pr_comment(c))
            .count();
        threads + pr_comments
    }

    pub fn inline_thread_count_for_review(&self, review_id: u64) -> usize {
        if review_id == 0 {
            return 0;
        }
        self.diff_comments
            .values()
            .flat_map(|threads| threads.iter())
            .filter(|thread| {
                thread.comments.first().and_then(|reply| reply.review_id) == Some(review_id)
            })
            .count()
    }

    pub fn reviews_for_commit(&self, commit_sha: &str) -> Vec<CommitReviewBadge> {
        if commit_sha.is_empty() {
            return Vec::new();
        }
        let mut badges: Vec<CommitReviewBadge> = Vec::new();
        for comment in self.pr_comments.iter() {
            let crate::types::PrCommentType::ReviewSummary(ref state) = comment.comment_type else {
                continue;
            };
            if comment.commit_id.as_deref() != Some(commit_sha) {
                continue;
            }
            let reviewer_state = match state.as_str() {
                "APPROVED" => crate::types::ReviewerState::Approved,
                "CHANGES_REQUESTED" => crate::types::ReviewerState::ChangesRequested,
                "DISMISSED" => crate::types::ReviewerState::Dismissed,
                _ => continue,
            };
            let author = comment.author.trim_start_matches('@');
            if let Some(existing) = badges
                .iter_mut()
                .find(|badge| badge.author.eq_ignore_ascii_case(author))
            {
                existing.author = author.to_string();
                existing.state = reviewer_state;
            } else {
                badges.push(CommitReviewBadge {
                    author: author.to_string(),
                    state: reviewer_state,
                });
            }
        }
        badges
    }

    pub fn all_comment_threads(&self) -> Vec<&CommentThread> {
        let mut threads: Vec<&CommentThread> = Vec::new();
        for file_threads in self.diff_comments.values() {
            for thread in file_threads {
                if self.hide_resolved_comments && thread.is_resolved {
                    continue;
                }
                threads.push(thread);
            }
        }
        threads.sort_by(|a, b| {
            let a_time = a
                .comments
                .first()
                .map(|c| c.created_at.as_str())
                .unwrap_or("");
            let b_time = b
                .comments
                .first()
                .map(|c| c.created_at.as_str())
                .unwrap_or("");
            a_time.cmp(b_time)
        });
        threads
    }

    pub fn total_comment_thread_count(&self) -> usize {
        self.diff_comments.values().map(|ts| ts.len()).sum()
    }

    pub(super) fn open_file_in_editor(&mut self, base_side: bool) {
        let target = self.resolve_comment_target();
        let (path, line, side) = match &target {
            Some(CommentTarget::Line {
                path, line, side, ..
            }) => (path.clone(), *line, side.clone()),
            Some(CommentTarget::Reply { comment_id }) => {
                if let Some(thread) = self.find_thread_by_comment_id(*comment_id) {
                    let line = thread.line.or(thread.original_line).unwrap_or(1);
                    (thread.path.clone(), line, thread.side.clone())
                } else if let Some(file) = self.diff_files().get(self.diff_file_index) {
                    (file.path.clone(), 1, "RIGHT".to_string())
                } else {
                    self.flash_message =
                        Some(("No file at cursor".to_string(), self.tick_count + 25));
                    return;
                }
            }
            _ => {
                if let Some(file) = self.diff_files().get(self.diff_file_index) {
                    let line = self.find_nearest_line_from_cursor().unwrap_or(1);
                    (file.path.clone(), line, "RIGHT".to_string())
                } else {
                    self.flash_message =
                        Some(("No file at cursor".to_string(), self.tick_count + 25));
                    return;
                }
            }
        };

        let wt_path = match select_editor_root_path(
            self.local_mode,
            base_side,
            &side,
            &self.local_repo.root,
            self.worktree_path.as_ref(),
        ) {
            Some(path) => path,
            None => {
                self.flash_message = Some((
                    "No local worktree available".to_string(),
                    self.tick_count + 25,
                ));
                return;
            }
        };

        let full_path = wt_path.join(&path);
        if !full_path.exists() {
            self.set_error_flash_message(format!("File not found: {path}"));
            return;
        }

        self.editor_file_path = Some((full_path, line));
    }

    fn find_nearest_line_from_cursor(&self) -> Option<u64> {
        for offset in 1..100 {
            for cursor in [
                self.diff_cursor + offset,
                self.diff_cursor.saturating_sub(offset),
            ] {
                if let Some(CommentTarget::Line { line, .. }) =
                    self.resolve_comment_target_at(cursor)
                {
                    return Some(line);
                }
            }
        }
        None
    }

    /// Toggle unified ↔ side-by-side diff layout and flash the new mode.
    pub(super) fn toggle_diff_view_mode(&mut self) {
        self.diff_view_mode = match self.diff_view_mode {
            DiffViewMode::Unified => DiffViewMode::SideBySide,
            DiffViewMode::SideBySide => DiffViewMode::Unified,
        };
        let label =
            diff_view_mode_flash(self.diff_view_mode, self.current_review_diff_panel_width());
        self.flash_message = Some((label.to_string(), self.tick_count + 30));
    }

    /// Toggle side-by-side connector gutter style: cells ↔ classic divider.
    pub(super) fn cycle_side_ribbon_mode(&mut self) {
        self.side_ribbon_mode = self.side_ribbon_mode.toggle();
        let label = self.side_ribbon_mode.label();
        self.set_flash_message(format!("Side-by-side ribbons: {label}"));
    }

    /// Toggle smart lockfile dependency delta view ↔ raw lockfile diff.
    pub(super) fn toggle_lockfile_raw_mode(&mut self) {
        self.lockfile_raw_mode = !self.lockfile_raw_mode;
        self.reset_diff_scroll();
        self.versions.bump_comments();
        let msg = if self.lockfile_raw_mode {
            "Lockfile view: raw diff (vx for smart)"
        } else {
            "Lockfile view: smart delta (vx for raw)"
        };
        self.set_flash_message(msg.to_string());
    }
}

fn diff_view_mode_flash(mode: DiffViewMode, panel_width: u16) -> &'static str {
    match mode {
        DiffViewMode::Unified => "Diff: unified",
        DiffViewMode::SideBySide
            if panel_width < super::getters_ui::SIDE_BY_SIDE_MIN_PANEL_WIDTH =>
        {
            "Diff: side-by-side (unified until wider)"
        }
        DiffViewMode::SideBySide => "Diff: side-by-side",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Span;

    #[test]
    fn diff_view_mode_flash_says_when_side_by_side_is_not_shown_yet() {
        assert_eq!(
            diff_view_mode_flash(DiffViewMode::SideBySide, 46),
            "Diff: side-by-side (unified until wider)"
        );
        assert_eq!(
            diff_view_mode_flash(DiffViewMode::SideBySide, 120),
            "Diff: side-by-side"
        );
        assert_eq!(
            diff_view_mode_flash(DiffViewMode::Unified, 46),
            "Diff: unified"
        );
    }

    #[test]
    fn graphics_query_runs_on_a_plain_terminal() {
        assert!(should_query_terminal_graphics(
            true,
            true,
            true,
            TmuxPassthrough::NotInTmux
        ));
        assert!(should_query_terminal_graphics(
            true,
            true,
            true,
            TmuxPassthrough::Enabled
        ));
    }

    #[test]
    fn graphics_query_is_skipped_when_no_reply_can_arrive() {
        // tmux without allow-passthrough never forwards the reply.
        assert!(!should_query_terminal_graphics(
            true,
            true,
            true,
            TmuxPassthrough::Disabled
        ));
        // Piped stdin/stdout: nothing on the other end to answer.
        assert!(!should_query_terminal_graphics(
            true,
            false,
            true,
            TmuxPassthrough::NotInTmux
        ));
        assert!(!should_query_terminal_graphics(
            true,
            true,
            false,
            TmuxPassthrough::NotInTmux
        ));
        // Opt-out for terminals that accept the query but never answer.
        assert!(!should_query_terminal_graphics(
            false,
            true,
            true,
            TmuxPassthrough::NotInTmux
        ));
    }

    #[test]
    fn ci_log_render_cache_reuses_same_fold_and_width() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let url = "https://example.com/logs/1";
        let body = "\
2026-07-21T20:21:47Z ##[group]Setup
2026-07-21T20:21:48Z ok
2026-07-21T20:21:49Z ##[endgroup]
";
        app.cache_ci_log(
            url.to_string(),
            CiLogState::Loaded(std::sync::Arc::new(body.into())),
        );
        let prefix = Span::raw("| ");
        let fold = crate::ui::review_view::ci_log::CiLogFoldState::Smart;

        let first_len = app
            .get_or_render_ci_log(url, body, 80, &prefix, &fold)
            .lines
            .len();
        let second_len = app
            .get_or_render_ci_log(url, body, 80, &prefix, &fold)
            .lines
            .len();
        assert_eq!(first_len, second_len);
        assert!(
            app.ci_popup
                .log_render_cache
                .borrow()
                .as_ref()
                .is_some_and(|cache| cache.details_url == url && cache.width == 80)
        );

        assert_eq!(
            app.get_or_render_ci_log(url, body, 40, &prefix, &fold)
                .lines
                .len(),
            app.ci_popup
                .log_render_cache
                .borrow()
                .as_ref()
                .unwrap()
                .render
                .lines
                .len()
        );
        assert_eq!(
            app.ci_popup
                .log_render_cache
                .borrow()
                .as_ref()
                .unwrap()
                .width,
            40
        );

        app.set_ci_log_fold_state(
            url,
            crate::ui::review_view::ci_log::CiLogFoldState::Manual(std::collections::HashSet::new()),
        );
        assert!(app.ci_popup.log_render_cache.borrow().is_none());
    }

    fn test_app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    // The attempt limit is driven through the real failure path in
    // `run_tick_followups`, where the count is recorded.

    #[test]
    fn an_in_flight_url_is_not_fetched_twice_even_if_its_entry_is_evicted() {
        let mut app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        app.images
            .cache
            .borrow_mut()
            .set_limits_for_test(IMAGE_CACHE_MAX_BYTES, 16);
        let url = "https://example.com/a.png";

        app.request_image_fetch(url);
        assert_eq!(app.images.fetch_queue.borrow().len(), 1);
        app.images.fetch_queue.borrow_mut().clear();

        // Enough other images to push the Loading entry out of the LRU.
        for i in 0..32 {
            app.images
                .cache
                .borrow_mut()
                .insert(format!("https://example.com/{i}.png"), ImageState::Video);
        }
        assert!(!app.images.cache.borrow().contains_key(url));

        app.request_image_fetch(url);
        assert!(app.images.fetch_queue.borrow().is_empty());
    }

    #[test]
    fn a_failed_image_waits_for_its_retry_tick() {
        let mut app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        let url = "https://example.com/a.png";
        app.images
            .cache
            .borrow_mut()
            .insert(url.to_string(), ImageState::Failed { retry_after: 10 });

        app.tick_count = 9;
        app.request_image_fetch(url);
        assert!(app.images.fetch_queue.borrow().is_empty());

        app.tick_count = 10;
        app.request_image_fetch(url);
        assert_eq!(app.images.fetch_queue.borrow().len(), 1);
    }

    #[test]
    fn an_image_the_frame_did_not_draw_loses_its_transmitted_state() {
        let app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        let drawn = "https://example.com/drawn.png".to_string();
        let hidden = "https://example.com/hidden.png".to_string();

        for url in [&drawn, &hidden] {
            let mut loaded = LoadedImage::new(image::DynamicImage::new_rgba8(64, 64));
            // The frame that transmitted the pixels: one send spent, the next
            // one waiting out its spacing.
            let area = ratatui::layout::Rect::new(0, 0, 20, 8);
            let sent = loaded.kitty_placement((8, 16), area, false).is_some();
            loaded.mark_kitty_drawn(sent, (0, 0, 8, 0), true);
            let _ = loaded.protocol_mut(&picker);
            app.images
                .cache
                .borrow_mut()
                .insert(url.clone(), ImageState::Loaded(Box::new(loaded)));
        }

        app.begin_image_frame();
        app.mark_image_rendered(&drawn);
        app.release_offscreen_image_protocols();

        let mut cache = app.images.cache.borrow_mut();
        assert_ne!(loaded_send_state(&mut cache, &drawn), Some((2, 0)));
        assert_eq!(loaded_send_state(&mut cache, &hidden), Some((2, 0)));
        // Leaving the viewport costs the other protocols nothing.
        assert!(loaded_has_protocol(&mut cache, &hidden));

        drop(cache);
        app.release_all_image_protocols();
        let mut cache = app.images.cache.borrow_mut();
        assert_eq!(loaded_send_state(&mut cache, &drawn), Some((2, 0)));
        assert!(!loaded_has_protocol(&mut cache, &drawn));
    }

    fn loaded_image<'a>(cache: &'a mut ImageCache, url: &str) -> &'a mut LoadedImage {
        match cache.get_mut(url) {
            Some(ImageState::Loaded(loaded)) => loaded,
            _ => panic!("expected a loaded image for {url}"),
        }
    }

    fn loaded_has_protocol(cache: &mut ImageCache, url: &str) -> bool {
        loaded_image(cache, url).has_protocol()
    }

    fn loaded_send_state(cache: &mut ImageCache, url: &str) -> Option<(u8, u8)> {
        loaded_image(cache, url).kitty_send_state()
    }

    #[test]
    fn request_image_fetch_queues_before_picker_init() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        assert!(app.images.picker.is_none());

        app.request_image_fetch("https://example.com/a.png");

        assert_eq!(
            app.images
                .fetch_queue
                .borrow()
                .iter()
                .map(|request| request.url.as_str())
                .collect::<Vec<_>>(),
            ["https://example.com/a.png"]
        );
    }

    #[test]
    fn request_image_fetch_skips_when_picker_unsupported() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.images.picker = Some(None);

        app.request_image_fetch("https://example.com/a.png");

        assert!(app.images.fetch_queue.borrow().is_empty());
        // Recorded as failed so the renderer shows alt text instead of the
        // "not requested yet" state on every draw.
        assert!(matches!(
            app.images
                .cache
                .borrow_mut()
                .get("https://example.com/a.png"),
            Some(ImageState::Failed { .. })
        ));
    }

    #[test]
    fn loading_entries_do_not_evict_loaded_images() {
        let mut app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        let loaded_url = "https://example.com/loaded.png";
        app.images.cache.borrow_mut().insert(
            loaded_url.to_string(),
            ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                80, 20,
            )))),
        );

        for i in 0..40 {
            app.request_image_fetch(&format!("https://example.com/badge-{i}.png"));
        }

        assert!(matches!(
            app.images.cache.borrow().peek(loaded_url),
            Some(ImageState::Loaded(_))
        ));
    }

    #[test]
    fn rendered_images_are_protected_from_byte_budget_eviction() {
        let mut app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        // Two 10x10 RGBA8 images = 800 bytes total; budget fits only one.
        app.images.cache.borrow_mut().set_limits_for_test(500, 64);

        let visible = "https://example.com/visible.png";
        let offscreen = "https://example.com/offscreen.png";
        let newcomer = "https://example.com/newcomer.png";

        app.images.cache.borrow_mut().insert(
            visible.to_string(),
            ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                10, 10,
            )))),
        );
        app.begin_image_frame();
        app.mark_image_rendered(visible);
        app.release_offscreen_image_protocols();

        let protected = app.images.protected.borrow().clone();
        app.images.cache.borrow_mut().insert_protecting(
            offscreen.to_string(),
            ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                10, 10,
            )))),
            &protected,
        );
        app.images.cache.borrow_mut().insert_protecting(
            newcomer.to_string(),
            ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                10, 10,
            )))),
            &protected,
        );

        let cache = app.images.cache.borrow();
        assert!(matches!(cache.peek(visible), Some(ImageState::Loaded(_))));
        assert!(cache.peek(offscreen).is_none());
        assert!(matches!(cache.peek(newcomer), Some(ImageState::Loaded(_))));
    }

    #[test]
    fn offscreen_fetch_is_skipped_when_image_cache_is_at_budget() {
        let mut app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        app.images.cache.borrow_mut().set_limits_for_test(400, 64);
        app.images.cache.borrow_mut().insert(
            "https://example.com/full.png".to_string(),
            ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                10, 10,
            )))),
        );
        assert!(app.images.cache.borrow().is_at_budget());

        app.request_image_fetch_for_viewport("https://example.com/offscreen.png", false);
        assert!(app.images.fetch_queue.borrow().is_empty());

        app.request_image_fetch_for_viewport("https://example.com/visible.png", true);
        assert_eq!(app.images.fetch_queue.borrow().len(), 1);
    }

    #[test]
    fn drain_image_fetch_queue_respects_limit_and_deduplicates() {
        let mut app = test_app();
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        for i in 0..10 {
            app.request_image_fetch(&format!("https://example.com/{i}.png"));
        }
        // Push an explicit duplicate directly to verify in-batch dedup.
        app.images.fetch_queue.borrow_mut().push(ImageFetchRequest {
            url: "https://example.com/0.png".to_string(),
            repo_context: None,
        });

        let first = app.drain_image_fetch_queue(6);
        assert_eq!(first.len(), 6);
        let second = app.drain_image_fetch_queue(6);
        assert_eq!(second.len(), 4);
        assert!(app.drain_image_fetch_queue(6).is_empty());
    }

    #[test]
    fn refresh_image_picker_font_size_updates_kitty_picker_on_font_change() {
        let mut app = test_app();
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        app.set_image_picker(picker);

        app.refresh_image_picker_font_size_with((10, 20));
        let updated = app.image_picker_ref().expect("kitty picker");
        assert_eq!(
            updated.protocol_type(),
            ratatui_image::picker::ProtocolType::Kitty
        );
        assert_eq!(
            (updated.font_size().width, updated.font_size().height),
            (10, 20)
        );
    }
}
