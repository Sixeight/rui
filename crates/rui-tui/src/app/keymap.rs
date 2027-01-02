use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PaletteKey {
    pub(crate) code: KeyCode,
    pub(crate) modifiers: KeyModifiers,
}

impl PaletteKey {
    pub(crate) const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self { code, modifiers }
    }

    pub(crate) fn into_key_event(self) -> KeyEvent {
        KeyEvent::new(self.code, self.modifiers)
    }
}

const fn pk(ch: char) -> PaletteKey {
    PaletteKey::new(KeyCode::Char(ch), KeyModifiers::NONE)
}

const fn pk_ctrl(ch: char) -> PaletteKey {
    PaletteKey::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

const fn pk_alt(ch: char) -> PaletteKey {
    PaletteKey::new(KeyCode::Char(ch), KeyModifiers::ALT)
}

const fn pk_code(code: KeyCode) -> PaletteKey {
    PaletteKey::new(code, KeyModifiers::NONE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum KeymapContext {
    List,
    AgentList,
    ReviewFileList,
    ReviewDiffContent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PendingPrefix {
    Filter,
    Jump,
    View,
    Agent,
    Fold,
    Yank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayState {
    TaskLog,
    AgentMessages,
    Help,
    ListActions,
    LabelEditor,
    Sections,
    FetchRemote,
    CommentList,
    CiPopup,
    ReactionSelector,
    UrlSelector,
    DefinitionSelector,
    MovedComparison,
    ReferenceSelector,
    SymbolOutline,
    GlobalSearch,
    CommentEditing,
    ReviewSummary,
    DraftConfirm,
    CloseConfirm,
    BackgroundAgentStopConfirm,
    LeaveReviewConfirm,
    RerequestConfirm,
    MergePopup,
    SubmitPopup,
    CommitSelector,
    LineCommitPopup,
    UrlInput,
    AgentInstruction,
    AgentList,
    DiffFilter,
    LanguageFilter,
    DraftFilter,
    OwnerFilter,
    CiFilter,
    AttentionFilter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyHint {
    pub(crate) keys: &'static str,
    pub(crate) desc: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum HelpCategory {
    Navigate,
    Code,
    Filter,
    Display,
    Review,
    Pr,
    PrsAndSections,
    CopyAndTools,
    Agents,
    App,
    Symbols,
}

impl HelpCategory {
    pub(crate) fn tab_label(self) -> &'static str {
        match self {
            Self::Navigate => "Move",
            Self::Code => "Code",
            Self::Filter => "Filter",
            Self::Display => "Views",
            Self::Review => "Review",
            Self::Pr => "PR",
            Self::PrsAndSections => "PRs",
            Self::CopyAndTools => "Copy",
            Self::Agents => "Agents",
            Self::App => "App",
            Self::Symbols => "Symbols",
        }
    }

    pub(crate) fn section_title(self, context: KeymapContext) -> &'static str {
        match self {
            Self::Navigate => match context {
                KeymapContext::List => "Navigate & Open",
                KeymapContext::AgentList => "Navigate & Inspect",
                KeymapContext::ReviewFileList => "Navigate Files & PRs",
                KeymapContext::ReviewDiffContent => "Navigate Diff & Files",
            },
            Self::Code => "Code Navigation",
            Self::Filter => match context {
                KeymapContext::List => "Search, Filter & Sort",
                _ => "Search, Filter & Display",
            },
            Self::Display => "Views & Folding",
            Self::Review => "Review & Comments",
            Self::Pr => "PR Actions",
            Self::PrsAndSections => "PR & Section Actions",
            Self::CopyAndTools => "Copy & External Tools",
            Self::Agents => "Agents",
            Self::App => "App & Logs",
            Self::Symbols => "Symbols & Commit Types",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelpScope {
    Always,
    GitHubOnly,
    LocalOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HelpEntry {
    pub(crate) category: HelpCategory,
    pub(crate) keys: &'static str,
    pub(crate) desc: &'static str,
    pub(crate) keywords: &'static str,
    pub(crate) scope: HelpScope,
    pub(crate) command: Option<&'static [PaletteKey]>,
}

impl HelpEntry {
    const fn with_command(mut self, command: &'static [PaletteKey]) -> Self {
        self.command = Some(command);
        self
    }
}

const fn entry(
    category: HelpCategory,
    keys: &'static str,
    desc: &'static str,
    keywords: &'static str,
) -> HelpEntry {
    HelpEntry {
        category,
        keys,
        desc,
        keywords,
        scope: HelpScope::Always,
        command: None,
    }
}

const fn gh_entry(
    category: HelpCategory,
    keys: &'static str,
    desc: &'static str,
    keywords: &'static str,
) -> HelpEntry {
    HelpEntry {
        category,
        keys,
        desc,
        keywords,
        scope: HelpScope::GitHubOnly,
        command: None,
    }
}

const fn local_entry(
    category: HelpCategory,
    keys: &'static str,
    desc: &'static str,
    keywords: &'static str,
) -> HelpEntry {
    HelpEntry {
        category,
        keys,
        desc,
        keywords,
        scope: HelpScope::LocalOnly,
        command: None,
    }
}

pub(crate) const ROOT_AGENT_LIST: [KeyHint; 7] = [
    KeyHint {
        keys: "j/k",
        desc: "move",
    },
    KeyHint {
        keys: "Enter",
        desc: "open",
    },
    KeyHint {
        keys: "n",
        desc: "start",
    },
    KeyHint {
        keys: "v",
        desc: "preview",
    },
    KeyHint {
        keys: "/",
        desc: "search",
    },
    KeyHint {
        keys: "Tab",
        desc: "PRs",
    },
    KeyHint {
        keys: "?",
        desc: "help",
    },
];

pub(crate) const ROOT_AGENT_WORKTREES: [KeyHint; 6] = [
    KeyHint {
        keys: "j/k",
        desc: "move",
    },
    KeyHint {
        keys: "Enter",
        desc: "start",
    },
    KeyHint {
        keys: "N",
        desc: "new",
    },
    KeyHint {
        keys: "Tab",
        desc: "PRs",
    },
    KeyHint {
        keys: "Esc",
        desc: "back",
    },
    KeyHint {
        keys: "?",
        desc: "help",
    },
];

const HELP_AGENT_LIST: &[HelpEntry] = &[
    // Navigate & Inspect
    entry(
        HelpCategory::Navigate,
        "j / k",
        "Move selection up / down",
        "up down cursor arrow next prev",
    ),
    entry(
        HelpCategory::Navigate,
        "Enter",
        "Attach to selected Agent (or start in worktree)",
        "open terminal focus",
    )
    .with_command(&[pk_code(KeyCode::Enter)]),
    entry(
        HelpCategory::Navigate,
        "/",
        "Search Agents by text",
        "find filter query",
    )
    .with_command(&[pk('/')]),
    entry(
        HelpCategory::Navigate,
        "v",
        "Toggle Agent output & worktree preview",
        "details diff changes",
    )
    .with_command(&[pk('v')]),
    entry(
        HelpCategory::Navigate,
        "Tab / Esc",
        "Return to PR list",
        "prs back close",
    )
    .with_command(&[pk_code(KeyCode::Tab)]),
    // Agents
    entry(
        HelpCategory::Agents,
        "n",
        "Start Agent in an existing worktree",
        "new launch claude",
    )
    .with_command(&[pk('n')]),
    entry(
        HelpCategory::Agents,
        "N",
        "Create a new worktree and start an Agent",
        "branch worktree new",
    )
    .with_command(&[pk('N')]),
    entry(
        HelpCategory::Agents,
        "R",
        "Start or attach repo Agent",
        "repository assistant",
    )
    .with_command(&[pk('R')]),
    entry(
        HelpCategory::Agents,
        "d",
        "Detach window-attached Agent back to background",
        "background window",
    )
    .with_command(&[pk('d')]),
    entry(
        HelpCategory::Agents,
        "x",
        "Stop or remove selected Agent",
        "kill delete remove",
    )
    .with_command(&[pk('x')]),
    entry(
        HelpCategory::Agents,
        "r",
        "Refresh Agent sessions & details",
        "reload sync",
    )
    .with_command(&[pk('r')]),
    entry(
        HelpCategory::Agents,
        "H",
        "View Agent notification history",
        "messages alerts notify",
    )
    .with_command(&[pk('H')]),
    // App & Logs
    entry(
        HelpCategory::App,
        "E",
        "Open error log",
        "errors history diagnostics",
    )
    .with_command(&[pk('E')]),
    entry(
        HelpCategory::App,
        "L",
        "Open background task log",
        "tasks activity debug",
    )
    .with_command(&[pk('L')]),
    entry(HelpCategory::App, "?", "Toggle this help", "shortcuts keys"),
    entry(
        HelpCategory::App,
        "q / Esc",
        "Back to PR list (Q quits app)",
        "exit close",
    )
    .with_command(&[pk('q')]),
];

const ROOT_LIST: [KeyHint; 7] = [
    KeyHint {
        keys: "j/k",
        desc: "move",
    },
    KeyHint {
        keys: "Enter/l",
        desc: "open",
    },
    KeyHint {
        keys: "Tab",
        desc: "agents",
    },
    KeyHint {
        keys: "/",
        desc: "search",
    },
    KeyHint {
        keys: "f",
        desc: "filter",
    },
    KeyHint {
        keys: "a",
        desc: "actions",
    },
    KeyHint {
        keys: "?",
        desc: "help",
    },
];

const ROOT_REVIEW_FILE_LIST: [KeyHint; 10] = [
    KeyHint {
        keys: "j/k",
        desc: "move",
    },
    KeyHint {
        keys: "Enter/l",
        desc: "diff",
    },
    KeyHint {
        keys: "h/q",
        desc: "back",
    },
    KeyHint {
        keys: "f",
        desc: "filter",
    },
    KeyHint {
        keys: "g",
        desc: "go",
    },
    KeyHint {
        keys: "v",
        desc: "view",
    },
    KeyHint {
        keys: "a",
        desc: "actions",
    },
    KeyHint {
        keys: "c",
        desc: "comment",
    },
    KeyHint {
        keys: "R",
        desc: "review",
    },
    KeyHint {
        keys: "?",
        desc: "help",
    },
];

const ROOT_REVIEW_DIFF: [KeyHint; 10] = [
    KeyHint {
        keys: "j/k",
        desc: "move",
    },
    KeyHint {
        keys: "Tab/S-Tab",
        desc: "file",
    },
    KeyHint {
        keys: "h/q",
        desc: "back",
    },
    KeyHint {
        keys: "f",
        desc: "filter",
    },
    KeyHint {
        keys: "g",
        desc: "go",
    },
    KeyHint {
        keys: "v",
        desc: "view",
    },
    KeyHint {
        keys: "a",
        desc: "actions",
    },
    KeyHint {
        keys: "c",
        desc: "comment",
    },
    KeyHint {
        keys: "R",
        desc: "review",
    },
    KeyHint {
        keys: "?",
        desc: "help",
    },
];

const HELP_LIST: &[HelpEntry] = &[
    // Navigate & Open
    entry(
        HelpCategory::Navigate,
        "j / k",
        "Move selection up / down",
        "up down cursor arrow next prev",
    ),
    entry(
        HelpCategory::Navigate,
        "Ctrl-d / Ctrl-u",
        "Scroll half page",
        "page down up",
    ),
    entry(
        HelpCategory::Navigate,
        "Ctrl-f/b PgDn/Up",
        "Scroll full page",
        "pagedown pageup",
    ),
    entry(
        HelpCategory::Navigate,
        "gg / G  Home/End",
        "Jump to top / bottom",
        "first last start end",
    ),
    entry(
        HelpCategory::Navigate,
        "← / →",
        "Scroll table horizontally",
        "left right pan columns",
    ),
    entry(
        HelpCategory::Navigate,
        "} / {",
        "Jump to next / previous section",
        "group header",
    ),
    entry(
        HelpCategory::Navigate,
        "Enter / l",
        "Open PR review (or toggle section)",
        "diff inspect fold",
    )
    .with_command(&[pk_code(KeyCode::Enter)]),
    entry(
        HelpCategory::Navigate,
        "o",
        "Open PR (or marked PRs) in browser",
        "web github url link",
    )
    .with_command(&[pk('o')]),
    entry(
        HelpCategory::Navigate,
        "O",
        "Open any PR by URL or number",
        "fetch load link",
    )
    .with_command(&[pk('O')]),
    // Search, Filter & Sort
    entry(
        HelpCategory::Filter,
        "/",
        "Search PRs by text",
        "find filter query",
    )
    .with_command(&[pk('/')]),
    entry(
        HelpCategory::Filter,
        "fa",
        "Filter by attention",
        "actionable ready waiting parked",
    )
    .with_command(&[pk('f'), pk('a')]),
    entry(
        HelpCategory::Filter,
        "fd",
        "Filter drafts",
        "open ready wip",
    )
    .with_command(&[pk('f'), pk('d')]),
    entry(
        HelpCategory::Filter,
        "fo",
        "Filter by owner",
        "mine requested involved author",
    )
    .with_command(&[pk('f'), pk('o')]),
    entry(
        HelpCategory::Filter,
        "fc",
        "Filter by CI status",
        "checks passed failed pending",
    )
    .with_command(&[pk('f'), pk('c')]),
    entry(
        HelpCategory::Filter,
        "fm",
        "Hide / show muted PRs",
        "mute silenced",
    )
    .with_command(&[pk('f'), pk('m')]),
    entry(
        HelpCategory::Filter,
        "fh",
        "Toggle my PR history (merged / closed)",
        "past archive mine",
    )
    .with_command(&[pk('f'), pk('h')]),
    entry(
        HelpCategory::Filter,
        "fs / fS",
        "Change sort field / direction",
        "order ascending descending",
    )
    .with_command(&[pk('f'), pk('s')]),
    // PR & Section Actions
    entry(
        HelpCategory::PrsAndSections,
        "Space",
        "Select / mark PR for batch actions",
        "multi check toggle",
    )
    .with_command(&[pk(' ')]),
    entry(
        HelpCategory::PrsAndSections,
        "a",
        "Open PR or section actions menu",
        "menu batch rename delete stop agent labels",
    )
    .with_command(&[pk('a')]),
    gh_entry(
        HelpCategory::PrsAndSections,
        "#",
        "Edit PR labels",
        "label tag add remove",
    )
    .with_command(&[pk('#')]),
    entry(
        HelpCategory::PrsAndSections,
        "d",
        "Toggle draft / ready (or marked PRs)",
        "wip convert",
    )
    .with_command(&[pk('d')]),
    entry(
        HelpCategory::PrsAndSections,
        "!",
        "Merge PR (or marked PRs)",
        "auto-merge squash rebase stack",
    )
    .with_command(&[pk('!')]),
    entry(
        HelpCategory::PrsAndSections,
        "x",
        "Close PR",
        "delete cancel",
    )
    .with_command(&[pk('x')]),
    entry(
        HelpCategory::PrsAndSections,
        "e",
        "Mute / unmute PR (or marked PRs)",
        "hide ignore silence",
    )
    .with_command(&[pk('e')]),
    entry(
        HelpCategory::PrsAndSections,
        "m",
        "Move PR to / from section",
        "later group defer ungrouped",
    )
    .with_command(&[pk('m')]),
    entry(
        HelpCategory::PrsAndSections,
        "zf",
        "Fold / unfold section",
        "collapse expand group",
    )
    .with_command(&[pk('z'), pk('f')]),
    entry(
        HelpCategory::PrsAndSections,
        "zM / zR",
        "Fold / unfold all sections",
        "collapse expand all groups",
    ),
    entry(
        HelpCategory::PrsAndSections,
        "S",
        "Open section manager",
        "sections organize create rename",
    )
    .with_command(&[pk('S')]),
    entry(
        HelpCategory::PrsAndSections,
        "J / K",
        "Reorder focused section up / down",
        "move section order",
    ),
    // Copy & External Tools
    entry(
        HelpCategory::CopyAndTools,
        "yy",
        "Copy PR reference (owner/repo#N)",
        "yank clipboard",
    )
    .with_command(&[pk('y'), pk('y')]),
    entry(
        HelpCategory::CopyAndTools,
        "yn",
        "Copy PR number",
        "yank clipboard id",
    )
    .with_command(&[pk('y'), pk('n')]),
    entry(
        HelpCategory::CopyAndTools,
        "yu",
        "Copy PR URL",
        "yank clipboard link",
    )
    .with_command(&[pk('y'), pk('u')]),
    entry(
        HelpCategory::CopyAndTools,
        "yb",
        "Copy branch name",
        "yank clipboard git ref",
    )
    .with_command(&[pk('y'), pk('b')]),
    entry(
        HelpCategory::CopyAndTools,
        "gf",
        "Open PR worktree in editor",
        "checkout vim nvim code",
    )
    .with_command(&[pk('g'), pk('f')]),
    entry(
        HelpCategory::CopyAndTools,
        "gt",
        "Open PR worktree in terminal",
        "shell tmux rex pane",
    )
    .with_command(&[pk('g'), pk('t')]),
    // Agents
    entry(
        HelpCategory::Agents,
        "Tab / bl",
        "Open Agent list",
        "claude ai background sessions",
    )
    .with_command(&[pk('b'), pk('l')]),
    entry(
        HelpCategory::Agents,
        "ba",
        "Start or attach PR background Agent",
        "claude ai session worktree",
    )
    .with_command(&[pk('b'), pk('a')]),
    entry(
        HelpCategory::Agents,
        "bw",
        "Open PR Agent in multiplexer window",
        "claude tmux rex window",
    )
    .with_command(&[pk('b'), pk('w')]),
    entry(
        HelpCategory::Agents,
        "Alt-r / br",
        "Toggle repo Agent",
        "claude ai repository assistant",
    )
    .with_command(&[pk('b'), pk('r')]),
    entry(
        HelpCategory::Agents,
        "bp",
        "Run one-shot repo Agent",
        "claude ai repository assistant prompt once",
    )
    .with_command(&[pk('b'), pk('p')]),
    entry(
        HelpCategory::Agents,
        "bm",
        "Send prompt with screen context to running Agent",
        "claude ai message prompt context send",
    )
    .with_command(&[pk('b'), pk('m')]),
    entry(
        HelpCategory::Agents,
        "H / bh",
        "View Agent notification history",
        "messages alerts notify",
    )
    .with_command(&[pk('b'), pk('h')]),
    entry(
        HelpCategory::Agents,
        "F6 / Ctrl-\\",
        "Switch focus between rui and Agent panel (Shift-Esc / Alt-h back)",
        "claude terminal pane focus back escape",
    )
    .with_command(&[pk_code(KeyCode::F(6))]),
    entry(
        HelpCategory::Agents,
        "Ctrl-]",
        "Agent panel menu (h hide, z zoom, a switch, r repo, l list) / reopen",
        "claude terminal close toggle hide prefix",
    )
    .with_command(&[pk_ctrl(']')]),
    entry(
        HelpCategory::Agents,
        "Ctrl-] z",
        "Toggle Agent panel split / fullscreen (also Ctrl-6)",
        "claude terminal zoom maximize ctrl-6",
    )
    .with_command(&[pk_ctrl('6')]),
    entry(
        HelpCategory::Agents,
        "Ctrl-] a",
        "Switch active Agent when panel open (also Alt-a)",
        "claude switcher alt-a",
    )
    .with_command(&[pk_alt('a')]),
    // App & Logs
    entry(
        HelpCategory::App,
        "Ctrl-r",
        "Refresh PR list",
        "reload fetch sync",
    )
    .with_command(&[pk_ctrl('r')]),
    entry(
        HelpCategory::App,
        "E",
        "Open error log",
        "errors history diagnostics",
    )
    .with_command(&[pk('E')]),
    entry(
        HelpCategory::App,
        "L",
        "Open background task log",
        "tasks activity debug",
    )
    .with_command(&[pk('L')]),
    entry(HelpCategory::App, "?", "Toggle this help", "shortcuts keys"),
    entry(
        HelpCategory::App,
        "q / Ctrl-c",
        "Quit (Q quits immediately)",
        "exit close",
    )
    .with_command(&[pk('q')]),
];

const HELP_REVIEW_FILE_LIST: &[HelpEntry] = &[
    // Navigate Files & PRs
    entry(
        HelpCategory::Navigate,
        "j / k",
        "Move file selection up / down",
        "up down cursor arrow",
    ),
    entry(
        HelpCategory::Navigate,
        "Ctrl-d / Ctrl-u",
        "Scroll half page",
        "page down up",
    ),
    entry(
        HelpCategory::Navigate,
        "Ctrl-f/b PgDn/Up",
        "Scroll full page",
        "pagedown pageup",
    ),
    entry(
        HelpCategory::Navigate,
        "gg / G  Home/End",
        "Jump to top / bottom",
        "first last start end",
    ),
    entry(
        HelpCategory::Navigate,
        "J / K",
        "Scroll diff preview half page",
        "preview down up",
    ),
    entry(
        HelpCategory::Navigate,
        "Enter / l",
        "Focus diff (or expand directory)",
        "open file code",
    )
    .with_command(&[pk_code(KeyCode::Enter)]),
    gh_entry(
        HelpCategory::Navigate,
        "h / q",
        "Back to PR list",
        "return leave exit",
    )
    .with_command(&[pk('q')]),
    local_entry(HelpCategory::Navigate, "q", "Quit", "exit close").with_command(&[pk('q')]),
    entry(
        HelpCategory::Navigate,
        "u / gu",
        "Jump to next unviewed file",
        "unread remaining",
    )
    .with_command(&[pk('u')]),
    entry(
        HelpCategory::Navigate,
        "T",
        "Switch between implementation and test file",
        "counterpart spec jump",
    )
    .with_command(&[pk('T')]),
    entry(
        HelpCategory::Navigate,
        "gs",
        "Open symbol outline",
        "functions structs classes methods code",
    )
    .with_command(&[pk('g'), pk('s')]),
    entry(
        HelpCategory::Navigate,
        "g< / g>",
        "Previous / next commit diff",
        "commit walkthrough step history",
    ),
    gh_entry(
        HelpCategory::Navigate,
        "Ctrl-n / Ctrl-p",
        "Next / previous PR in list",
        "switch pr",
    ),
    gh_entry(
        HelpCategory::Navigate,
        "g[ / g]",
        "Previous / next stacked PR",
        "stack parent child",
    ),
    // Views & Folding
    entry(
        HelpCategory::Display,
        "i / vi",
        "Toggle PR overview panel",
        "overview description conversation info",
    )
    .with_command(&[pk('i')]),
    gh_entry(
        HelpCategory::Display,
        "vc",
        "Open CI checks",
        "status build test workflow rerun log",
    )
    .with_command(&[pk('v'), pk('c')]),
    entry(
        HelpCategory::Display,
        "t / vt",
        "Open comments (inline & PR)",
        "threads discussions pr reviews activity",
    )
    .with_command(&[pk('t')]),
    entry(
        HelpCategory::Display,
        "vl",
        "Select / inspect commits",
        "commit list filter sha",
    )
    .with_command(&[pk('v'), pk('l')]),
    entry(
        HelpCategory::Display,
        "vm",
        "Toggle Markdown source / preview",
        "render raw description",
    )
    .with_command(&[pk('v'), pk('m')]),
    entry(
        HelpCategory::Display,
        "vw",
        "Toggle diff line wrap",
        "soft wrap long lines horizontal",
    )
    .with_command(&[pk('v'), pk('w')]),
    entry(
        HelpCategory::Display,
        "vr",
        "Toggle side-by-side connector ribbons",
        "ribbons cells wedges classic divider gutter",
    )
    .with_command(&[pk('v'), pk('r')]),
    entry(
        HelpCategory::Display,
        "vx",
        "Toggle smart / raw lockfile diff",
        "lockfile cargo package-lock go.sum dependency delta",
    )
    .with_command(&[pk('v'), pk('x')]),
    entry(
        HelpCategory::Display,
        "s",
        "Toggle file list sidebar",
        "hide show pane tree",
    )
    .with_command(&[pk('s')]),
    entry(
        HelpCategory::Display,
        "zf",
        "Fold / unfold directory",
        "collapse expand folder",
    )
    .with_command(&[pk('z'), pk('f')]),
    entry(
        HelpCategory::Display,
        "zM / zR",
        "Fold / unfold all directories",
        "collapse expand all folders",
    ),
    // Search, Filter & Display
    entry(
        HelpCategory::Filter,
        "/",
        "Filter files by path",
        "search find filename",
    )
    .with_command(&[pk('/')]),
    entry(
        HelpCategory::Filter,
        "ff",
        "Switch file list view (categories / flat)",
        "view mode tree group",
    )
    .with_command(&[pk('f'), pk('f')]),
    entry(
        HelpCategory::Filter,
        "fv",
        "Hide / show viewed files",
        "filter unread",
    )
    .with_command(&[pk('f'), pk('v')]),
    entry(
        HelpCategory::Filter,
        "fg",
        "Hide / show generated files",
        "filter lockfile noise",
    )
    .with_command(&[pk('f'), pk('g')]),
    entry(
        HelpCategory::Filter,
        "ft",
        "Filter by file type (All / Impl / Tests)",
        "category test source",
    )
    .with_command(&[pk('f'), pk('t')]),
    entry(
        HelpCategory::Filter,
        "fl",
        "Filter by language",
        "rust typescript python go",
    )
    .with_command(&[pk('f'), pk('l')]),
    entry(
        HelpCategory::Filter,
        "fs / fS",
        "Change file sort field / direction",
        "order path size",
    )
    .with_command(&[pk('f'), pk('s')]),
    entry(
        HelpCategory::Filter,
        "fc",
        "Toggle inline comments",
        "hide show line comments",
    )
    .with_command(&[pk('f'), pk('c')]),
    entry(
        HelpCategory::Filter,
        "fr",
        "Hide / show resolved comments",
        "filter outdated minimized",
    )
    .with_command(&[pk('f'), pk('r')]),
    entry(
        HelpCategory::Filter,
        "p / fp",
        "Toggle unified / side-by-side diff",
        "split layout view mode",
    )
    .with_command(&[pk('p')]),
    entry(
        HelpCategory::Filter,
        "w / fw",
        "Ignore whitespace changes",
        "spaces indent diff",
    )
    .with_command(&[pk('w')]),
    entry(
        HelpCategory::Filter,
        "W / fW",
        "Show / hide trailing whitespace",
        "spaces visible",
    )
    .with_command(&[pk('W')]),
    local_entry(
        HelpCategory::Filter,
        "fb",
        "Switch local diff base",
        "git head branch merge-base working tree",
    )
    .with_command(&[pk('f'), pk('b')]),
    // Review & Comments
    entry(
        HelpCategory::Review,
        "e",
        "Mark file as viewed and advance",
        "done check read seen",
    )
    .with_command(&[pk('e')]),
    entry(
        HelpCategory::Review,
        "c",
        "Add file or PR comment",
        "new note feedback",
    )
    .with_command(&[pk('c')]),
    entry(
        HelpCategory::Review,
        "R",
        "Start review",
        "submit pending publish",
    )
    .with_command(&[pk('R')]),
    entry(
        HelpCategory::Review,
        "D",
        "Discard pending review",
        "cancel drop clear",
    )
    .with_command(&[pk('D')]),
    gh_entry(
        HelpCategory::Review,
        "A",
        "Approve PR",
        "lgtm review accept",
    )
    .with_command(&[pk('A')]),
    // PR Actions
    gh_entry(
        HelpCategory::Pr,
        "a",
        "Open PR actions menu",
        "menu actions pr",
    )
    .with_command(&[pk('a')]),
    entry(
        HelpCategory::Pr,
        "o",
        "Open PR or links in browser",
        "web github url target",
    )
    .with_command(&[pk('o')]),
    gh_entry(
        HelpCategory::Pr,
        "d",
        "Toggle draft / ready for review",
        "wip convert",
    )
    .with_command(&[pk('d')]),
    gh_entry(
        HelpCategory::Pr,
        "!",
        "Merge PR",
        "auto-merge squash rebase stack",
    )
    .with_command(&[pk('!')]),
    gh_entry(HelpCategory::Pr, "x", "Close PR", "delete cancel").with_command(&[pk('x')]),
    gh_entry(
        HelpCategory::Pr,
        "@",
        "Re-request reviewers",
        "review request ping",
    )
    .with_command(&[pk('@')]),
    gh_entry(
        HelpCategory::Pr,
        "#",
        "Edit PR labels",
        "label tag add remove",
    )
    .with_command(&[pk('#')]),
    // Copy & External Tools
    entry(
        HelpCategory::CopyAndTools,
        "yy",
        "Copy file path",
        "yank clipboard",
    )
    .with_command(&[pk('y'), pk('y')]),
    gh_entry(
        HelpCategory::CopyAndTools,
        "yn",
        "Copy PR number",
        "yank clipboard id",
    )
    .with_command(&[pk('y'), pk('n')]),
    gh_entry(
        HelpCategory::CopyAndTools,
        "yu",
        "Copy PR URL",
        "yank clipboard link",
    )
    .with_command(&[pk('y'), pk('u')]),
    entry(
        HelpCategory::CopyAndTools,
        "yb",
        "Copy branch name",
        "yank clipboard git ref",
    )
    .with_command(&[pk('y'), pk('b')]),
    entry(
        HelpCategory::CopyAndTools,
        "gf",
        "Open file in editor",
        "checkout vim nvim code",
    )
    .with_command(&[pk('g'), pk('f')]),
    entry(
        HelpCategory::CopyAndTools,
        "gt",
        "Open worktree in terminal",
        "shell tmux rex pane",
    )
    .with_command(&[pk('g'), pk('t')]),
    // Agents
    gh_entry(
        HelpCategory::Agents,
        "bl",
        "Open Agent list",
        "claude ai background sessions",
    )
    .with_command(&[pk('b'), pk('l')]),
    gh_entry(
        HelpCategory::Agents,
        "ba",
        "Start or attach PR background Agent",
        "claude ai session worktree",
    )
    .with_command(&[pk('b'), pk('a')]),
    local_entry(
        HelpCategory::Agents,
        "ba",
        "Open Agent in worktree terminal",
        "claude ai session",
    )
    .with_command(&[pk('b'), pk('a')]),
    gh_entry(
        HelpCategory::Agents,
        "bw",
        "Open PR Agent in multiplexer window",
        "claude tmux rex window",
    )
    .with_command(&[pk('b'), pk('w')]),
    gh_entry(
        HelpCategory::Agents,
        "Alt-r / br",
        "Toggle repo Agent",
        "claude ai repository assistant",
    )
    .with_command(&[pk('b'), pk('r')]),
    gh_entry(
        HelpCategory::Agents,
        "bp",
        "Run one-shot repo Agent",
        "claude ai repository assistant prompt once",
    )
    .with_command(&[pk('b'), pk('p')]),
    entry(
        HelpCategory::Agents,
        "bm",
        "Send prompt with screen context to running Agent",
        "claude ai message prompt context lines send",
    )
    .with_command(&[pk('b'), pk('m')]),
    gh_entry(
        HelpCategory::Agents,
        "H / bh",
        "View Agent notification history",
        "messages alerts notify",
    )
    .with_command(&[pk('b'), pk('h')]),
    gh_entry(
        HelpCategory::Agents,
        "bs",
        "Summarize PR description",
        "summary ai overview",
    )
    .with_command(&[pk('b'), pk('s')]),
    gh_entry(
        HelpCategory::Agents,
        "F6 / Ctrl-\\",
        "Switch focus between rui and Agent panel (Shift-Esc / Alt-h back)",
        "claude terminal pane focus back escape",
    )
    .with_command(&[pk_code(KeyCode::F(6))]),
    gh_entry(
        HelpCategory::Agents,
        "Ctrl-]",
        "Agent panel menu (h hide, z zoom, a switch, r repo, l list) / reopen",
        "claude terminal close toggle hide prefix",
    )
    .with_command(&[pk_ctrl(']')]),
    gh_entry(
        HelpCategory::Agents,
        "Ctrl-] z",
        "Toggle Agent panel split / fullscreen (also Ctrl-6)",
        "claude terminal zoom maximize ctrl-6",
    )
    .with_command(&[pk_ctrl('6')]),
    gh_entry(
        HelpCategory::Agents,
        "Ctrl-] a",
        "Switch active Agent when panel open (also Alt-a)",
        "claude switcher alt-a",
    )
    .with_command(&[pk_alt('a')]),
    // App & Logs
    entry(
        HelpCategory::App,
        "Ctrl-r",
        "Refresh PR diff & comments",
        "reload fetch sync",
    )
    .with_command(&[pk_ctrl('r')]),
    entry(
        HelpCategory::App,
        "E",
        "Open error log",
        "errors history diagnostics",
    )
    .with_command(&[pk('E')]),
    entry(
        HelpCategory::App,
        "L",
        "Open background task log",
        "tasks activity debug",
    )
    .with_command(&[pk('L')]),
    entry(HelpCategory::App, "?", "Toggle this help", "shortcuts keys"),
    entry(HelpCategory::App, "Q / Ctrl-c", "Quit app", "exit close").with_command(&[pk('Q')]),
];

const HELP_REVIEW_DIFF: &[HelpEntry] = &[
    // Navigate Diff & Files
    entry(
        HelpCategory::Navigate,
        "j / k",
        "Move cursor up / down",
        "up down line arrow",
    ),
    entry(
        HelpCategory::Navigate,
        "Ctrl-d / Ctrl-u",
        "Scroll half page",
        "page down up",
    ),
    entry(
        HelpCategory::Navigate,
        "Ctrl-f/b PgDn/Up",
        "Scroll full page",
        "pagedown pageup",
    ),
    entry(
        HelpCategory::Navigate,
        "gg/[n]G Home/End",
        "Jump to top / line N / bottom",
        "first last goto line end",
    ),
    entry(
        HelpCategory::Navigate,
        "← / →",
        "Scroll diff horizontally",
        "left right pan",
    ),
    entry(
        HelpCategory::Navigate,
        "h / q / gh",
        "Back to file list",
        "return sidebar focus",
    )
    .with_command(&[pk('q')]),
    entry(
        HelpCategory::Navigate,
        "Tab / S-Tab",
        "Next / previous file",
        "switch file",
    ),
    entry(
        HelpCategory::Navigate,
        "{ / }",
        "Previous / next hunk",
        "diff chunk change block",
    ),
    entry(
        HelpCategory::Navigate,
        "( / )",
        "Previous / next important change",
        "signal high priority",
    ),
    entry(
        HelpCategory::Navigate,
        "gn / gp",
        "Next / previous change cluster",
        "logical change group",
    ),
    entry(
        HelpCategory::Navigate,
        "[ / ]",
        "Previous / next comment",
        "thread note",
    ),
    entry(
        HelpCategory::Navigate,
        "T",
        "Switch between implementation and test file",
        "counterpart spec jump",
    )
    .with_command(&[pk('T')]),
    entry(
        HelpCategory::Navigate,
        "gu",
        "Jump to next unviewed file",
        "unread remaining",
    )
    .with_command(&[pk('g'), pk('u')]),
    entry(
        HelpCategory::Navigate,
        "Ctrl-o/i  go/gO",
        "Jump back / forward in history",
        "previous next location",
    ),
    entry(
        HelpCategory::Navigate,
        "g< / g>",
        "Previous / next commit diff",
        "commit walkthrough step history",
    ),
    gh_entry(
        HelpCategory::Navigate,
        "Ctrl-n / Ctrl-p",
        "Next / previous PR in list",
        "switch pr",
    ),
    gh_entry(
        HelpCategory::Navigate,
        "g[ / g]",
        "Previous / next stacked PR",
        "stack parent child",
    ),
    // Code Navigation
    entry(
        HelpCategory::Code,
        "gd",
        "Go to definition",
        "jump symbol declaration",
    )
    .with_command(&[pk('g'), pk('d')]),
    entry(
        HelpCategory::Code,
        "gD",
        "Peek definition",
        "preview popup symbol",
    )
    .with_command(&[pk('g'), pk('D')]),
    entry(
        HelpCategory::Code,
        "gr",
        "Go to references",
        "usages callers find",
    )
    .with_command(&[pk('g'), pk('r')]),
    entry(
        HelpCategory::Code,
        "gR",
        "Peek references",
        "preview usages callers",
    )
    .with_command(&[pk('g'), pk('R')]),
    entry(
        HelpCategory::Code,
        "gs",
        "Open symbol outline",
        "functions structs classes methods",
    )
    .with_command(&[pk('g'), pk('s')]),
    entry(
        HelpCategory::Code,
        "m",
        "Jump to moved code counterpart",
        "move refactor relocated",
    )
    .with_command(&[pk('m')]),
    entry(
        HelpCategory::Code,
        "gM",
        "Compare moved code block",
        "diff moved refactor",
    )
    .with_command(&[pk('g'), pk('M')]),
    entry(
        HelpCategory::Code,
        "gb",
        "Show commit for line (blame)",
        "git blame history sha",
    )
    .with_command(&[pk('g'), pk('b')]),
    // Views & Folding
    entry(
        HelpCategory::Display,
        "i / vi",
        "Toggle PR overview panel",
        "overview description conversation info",
    )
    .with_command(&[pk('i')]),
    gh_entry(
        HelpCategory::Display,
        "vc",
        "Open CI checks",
        "status build test workflow rerun log",
    )
    .with_command(&[pk('v'), pk('c')]),
    entry(
        HelpCategory::Display,
        "t / vt",
        "Open comments (inline & PR)",
        "threads discussions pr reviews activity",
    )
    .with_command(&[pk('t')]),
    entry(
        HelpCategory::Display,
        "vl",
        "Select / inspect commits",
        "commit list filter sha",
    )
    .with_command(&[pk('v'), pk('l')]),
    entry(
        HelpCategory::Display,
        "vm",
        "Toggle Markdown source / preview",
        "render raw description",
    )
    .with_command(&[pk('v'), pk('m')]),
    entry(
        HelpCategory::Display,
        "vw",
        "Toggle diff line wrap",
        "soft wrap long lines horizontal",
    )
    .with_command(&[pk('v'), pk('w')]),
    entry(
        HelpCategory::Display,
        "vr",
        "Toggle side-by-side connector ribbons",
        "ribbons cells wedges classic divider gutter",
    )
    .with_command(&[pk('v'), pk('r')]),
    entry(
        HelpCategory::Display,
        "vx",
        "Toggle smart / raw lockfile diff",
        "lockfile cargo package-lock go.sum dependency delta",
    )
    .with_command(&[pk('v'), pk('x')]),
    entry(
        HelpCategory::Display,
        "s",
        "Toggle file list sidebar",
        "hide show pane tree",
    )
    .with_command(&[pk('s')]),
    entry(
        HelpCategory::Display,
        "zz / zt / zb",
        "Center / top / bottom cursor in viewport",
        "scroll align screen",
    ),
    entry(
        HelpCategory::Display,
        "zx / zX",
        "Expand / collapse folded context",
        "fold unfold lines details",
    ),
    entry(
        HelpCategory::Display,
        "za",
        "Toggle adaptive context folding",
        "fold context lines",
    )
    .with_command(&[pk('z'), pk('a')]),
    entry(
        HelpCategory::Display,
        "zs",
        "Toggle low-signal folding",
        "fold density noise",
    )
    .with_command(&[pk('z'), pk('s')]),
    entry(
        HelpCategory::Display,
        "zi",
        "Zoom selected conversation image",
        "media picture fullscreen",
    )
    .with_command(&[pk('z'), pk('i')]),
    // Search, Filter & Display
    entry(
        HelpCategory::Filter,
        "/",
        "Search in diff",
        "find text query",
    )
    .with_command(&[pk('/')]),
    entry(
        HelpCategory::Filter,
        "n / N",
        "Next / previous search match (across files)",
        "find repeat",
    ),
    entry(
        HelpCategory::Filter,
        "ff",
        "Switch file list view (categories / flat)",
        "view mode tree group",
    )
    .with_command(&[pk('f'), pk('f')]),
    entry(
        HelpCategory::Filter,
        "fv",
        "Hide / show viewed files",
        "filter unread",
    )
    .with_command(&[pk('f'), pk('v')]),
    entry(
        HelpCategory::Filter,
        "fg",
        "Hide / show generated files",
        "filter lockfile noise",
    )
    .with_command(&[pk('f'), pk('g')]),
    entry(
        HelpCategory::Filter,
        "ft",
        "Filter by file type (All / Impl / Tests)",
        "category test source",
    )
    .with_command(&[pk('f'), pk('t')]),
    entry(
        HelpCategory::Filter,
        "fl",
        "Filter by language",
        "rust typescript python go",
    )
    .with_command(&[pk('f'), pk('l')]),
    entry(
        HelpCategory::Filter,
        "fs / fS",
        "Change file sort field / direction",
        "order path size",
    )
    .with_command(&[pk('f'), pk('s')]),
    entry(
        HelpCategory::Filter,
        "fc",
        "Toggle inline comments",
        "hide show line comments",
    )
    .with_command(&[pk('f'), pk('c')]),
    entry(
        HelpCategory::Filter,
        "fr",
        "Hide / show resolved comments",
        "filter outdated minimized",
    )
    .with_command(&[pk('f'), pk('r')]),
    entry(
        HelpCategory::Filter,
        "p / fp",
        "Toggle unified / side-by-side diff",
        "split layout view mode",
    )
    .with_command(&[pk('p')]),
    entry(
        HelpCategory::Filter,
        "w / fw",
        "Ignore whitespace changes",
        "spaces indent diff",
    )
    .with_command(&[pk('w')]),
    entry(
        HelpCategory::Filter,
        "W / fW",
        "Show / hide trailing whitespace",
        "spaces visible",
    )
    .with_command(&[pk('W')]),
    entry(
        HelpCategory::Filter,
        "Ctrl-l",
        "Load full diff for truncated file",
        "raw large file expand",
    )
    .with_command(&[pk_ctrl('l')]),
    local_entry(
        HelpCategory::Filter,
        "fb",
        "Switch local diff base",
        "git head branch merge-base working tree",
    )
    .with_command(&[pk('f'), pk('b')]),
    // Review & Comments
    entry(
        HelpCategory::Review,
        "c / C",
        "Comment on right (new) / left (old) line",
        "new note feedback inline",
    )
    .with_command(&[pk('c')]),
    entry(
        HelpCategory::Review,
        "Space",
        "Select line range for multi-line comment",
        "visual range anchor",
    )
    .with_command(&[pk(' ')]),
    entry(
        HelpCategory::Review,
        "r",
        "Reply to comment under cursor",
        "respond thread",
    )
    .with_command(&[pk('r')]),
    gh_entry(
        HelpCategory::Review,
        "e",
        "Resolve thread / mark file viewed",
        "done check read",
    )
    .with_command(&[pk('e')]),
    local_entry(
        HelpCategory::Review,
        "e",
        "Mark file as viewed and advance",
        "done check read seen",
    )
    .with_command(&[pk('e')]),
    entry(
        HelpCategory::Review,
        "Enter",
        "Edit pending comment / toggle details / zoom image",
        "open edit fold",
    )
    .with_command(&[pk_code(KeyCode::Enter)]),
    entry(
        HelpCategory::Review,
        "Backspace / Del",
        "Delete pending comment under cursor",
        "remove draft",
    )
    .with_command(&[pk_code(KeyCode::Backspace)]),
    entry(
        HelpCategory::Review,
        "+",
        "Add reaction to comment",
        "emoji thumbs up",
    )
    .with_command(&[pk('+')]),
    gh_entry(
        HelpCategory::Review,
        "M",
        "Minimize comment",
        "hide collapse spam outdated",
    )
    .with_command(&[pk('M')]),
    entry(
        HelpCategory::Review,
        "R",
        "Start review",
        "submit pending publish",
    )
    .with_command(&[pk('R')]),
    entry(
        HelpCategory::Review,
        "D",
        "Discard pending review",
        "cancel drop clear",
    )
    .with_command(&[pk('D')]),
    gh_entry(
        HelpCategory::Review,
        "A",
        "Approve PR",
        "lgtm review accept",
    )
    .with_command(&[pk('A')]),
    // PR Actions
    gh_entry(
        HelpCategory::Pr,
        "a",
        "Open PR actions menu",
        "menu actions pr",
    )
    .with_command(&[pk('a')]),
    entry(
        HelpCategory::Pr,
        "o",
        "Open PR or links in browser",
        "web github url target",
    )
    .with_command(&[pk('o')]),
    gh_entry(
        HelpCategory::Pr,
        "d",
        "Toggle draft / ready for review",
        "wip convert",
    )
    .with_command(&[pk('d')]),
    gh_entry(
        HelpCategory::Pr,
        "!",
        "Merge PR",
        "auto-merge squash rebase stack",
    )
    .with_command(&[pk('!')]),
    gh_entry(HelpCategory::Pr, "x", "Close PR", "delete cancel").with_command(&[pk('x')]),
    gh_entry(
        HelpCategory::Pr,
        "@",
        "Re-request reviewers",
        "review request ping",
    )
    .with_command(&[pk('@')]),
    gh_entry(
        HelpCategory::Pr,
        "#",
        "Edit PR labels",
        "label tag add remove",
    )
    .with_command(&[pk('#')]),
    // Copy & External Tools
    entry(
        HelpCategory::CopyAndTools,
        "yy",
        "Copy file path (or path:line reference)",
        "yank clipboard",
    )
    .with_command(&[pk('y'), pk('y')]),
    gh_entry(
        HelpCategory::CopyAndTools,
        "yg",
        "Copy GitHub line permalink",
        "yank clipboard url link",
    )
    .with_command(&[pk('y'), pk('g')]),
    local_entry(
        HelpCategory::CopyAndTools,
        "yg",
        "Copy line prompt reference",
        "yank clipboard agent",
    )
    .with_command(&[pk('y'), pk('g')]),
    gh_entry(
        HelpCategory::CopyAndTools,
        "yn",
        "Copy PR number",
        "yank clipboard id",
    )
    .with_command(&[pk('y'), pk('n')]),
    gh_entry(
        HelpCategory::CopyAndTools,
        "yu",
        "Copy PR URL",
        "yank clipboard link",
    )
    .with_command(&[pk('y'), pk('u')]),
    entry(
        HelpCategory::CopyAndTools,
        "yb",
        "Copy branch name",
        "yank clipboard git ref",
    )
    .with_command(&[pk('y'), pk('b')]),
    entry(
        HelpCategory::CopyAndTools,
        "gf / gF",
        "Open file in editor (head / base side)",
        "checkout vim nvim code",
    )
    .with_command(&[pk('g'), pk('f')]),
    entry(
        HelpCategory::CopyAndTools,
        "gt",
        "Open worktree in terminal",
        "shell tmux rex pane",
    )
    .with_command(&[pk('g'), pk('t')]),
    // Agents
    gh_entry(
        HelpCategory::Agents,
        "bl",
        "Open Agent list",
        "claude ai background sessions",
    )
    .with_command(&[pk('b'), pk('l')]),
    gh_entry(
        HelpCategory::Agents,
        "ba",
        "Start or attach PR background Agent",
        "claude ai session worktree",
    )
    .with_command(&[pk('b'), pk('a')]),
    local_entry(
        HelpCategory::Agents,
        "ba",
        "Open Agent in worktree terminal",
        "claude ai session",
    )
    .with_command(&[pk('b'), pk('a')]),
    gh_entry(
        HelpCategory::Agents,
        "bw",
        "Open PR Agent in multiplexer window",
        "claude tmux rex window",
    )
    .with_command(&[pk('b'), pk('w')]),
    gh_entry(
        HelpCategory::Agents,
        "Alt-r / br",
        "Toggle repo Agent",
        "claude ai repository assistant",
    )
    .with_command(&[pk('b'), pk('r')]),
    gh_entry(
        HelpCategory::Agents,
        "bp",
        "Run one-shot repo Agent",
        "claude ai repository assistant prompt once",
    )
    .with_command(&[pk('b'), pk('p')]),
    entry(
        HelpCategory::Agents,
        "bm",
        "Send prompt with screen context to running Agent",
        "claude ai message prompt context lines send",
    )
    .with_command(&[pk('b'), pk('m')]),
    gh_entry(
        HelpCategory::Agents,
        "H / bh",
        "View Agent notification history",
        "messages alerts notify",
    )
    .with_command(&[pk('b'), pk('h')]),
    gh_entry(
        HelpCategory::Agents,
        "bs",
        "Summarize PR description",
        "summary ai overview",
    )
    .with_command(&[pk('b'), pk('s')]),
    gh_entry(
        HelpCategory::Agents,
        "F6 / Ctrl-\\",
        "Switch focus between rui and Agent panel (Shift-Esc / Alt-h back)",
        "claude terminal pane focus back escape",
    )
    .with_command(&[pk_code(KeyCode::F(6))]),
    gh_entry(
        HelpCategory::Agents,
        "Ctrl-]",
        "Agent panel menu (h hide, z zoom, a switch, r repo, l list) / reopen",
        "claude terminal close toggle hide prefix",
    )
    .with_command(&[pk_ctrl(']')]),
    gh_entry(
        HelpCategory::Agents,
        "Ctrl-] z",
        "Toggle Agent panel split / fullscreen (also Ctrl-6)",
        "claude terminal zoom maximize ctrl-6",
    )
    .with_command(&[pk_ctrl('6')]),
    gh_entry(
        HelpCategory::Agents,
        "Ctrl-] a",
        "Switch active Agent when panel open (also Alt-a)",
        "claude switcher alt-a",
    )
    .with_command(&[pk_alt('a')]),
    // App & Logs
    entry(
        HelpCategory::App,
        "Ctrl-r",
        "Refresh PR diff & comments",
        "reload fetch sync",
    )
    .with_command(&[pk_ctrl('r')]),
    entry(
        HelpCategory::App,
        "E",
        "Open error log",
        "errors history diagnostics",
    )
    .with_command(&[pk('E')]),
    entry(
        HelpCategory::App,
        "L",
        "Open background task log",
        "tasks activity debug",
    )
    .with_command(&[pk('L')]),
    entry(HelpCategory::App, "?", "Toggle this help", "shortcuts keys"),
    entry(HelpCategory::App, "Q / Ctrl-c", "Quit app", "exit close").with_command(&[pk('Q')]),
];

const LIST_FILTER: [KeyHint; 7] = [
    KeyHint {
        keys: "a",
        desc: "attention",
    },
    KeyHint {
        keys: "d",
        desc: "draft",
    },
    KeyHint {
        keys: "o",
        desc: "owner",
    },
    KeyHint {
        keys: "h",
        desc: "my PR history",
    },
    KeyHint {
        keys: "c",
        desc: "CI filter",
    },
    KeyHint {
        keys: "m",
        desc: "hide muted",
    },
    KeyHint {
        keys: "s/S",
        desc: "sort key/dir",
    },
];

const LIST_JUMP: [KeyHint; 4] = [
    KeyHint {
        keys: "g",
        desc: "top",
    },
    KeyHint {
        keys: "G",
        desc: "end",
    },
    KeyHint {
        keys: "f",
        desc: "editor",
    },
    KeyHint {
        keys: "t",
        desc: "terminal",
    },
];

const LIST_AGENT: [KeyHint; 7] = [
    KeyHint {
        keys: "a",
        desc: "agent/open",
    },
    KeyHint {
        keys: "w",
        desc: "agent window",
    },
    KeyHint {
        keys: "l",
        desc: "agents",
    },
    KeyHint {
        keys: "r",
        desc: "repo Agent",
    },
    KeyHint {
        keys: "p",
        desc: "repo Agent once",
    },
    KeyHint {
        keys: "m",
        desc: "send prompt",
    },
    KeyHint {
        keys: "h",
        desc: "notifications",
    },
];

const LIST_FOLD: [KeyHint; 2] = [
    KeyHint {
        keys: "f",
        desc: "fold section",
    },
    KeyHint {
        keys: "M/R",
        desc: "fold/unfold all",
    },
];

const LIST_YANK: [KeyHint; 4] = [
    KeyHint {
        keys: "y",
        desc: "PR ref",
    },
    KeyHint {
        keys: "n",
        desc: "PR number",
    },
    KeyHint {
        keys: "u",
        desc: "url",
    },
    KeyHint {
        keys: "b",
        desc: "branch",
    },
];

const REVIEW_FILTER: [KeyHint; 12] = [
    KeyHint {
        keys: "f",
        desc: "file list view",
    },
    KeyHint {
        keys: "v",
        desc: "hide viewed",
    },
    KeyHint {
        keys: "g",
        desc: "hide generated",
    },
    KeyHint {
        keys: "t",
        desc: "file type",
    },
    KeyHint {
        keys: "l",
        desc: "language",
    },
    KeyHint {
        keys: "s/S",
        desc: "sort key/dir",
    },
    KeyHint {
        keys: "c",
        desc: "line comments",
    },
    KeyHint {
        keys: "r",
        desc: "hide resolved",
    },
    KeyHint {
        keys: "w",
        desc: "ignore whitespace",
    },
    KeyHint {
        keys: "W",
        desc: "trailing visible",
    },
    KeyHint {
        keys: "p",
        desc: "side-by-side",
    },
    KeyHint {
        keys: "b",
        desc: "local diff base",
    },
];

const REVIEW_FILE_JUMP: [KeyHint; 8] = [
    KeyHint {
        keys: "</>",
        desc: "prev/next commit",
    },
    KeyHint {
        keys: "g",
        desc: "top",
    },
    KeyHint {
        keys: "G",
        desc: "end",
    },
    KeyHint {
        keys: "u",
        desc: "next unviewed",
    },
    KeyHint {
        keys: "f",
        desc: "editor",
    },
    KeyHint {
        keys: "t",
        desc: "terminal",
    },
    KeyHint {
        keys: "s",
        desc: "symbol outline",
    },
    KeyHint {
        keys: "[/]",
        desc: "prev/next stacked PR",
    },
];

const REVIEW_AGENT: [KeyHint; 8] = [
    KeyHint {
        keys: "a",
        desc: "agent/open",
    },
    KeyHint {
        keys: "w",
        desc: "agent window",
    },
    KeyHint {
        keys: "l",
        desc: "agents",
    },
    KeyHint {
        keys: "r",
        desc: "repo Agent",
    },
    KeyHint {
        keys: "p",
        desc: "repo Agent once",
    },
    KeyHint {
        keys: "m",
        desc: "send prompt",
    },
    KeyHint {
        keys: "h",
        desc: "notifications",
    },
    KeyHint {
        keys: "s",
        desc: "summarize Description",
    },
];

const REVIEW_VIEW: [KeyHint; 8] = [
    KeyHint {
        keys: "i",
        desc: "overview",
    },
    KeyHint {
        keys: "c",
        desc: "checks",
    },
    KeyHint {
        keys: "t",
        desc: "comments",
    },
    KeyHint {
        keys: "l",
        desc: "commits",
    },
    KeyHint {
        keys: "m",
        desc: "Markdown source/preview",
    },
    KeyHint {
        keys: "w",
        desc: "wrap lines",
    },
    KeyHint {
        keys: "r",
        desc: "side ribbons",
    },
    KeyHint {
        keys: "x",
        desc: "lockfile raw/smart",
    },
];

const REVIEW_FILE_FOLD: [KeyHint; 2] = [
    KeyHint {
        keys: "f",
        desc: "fold",
    },
    KeyHint {
        keys: "M/R",
        desc: "fold/unfold all",
    },
];

const REVIEW_FILE_YANK: [KeyHint; 4] = [
    KeyHint {
        keys: "y",
        desc: "path",
    },
    KeyHint {
        keys: "n",
        desc: "PR number",
    },
    KeyHint {
        keys: "u",
        desc: "url",
    },
    KeyHint {
        keys: "b",
        desc: "branch",
    },
];

const REVIEW_DIFF_JUMP: [KeyHint; 17] = [
    KeyHint {
        keys: "</>",
        desc: "prev/next commit",
    },
    KeyHint {
        keys: "u",
        desc: "next unviewed",
    },
    KeyHint {
        keys: "M",
        desc: "compare moved block",
    },
    KeyHint {
        keys: "g",
        desc: "top",
    },
    KeyHint {
        keys: "d",
        desc: "definition",
    },
    KeyHint {
        keys: "D",
        desc: "peek definition",
    },
    KeyHint {
        keys: "r",
        desc: "references",
    },
    KeyHint {
        keys: "R",
        desc: "peek references",
    },
    KeyHint {
        keys: "s",
        desc: "symbol outline",
    },
    KeyHint {
        keys: "G",
        desc: "end",
    },
    KeyHint {
        keys: "h",
        desc: "file list",
    },
    KeyHint {
        keys: "n/p",
        desc: "next/prev change",
    },
    KeyHint {
        keys: "o/O",
        desc: "jump back/forward",
    },
    KeyHint {
        keys: "f/F",
        desc: "editor",
    },
    KeyHint {
        keys: "t",
        desc: "terminal",
    },
    KeyHint {
        keys: "b",
        desc: "line commit",
    },
    KeyHint {
        keys: "[/]",
        desc: "prev/next stacked PR",
    },
];

const REVIEW_DIFF_FOLD: [KeyHint; 7] = [
    KeyHint {
        keys: "z",
        desc: "center",
    },
    KeyHint {
        keys: "t",
        desc: "top",
    },
    KeyHint {
        keys: "b",
        desc: "bottom",
    },
    KeyHint {
        keys: "x/X",
        desc: "expand/collapse",
    },
    KeyHint {
        keys: "a",
        desc: "adaptive context",
    },
    KeyHint {
        keys: "s",
        desc: "signal fold",
    },
    KeyHint {
        keys: "i",
        desc: "zoom image",
    },
];

const REVIEW_DIFF_YANK: [KeyHint; 5] = [
    KeyHint {
        keys: "y",
        desc: "path",
    },
    KeyHint {
        keys: "n",
        desc: "PR number",
    },
    KeyHint {
        keys: "g",
        desc: "permalink",
    },
    KeyHint {
        keys: "u",
        desc: "url",
    },
    KeyHint {
        keys: "b",
        desc: "branch",
    },
];

pub(crate) fn root_hints(context: KeymapContext) -> &'static [KeyHint] {
    match context {
        KeymapContext::List => &ROOT_LIST,
        KeymapContext::AgentList => &ROOT_AGENT_LIST,
        KeymapContext::ReviewFileList => &ROOT_REVIEW_FILE_LIST,
        KeymapContext::ReviewDiffContent => &ROOT_REVIEW_DIFF,
    }
}

pub(crate) fn help_entries(context: KeymapContext) -> &'static [HelpEntry] {
    match context {
        KeymapContext::List => HELP_LIST,
        KeymapContext::AgentList => HELP_AGENT_LIST,
        KeymapContext::ReviewFileList => HELP_REVIEW_FILE_LIST,
        KeymapContext::ReviewDiffContent => HELP_REVIEW_DIFF,
    }
}

pub(crate) fn all_prefixes() -> &'static [PendingPrefix] {
    &[
        PendingPrefix::Filter,
        PendingPrefix::Jump,
        PendingPrefix::View,
        PendingPrefix::Agent,
        PendingPrefix::Fold,
        PendingPrefix::Yank,
    ]
}

pub(crate) fn prefix_hints(context: KeymapContext, prefix: PendingPrefix) -> &'static [KeyHint] {
    match (context, prefix) {
        (KeymapContext::List, PendingPrefix::Filter) => &LIST_FILTER,
        (KeymapContext::List, PendingPrefix::Jump) => &LIST_JUMP,
        (KeymapContext::List, PendingPrefix::View) => &[],
        (KeymapContext::List, PendingPrefix::Agent) => &LIST_AGENT,
        (KeymapContext::List, PendingPrefix::Fold) => &LIST_FOLD,
        (KeymapContext::List, PendingPrefix::Yank) => &LIST_YANK,
        (KeymapContext::AgentList, _) => &[],
        (KeymapContext::ReviewFileList, PendingPrefix::Filter) => &REVIEW_FILTER,
        (KeymapContext::ReviewFileList, PendingPrefix::Jump) => &REVIEW_FILE_JUMP,
        (KeymapContext::ReviewFileList, PendingPrefix::View) => &REVIEW_VIEW,
        (KeymapContext::ReviewFileList, PendingPrefix::Agent) => &REVIEW_AGENT,
        (KeymapContext::ReviewFileList, PendingPrefix::Fold) => &REVIEW_FILE_FOLD,
        (KeymapContext::ReviewFileList, PendingPrefix::Yank) => &REVIEW_FILE_YANK,
        (KeymapContext::ReviewDiffContent, PendingPrefix::Filter) => &REVIEW_FILTER,
        (KeymapContext::ReviewDiffContent, PendingPrefix::Jump) => &REVIEW_DIFF_JUMP,
        (KeymapContext::ReviewDiffContent, PendingPrefix::View) => &REVIEW_VIEW,
        (KeymapContext::ReviewDiffContent, PendingPrefix::Agent) => &REVIEW_AGENT,
        (KeymapContext::ReviewDiffContent, PendingPrefix::Fold) => &REVIEW_DIFF_FOLD,
        (KeymapContext::ReviewDiffContent, PendingPrefix::Yank) => &REVIEW_DIFF_YANK,
    }
}

pub(crate) fn help_query_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|token| !token.is_empty())
        .collect()
}

pub(crate) fn help_entry_matches(
    entry: &HelpEntry,
    section_title: &str,
    tab_label: &str,
    tokens: &[String],
) -> bool {
    let haystack = format!(
        "{} {} {} {} {}",
        entry.keys, entry.desc, entry.keywords, section_title, tab_label
    )
    .to_lowercase();
    tokens.iter().all(|token| haystack.contains(token.as_str()))
}

pub(crate) fn prefix_key(prefix: PendingPrefix) -> &'static str {
    match prefix {
        PendingPrefix::Filter => "f",
        PendingPrefix::Jump => "g",
        PendingPrefix::View => "v",
        PendingPrefix::Agent => "b",
        PendingPrefix::Fold => "z",
        PendingPrefix::Yank => "y",
    }
}

pub(crate) fn prefix_label(prefix: PendingPrefix) -> &'static str {
    match prefix {
        PendingPrefix::Filter => "Filter",
        PendingPrefix::Jump => "Go",
        PendingPrefix::View => "View",
        PendingPrefix::Agent => "Agent",
        PendingPrefix::Fold => "Fold",
        PendingPrefix::Yank => "Copy",
    }
}

impl App {
    pub(crate) fn available_root_hints(&self) -> Vec<KeyHint> {
        let mut hints = root_hints(self.keymap_context()).to_vec();
        if self.selected_loaded_conversation_image_url().is_some() {
            hints.push(KeyHint {
                keys: "zi",
                desc: "zoom image",
            });
        }
        if self.local_mode
            && matches!(
                self.keymap_context(),
                KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent
            )
        {
            hints.retain(|hint| hint.keys != "a");
            let quit_keys = if self.keymap_context() == KeymapContext::ReviewFileList {
                "q"
            } else {
                "Q"
            };
            for hint in &mut hints {
                if hint.keys == "h/q" {
                    hint.keys = quit_keys;
                    hint.desc = "quit";
                }
            }
        }
        hints
    }

    pub(crate) fn available_help_entries(&self) -> Vec<HelpEntry> {
        let context = self.keymap_context();
        let mut entries: Vec<HelpEntry> = help_entries(context)
            .iter()
            .copied()
            .filter(|entry| match entry.scope {
                HelpScope::Always => true,
                HelpScope::GitHubOnly => !self.local_mode,
                HelpScope::LocalOnly => self.local_mode,
            })
            .collect();

        if matches!(
            context,
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent
        ) {
            for entry in &mut entries {
                if entry.keys == "R" {
                    if self.local_mode {
                        entry.desc = "Review / copy comments for Agent";
                    } else if self.review.reviewing {
                        entry.desc = "Submit pending review";
                    }
                }
            }
        }

        entries
    }

    pub(crate) fn available_help_categories(&self) -> Vec<HelpCategory> {
        let mut categories = Vec::new();
        for entry in self.available_help_entries() {
            if !categories.contains(&entry.category) {
                categories.push(entry.category);
            }
        }
        if self.keymap_context() == KeymapContext::List {
            categories.push(HelpCategory::Symbols);
        }
        categories
    }

    pub(crate) fn visible_help_command_entries(&self) -> Vec<HelpEntry> {
        let context = self.keymap_context();
        let categories = self.available_help_categories();
        let tokens = help_query_tokens(&self.help.query);
        let filtering = !tokens.is_empty();
        let active_tab = self.help.tab.min(categories.len());
        let selected_category = active_tab
            .checked_sub(1)
            .and_then(|idx| categories.get(idx).copied());
        let visible_categories: Vec<HelpCategory> = if filtering {
            categories
        } else if let Some(category) = selected_category {
            vec![category]
        } else {
            categories
        };
        let entries = self.available_help_entries();
        let mut result = Vec::new();
        for category in visible_categories {
            if category == HelpCategory::Symbols {
                continue;
            }
            let section_title = category.section_title(context);
            let tab_label = category.tab_label();
            for entry in &entries {
                if entry.category != category || entry.command.is_none() {
                    continue;
                }
                if !filtering || help_entry_matches(entry, section_title, tab_label, &tokens) {
                    result.push(*entry);
                }
            }
        }
        result
    }

    pub(crate) fn available_prefixes(&self) -> Vec<PendingPrefix> {
        all_prefixes()
            .iter()
            .copied()
            .filter(|&prefix| !self.available_prefix_hints(prefix).is_empty())
            .collect()
    }

    pub(crate) fn available_prefix_hints(&self, prefix: PendingPrefix) -> Vec<KeyHint> {
        let mut hints = prefix_hints(self.keymap_context(), prefix).to_vec();
        if !self.local_mode {
            if prefix == PendingPrefix::Filter {
                hints.retain(|hint| hint.keys != "b");
            }
            return hints;
        }

        if !matches!(
            self.keymap_context(),
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent
        ) {
            return hints;
        }

        if prefix == PendingPrefix::Jump {
            hints.retain(|hint| hint.keys != "[/]");
        }
        if prefix == PendingPrefix::View {
            hints.retain(|hint| hint.keys != "c");
        }
        if prefix == PendingPrefix::Agent {
            hints.retain(|hint| matches!(hint.keys, "a" | "m"));
        }

        hints
    }

    pub(crate) fn keymap_context(&self) -> KeymapContext {
        if self.agent_list.open {
            return KeymapContext::AgentList;
        }
        match self.screen {
            Screen::List => KeymapContext::List,
            Screen::Review(_) => match self.diff_focus {
                DiffFocus::FileList => KeymapContext::ReviewFileList,
                DiffFocus::DiffContent => KeymapContext::ReviewDiffContent,
            },
        }
    }

    pub(crate) fn pending_prefix(&self) -> Option<PendingPrefix> {
        self.pending_prefix
    }

    pub(crate) fn visible_pending_prefix(&self) -> Option<PendingPrefix> {
        self.visible_pending_prefix_at(std::time::Instant::now())
    }

    pub(crate) fn visible_pending_prefix_at(
        &self,
        now: std::time::Instant,
    ) -> Option<PendingPrefix> {
        let prefix = self.pending_prefix?;
        match self.pending_prefix_show_at {
            None => Some(prefix),
            Some(show_at) if now >= show_at => Some(prefix),
            Some(_) => None,
        }
    }

    pub(crate) fn which_key_show_at(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        const MAX_WHICH_KEY_DELAY_MS: u64 = 86_400_000;
        let delay_ms = self.config.ui.which_key_delay_ms;
        if delay_ms == 0 {
            None
        } else {
            now.checked_add(std::time::Duration::from_millis(
                delay_ms.min(MAX_WHICH_KEY_DELAY_MS),
            ))
        }
    }

    pub(crate) fn which_key_deadline(&self) -> Option<std::time::Instant> {
        let rui_deadline = self.pending_prefix.and(self.pending_prefix_show_at);
        let agent_deadline = self.agent_terminal_which_key_deadline();
        match (rui_deadline, agent_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(crate) fn reveal_pending_prefix_now(&mut self) {
        self.pending_prefix_show_at = None;
        self.reveal_agent_terminal_prefix_now();
    }

    pub(crate) fn reveal_pending_prefix_if_due(&mut self, now: std::time::Instant) -> bool {
        let mut revealed = false;
        if let Some(show_at) = self.pending_prefix_show_at {
            if self.pending_prefix.is_none() {
                self.pending_prefix_show_at = None;
            } else if now >= show_at {
                self.pending_prefix_show_at = None;
                revealed = true;
            }
        }
        if self.reveal_agent_terminal_prefix_if_due(now) {
            revealed = true;
        }
        revealed
    }

    pub(crate) fn clear_pending_prefix(&mut self) {
        self.pending_prefix = None;
        self.pending_prefix_show_at = None;
    }

    pub(crate) fn start_prefix(&mut self, prefix: PendingPrefix) {
        self.start_prefix_at(prefix, std::time::Instant::now());
    }

    pub(crate) fn start_prefix_at(&mut self, prefix: PendingPrefix, now: std::time::Instant) {
        self.pending_prefix = Some(prefix);
        self.pending_prefix_show_at = self.which_key_show_at(now);
    }

    pub(crate) fn active_overlay(&self) -> Option<OverlayState> {
        if self.leave_review_confirm == Some(LeaveReview::App) {
            Some(OverlayState::LeaveReviewConfirm)
        } else if self.task_log.open {
            Some(OverlayState::TaskLog)
        } else if self.agent_messages_open {
            Some(OverlayState::AgentMessages)
        } else if self.help.open {
            Some(OverlayState::Help)
        } else if self.moved_comparison.is_some() {
            Some(OverlayState::MovedComparison)
        } else if self.list_action_popup {
            Some(OverlayState::ListActions)
        } else if self.label_editor.is_some() {
            Some(OverlayState::LabelEditor)
        } else if self.section_popup.is_some() {
            Some(OverlayState::Sections)
        } else if self.fetch_remote_popup.is_some() {
            Some(OverlayState::FetchRemote)
        } else if self.code_nav.url_selector_open {
            Some(OverlayState::UrlSelector)
        } else if self.reaction_selector_open {
            Some(OverlayState::ReactionSelector)
        } else if self.comment_list.open {
            Some(OverlayState::CommentList)
        } else if self.ci_popup.open {
            Some(OverlayState::CiPopup)
        } else if self.code_nav.definition_selector_open {
            Some(OverlayState::DefinitionSelector)
        } else if self.code_nav.reference_selector_open {
            Some(OverlayState::ReferenceSelector)
        } else if self.code_nav.symbol_outline_open {
            Some(OverlayState::SymbolOutline)
        } else if self.code_nav.global_search_open {
            Some(OverlayState::GlobalSearch)
        } else if self.comment_editing {
            Some(OverlayState::CommentEditing)
        } else if self.review_summary_open {
            Some(OverlayState::ReviewSummary)
        } else if self.draft_confirm {
            Some(OverlayState::DraftConfirm)
        } else if self.close_confirm {
            Some(OverlayState::CloseConfirm)
        } else if self.background_agent_stop_target.is_some() {
            Some(OverlayState::BackgroundAgentStopConfirm)
        } else if self.leave_review_confirm.is_some() {
            Some(OverlayState::LeaveReviewConfirm)
        } else if self.rerequest_confirm {
            Some(OverlayState::RerequestConfirm)
        } else if self.merge_state.open {
            Some(OverlayState::MergePopup)
        } else if self.submit_state.open {
            Some(OverlayState::SubmitPopup)
        } else if self.commit_selector_open {
            Some(OverlayState::CommitSelector)
        } else if self.line_commit_popup_open {
            Some(OverlayState::LineCommitPopup)
        } else if self.url_input_popup {
            Some(OverlayState::UrlInput)
        } else if self.agent_instruction_popup {
            Some(OverlayState::AgentInstruction)
        } else if self.agent_list.open {
            Some(OverlayState::AgentList)
        } else if self.diff_filter_popup && matches!(self.screen, Screen::Review(_)) {
            Some(OverlayState::DiffFilter)
        } else if self.language_filter_popup && matches!(self.screen, Screen::Review(_)) {
            Some(OverlayState::LanguageFilter)
        } else if self.draft_filter_popup {
            Some(OverlayState::DraftFilter)
        } else if self.owner_filter_popup {
            Some(OverlayState::OwnerFilter)
        } else if self.ci_filter_popup {
            Some(OverlayState::CiFilter)
        } else if self.attention_filter_popup {
            Some(OverlayState::AttentionFilter)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HelpCategory, HelpEntry, KeymapContext, PendingPrefix, all_prefixes, help_entries,
        prefix_hints, prefix_key,
    };
    use crate::app::{App, Screen};
    use crate::local::LocalRepo;
    use crate::types::DiffFocus;
    use std::collections::HashSet;

    fn test_app() -> App {
        App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    fn has_key(entries: &[HelpEntry], needle: &str) -> bool {
        entries.iter().any(|entry| entry.keys.contains(needle))
    }

    #[test]
    fn available_help_entries_have_no_duplicate_key_chords() {
        for (screen, focus, local_mode) in [
            (Screen::List, DiffFocus::FileList, false),
            (Screen::Review(0), DiffFocus::FileList, false),
            (Screen::Review(0), DiffFocus::FileList, true),
            (Screen::Review(0), DiffFocus::DiffContent, false),
            (Screen::Review(0), DiffFocus::DiffContent, true),
        ] {
            let mut app = test_app();
            app.screen = screen;
            app.diff_focus = focus;
            app.local_mode = local_mode;

            let context = app.keymap_context();
            let entries = app.available_help_entries();
            let mut seen = HashSet::new();
            for entry in entries {
                assert!(
                    seen.insert(entry.keys),
                    "duplicate help key {:?} in {context:?} (local={local_mode})",
                    entry.keys
                );
            }
        }
    }

    #[test]
    fn every_prefix_hint_is_covered_by_organized_help_entries() {
        for (screen, focus, local_mode) in [
            (Screen::List, DiffFocus::FileList, false),
            (Screen::Review(0), DiffFocus::FileList, false),
            (Screen::Review(0), DiffFocus::FileList, true),
            (Screen::Review(0), DiffFocus::DiffContent, false),
            (Screen::Review(0), DiffFocus::DiffContent, true),
        ] {
            let mut app = test_app();
            app.screen = screen;
            app.diff_focus = focus;
            app.local_mode = local_mode;
            let context = app.keymap_context();
            let entries = app.available_help_entries();

            for prefix in app.available_prefixes() {
                let p = prefix_key(prefix);
                for hint in app.available_prefix_hints(prefix) {
                    // `gG` is the `G` alias for jumping to the end; `yn`/`yu` are GitHub-only.
                    if p == "g" && hint.keys == "G" {
                        continue;
                    }
                    if local_mode && p == "y" && matches!(hint.keys, "n" | "u") {
                        continue;
                    }
                    let first_subkey = hint.keys.split('/').next().unwrap();
                    let full_chord = format!("{p}{first_subkey}");
                    assert!(
                        entries.iter().any(|entry| entry.keys.contains(&full_chord)),
                        "missing full chord {full_chord:?} ({}) in {context:?} (local={local_mode})",
                        hint.desc
                    );
                }
            }
        }
    }

    #[test]
    fn help_entries_cover_extended_actions() {
        let list = help_entries(KeymapContext::List);
        assert!(!list.iter().any(|entry| entry.keys == "v"));
        assert!(list.iter().any(|entry| entry.keys == "!"));

        let file_list = help_entries(KeymapContext::ReviewFileList);
        for key in [
            "t / vt", "vc", "vl", "vm", "ff", "R", "a", "i / vi", "T", "gs",
        ] {
            assert!(
                file_list.iter().any(|entry| entry.keys == key),
                "file list help lacks {key}"
            );
        }
        for legacy in ["gc", "gC", "gm", "i / fi", "v", "vv"] {
            assert!(
                !file_list.iter().any(|entry| entry.keys == legacy),
                "file list help should not retain legacy key {legacy}"
            );
        }

        let diff = help_entries(KeymapContext::ReviewDiffContent);
        for key in ["t / vt", "vc", "vl", "vm", "i / vi", "ff", "fs / fS"] {
            assert!(
                diff.iter().any(|entry| entry.keys == key),
                "diff help lacks {key}"
            );
        }
        for legacy in ["gc", "gC", "gm", "i / fi"] {
            assert!(
                !diff.iter().any(|entry| entry.keys == legacy),
                "diff help should not retain legacy key {legacy}"
            );
        }
        assert!(
            diff.iter()
                .any(|entry| entry.keys == "T" && entry.desc.contains("implementation and test"))
        );
    }

    #[test]
    fn filter_p_diff_layout_only_in_review() {
        assert!(
            !prefix_hints(KeymapContext::List, PendingPrefix::Filter)
                .iter()
                .any(|hint| hint.keys.contains('p')),
            "List has no diff — fp must not change layout"
        );
        for context in [
            KeymapContext::ReviewFileList,
            KeymapContext::ReviewDiffContent,
        ] {
            let hints = prefix_hints(context, PendingPrefix::Filter);
            assert!(
                hints
                    .iter()
                    .any(|hint| hint.keys.contains('p') && hint.desc.contains("side-by-side")),
                "fp should mean side-by-side for {context:?}"
            );
        }
    }

    #[test]
    fn whitespace_help_distinguishes_ignored_changes_from_visible_trailing_spaces() {
        for context in [
            KeymapContext::ReviewFileList,
            KeymapContext::ReviewDiffContent,
        ] {
            let entries = help_entries(context);
            assert!(entries.iter().any(|entry| {
                entry.keys == "w / fw" && entry.desc.to_lowercase().contains("ignore whitespace")
            }));
            assert!(entries.iter().any(|entry| {
                entry.keys == "W / fW" && entry.desc.to_lowercase().contains("trailing whitespace")
            }));
            assert!(
                prefix_hints(context, PendingPrefix::Filter)
                    .iter()
                    .any(|hint| hint.keys == "W" && hint.desc == "trailing visible")
            );
        }
    }

    #[test]
    fn list_help_omits_diff_layout() {
        assert!(
            !help_entries(KeymapContext::List)
                .iter()
                .any(|entry| entry.keys == "p" || entry.desc.contains("side-by-side"))
        );
    }

    #[test]
    fn diff_help_separates_moved_and_minimize() {
        let entries = help_entries(KeymapContext::ReviewDiffContent);
        assert!(
            entries
                .iter()
                .any(|entry| entry.keys == "m" && entry.desc.to_lowercase().contains("moved"))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.keys == "M" && entry.desc.to_lowercase().contains("minimize"))
        );
    }

    #[test]
    fn review_help_includes_mark_viewed_and_separates_comment_and_reply() {
        assert!(
            help_entries(KeymapContext::ReviewFileList)
                .iter()
                .any(|entry| entry.keys == "e"
                    && entry.desc.to_lowercase().contains("mark file as viewed"))
        );
        let diff = help_entries(KeymapContext::ReviewDiffContent);
        assert!(diff.iter().any(|entry| entry.keys == "c / C"));
        assert!(
            diff.iter()
                .any(|entry| entry.keys == "r" && entry.desc.to_lowercase().contains("reply"))
        );
        assert!(
            diff.iter()
                .any(|entry| entry.keys == "e" && entry.desc.to_lowercase().contains("resolve"))
        );
    }

    #[test]
    fn go_and_agent_families_use_expected_labels() {
        for context in [
            KeymapContext::List,
            KeymapContext::ReviewFileList,
            KeymapContext::ReviewDiffContent,
        ] {
            let jump = prefix_hints(context, PendingPrefix::Jump);
            assert!(
                jump.iter()
                    .any(|hint| hint.keys.contains('t') && hint.desc == "terminal"),
                "missing terminal label for {context:?}"
            );
            for removed in ["a", "A", "B", "P", "S"] {
                assert!(
                    !jump.iter().any(|hint| hint.keys == removed),
                    "agent/AI key {removed} should not remain in Jump for {context:?}"
                );
            }

            let agent = prefix_hints(context, PendingPrefix::Agent);
            assert!(
                agent
                    .iter()
                    .any(|hint| hint.keys == "a" && hint.desc == "agent/open"),
                "missing agent label for {context:?}"
            );
            assert!(agent.iter().any(|hint| hint.keys == "w"));
            assert!(agent.iter().any(|hint| hint.keys == "l"));
            assert!(agent.iter().any(|hint| hint.keys == "r"));
            assert!(agent.iter().any(|hint| hint.keys == "p"));
            assert!(agent.iter().any(|hint| hint.keys == "h"));
        }
        assert!(
            prefix_hints(KeymapContext::ReviewFileList, PendingPrefix::Agent)
                .iter()
                .any(|hint| hint.keys == "s")
        );
        assert!(
            !prefix_hints(KeymapContext::List, PendingPrefix::Agent)
                .iter()
                .any(|hint| hint.keys == "s")
        );
    }

    #[test]
    fn fold_prefix_available_in_all_contexts() {
        let list_fold = prefix_hints(KeymapContext::List, PendingPrefix::Fold);
        assert!(list_fold.iter().any(|h| h.keys == "f"));
        assert!(list_fold.iter().any(|h| h.keys == "M/R"));

        let file_fold = prefix_hints(KeymapContext::ReviewFileList, PendingPrefix::Fold);
        assert!(file_fold.iter().any(|h| h.keys == "f"));
        assert!(file_fold.iter().any(|h| h.keys == "M/R"));

        assert!(!prefix_hints(KeymapContext::ReviewDiffContent, PendingPrefix::Fold).is_empty());
    }

    #[test]
    fn review_filter_hints_are_shared_between_file_list_and_diff() {
        assert_eq!(
            prefix_hints(KeymapContext::ReviewFileList, PendingPrefix::Filter),
            prefix_hints(KeymapContext::ReviewDiffContent, PendingPrefix::Filter)
        );
    }

    #[test]
    fn all_prefixes_returns_expected_order() {
        assert_eq!(
            all_prefixes(),
            &[
                PendingPrefix::Filter,
                PendingPrefix::Jump,
                PendingPrefix::View,
                PendingPrefix::Agent,
                PendingPrefix::Fold,
                PendingPrefix::Yank,
            ]
        );
    }

    #[test]
    fn view_prefix_is_only_available_in_review_contexts() {
        assert!(prefix_hints(KeymapContext::List, PendingPrefix::View).is_empty());
        assert!(prefix_hints(KeymapContext::AgentList, PendingPrefix::View).is_empty());

        for context in [
            KeymapContext::ReviewFileList,
            KeymapContext::ReviewDiffContent,
        ] {
            let views = prefix_hints(context, PendingPrefix::View);
            let keys: Vec<_> = views.iter().map(|hint| hint.keys).collect();
            assert_eq!(
                keys,
                ["i", "c", "t", "l", "m", "w", "r", "x"],
                "unexpected view hints for {context:?}"
            );
            assert!(
                !prefix_hints(context, PendingPrefix::Filter)
                    .iter()
                    .any(|hint| hint.keys == "i"),
                "overview should not remain in filter hints for {context:?}"
            );
            assert!(
                !prefix_hints(context, PendingPrefix::Jump)
                    .iter()
                    .any(|hint| hint.keys == "m"),
                "markdown preview should not remain in jump hints for {context:?}"
            );
        }

        assert!(
            prefix_hints(KeymapContext::ReviewFileList, PendingPrefix::Filter)
                .iter()
                .any(|hint| hint.keys == "f")
        );
    }

    #[test]
    fn repo_agent_key_is_in_help_on_every_screen_except_local_mode() {
        for context in [
            KeymapContext::List,
            KeymapContext::ReviewFileList,
            KeymapContext::ReviewDiffContent,
        ] {
            assert!(
                help_entries(context)
                    .iter()
                    .any(|entry| entry.keys == "Alt-r / br" && entry.desc.contains("repo Agent")),
                "missing repo Agent for {context:?}"
            );
            assert!(
                help_entries(context)
                    .iter()
                    .any(|entry| entry.keys == "bp" && entry.desc.contains("one-shot repo Agent")),
                "missing one-shot repo Agent for {context:?}"
            );
            assert!(
                prefix_hints(context, PendingPrefix::Agent)
                    .iter()
                    .any(|hint| hint.keys == "p" && hint.desc.contains("repo Agent")),
                "missing bp agent hint for {context:?}"
            );
        }
        let mut app = test_app();
        app.local_mode = true;
        app.screen = Screen::Review(0);
        assert!(
            !app.available_help_entries()
                .iter()
                .any(|entry| entry.keys == "Alt-r / br" || entry.keys == "bp")
        );
        assert!(
            !app.available_prefix_hints(PendingPrefix::Agent)
                .iter()
                .any(|hint| hint.keys == "p")
        );
    }

    #[test]
    fn local_mode_filters_ci_and_github_only_entries() {
        let mut app = test_app();
        app.local_mode = true;
        app.screen = Screen::Review(0);

        let jump = app.available_prefix_hints(PendingPrefix::Jump);
        assert!(!jump.iter().any(|hint| hint.keys == "c"));
        assert!(!jump.iter().any(|hint| hint.keys == "C"));

        let view = app.available_prefix_hints(PendingPrefix::View);
        assert!(!view.iter().any(|hint| hint.keys == "c"));
        assert!(view.iter().any(|hint| hint.keys == "t"));
        assert!(view.iter().any(|hint| hint.keys == "l"));

        let agent = app.available_prefix_hints(PendingPrefix::Agent);
        let agent_keys: Vec<_> = agent.iter().map(|hint| hint.keys).collect();
        assert_eq!(agent_keys, ["a", "m"]);

        let entries = app.available_help_entries();
        for gh_key in [
            "vc",
            "bw",
            "bl",
            "Alt-r / br",
            "bp",
            "H / bh",
            "bs",
            "a",
            "A",
            "!",
            "x",
            "@",
        ] {
            assert!(
                !entries.iter().any(|entry| entry.keys == gh_key),
                "local mode should hide GitHub-only key {gh_key}"
            );
        }
        assert!(entries.iter().any(|entry| entry.keys == "fb"));
        assert!(
            entries
                .iter()
                .any(|entry| entry.keys == "q" && entry.desc == "Quit")
        );
    }

    #[test]
    fn local_diff_mode_hint_is_only_available_in_local_review() {
        let mut app = test_app();
        app.screen = Screen::Review(0);
        app.local_mode = true;

        assert!(
            app.available_prefix_hints(PendingPrefix::Filter)
                .iter()
                .any(|hint| hint.keys == "b" && hint.desc == "local diff base")
        );
        assert!(app.available_help_entries().iter().any(|e| e.keys == "fb"));

        app.local_mode = false;
        assert!(
            !app.available_prefix_hints(PendingPrefix::Filter)
                .iter()
                .any(|hint| hint.keys == "b")
        );
        assert!(!app.available_help_entries().iter().any(|e| e.keys == "fb"));
    }

    #[test]
    fn code_navigation_entries_survive_local_mode() {
        let mut app = test_app();
        app.local_mode = true;
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;

        let entries = app.available_help_entries();
        for key in ["gd", "gD", "gr", "gR", "gs", "gM", "gb"] {
            assert!(
                entries
                    .iter()
                    .any(|entry| entry.keys == key && entry.category == HelpCategory::Code),
                "local diff help should include {key} under Code"
            );
        }
    }

    #[test]
    fn review_submit_label_reflects_review_state_and_local_mode() {
        let mut app = test_app();
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::FileList;

        assert!(
            app.available_help_entries()
                .iter()
                .any(|entry| entry.keys == "R" && entry.desc == "Start review")
        );

        app.review.reviewing = true;
        assert!(
            app.available_help_entries()
                .iter()
                .any(|entry| entry.keys == "R" && entry.desc == "Submit pending review")
        );

        app.local_mode = true;
        assert!(
            app.available_help_entries()
                .iter()
                .any(|entry| entry.keys == "R" && entry.desc.contains("copy comments"))
        );
    }

    #[test]
    fn help_lists_paging_and_essential_keys() {
        let mut app = test_app();

        let list = app.available_help_entries();
        for keys in ["PgDn/Up", "Home/End", "q / Ctrl-c", "E", "L"] {
            assert!(has_key(&list, keys), "list help lacks {keys}");
        }

        app.screen = Screen::Review(0);
        for local_mode in [false, true] {
            app.local_mode = local_mode;
            app.diff_focus = DiffFocus::FileList;
            let file_list = app.available_help_entries();
            for keys in ["PgDn/Up", "Home/End", "D", "E", "L"] {
                assert!(
                    has_key(&file_list, keys),
                    "file list help lacks {keys} (local: {local_mode})"
                );
            }

            app.diff_focus = DiffFocus::DiffContent;
            let diff = app.available_help_entries();
            for keys in ["PgDn/Up", "Home/End", "D", "d", "Ctrl-o/i", "Q / Ctrl-c"] {
                assert!(
                    has_key(&diff, keys),
                    "diff help lacks {keys} (local: {local_mode})"
                );
            }
        }
    }

    #[test]
    fn compact_footer_hints_keep_only_primary_actions_and_help() {
        let mut app = test_app();

        let list_keys: Vec<_> = app
            .available_root_hints()
            .iter()
            .map(|hint| hint.keys)
            .collect();
        assert_eq!(list_keys, ["j/k", "Enter/l", "Tab", "/", "f", "a", "?"]);

        app.screen = Screen::Review(0);
        app.diff_focus = crate::types::DiffFocus::FileList;
        let file_list_keys: Vec<_> = app
            .available_root_hints()
            .iter()
            .map(|hint| hint.keys)
            .collect();
        assert_eq!(
            file_list_keys,
            ["j/k", "Enter/l", "h/q", "f", "g", "v", "a", "c", "R", "?"]
        );

        app.diff_focus = crate::types::DiffFocus::DiffContent;
        let diff_keys: Vec<_> = app
            .available_root_hints()
            .iter()
            .map(|hint| hint.keys)
            .collect();
        assert_eq!(
            diff_keys,
            ["j/k", "Tab/S-Tab", "h/q", "f", "g", "v", "a", "c", "R", "?"]
        );

        app.local_mode = true;
        let local_diff_keys: Vec<_> = app
            .available_root_hints()
            .iter()
            .map(|hint| hint.keys)
            .collect();
        assert_eq!(
            local_diff_keys,
            ["j/k", "Tab/S-Tab", "Q", "f", "g", "v", "c", "R", "?"]
        );
    }

    #[test]
    fn prefix_hints_wait_for_configured_delay_before_becoming_visible() {
        let mut app = test_app();
        app.config.ui.which_key_delay_ms = 400;
        let t0 = std::time::Instant::now();

        app.start_prefix_at(PendingPrefix::Jump, t0);

        assert_eq!(app.pending_prefix(), Some(PendingPrefix::Jump));
        assert_eq!(app.visible_pending_prefix_at(t0), None);
        assert_eq!(
            app.visible_pending_prefix_at(t0 + std::time::Duration::from_millis(399)),
            None
        );
        assert_eq!(
            app.which_key_deadline(),
            Some(t0 + std::time::Duration::from_millis(400))
        );
        assert!(!app.reveal_pending_prefix_if_due(t0 + std::time::Duration::from_millis(399)));

        let due = t0 + std::time::Duration::from_millis(400);
        assert_eq!(
            app.visible_pending_prefix_at(due),
            Some(PendingPrefix::Jump)
        );
        assert!(app.reveal_pending_prefix_if_due(due));
        assert_eq!(app.which_key_deadline(), None);
        assert!(!app.reveal_pending_prefix_if_due(due));
    }

    #[test]
    fn zero_which_key_delay_reveals_prefix_hints_immediately() {
        let mut app = test_app();
        app.config.ui.which_key_delay_ms = 0;
        let t0 = std::time::Instant::now();

        app.start_prefix_at(PendingPrefix::Jump, t0);

        assert_eq!(app.visible_pending_prefix_at(t0), Some(PendingPrefix::Jump));
        assert_eq!(app.which_key_deadline(), None);
    }

    #[test]
    fn clearing_pending_prefix_cancels_scheduled_which_key_deadline() {
        let mut app = test_app();
        app.config.ui.which_key_delay_ms = 400;
        let t0 = std::time::Instant::now();

        app.start_prefix_at(PendingPrefix::Jump, t0);
        assert!(app.which_key_deadline().is_some());

        app.clear_pending_prefix();
        assert_eq!(app.pending_prefix(), None);
        assert_eq!(app.visible_pending_prefix_at(t0), None);
        assert_eq!(app.which_key_deadline(), None);
    }
}
