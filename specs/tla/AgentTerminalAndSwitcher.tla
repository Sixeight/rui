------------------- MODULE AgentTerminalAndSwitcher -------------------
(*
 * Formal model of rui's embedded AgentTerminal, AgentSwitcher,
 * attach_background_agent handshake, and merged-agent cleanup.
 *
 * Mirrors:
 *   - crates/rui-tui/src/app/agent_terminal.rs (AgentTerminal, hide_agent_terminal,
 *       hide_agent_terminal_showing, handle_agent_terminal_key, poll_agent_terminal)
 *   - crates/rui-tui/src/app/agent_switcher.rs (AgentSwitcher, open_agent_switcher,
 *       handle_agent_switcher_key, install_agent_terminal, finish_agent_switch, reuse_agent_terminal)
 *   - crates/rui-tui/src/app/run.rs:629-675 (attach_background_agent processing)
 *   - crates/rui-tui/src/app/run_agent.rs:269-325 (stop_merged_background_agents)
 *)
EXTENDS FiniteSets

CONSTANTS
    Agents  \* e.g. {"a1", "a2"}

VARIABLES
    \* Embedded terminal state
    term_exists,        \* BOOLEAN
    term_title,         \* Agent or "None"
    term_visible,       \* BOOLEAN
    term_focused,       \* BOOLEAN (AgentTerminal.focused field)
    term_focused_flag,  \* BOOLEAN (AgentTerminal.focused_flag Cell)
    term_fullscreen,    \* BOOLEAN
    term_prefix,        \* BOOLEAN

    \* Pending attach request (App.attach_background_agent)
    attach_req,         \* Agent or "None"
    window_req,         \* BOOLEAN (App.background_agent_window_requested)

    \* Agent switcher popup (App.agent_list.switcher)
    sw_open,            \* BOOLEAN
    sw_pending,         \* BOOLEAN
    sw_previous,        \* Agent or "None"

    \* Live agents set (available_background_agents)
    live_agents

vars == <<
    term_exists, term_title, term_visible, term_focused, term_focused_flag,
    term_fullscreen, term_prefix,
    attach_req, window_req,
    sw_open, sw_pending, sw_previous,
    live_agents
>>

None == "None"

TermOpen == term_exists /\ term_visible

Init ==
    /\ term_exists = FALSE
    /\ term_title = None
    /\ term_visible = FALSE
    /\ term_focused = FALSE
    /\ term_focused_flag = FALSE
    /\ term_fullscreen = FALSE
    /\ term_prefix = FALSE
    /\ attach_req = None
    /\ window_req = FALSE
    /\ sw_open = FALSE
    /\ sw_pending = FALSE
    /\ sw_previous = None
    /\ live_agents = Agents

\* User requests attach to a live agent (ga or AgentList Enter)
RequestAttach(a, in_window) ==
    /\ a \in live_agents
    /\ ~sw_open
    /\ attach_req' = a
    /\ window_req' = in_window
    /\ UNCHANGED <<term_exists, term_title, term_visible, term_focused, term_focused_flag,
                   term_fullscreen, term_prefix, sw_open, sw_pending, sw_previous, live_agents>>

\* Event loop processes attach_background_agent (run.rs:629-675)
ProcessAttach(ok) ==
    /\ attach_req # None
    /\ LET id == attach_req IN
       /\ attach_req' = None
       /\ window_req' = FALSE
       \* Reuse existing terminal if same id and not in_window (agent_switcher.rs:274)
       /\ IF ~window_req /\ term_exists /\ term_title = id THEN
              /\ term_visible' = TRUE
              /\ term_focused' = TRUE
              /\ term_focused_flag' = TRUE
              /\ sw_pending' = FALSE
              /\ IF sw_pending THEN sw_open' = FALSE ELSE UNCHANGED sw_open
              /\ UNCHANGED <<term_exists, term_title, term_fullscreen, term_prefix, sw_previous>>
          ELSE IF ~window_req THEN
              IF ok /\ id \in live_agents THEN
                  \* install_agent_terminal + finish_agent_switch(None)
                  /\ sw_previous' = IF term_exists THEN term_title ELSE sw_previous
                  /\ term_exists' = TRUE
                  /\ term_title' = id
                  /\ term_visible' = TRUE
                  /\ term_focused' = TRUE
                  /\ term_focused_flag' = TRUE
                  /\ term_prefix' = FALSE
                  /\ UNCHANGED term_fullscreen
                  /\ sw_pending' = FALSE
                  /\ IF sw_pending THEN sw_open' = FALSE ELSE UNCHANGED sw_open
              ELSE
                  \* Error: finish_agent_switch(Some(err)) re-opens switcher only if sw_pending /\ term_exists
                  /\ sw_pending' = FALSE
                  /\ IF sw_pending THEN sw_open' = term_exists ELSE UNCHANGED sw_open
                  /\ UNCHANGED <<term_exists, term_title, term_visible, term_focused, term_focused_flag,
                                 term_fullscreen, term_prefix, sw_previous>>
          ELSE
              \* External window attach
              /\ sw_pending' = FALSE
              /\ IF sw_pending THEN sw_open' = (~ok /\ term_exists) ELSE UNCHANGED sw_open
              /\ UNCHANGED <<term_exists, term_title, term_visible, term_focused, term_focused_flag,
                             term_fullscreen, term_prefix, sw_previous>>
    /\ UNCHANGED live_agents

\* Press Alt-a to open AgentSwitcher (agent_switcher.rs:22)
OpenSwitcher ==
    /\ ~sw_open
    /\ TermOpen
    /\ sw_open' = TRUE
    /\ UNCHANGED <<term_exists, term_title, term_visible, term_focused, term_focused_flag,
                   term_fullscreen, term_prefix, attach_req, window_req,
                   sw_pending, sw_previous, live_agents>>

\* Confirm selection in AgentSwitcher (agent_switcher.rs:77-84)
ConfirmSwitcher(a) ==
    /\ sw_open
    /\ a \in live_agents
    /\ attach_req' = a
    /\ window_req' = FALSE
    /\ sw_open' = FALSE
    /\ sw_pending' = TRUE
    /\ UNCHANGED <<term_exists, term_title, term_visible, term_focused, term_focused_flag,
                   term_fullscreen, term_prefix, sw_previous, live_agents>>

\* Hide agent terminal via Ctrl-] h or Alt-r (agent_terminal.rs:733, 850)
HideTerminal ==
    /\ TermOpen
    /\ ~sw_open
    /\ term_visible' = FALSE
    /\ term_prefix' = FALSE
    /\ term_focused' = FALSE
    /\ term_focused_flag' = FALSE
    /\ UNCHANGED <<term_exists, term_title, term_fullscreen,
                   attach_req, window_req, sw_open, sw_pending, sw_previous, live_agents>>

\* Reopen hidden terminal via Ctrl-] (agent_terminal.rs:788-791)
ReopenTerminal ==
    /\ term_exists /\ ~term_visible /\ ~sw_open
    /\ term_visible' = TRUE
    /\ term_prefix' = FALSE
    /\ term_focused' = TRUE
    /\ term_focused_flag' = TRUE
    /\ UNCHANGED <<term_exists, term_title, term_fullscreen,
                   attach_req, window_req, sw_open, sw_pending, sw_previous, live_agents>>

\* Embedded terminal child process exits during tick (poll_agent_terminal)
TerminalChildExits ==
    /\ term_exists
    /\ term_exists' = FALSE
    /\ term_title' = None
    /\ term_visible' = FALSE
    /\ term_focused' = FALSE
    /\ term_focused_flag' = FALSE
    /\ term_fullscreen' = FALSE
    /\ term_prefix' = FALSE
    /\ sw_open' = FALSE
    /\ UNCHANGED <<attach_req, window_req, sw_pending, sw_previous, live_agents>>

\* Background cleanup stops a merged PR's agent (run_agent.rs:281-286)
CleanupMergedAgent(a) ==
    /\ a \in live_agents
    /\ live_agents' = live_agents \ {a}
    /\ IF attach_req = a THEN
           /\ attach_req' = None
           /\ sw_pending' = FALSE
       ELSE
           /\ UNCHANGED <<attach_req, sw_pending>>
    /\ UNCHANGED <<term_exists, term_title, term_visible, term_focused, term_focused_flag,
                   term_fullscreen, term_prefix, window_req, sw_open, sw_previous>>

Next ==
    \/ \E a \in Agents, w \in BOOLEAN : RequestAttach(a, w)
    \/ \E ok \in BOOLEAN : ProcessAttach(ok)
    \/ OpenSwitcher
    \/ \E a \in Agents : ConfirmSwitcher(a)
    \/ HideTerminal
    \/ ReopenTerminal
    \/ TerminalChildExits
    \/ \E a \in Agents : CleanupMergedAgent(a)

Spec == Init /\ [][Next]_vars

------------------------------------------------------------------------
(* Safety Invariants *)
------------------------------------------------------------------------

\* 1. AgentTerminal.focused and AgentTerminal.focused_flag stay in sync!
InvFocusedFieldsSynced == term_exists => (term_focused = term_focused_flag)

\* 2. Switcher pending flag always has a matching attach_background_agent request in flight
InvSwitcherPendingHasAttachReq == sw_pending => (attach_req # None)

\* 3. Switcher popup is only open when an agent terminal exists
InvSwitcherHasTerminal == sw_open => term_exists

========================================================================
