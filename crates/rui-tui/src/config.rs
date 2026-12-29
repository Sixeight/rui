use serde::Deserialize;
use std::path::PathBuf;

use crate::types::{
    CiFilter, CommentSortKey, DensityMode, DiffFilter, DraftFilter, PrOwnerFilter, SortDir,
};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ui: UiConfig,
    pub review: ReviewConfig,
    pub files: FilesConfig,
    pub snippets: SnippetsConfig,
    pub refresh: RefreshConfig,
    pub multiplexer: MultiplexerConfig,
    pub tools: ToolsConfig,
    pub agent: AgentConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconPreference {
    #[default]
    Auto,
    Nerd,
    Unicode,
}

pub const DEFAULT_WHICH_KEY_DELAY_MS: u64 = 400;

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub diff_mode: String,
    pub theme: ThemePreference,
    pub icons: IconPreference,
    pub which_key_delay_ms: u64,
    pub list: ListConfig,
    pub review: ReviewViewConfig,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            diff_mode: "unified".to_string(),
            theme: ThemePreference::Auto,
            icons: IconPreference::Auto,
            which_key_delay_ms: DEFAULT_WHICH_KEY_DELAY_MS,
            list: ListConfig::default(),
            review: ReviewViewConfig::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct ListConfig {
    #[serde(deserialize_with = "deserialize_draft_filter")]
    pub draft: DraftFilter,
    pub hide_muted: bool,
    #[serde(default = "default_list_owner")]
    pub owner: PrOwnerFilter,
    pub ci: CiFilter,
    pub always_show_labels: Vec<String>,
}

fn default_list_owner() -> PrOwnerFilter {
    PrOwnerFilter::involved()
}

/// Deserialize DraftFilter from either a string ("all"/"open"/"draft") or
/// a bool (legacy `hide_draft` compatibility: true → Open, false → All).
fn deserialize_draft_filter<'de, D>(deserializer: D) -> Result<DraftFilter, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum DraftFilterRepr {
        Str(String),
        Bool(bool),
    }

    match DraftFilterRepr::deserialize(deserializer)? {
        DraftFilterRepr::Str(s) => match s.as_str() {
            "all" => Ok(DraftFilter::All),
            "open" => Ok(DraftFilter::Open),
            "draft" => Ok(DraftFilter::Draft),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["all", "open", "draft"],
            )),
        },
        DraftFilterRepr::Bool(b) => {
            if b {
                Ok(DraftFilter::Open)
            } else {
                Ok(DraftFilter::All)
            }
        }
    }
}

impl Default for ListConfig {
    fn default() -> Self {
        Self {
            draft: DraftFilter::All,
            hide_muted: true,
            // Skip unrelated open PRs by default (important for busy monorepos).
            owner: PrOwnerFilter::involved(),
            ci: CiFilter::all(),
            always_show_labels: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct ReviewViewConfig {
    pub ignore_whitespace: bool,
    pub files: DiffFilter,
    pub hide_viewed: bool,
    pub hide_generated: bool,
    pub hide_resolved_comments: bool,
    pub comments_sort: CommentSortKey,
    pub comments_sort_dir: SortDir,
    pub density: DensityMode,
    pub wrap_lines: bool,
    pub line_length_indicator: Option<usize>,
    pub performance_mode: PerformanceMode,
    pub progressive_load: bool,
    pub large_pr_changed_lines: usize,
    pub large_pr_changed_files: usize,
    pub defer_moved_detection: bool,
    pub annotation_budget_ms: u64,
    pub markdown_lazy_render: bool,
    pub syntax_theme: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum PerformanceMode {
    #[default]
    Balanced,
    Quality,
    Speed,
}

impl Default for ReviewViewConfig {
    fn default() -> Self {
        Self {
            ignore_whitespace: false,
            files: DiffFilter::All,
            hide_viewed: true,
            hide_generated: false,
            hide_resolved_comments: true,
            comments_sort: CommentSortKey::Created,
            comments_sort_dir: SortDir::Asc,
            density: DensityMode::Signal,
            wrap_lines: false,
            line_length_indicator: Some(120),
            performance_mode: PerformanceMode::Balanced,
            progressive_load: true,
            large_pr_changed_lines: 3000,
            large_pr_changed_files: 80,
            defer_moved_detection: true,
            annotation_budget_ms: 12,
            markdown_lazy_render: true,
            syntax_theme: None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct ReviewConfig {
    pub default_comment_prefix: String,
    pub description_summary_command: Vec<String>,
    /// Append the changed files, renames, and definitions after the
    /// Description on the summary command's stdin.
    pub description_summary_includes_changes: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct FilesConfig {
    pub auto_generated: Vec<String>,
    pub tests: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SnippetsConfig {
    pub comment: Vec<String>,
    pub merge: Vec<String>,
    /// Initial Agent prompts that Tab cycles through for your own PRs.
    pub agent_authored_pr: Vec<AgentPromptSnippet>,
    /// Initial Agent prompts that Tab cycles through for other authors' PRs.
    pub agent_review_pr: Vec<AgentPromptSnippet>,
}

/// An Agent prompt; the first one whose `when` matches the PR fills the prompt on open.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "AgentPromptSnippetToml")]
pub struct AgentPromptSnippet {
    pub prompt: String,
    pub when: Option<AgentPromptCondition>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AgentPromptSnippetToml {
    Prompt(String),
    Conditional {
        prompt: String,
        when: Option<AgentPromptCondition>,
    },
}

impl From<AgentPromptSnippetToml> for AgentPromptSnippet {
    fn from(value: AgentPromptSnippetToml) -> Self {
        match value {
            AgentPromptSnippetToml::Prompt(prompt) => Self { prompt, when: None },
            AgentPromptSnippetToml::Conditional { prompt, when } => Self { prompt, when },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPromptCondition {
    Conflicting,
    ChecksFailed,
    UnresolvedThreads,
    ChangesRequested,
    Draft,
}

impl AgentPromptCondition {
    pub fn matches(self, pr: &rui_core::types::PullRequest) -> bool {
        match self {
            Self::Conflicting => pr.conflicting,
            Self::ChecksFailed => pr.checks_state == rui_core::types::ChecksState::Failure,
            Self::UnresolvedThreads => {
                pr.unresolved_threads_hydrated && pr.unresolved_review_thread_count > 0
            }
            Self::ChangesRequested => pr.review_decision.as_deref() == Some("CHANGES_REQUESTED"),
            Self::Draft => pr.draft,
        }
    }
}

/// How often GitHub state is polled, in seconds.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct RefreshConfig {
    pub pr_list_secs: u64,
    pub comments_secs: u64,
    pub checks_success_secs: u64,
    pub unresolved_secs: u64,
}

impl Default for RefreshConfig {
    fn default() -> Self {
        Self {
            pr_list_secs: 30,
            comments_secs: 30,
            checks_success_secs: 120,
            unresolved_secs: 300,
        }
    }
}

/// `RefreshConfig` in event-loop ticks, floored so a typo cannot burn the API budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshTicks {
    pub pr_list: usize,
    pub comments: usize,
    pub checks_success: usize,
    pub unresolved: usize,
}

impl RefreshConfig {
    const TICK_MILLIS: u64 = 80;
    const MIN_SECS: u64 = 10;
    const MIN_UNRESOLVED_SECS: u64 = 60;

    /// The PR list interval actually in effect, for anything measured in seconds.
    pub fn effective_pr_list_secs(&self) -> u64 {
        self.pr_list_secs.max(Self::MIN_SECS)
    }

    pub fn ticks(&self) -> RefreshTicks {
        let ticks = |secs: u64, floor: u64| {
            usize::try_from(secs.max(floor).saturating_mul(1_000) / Self::TICK_MILLIS)
                .unwrap_or(usize::MAX)
        };
        RefreshTicks {
            pr_list: ticks(self.pr_list_secs, Self::MIN_SECS),
            comments: ticks(self.comments_secs, Self::MIN_SECS),
            checks_success: ticks(self.checks_success_secs, Self::MIN_SECS),
            unresolved: ticks(self.unresolved_secs, Self::MIN_UNRESOLVED_SECS),
        }
    }
}

impl Default for RefreshTicks {
    fn default() -> Self {
        RefreshConfig::default().ticks()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgramStatusMode {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MultiplexerConfig {
    #[serde(deserialize_with = "deserialize_multiplexer_command")]
    pub command: Vec<String>,
    pub when_env: Vec<String>,
    pub strip_env: Vec<String>,
    pub program_status: ProgramStatusMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    #[serde(deserialize_with = "deserialize_tool_command")]
    pub editor: Vec<String>,
    #[serde(deserialize_with = "deserialize_tool_command")]
    pub agent: Vec<String>,
    #[serde(deserialize_with = "deserialize_tool_command")]
    pub markdown_opener: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentBackendMode {
    #[default]
    Auto,
    Rex,
    Claude,
    Tmux,
    Command,
}

impl From<AgentBackendMode> for rui_core::background_agent::AgentBackendKind {
    fn from(mode: AgentBackendMode) -> Self {
        match mode {
            AgentBackendMode::Auto => Self::Auto,
            AgentBackendMode::Rex => Self::Rex,
            AgentBackendMode::Claude => Self::Claude,
            AgentBackendMode::Tmux => Self::Tmux,
            AgentBackendMode::Command => Self::Command,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentPresetMode {
    #[default]
    Auto,
    Claude,
    Codex,
    Antigravity,
    Opencode,
    Custom,
}

impl From<AgentPresetMode> for rui_core::agent_cli::AgentCliPreset {
    fn from(mode: AgentPresetMode) -> Self {
        match mode {
            AgentPresetMode::Auto => Self::Auto,
            AgentPresetMode::Claude => Self::Claude,
            AgentPresetMode::Codex => Self::Codex,
            AgentPresetMode::Antigravity => Self::Antigravity,
            AgentPresetMode::Opencode => Self::Opencode,
            AgentPresetMode::Custom => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub backend: AgentBackendMode,
    #[serde(deserialize_with = "deserialize_tool_command")]
    pub backend_command: Vec<String>,
    pub preset: AgentPresetMode,
    #[serde(deserialize_with = "deserialize_tool_command")]
    pub command: Vec<String>,
    #[serde(deserialize_with = "deserialize_tool_command")]
    pub one_shot_command: Vec<String>,
}

impl From<&AgentConfig> for rui_core::background_agent::AgentBackendSpec {
    fn from(config: &AgentConfig) -> Self {
        Self {
            backend: config.backend.into(),
            backend_command: config.backend_command.clone(),
            cli: rui_core::agent_cli::AgentCliConfig {
                preset: config.preset.into(),
                command: config.command.clone(),
                one_shot_command: config.one_shot_command.clone(),
            },
        }
    }
}

/// Split a shell-style command line into argv tokens (supporting single/double
/// quotes and backslash escapes) without invoking a shell.
pub fn parse_command_line(command_line: &str) -> std::result::Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = command_line.chars();
    let mut quote = None;

    while let Some(ch) = chars.next() {
        match quote {
            Some(active_quote) => match ch {
                '\\' if active_quote == '"' => {
                    let Some(next) = chars.next() else {
                        return Err(format!("unterminated escape in command: {command_line}"));
                    };
                    current.push(next);
                }
                q if q == active_quote => quote = None,
                _ => current.push(ch),
            },
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    has_token = true;
                }
                '\\' => {
                    let Some(next) = chars.next() else {
                        return Err(format!("unterminated escape in command: {command_line}"));
                    };
                    current.push(next);
                    has_token = true;
                }
                ch if ch.is_whitespace() => {
                    if has_token {
                        args.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                _ => {
                    current.push(ch);
                    has_token = true;
                }
            },
        }
    }

    if quote.is_some() {
        return Err(format!("unterminated quote in command: {command_line}"));
    }
    if has_token {
        args.push(current);
    }
    Ok(args)
}

fn deserialize_tool_command<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum CommandRepr {
        Single(String),
        Argv(Vec<String>),
    }

    match CommandRepr::deserialize(deserializer)? {
        CommandRepr::Single(command_line) => {
            let argv = parse_command_line(&command_line).map_err(serde::de::Error::custom)?;
            if argv.first().is_some_and(String::is_empty) {
                return Err(serde::de::Error::custom(
                    "tool command program must not be empty",
                ));
            }
            Ok(argv)
        }
        CommandRepr::Argv(argv) => {
            if argv.first().is_some_and(String::is_empty) {
                return Err(serde::de::Error::custom(
                    "tool command program must not be empty",
                ));
            }
            Ok(argv)
        }
    }
}

fn deserialize_multiplexer_command<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum CommandRepr {
        Single(String),
        Argv(Vec<String>),
    }

    match CommandRepr::deserialize(deserializer)? {
        CommandRepr::Single(program) => {
            if program.is_empty() {
                Ok(Vec::new())
            } else {
                Ok(vec![program])
            }
        }
        CommandRepr::Argv(argv) => {
            if argv.first().is_some_and(String::is_empty) {
                return Err(serde::de::Error::custom(
                    "multiplexer.command program must not be empty",
                ));
            }
            Ok(argv)
        }
    }
}

impl Config {
    pub fn load() -> Self {
        Self::load_with_warning().0
    }

    pub fn load_with_warning() -> (Self, Option<String>) {
        let path = Self::config_path();
        Self::load_from_path_with_warning(&path)
    }

    fn load_from_path_with_warning(path: &std::path::Path) -> (Self, Option<String>) {
        let Ok(content) = std::fs::read_to_string(path) else {
            return (Self::default(), None);
        };
        match Self::parse_with_warnings(&content) {
            Ok((config, warnings)) if warnings.is_empty() => (config, None),
            Ok((config, warnings)) => {
                let warning = format!(
                    "Config warning in {}: {}",
                    path.display(),
                    warnings.join("; ")
                );
                eprintln!("WARNING: {warning}");
                (config, Some(warning))
            }
            Err(message) => {
                crate::telemetry::record_error("configuration", "parse");
                tracing::error!(error.type = "configuration", "configuration_parse_failed");
                let warning = format!(
                    "Could not parse {} (using defaults): {message}",
                    path.display()
                );
                // config.toml is hand-written and never rewritten by rui, so a
                // single typo used to drop every setting with no sign of it.
                eprintln!("ERROR: {warning}");
                (Self::default(), Some(warning))
            }
        }
    }

    pub fn parse(content: &str) -> std::result::Result<Self, String> {
        toml::from_str(content).map_err(|e| e.to_string())
    }

    pub fn parse_with_warnings(content: &str) -> std::result::Result<(Self, Vec<String>), String> {
        let config = Self::parse(content)?;
        let mut warnings = Vec::new();
        if let Ok(table) = toml::from_str::<toml::Table>(content) {
            let mut unknown = Vec::new();
            collect_unknown_config_keys(&table, &mut unknown);
            if !unknown.is_empty() {
                warnings.push(format!("unknown key(s): {}", unknown.join(", ")));
            }
        }
        if !matches!(config.ui.diff_mode.as_str(), "unified" | "side-by-side") {
            warnings.push(format!(
                "unknown ui.diff_mode {:?} (expected \"unified\" or \"side-by-side\"; using \"unified\")",
                config.ui.diff_mode
            ));
        }
        Ok((config, warnings))
    }

    pub fn config_path() -> PathBuf {
        rui_core::paths::config_dir()
            .unwrap_or_else(|| PathBuf::from(".config/rui"))
            .join("config.toml")
    }
}

struct TableSchema {
    keys: &'static [&'static str],
    subtables: &'static [(&'static str, &'static TableSchema)],
    table_arrays: &'static [(&'static str, &'static [&'static str])],
}

const UI_LIST_SCHEMA: TableSchema = TableSchema {
    keys: &["draft", "hide_muted", "owner", "ci", "always_show_labels"],
    subtables: &[],
    table_arrays: &[],
};

const UI_REVIEW_SCHEMA: TableSchema = TableSchema {
    keys: &[
        "ignore_whitespace",
        "files",
        "hide_viewed",
        "hide_generated",
        "hide_resolved_comments",
        "comments_sort",
        "comments_sort_dir",
        "density",
        "line_length_indicator",
        "performance_mode",
        "progressive_load",
        "large_pr_changed_lines",
        "large_pr_changed_files",
        "defer_moved_detection",
        "annotation_budget_ms",
        "markdown_lazy_render",
        "syntax_theme",
    ],
    subtables: &[],
    table_arrays: &[],
};

const UI_SCHEMA: TableSchema = TableSchema {
    keys: &[
        "diff_mode",
        "theme",
        "icons",
        "which_key_delay_ms",
        "list",
        "review",
    ],
    subtables: &[("list", &UI_LIST_SCHEMA), ("review", &UI_REVIEW_SCHEMA)],
    table_arrays: &[],
};

const REVIEW_SCHEMA: TableSchema = TableSchema {
    keys: &[
        "default_comment_prefix",
        "description_summary_command",
        "description_summary_includes_changes",
    ],
    subtables: &[],
    table_arrays: &[],
};

const FILES_SCHEMA: TableSchema = TableSchema {
    keys: &["auto_generated", "tests"],
    subtables: &[],
    table_arrays: &[],
};

const SNIPPETS_SCHEMA: TableSchema = TableSchema {
    keys: &["comment", "merge", "agent_authored_pr", "agent_review_pr"],
    subtables: &[],
    table_arrays: &[
        ("agent_authored_pr", &["prompt", "when"]),
        ("agent_review_pr", &["prompt", "when"]),
    ],
};

const REFRESH_SCHEMA: TableSchema = TableSchema {
    keys: &[
        "pr_list_secs",
        "comments_secs",
        "checks_success_secs",
        "unresolved_secs",
    ],
    subtables: &[],
    table_arrays: &[],
};

const MULTIPLEXER_SCHEMA: TableSchema = TableSchema {
    keys: &["command", "when_env", "strip_env", "program_status"],
    subtables: &[],
    table_arrays: &[],
};

const TOOLS_SCHEMA: TableSchema = TableSchema {
    keys: &["editor", "agent", "markdown_opener"],
    subtables: &[],
    table_arrays: &[],
};

const AGENT_SCHEMA: TableSchema = TableSchema {
    keys: &[
        "backend",
        "backend_command",
        "preset",
        "command",
        "one_shot_command",
    ],
    subtables: &[],
    table_arrays: &[],
};

const ROOT_SCHEMA: TableSchema = TableSchema {
    keys: &[
        "ui",
        "review",
        "files",
        "snippets",
        "refresh",
        "multiplexer",
        "tools",
        "agent",
    ],
    subtables: &[
        ("ui", &UI_SCHEMA),
        ("review", &REVIEW_SCHEMA),
        ("files", &FILES_SCHEMA),
        ("snippets", &SNIPPETS_SCHEMA),
        ("refresh", &REFRESH_SCHEMA),
        ("multiplexer", &MULTIPLEXER_SCHEMA),
        ("tools", &TOOLS_SCHEMA),
        ("agent", &AGENT_SCHEMA),
    ],
    table_arrays: &[],
};

fn collect_unknown_config_keys(table: &toml::Table, unknown: &mut Vec<String>) {
    collect_unknown_table_keys(table, "", &ROOT_SCHEMA, unknown);
}

fn collect_unknown_table_keys(
    table: &toml::Table,
    prefix: &str,
    schema: &TableSchema,
    unknown: &mut Vec<String>,
) {
    for (key, value) in table {
        let full_key = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if !schema.keys.contains(&key.as_str()) {
            unknown.push(full_key);
            continue;
        }
        if let Some((_, subschema)) = schema
            .subtables
            .iter()
            .find(|(name, _)| *name == key.as_str())
            && let Some(subtable) = value.as_table()
        {
            collect_unknown_table_keys(subtable, &full_key, subschema, unknown);
        }
        if let Some((_, allowed)) = schema
            .table_arrays
            .iter()
            .find(|(name, _)| *name == key.as_str())
            && let Some(items) = value.as_array()
        {
            for (index, item) in items.iter().enumerate() {
                if let Some(item_table) = item.as_table() {
                    for item_key in item_table.keys() {
                        if !allowed.contains(&item_key.as_str()) {
                            unknown.push(format!("{full_key}[{index}].{item_key}"));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn a_malformed_config_is_reported_rather_than_silently_discarded() {
        let err = Config::parse("[ui.list]\ndraft = \"opne\"\n").unwrap_err();

        assert!(!err.is_empty(), "parse failure carried no diagnostic");
    }

    #[test]
    fn list_always_show_labels_parses_and_defaults_to_empty() {
        let config =
            Config::parse("[ui.list]\nalways_show_labels = [\"area/api\", \"size/L\"]\n").unwrap();
        assert_eq!(config.ui.list.always_show_labels, ["area/api", "size/L"]);
        assert!(Config::default().ui.list.always_show_labels.is_empty());
    }

    #[test]
    fn refresh_intervals_default_to_the_built_in_cadence() {
        let ticks = Config::parse("").unwrap().refresh.ticks();

        assert_eq!(ticks.pr_list, 375);
        assert_eq!(ticks.comments, 375);
        assert_eq!(ticks.checks_success, 1_500);
        assert_eq!(ticks.unresolved, 3_750);
    }

    #[test]
    fn refresh_intervals_are_read_in_seconds_and_floored_to_protect_the_api_budget() {
        let config = Config::parse(
            "[refresh]\npr_list_secs = 60\ncomments_secs = 0\nchecks_success_secs = 20\n",
        )
        .unwrap();
        let ticks = config.refresh.ticks();

        assert_eq!(ticks.pr_list, 750);
        assert_eq!(ticks.comments, 125, "0s was not raised to the 10s floor");
        assert_eq!(ticks.checks_success, 250);
        assert_eq!(ticks.unresolved, 3_750);
    }

    #[test]
    fn the_stale_threshold_uses_the_same_floor_as_the_poll() {
        let config = Config::parse("[refresh]\npr_list_secs = 0\n").unwrap();

        assert_eq!(config.refresh.effective_pr_list_secs(), 10);
    }

    #[test]
    fn agent_snippets_accept_plain_and_conditional_prompts() {
        let config = Config::parse(
            r#"
            [snippets]
            agent_authored_pr = [
              { prompt = "/fix-conflict", when = "conflicting" },
              { prompt = "/fix-ci", when = "checks_failed" },
              { prompt = "/fix-pr-comments", when = "unresolved_threads" },
              { prompt = "/address", when = "changes_requested" },
              { prompt = "/ready", when = "draft" },
              "/watch-pr",
            ]
            agent_review_pr = ["/watch-review"]
        "#,
        )
        .unwrap();

        let authored: Vec<_> = config
            .snippets
            .agent_authored_pr
            .iter()
            .map(|snippet| (snippet.prompt.as_str(), snippet.when))
            .collect();
        assert_eq!(
            authored,
            vec![
                ("/fix-conflict", Some(AgentPromptCondition::Conflicting)),
                ("/fix-ci", Some(AgentPromptCondition::ChecksFailed)),
                (
                    "/fix-pr-comments",
                    Some(AgentPromptCondition::UnresolvedThreads)
                ),
                ("/address", Some(AgentPromptCondition::ChangesRequested)),
                ("/ready", Some(AgentPromptCondition::Draft)),
                ("/watch-pr", None),
            ]
        );
        assert_eq!(config.snippets.agent_review_pr[0].prompt, "/watch-review");
        assert_eq!(config.snippets.agent_review_pr[0].when, None);
    }

    #[test]
    fn agent_snippets_reject_an_unknown_condition() {
        assert!(
            Config::parse(
                "[snippets]\nagent_authored_pr = [{ prompt = \"/x\", when = \"typo\" }]\n"
            )
            .is_err()
        );
    }

    #[test]
    fn agent_prompt_conditions_read_the_pr_state() {
        use rui_core::types::{ChecksState, PullRequest};
        let base = PullRequest::for_test("owner", "repo", 1);
        type Case = (AgentPromptCondition, fn(&mut PullRequest));
        let cases: Vec<Case> = vec![
            (AgentPromptCondition::Conflicting, |pr| {
                pr.conflicting = true
            }),
            (AgentPromptCondition::ChecksFailed, |pr| {
                pr.checks_state = ChecksState::Failure
            }),
            (AgentPromptCondition::UnresolvedThreads, |pr| {
                pr.unresolved_threads_hydrated = true;
                pr.unresolved_review_thread_count = 1;
            }),
            (AgentPromptCondition::ChangesRequested, |pr| {
                pr.review_decision = Some("CHANGES_REQUESTED".into())
            }),
            (AgentPromptCondition::Draft, |pr| pr.draft = true),
        ];
        for (condition, apply) in cases {
            assert!(!condition.matches(&base), "{condition:?} on a plain PR");
            let mut pr = base.clone();
            apply(&mut pr);
            assert!(condition.matches(&pr), "{condition:?}");
        }
        let mut unhydrated = base.clone();
        unhydrated.unresolved_review_thread_count = 1;
        assert!(!AgentPromptCondition::UnresolvedThreads.matches(&unhydrated));
    }

    #[test]
    fn a_valid_config_still_parses() {
        let config = Config::parse("[ui]\ndiff_mode = \"side-by-side\"\n").unwrap();

        assert_eq!(config.ui.diff_mode, "side-by-side");
    }

    #[test]
    fn which_key_delay_ms_defaults_and_accepts_toml_override() {
        let default_config = Config::parse("").unwrap();
        assert_eq!(default_config.ui.which_key_delay_ms, 400);

        let immediate = Config::parse("[ui]\nwhich_key_delay_ms = 0\n").unwrap();
        assert_eq!(immediate.ui.which_key_delay_ms, 0);

        let custom = Config::parse("[ui]\nwhich_key_delay_ms = 750\n").unwrap();
        assert_eq!(custom.ui.which_key_delay_ms, 750);
    }

    #[test]
    fn description_summary_includes_changes_is_opt_in() {
        assert!(
            !Config::default()
                .review
                .description_summary_includes_changes
        );
        let config: Config = toml::from_str(
            r#"
            [review]
            description_summary_includes_changes = true
            "#,
        )
        .unwrap();
        assert!(config.review.description_summary_includes_changes);
    }

    #[test]
    fn density_from_string() {
        let config: Config = toml::from_str(
            r#"
            [ui.review]
            density = "normal"
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.review.density, DensityMode::Normal);
    }

    #[test]
    fn density_default_is_signal() {
        let config = Config::default();
        assert_eq!(config.ui.review.density, DensityMode::Signal);
    }

    #[test]
    fn density_signal_from_string() {
        let config: Config = toml::from_str(
            r#"
            [ui.review]
            density = "signal"
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.review.density, DensityMode::Signal);
    }

    #[test]
    fn draft_filter_from_string() {
        let config: Config = toml::from_str(
            r#"
            [ui.list]
            draft = "open"
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.list.draft, DraftFilter::Open);
    }

    #[test]
    fn draft_filter_from_string_draft() {
        let config: Config = toml::from_str(
            r#"
            [ui.list]
            draft = "draft"
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.list.draft, DraftFilter::Draft);
    }

    #[test]
    fn draft_filter_default() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.ui.list.draft, DraftFilter::All);
    }

    #[test]
    fn owner_filter_defaults_to_involved_scope() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.ui.list.owner, PrOwnerFilter::involved());
        assert!(!config.ui.list.owner.requires_all_open_prs());
    }

    #[test]
    fn owner_filter_defaults_when_list_section_omits_owner() {
        let config: Config = toml::from_str(
            r#"
            [ui.list]
            hide_muted = true
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.list.owner, PrOwnerFilter::involved());
    }

    #[test]
    fn owner_filter_all_still_honors_explicit_config() {
        let config: Config = toml::from_str(
            r#"
            [ui.list]
            owner = "all"
        "#,
        )
        .unwrap();
        assert!(config.ui.list.owner.is_all());
        assert!(config.ui.list.owner.requires_all_open_prs());
    }

    #[test]
    fn legacy_hide_draft_true_becomes_open() {
        // Legacy config: hide_draft = true maps to the "draft" key via serde alias
        // But since we renamed the field, legacy users with `hide_draft = true`
        // would need the old key name. We use `draft` as the field name and
        // accept bool as untagged variant.
        let config: Config = toml::from_str(
            r#"
            [ui.list]
            draft = true
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.list.draft, DraftFilter::Open);
    }

    #[test]
    fn legacy_hide_draft_false_becomes_all() {
        let config: Config = toml::from_str(
            r#"
            [ui.list]
            draft = false
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.list.draft, DraftFilter::All);
    }

    #[test]
    fn review_performance_defaults() {
        let config: Config = toml::from_str("").unwrap();
        assert!(config.ui.review.progressive_load);
        assert_eq!(config.ui.review.performance_mode, PerformanceMode::Balanced);
        assert_eq!(config.ui.review.large_pr_changed_lines, 3000);
        assert_eq!(config.ui.review.large_pr_changed_files, 80);
        assert!(config.ui.review.defer_moved_detection);
        assert_eq!(config.ui.review.annotation_budget_ms, 12);
        assert!(config.ui.review.markdown_lazy_render);
    }

    #[test]
    fn custom_generated_patterns_do_not_disable_builtin_har_detection() {
        let config: Config = toml::from_str(
            r#"
            [files]
            auto_generated = ["*.snap"]
            "#,
        )
        .unwrap();
        assert!(crate::github::client::is_generated_path(
            "fixtures/map.har",
            &config.files.auto_generated
        ));
    }

    #[test]
    fn files_tests_patterns_parse_and_default_to_empty() {
        assert!(Config::default().files.tests.is_empty());
        let config = Config::parse(
            r#"
            [files]
            tests = ["qa/**", "*_harness.rs", "!src/fixtures/**"]
            "#,
        )
        .unwrap();
        assert_eq!(
            config.files.tests,
            ["qa/**", "*_harness.rs", "!src/fixtures/**"]
        );
        assert!(crate::types::is_test_path(
            "qa/smoke.rs",
            &config.files.tests
        ));
        assert!(crate::types::is_test_path(
            "src/api_harness.rs",
            &config.files.tests
        ));
        assert!(crate::types::is_test_path(
            "tests/unit.rs",
            &config.files.tests
        ));
        assert!(!crate::types::is_test_path(
            "src/fixtures/seed.rs",
            &config.files.tests
        ));
    }

    #[test]
    fn review_performance_toml_override() {
        let config: Config = toml::from_str(
            r#"
            [ui.review]
            performance_mode = "speed"
            progressive_load = false
            large_pr_changed_lines = 5000
            large_pr_changed_files = 120
            defer_moved_detection = false
            annotation_budget_ms = 5
            markdown_lazy_render = false
        "#,
        )
        .unwrap();
        assert_eq!(config.ui.review.performance_mode, PerformanceMode::Speed);
        assert!(!config.ui.review.progressive_load);
        assert_eq!(config.ui.review.large_pr_changed_lines, 5000);
        assert_eq!(config.ui.review.large_pr_changed_files, 120);
        assert!(!config.ui.review.defer_moved_detection);
        assert_eq!(config.ui.review.annotation_budget_ms, 5);
        assert!(!config.ui.review.markdown_lazy_render);
    }

    #[test]
    fn review_syntax_theme_toml_override() {
        let config: Config = toml::from_str(
            r#"
            [ui.review]
            syntax_theme = "/tmp/github_dark.tmTheme"
        "#,
        )
        .unwrap();
        assert_eq!(
            config.ui.review.syntax_theme.as_deref(),
            Some("/tmp/github_dark.tmTheme")
        );
    }

    #[test]
    fn multiplexer_config_defaults_to_builtin_detection() {
        let config = Config::parse("").unwrap();
        assert!(config.multiplexer.command.is_empty());
        assert!(config.multiplexer.when_env.is_empty());
        assert!(config.multiplexer.strip_env.is_empty());
    }

    #[test]
    fn multiplexer_config_accepts_string_or_argv_command_and_env_lists() {
        let from_string = Config::parse(
            r#"
            [multiplexer]
            command = "rui-mux-wezterm"
            when_env = ["WEZTERM_PANE"]
            strip_env = ["WEZTERM_PANE", "WEZTERM_UNIX_SOCKET"]
            "#,
        )
        .unwrap();
        assert_eq!(from_string.multiplexer.command, ["rui-mux-wezterm"]);
        assert_eq!(from_string.multiplexer.when_env, ["WEZTERM_PANE"]);
        assert_eq!(
            from_string.multiplexer.strip_env,
            ["WEZTERM_PANE", "WEZTERM_UNIX_SOCKET"]
        );

        let from_array = Config::parse(
            r#"
            [multiplexer]
            command = ["my-mux", "--profile", "dev"]
            "#,
        )
        .unwrap();
        assert_eq!(
            from_array.multiplexer.command,
            ["my-mux", "--profile", "dev"]
        );

        let empty_string = Config::parse("[multiplexer]\ncommand = \"\"\n").unwrap();
        assert!(empty_string.multiplexer.command.is_empty());

        let blank_program = Config::parse("[multiplexer]\ncommand = [\"\", \"--flag\"]\n");
        assert!(blank_program.is_err());
    }

    #[test]
    fn multiplexer_program_status_defaults_to_auto_and_parses_explicit_modes() {
        assert_eq!(
            Config::parse("").unwrap().multiplexer.program_status,
            ProgramStatusMode::Auto
        );
        assert_eq!(
            Config::parse("[multiplexer]\nprogram_status = \"always\"\n")
                .unwrap()
                .multiplexer
                .program_status,
            ProgramStatusMode::Always
        );
        assert_eq!(
            Config::parse("[multiplexer]\nprogram_status = \"never\"\n")
                .unwrap()
                .multiplexer
                .program_status,
            ProgramStatusMode::Never
        );
        assert!(Config::parse("[multiplexer]\nprogram_status = \"bogus\"\n").is_err());
    }

    #[test]
    fn tools_config_parses_string_and_argv_commands() {
        let default_cfg = Config::parse("").unwrap();
        assert!(default_cfg.tools.editor.is_empty());
        assert!(default_cfg.tools.agent.is_empty());
        assert!(default_cfg.tools.markdown_opener.is_empty());

        let from_strings = Config::parse(
            r#"
            [tools]
            editor = 'code --wait --profile "My Profile"'
            agent = "codex"
            markdown_opener = "mo --target rui --open"
            "#,
        )
        .unwrap();
        assert_eq!(
            from_strings.tools.editor,
            ["code", "--wait", "--profile", "My Profile"]
        );
        assert_eq!(from_strings.tools.agent, ["codex"]);
        assert_eq!(
            from_strings.tools.markdown_opener,
            ["mo", "--target", "rui", "--open"]
        );

        let from_arrays = Config::parse(
            r#"
            [tools]
            editor = ["/Applications/My Editor/bin/ed", "--wait"]
            markdown_opener = ["glow", "{url}"]
            "#,
        )
        .unwrap();
        assert_eq!(
            from_arrays.tools.editor,
            ["/Applications/My Editor/bin/ed", "--wait"]
        );
        assert_eq!(from_arrays.tools.markdown_opener, ["glow", "{url}"]);

        let empty_string = Config::parse("[tools]\neditor = \"   \"\n").unwrap();
        assert!(empty_string.tools.editor.is_empty());

        assert!(Config::parse("[tools]\neditor = [\"\", \"--wait\"]\n").is_err());
        assert!(Config::parse("[tools]\neditor = '\"unterminated'\n").is_err());
    }

    #[test]
    fn agent_backend_defaults_to_auto_and_parses_explicit_modes() {
        assert_eq!(
            Config::parse("").unwrap().agent.backend,
            AgentBackendMode::Auto
        );
        assert_eq!(
            Config::parse("[agent]\nbackend = \"rex\"\n")
                .unwrap()
                .agent
                .backend,
            AgentBackendMode::Rex
        );
        assert_eq!(
            Config::parse("[agent]\nbackend = \"claude\"\n")
                .unwrap()
                .agent
                .backend,
            AgentBackendMode::Claude
        );
        assert_eq!(
            Config::parse("[agent]\nbackend = \"tmux\"\n")
                .unwrap()
                .agent
                .backend,
            AgentBackendMode::Tmux
        );
        assert_eq!(
            Config::parse("[agent]\nbackend = \"command\"\n")
                .unwrap()
                .agent
                .backend,
            AgentBackendMode::Command
        );
        assert!(Config::parse("[agent]\nbackend = \"bogus\"\n").is_err());

        let (full, warnings) = Config::parse_with_warnings(
            r#"
            [agent]
            backend = "command"
            backend_command = ["rui-agent-adapter", "--verbose"]
            preset = "codex"
            command = "codex -m my-model"
            one_shot_command = ["codex", "exec", "{prompt}"]
            "#,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(full.agent.backend, AgentBackendMode::Command);
        assert_eq!(
            full.agent.backend_command,
            ["rui-agent-adapter", "--verbose"]
        );
        assert_eq!(full.agent.preset, AgentPresetMode::Codex);
        assert_eq!(full.agent.command, ["codex", "-m", "my-model"]);
        assert_eq!(full.agent.one_shot_command, ["codex", "exec", "{prompt}"]);

        let spec = rui_core::background_agent::AgentBackendSpec::from(&full.agent);
        assert_eq!(
            spec.backend,
            rui_core::background_agent::AgentBackendKind::Command
        );
        assert_eq!(spec.cli.preset, rui_core::agent_cli::AgentCliPreset::Codex);
        assert_eq!(spec.cli.command, ["codex", "-m", "my-model"]);

        assert_eq!(
            Config::parse("[agent]\npreset = \"antigravity\"\n")
                .unwrap()
                .agent
                .preset,
            AgentPresetMode::Antigravity
        );
    }

    #[test]
    fn load_from_path_with_warning_surfaces_parse_error_for_tui() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui.list]\ndraft = \"opne\"\n").unwrap();

        let (config, warning) = Config::load_from_path_with_warning(&path);

        assert_eq!(config.ui.list.draft, DraftFilter::All);
        let warning = warning.expect("malformed config should return a TUI warning");
        assert!(warning.contains("config.toml"));
        assert!(warning.contains("using defaults"));
    }

    #[test]
    fn load_from_path_with_warning_reports_unknown_keys_while_preserving_valid_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[ui]\ntheme = \"light\"\ndiff_mod = \"side-by-side\"\n[unknown_section]\nfoo = 1\n",
        )
        .unwrap();

        let (config, warning) = Config::load_from_path_with_warning(&path);

        assert_eq!(config.ui.theme, ThemePreference::Light);
        let warning = warning.expect("unknown keys should return a TUI warning");
        assert!(warning.contains("ui.diff_mod"), "{warning}");
        assert!(warning.contains("unknown_section"), "{warning}");
    }

    #[test]
    fn parse_with_warnings_accepts_all_known_fields_and_flags_bad_diff_mode() {
        let (_, warnings) = Config::parse_with_warnings(
            r#"
            [ui]
            diff_mode = "side-by-side"
            theme = "dark"
            icons = "nerd"
            which_key_delay_ms = 200

            [ui.list]
            draft = "open"
            hide_muted = false
            owner = "all"
            ci = ["failed", "pending"]
            always_show_labels = ["area/api"]

            [ui.review]
            ignore_whitespace = true
            files = "impl"
            hide_viewed = false
            hide_generated = true
            hide_resolved_comments = false
            comments_sort = "updated"
            comments_sort_dir = "desc"
            density = "normal"
            line_length_indicator = 100
            performance_mode = "speed"
            progressive_load = false
            large_pr_changed_lines = 4000
            large_pr_changed_files = 100
            defer_moved_detection = false
            annotation_budget_ms = 8
            markdown_lazy_render = false
            syntax_theme = "base16-ocean.dark"

            [review]
            default_comment_prefix = "nit: "
            description_summary_command = ["cat"]
            description_summary_includes_changes = true

            [files]
            auto_generated = ["*.snap"]
            tests = ["qa/**"]

            [snippets]
            comment = ["nit: "]
            merge = ["LGTM"]
            agent_authored_pr = [{ prompt = "/fix", when = "checks_failed" }, "/watch"]
            agent_review_pr = ["/review"]

            [refresh]
            pr_list_secs = 30
            comments_secs = 30
            checks_success_secs = 120
            unresolved_secs = 300

            [multiplexer]
            command = ["rui-mux"]
            when_env = ["ZELLIJ"]
            strip_env = ["ZELLIJ"]
            program_status = "auto"

            [tools]
            editor = ["code", "--wait"]
            agent = ["claude"]
            markdown_opener = ["mo", "{url}"]

            [agent]
            backend = "claude"
            "#,
        )
        .unwrap();
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        let (_, bad_diff) =
            Config::parse_with_warnings("[ui]\ndiff_mode = \"side_by_side\"\n").unwrap();
        assert_eq!(bad_diff.len(), 1);
        assert!(bad_diff[0].contains("ui.diff_mode"), "{bad_diff:?}");

        let (_, bad_snippet_key) = Config::parse_with_warnings(
            "[snippets]\nagent_authored_pr = [{ prompt = \"/fix\", cond = \"draft\" }]\n",
        )
        .unwrap();
        assert_eq!(bad_snippet_key.len(), 1);
        assert!(
            bad_snippet_key[0].contains("snippets.agent_authored_pr[0].cond"),
            "{bad_snippet_key:?}"
        );
    }

    #[test]
    fn ui_theme_defaults_to_auto_and_parses_explicit_modes() {
        assert_eq!(Config::parse("").unwrap().ui.theme, ThemePreference::Auto);
        assert_eq!(
            Config::parse("[ui]\ntheme = \"light\"\n").unwrap().ui.theme,
            ThemePreference::Light
        );
        assert_eq!(
            Config::parse("[ui]\ntheme = \"dark\"\n").unwrap().ui.theme,
            ThemePreference::Dark
        );
        assert_eq!(
            Config::parse("[ui]\ntheme = \"auto\"\n").unwrap().ui.theme,
            ThemePreference::Auto
        );
        assert!(Config::parse("[ui]\ntheme = \"sepia\"\n").is_err());
    }

    #[test]
    fn ui_icons_defaults_to_auto_and_parses_explicit_modes() {
        assert_eq!(Config::parse("").unwrap().ui.icons, IconPreference::Auto);
        assert_eq!(
            Config::parse("[ui]\nicons = \"nerd\"\n").unwrap().ui.icons,
            IconPreference::Nerd
        );
        assert_eq!(
            Config::parse("[ui]\nicons = \"unicode\"\n")
                .unwrap()
                .ui
                .icons,
            IconPreference::Unicode
        );
        assert_eq!(
            Config::parse("[ui]\nicons = \"auto\"\n").unwrap().ui.icons,
            IconPreference::Auto
        );
        assert!(Config::parse("[ui]\nicons = \"emoji\"\n").is_err());
    }

    #[test]
    fn review_comments_sort_defaults_to_created_asc_and_parses_explicit_values() {
        let default_cfg = Config::parse("").unwrap();
        assert_eq!(default_cfg.ui.review.comments_sort, CommentSortKey::Created);
        assert_eq!(default_cfg.ui.review.comments_sort_dir, SortDir::Asc);

        let parsed = Config::parse(
            "[ui.review]\ncomments_sort = \"updated\"\ncomments_sort_dir = \"desc\"\n",
        )
        .unwrap();
        assert_eq!(parsed.ui.review.comments_sort, CommentSortKey::Updated);
        assert_eq!(parsed.ui.review.comments_sort_dir, SortDir::Desc);

        let path_cfg = Config::parse("[ui.review]\ncomments_sort = \"path\"\n").unwrap();
        assert_eq!(path_cfg.ui.review.comments_sort, CommentSortKey::Path);

        let unresolved_cfg =
            Config::parse("[ui.review]\ncomments_sort = \"unresolved\"\n").unwrap();
        assert_eq!(
            unresolved_cfg.ui.review.comments_sort,
            CommentSortKey::Unresolved
        );

        assert!(Config::parse("[ui.review]\ncomments_sort = \"author\"\n").is_err());
        assert!(Config::parse("[ui.review]\ncomments_sort_dir = \"up\"\n").is_err());
    }
}
