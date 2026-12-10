------------------- MODULE ScreenOverlayConsistency -------------------
(*
 * Formal model of rui's Screen, ReviewSession, Focus, Overlay Priority,
 * Rendering, and Keyboard Input Routing state machine.
 *
 * Mirrors:
 *   - crates/rui-tui/src/app/keymap.rs (active_overlay)
 *   - crates/rui-tui/src/app/getters.rs (is_text_input_active)
 *   - crates/rui-tui/src/app/keys.rs (handle_key)
 *   - crates/rui-tui/src/app/app_init.rs (App::draw)
 *   - crates/rui-tui/src/ui/list.rs (list::draw)
 *   - crates/rui-tui/src/ui/review_view/mod.rs (review_view::draw)
 *   - crates/rui-tui/src/app/run_tick_results.rs (remove_pr_row, restore_review_selection_after_pr_refresh)
 *   - crates/rui-tui/src/app/key_review.rs / key_review_actions.rs / key_review_prefix.rs
 *   - crates/rui-tui/src/app/run_agent.rs (poll_background_agent -> FetchRemote)
 *)
EXTENDS Naturals

VARIABLES
    running,                \* BOOLEAN
    screen,                 \* "List" or "Review"
    pr_count,               \* 0..2
    selected_index,         \* 0..2
    review_index,           \* 0..2 (valid when screen = "Review")
    diff_focus,             \* "FileList" or "DiffContent"
    sidebar_open,           \* BOOLEAN

    \* Review session
    reviewing,              \* BOOLEAN
    has_pending_comments,   \* BOOLEAN

    \* Overlays & modals (subset covering every architectural class in App)
    leave_review_confirm,   \* "None", "Screen", "ReviewMode", "App"
    task_log_open,          \* BOOLEAN
    help_open,              \* BOOLEAN
    fetch_remote_popup,     \* BOOLEAN
    ci_popup_open,          \* BOOLEAN
    url_selector_open,      \* BOOLEAN
    url_selector_searching, \* BOOLEAN
    comment_editing,        \* BOOLEAN
    review_summary_open,    \* BOOLEAN
    draft_confirm,          \* BOOLEAN
    submit_popup,           \* BOOLEAN
    agent_list_open,        \* BOOLEAN
    agent_list_searching,   \* BOOLEAN
    diff_filter_popup,      \* BOOLEAN

    \* Embedded agent terminal
    agent_term_open,        \* BOOLEAN

    \* Diagnostic flag: did pressing 'Q' quit while a search/text input was actively editing?
    quit_during_text_search

vars == <<
    running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
    reviewing, has_pending_comments,
    leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
    url_selector_open, url_selector_searching, comment_editing, review_summary_open,
    draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
    agent_term_open, quit_during_text_search
>>

None == "None"

\* Exact mirror of App::active_overlay (keymap.rs:2434-2514)
ActiveOverlay ==
    IF leave_review_confirm = "App" THEN "LeaveReviewConfirm"
    ELSE IF task_log_open THEN "TaskLog"
    ELSE IF help_open THEN "Help"
    ELSE IF fetch_remote_popup THEN "FetchRemote"
    ELSE IF ci_popup_open THEN "CiPopup"
    ELSE IF url_selector_open THEN "UrlSelector"
    ELSE IF comment_editing THEN "CommentEditing"
    ELSE IF review_summary_open THEN "ReviewSummary"
    ELSE IF draft_confirm THEN "DraftConfirm"
    ELSE IF leave_review_confirm # None THEN "LeaveReviewConfirm"
    ELSE IF submit_popup THEN "SubmitPopup"
    ELSE IF agent_list_open THEN "AgentList"
    ELSE IF diff_filter_popup /\ screen = "Review" THEN "DiffFilter"
    ELSE None

\* Exact mirror of App::is_text_input_active (getters.rs:20-43)
IsTextInputActive ==
    comment_editing
    \/ submit_popup
    \/ (url_selector_open /\ url_selector_searching)
    \/ (agent_list_open /\ agent_list_searching)

\* Whether the currently active overlay is ACTUALLY rendered on screen by App::draw!
\* Mirrors app_init.rs:648-694, ui/list.rs:1312-1367, ui/review_view/mod.rs:675-792
OverlayIsRendered(ov) ==
    CASE ov = None -> TRUE
      [] ov = "TaskLog" -> TRUE
      [] ov = "Help" -> TRUE
      [] ov = "AgentList" -> TRUE
      [] ov = "FetchRemote" -> TRUE
      [] ov = "DraftConfirm" -> (~agent_list_open)
      [] ov = "CiPopup" -> (screen = "Review" /\ ~agent_list_open)
      [] ov = "UrlSelector" -> (screen = "Review" /\ ~agent_list_open)
      [] ov = "CommentEditing" -> (screen = "Review" /\ ~agent_list_open)
      [] ov = "ReviewSummary" -> (screen = "Review" /\ ~agent_list_open)
      [] ov = "SubmitPopup" -> (screen = "Review" /\ ~agent_list_open)
      [] ov = "LeaveReviewConfirm" ->
           (screen = "Review" /\ ~agent_list_open)
           \/ (agent_list_open /\ leave_review_confirm = "App")
      [] ov = "DiffFilter" -> (screen = "Review" /\ ~agent_list_open)

\* Whether any active text/search input is genuinely accepting typed characters
TrulyTypingText ==
    comment_editing
    \/ submit_popup
    \/ (ActiveOverlay = "UrlSelector" /\ url_selector_searching)
    \/ (ActiveOverlay = "AgentList" /\ agent_list_searching)

Init ==
    /\ running = TRUE
    /\ screen = "List"
    /\ pr_count = 2
    /\ selected_index = 0
    /\ review_index = 0
    /\ diff_focus = "FileList"
    /\ sidebar_open = TRUE
    /\ reviewing = FALSE
    /\ has_pending_comments = FALSE
    /\ leave_review_confirm = None
    /\ task_log_open = FALSE
    /\ help_open = FALSE
    /\ fetch_remote_popup = FALSE
    /\ ci_popup_open = FALSE
    /\ url_selector_open = FALSE
    /\ url_selector_searching = FALSE
    /\ comment_editing = FALSE
    /\ review_summary_open = FALSE
    /\ draft_confirm = FALSE
    /\ submit_popup = FALSE
    /\ agent_list_open = FALSE
    /\ agent_list_searching = FALSE
    /\ diff_filter_popup = FALSE
    /\ agent_term_open = FALSE
    /\ quit_during_text_search = FALSE

------------------------------------------------------------------------
(* Screen & Review Transitions *)
------------------------------------------------------------------------

EnterReview(idx) ==
    /\ running
    /\ screen = "List"
    /\ ActiveOverlay = None
    /\ idx \in 0..(pr_count - 1)
    /\ screen' = "Review"
    /\ selected_index' = idx
    /\ review_index' = idx
    /\ diff_focus' = IF sidebar_open THEN "FileList" ELSE "DiffContent"
    /\ UNCHANGED <<running, pr_count, sidebar_open, reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Review screen: toggle sidebar 's' (key_review.rs:249-256)
ToggleSidebar ==
    /\ running /\ screen = "Review" /\ ActiveOverlay = None
    /\ sidebar_open' = ~sidebar_open
    /\ diff_focus' = IF ~sidebar_open THEN "FileList"
                     ELSE IF diff_focus = "FileList" THEN "DiffContent"
                     ELSE diff_focus
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Start review mode 'R' and add pending comment
StartReviewMode ==
    /\ running /\ screen = "Review" /\ ActiveOverlay = None /\ ~reviewing
    /\ reviewing' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

OpenCommentEditor ==
    /\ running /\ screen = "Review" /\ ActiveOverlay = None
    /\ comment_editing' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

SubmitPendingComment ==
    /\ running /\ ActiveOverlay = "CommentEditing" /\ reviewing
    /\ comment_editing' = FALSE
    /\ has_pending_comments' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Review screen: 'd' opens draft_confirm (key_review.rs:312 -> key_review_actions.rs:266)
OpenDraftConfirm ==
    /\ running /\ ActiveOverlay = None /\ pr_count > 0
    /\ draft_confirm' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Open CI popup ('gc' in Review)
OpenCiPopup ==
    /\ running /\ screen = "Review" /\ ActiveOverlay = None
    /\ ci_popup_open' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Open URL selector & enter search mode ('o' in Review -> '/')
OpenUrlSelectorAndSearch ==
    /\ running /\ screen = "Review" /\ ActiveOverlay = None
    /\ url_selector_open' = TRUE
    /\ url_selector_searching' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Open AgentList: Tab / gB on List, OR gB on Review (key_review_prefix.rs:283),
\* OR Ctrl-] l from AgentTerminal (agent_terminal.rs:896)
OpenAgentList ==
    /\ running /\ ActiveOverlay = None
    /\ agent_list_open' = TRUE
    /\ agent_list_searching' = FALSE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

StartAgentListSearch ==
    /\ running /\ ActiveOverlay = "AgentList" /\ ~agent_list_searching
    /\ agent_list_searching' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Background queued agent pops during tick and opens FetchRemotePopup (run_agent.rs:552-561)
\* Notice: it has NO guard checking ActiveOverlay = None!
BackgroundAgentOpensFetchRemote ==
    /\ running /\ ~fetch_remote_popup
    /\ fetch_remote_popup' = TRUE
    /\ UNCHANGED <<running, screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

\* Background PR list refresh removes the currently reviewed PR (run_tick_results.rs:clear_review_state_after_pr_removed)
BackgroundRefreshDropsReviewedPr ==
    /\ running
    /\ screen = "Review"
    /\ pr_count > 0
    /\ pr_count' = pr_count - 1
    /\ screen' = "List"
    /\ selected_index' = IF review_index > 0 THEN review_index - 1 ELSE 0
    /\ reviewing' = FALSE
    /\ has_pending_comments' = FALSE
    /\ leave_review_confirm' = None
    /\ ci_popup_open' = FALSE
    /\ url_selector_open' = FALSE
    /\ url_selector_searching' = FALSE
    /\ comment_editing' = FALSE
    /\ review_summary_open' = FALSE
    /\ draft_confirm' = FALSE
    /\ submit_popup' = FALSE
    /\ diff_filter_popup' = FALSE
    /\ UNCHANGED <<running, review_index, diff_focus, sidebar_open,
                   task_log_open, help_open, fetch_remote_popup,
                   agent_list_open, agent_list_searching,
                   agent_term_open, quit_during_text_search>>

\* User presses 'Q' (keys.rs:126-130)
PressCapitalQ ==
    /\ running
    /\ ~IsTextInputActive
    /\ running' = FALSE
    /\ quit_during_text_search' = (quit_during_text_search \/ TrulyTypingText)
    /\ UNCHANGED <<screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   leave_review_confirm, task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open>>

\* User presses Ctrl-C (keys.rs:131-134 -> request_quit)
PressCtrlC ==
    /\ running
    /\ ~IsTextInputActive
    /\ IF ~has_pending_comments THEN
           /\ running' = FALSE
           /\ UNCHANGED leave_review_confirm
       ELSE
           /\ leave_review_confirm' = "App"
           /\ UNCHANGED running
    /\ UNCHANGED <<screen, pr_count, selected_index, review_index, diff_focus, sidebar_open,
                   reviewing, has_pending_comments,
                   task_log_open, help_open, fetch_remote_popup, ci_popup_open,
                   url_selector_open, url_selector_searching, comment_editing, review_summary_open,
                   draft_confirm, submit_popup, agent_list_open, agent_list_searching, diff_filter_popup,
                   agent_term_open, quit_during_text_search>>

Next ==
    \/ \E idx \in 0..1 : EnterReview(idx)
    \/ ToggleSidebar
    \/ StartReviewMode
    \/ OpenCommentEditor
    \/ SubmitPendingComment
    \/ OpenDraftConfirm
    \/ OpenCiPopup
    \/ OpenUrlSelectorAndSearch
    \/ OpenAgentList
    \/ StartAgentListSearch
    \/ BackgroundAgentOpensFetchRemote
    \/ BackgroundRefreshDropsReviewedPr
    \/ PressCapitalQ
    \/ PressCtrlC

Spec == Init /\ [][Next]_vars

------------------------------------------------------------------------
(* Safety Invariants *)
------------------------------------------------------------------------

\* 1. Every active overlay capturing keyboard input MUST be rendered on the current screen
InvActiveOverlayIsRendered == running => OverlayIsRendered(ActiveOverlay)

\* 2. Pressing 'Q' while actively typing in a search box must NEVER quit the application
InvTypingNeverQuitsApp == ~quit_during_text_search

\* 3. When on Screen::List, no orphaned review session or pending comments should remain
InvNoOrphanedReviewSessionOnList ==
    (running /\ screen = "List") => (~reviewing /\ ~has_pending_comments /\ leave_review_confirm = None)

\* 4. When on Screen::Review, selected_index stays synchronized with review_index and in bounds
InvReviewIndexSynchronized ==
    (running /\ screen = "Review") => (review_index < pr_count /\ selected_index = review_index)

\* 5. Sidebar closed implies FileList cannot remain focused
InvSidebarClosedNotFileListFocus ==
    (running /\ screen = "Review" /\ ~sidebar_open) => (diff_focus # "FileList")

========================================================================
