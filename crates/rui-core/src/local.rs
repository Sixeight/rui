pub mod worktree;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use notify::event::{CreateKind, ModifyKind};
use notify::{
    Config as NotifyConfig, EventKind, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind,
};
use tokio::sync::Notify;

pub struct LocalFileWatcher {
    watcher: RecommendedWatcher,
    tree: Option<WatchedTree>,
    pending: Arc<AtomicBool>,
    tree_changes: Arc<Mutex<TreeChanges>>,
    notify: Arc<Notify>,
}

impl LocalFileWatcher {
    pub fn new(root: &Path) -> Result<Self> {
        let watches_each_directory = RecommendedWatcher::kind() == WatcherKind::Inotify;
        let git_dir = absolute_git_dir(root)?;
        let pending = Arc::new(AtomicBool::new(false));
        let tree_changes = Arc::new(Mutex::new(TreeChanges::default()));
        let notify = Arc::new(Notify::new());
        let callback_git_dir = git_dir.clone();
        let callback_pending = Arc::clone(&pending);
        let callback_tree_changes = Arc::clone(&tree_changes);
        let callback_notify = Arc::clone(&notify);
        let mut watcher = RecommendedWatcher::new(
            move |result: notify::Result<notify::Event>| {
                let Ok(event) = result else {
                    return;
                };
                if watches_each_directory
                    && callback_tree_changes
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .record(&event, &callback_git_dir)
                {
                    callback_notify.notify_one();
                }
                if should_refresh_local_change(&event.paths, &event.kind, &callback_git_dir)
                    && !callback_pending.swap(true, Ordering::AcqRel)
                {
                    callback_notify.notify_one();
                }
            },
            NotifyConfig::default(),
        )?;
        let tree = if watches_each_directory {
            watch_git_metadata(&mut watcher, &git_dir)?;
            let mut tree = WatchedTree::new(root)?;
            tree.watch_directories(vec![root.to_path_buf()], &mut |dir| {
                watch_directory(&mut watcher, dir)
            })?;
            Some(tree)
        } else {
            watcher.watch(root, RecursiveMode::Recursive)?;
            None
        };
        Ok(Self {
            watcher,
            tree,
            pending,
            tree_changes,
            notify,
        })
    }

    pub fn notification(&self) -> Arc<Notify> {
        Arc::clone(&self.notify)
    }

    pub fn take_pending(&mut self) -> bool {
        let changed = self.pending.swap(false, Ordering::AcqRel);
        let tree_changes = std::mem::take(
            &mut *self
                .tree_changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if let Some(tree) = self.tree.as_mut() {
            let watcher = &mut self.watcher;
            if let Err(error) = tree.apply(tree_changes, &mut |dir| watch_directory(watcher, dir)) {
                tracing::warn!(error = %error, "local_file_watcher_add_failed");
            }
        }
        changed
    }
}

#[derive(Default)]
struct TreeChanges {
    created_dirs: Vec<PathBuf>,
    ignore_rule_dirs: Vec<PathBuf>,
    index_changed: bool,
}

impl TreeChanges {
    /// Returns true for changes that need a watch update even when the diff is unchanged.
    fn record(&mut self, event: &notify::Event, git_dir: &Path) -> bool {
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        let mut changed = false;
        for path in &event.paths {
            if path.starts_with(git_dir) || is_git_path(path) {
                if path.parent() == Some(git_dir) && path.file_name() == Some("index".as_ref()) {
                    self.index_changed = true;
                    changed = true;
                }
            } else if path.file_name() == Some(".gitignore".as_ref()) {
                if let Some(dir) = path.parent() {
                    self.ignore_rule_dirs.push(dir.to_path_buf());
                    changed = true;
                }
            } else if may_add_directory(&event.kind) {
                self.created_dirs.push(path.clone());
            }
        }
        changed
    }
}

fn may_add_directory(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(CreateKind::Folder | CreateKind::Any)
            | EventKind::Modify(ModifyKind::Name(_))
    )
}

struct WatchedTree {
    root: PathBuf,
    tracked: HashMap<PathBuf, TrackedPaths>,
    ignored_dirs: HashSet<PathBuf>,
}

impl WatchedTree {
    fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            root: root.to_path_buf(),
            tracked: HashMap::from([(root.to_path_buf(), tracked_paths(root)?)]),
            ignored_dirs: HashSet::new(),
        })
    }

    fn apply(
        &mut self,
        changes: TreeChanges,
        watch: &mut dyn FnMut(&Path) -> Result<()>,
    ) -> Result<()> {
        let mut starts = changes.created_dirs;
        if changes.index_changed {
            let tracked = tracked_paths(&self.root)?;
            if let Some(previous) = self.tracked.get(&self.root) {
                starts.extend(
                    tracked
                        .dirs
                        .difference(&previous.dirs)
                        .chain(tracked.gitlinks.difference(&previous.gitlinks))
                        .filter_map(|path| std::str::from_utf8(path).ok())
                        .map(|path| self.root.join(path)),
                );
            }
            self.tracked.insert(self.root.clone(), tracked);
        }
        if !changes.ignore_rule_dirs.is_empty() {
            self.ignored_dirs.retain(|ignored| {
                let affected = changes
                    .ignore_rule_dirs
                    .iter()
                    .any(|dir| ignored.starts_with(dir));
                if affected {
                    starts.push(ignored.clone());
                }
                !affected
            });
        }
        self.watch_directories(starts, watch)
    }

    fn watch_directories(
        &mut self,
        mut starts: Vec<PathBuf>,
        watch: &mut dyn FnMut(&Path) -> Result<()>,
    ) -> Result<()> {
        starts.retain(|dir| is_directory(dir));
        starts.sort();
        let mut by_repository: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
        let mut outermost: Option<PathBuf> = None;
        for start in starts {
            if outermost.as_ref().is_some_and(|dir| start.starts_with(dir)) {
                continue;
            }
            by_repository
                .entry(self.repository_of(&start))
                .or_default()
                .push(start.clone());
            outermost = Some(start);
        }
        for (repository, starts) in by_repository {
            match self.walk(&repository, starts, watch) {
                Err(error) if repository != self.root => {
                    tracing::warn!(error = %error, path = %repository.display(), "local_file_watcher_submodule_skipped");
                }
                result => result?,
            }
        }
        Ok(())
    }

    /// Skips `path` itself so a submodule root is classified by its superproject.
    fn repository_of(&self, path: &Path) -> PathBuf {
        path.ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(&self.root))
            .find(|dir| *dir == self.root || dir.join(".git").exists())
            .unwrap_or(&self.root)
            .to_path_buf()
    }

    /// Watching each directory before listing it means a new child is either listed or reported.
    fn walk(
        &mut self,
        repository: &Path,
        starts: Vec<PathBuf>,
        watch: &mut dyn FnMut(&Path) -> Result<()>,
    ) -> Result<()> {
        let tracked = match self.tracked.entry(repository.to_path_buf()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(tracked_paths(repository)?)
            }
        };
        let mut submodules = Vec::new();
        let mut level = starts;
        while !level.is_empty() {
            let (kept, ignored) = classify_directories(repository, tracked, level)?;
            self.ignored_dirs.extend(ignored);
            let mut next = Vec::new();
            for dir in kept {
                if dir != repository && dir.join(".git").exists() {
                    if tracked.gitlinks.contains(relative_bytes(repository, &dir)) {
                        submodules.push(dir);
                    }
                    continue;
                }
                watch(&dir)?;
                next.extend(child_directories(&dir));
            }
            level = next;
        }
        for submodule in submodules {
            if let Err(error) = self.walk(&submodule, vec![submodule.clone()], watch) {
                tracing::warn!(error = %error, path = %submodule.display(), "local_file_watcher_submodule_skipped");
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct TrackedPaths {
    dirs: HashSet<Vec<u8>>,
    gitlinks: HashSet<Vec<u8>>,
}

impl TrackedPaths {
    fn contains(&self, path: &[u8]) -> bool {
        self.dirs.contains(path) || self.gitlinks.contains(path)
    }
}

fn is_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

fn watch_directory(watcher: &mut RecommendedWatcher, dir: &Path) -> Result<()> {
    match watcher.watch(dir, RecursiveMode::NonRecursive) {
        Ok(()) => Ok(()),
        Err(error) if is_missing_path_error(&error) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn is_missing_path_error(error: &notify::Error) -> bool {
    match &error.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(io) => io.kind() == std::io::ErrorKind::NotFound,
        _ => false,
    }
}

fn absolute_git_dir(root: &Path) -> Result<PathBuf> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--absolute-git-dir"])
        .current_dir(root)
        .output()
        .context("Failed to run git rev-parse")?;
    if !output.status.success() {
        anyhow::bail!("git rev-parse --absolute-git-dir failed: {}", output.status);
    }
    Ok(PathBuf::from(String::from_utf8(output.stdout)?.trim_end()))
}

fn watch_git_metadata(watcher: &mut RecommendedWatcher, git_dir: &Path) -> Result<()> {
    watcher.watch(git_dir, RecursiveMode::NonRecursive)?;
    for name in ["refs", "logs"] {
        let dir = git_dir.join(name);
        if dir.is_dir() {
            watcher.watch(&dir, RecursiveMode::Recursive)?;
        }
    }
    Ok(())
}

fn child_directories(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name() != ".git")
        .map(|entry| entry.path())
        .collect()
}

fn tracked_paths(repository: &Path) -> Result<TrackedPaths> {
    let output = std::process::Command::new("git")
        .args(["ls-files", "-z", "--stage"])
        .current_dir(repository)
        .output()
        .context("Failed to run git ls-files")?;
    if !output.status.success() {
        anyhow::bail!("git ls-files failed: {}", output.status);
    }
    let mut tracked = TrackedPaths::default();
    for entry in output.stdout.split(|byte| *byte == 0) {
        let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let file = &entry[tab + 1..];
        if entry.starts_with(b"160000 ") {
            tracked.gitlinks.insert(file.to_vec());
        }
        for (index, _) in file
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, byte)| **byte == b'/')
        {
            if !tracked.dirs.insert(file[..index].to_vec()) {
                break;
            }
        }
    }
    Ok(tracked)
}

fn classify_directories(
    repository: &Path,
    tracked: &TrackedPaths,
    dirs: Vec<PathBuf>,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut kept, untracked): (Vec<PathBuf>, Vec<PathBuf>) = dirs
        .into_iter()
        .partition(|dir| dir == repository || tracked.contains(relative_bytes(repository, dir)));
    let ignored_names = ignored_paths(repository, &untracked)?;
    let (ignored, unignored): (Vec<PathBuf>, Vec<PathBuf>) = untracked
        .into_iter()
        .partition(|dir| ignored_names.contains(relative_bytes(repository, dir)));
    kept.extend(unignored);
    Ok((kept, ignored))
}

/// Paths go in with a `./` prefix so names starting with `:` are not read as pathspec magic.
fn ignored_paths(repository: &Path, paths: &[PathBuf]) -> Result<HashSet<Vec<u8>>> {
    if paths.is_empty() {
        return Ok(HashSet::new());
    }
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(b"./");
        input.extend_from_slice(relative_bytes(repository, path));
        input.push(0);
    }
    let mut child = std::process::Command::new("git")
        .args(["check-ignore", "--stdin", "-z", "--no-index"])
        .current_dir(repository)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("Failed to run git check-ignore")?;
    let mut stdin = child.stdin.take().context("git check-ignore stdin")?;
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child
        .wait_with_output()
        .context("Failed to run git check-ignore")?;
    writer
        .join()
        .map_err(|_| anyhow::anyhow!("git check-ignore writer panicked"))?
        .context("Failed to write to git check-ignore")?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        anyhow::bail!("git check-ignore failed: {}", output.status);
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| path.strip_prefix(b"./"))
        .map(<[u8]>::to_vec)
        .collect())
}

fn relative_bytes<'a>(root: &Path, path: &'a Path) -> &'a [u8] {
    path.strip_prefix(root)
        .unwrap_or(path)
        .as_os_str()
        .as_encoded_bytes()
}

fn should_refresh_local_change(paths: &[PathBuf], kind: &EventKind, git_dir: &Path) -> bool {
    !matches!(kind, EventKind::Access(_))
        && paths.iter().any(|path| {
            is_git_commit_metadata_path(path) || !(is_git_path(path) || path.starts_with(git_dir))
        })
}

fn is_git_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == ".git")
}

fn is_git_commit_metadata_path(path: &Path) -> bool {
    if path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(".lock"))
    {
        return false;
    }

    let mut components = path.components();
    while let Some(component) = components.next() {
        if component.as_os_str() != ".git" {
            continue;
        }
        return matches!(
            components.next().map(|component| component.as_os_str()),
            Some(name)
                if name == "HEAD"
                    || name == "logs"
                    || name == "packed-refs"
                    || name == "refs"
        );
    }
    false
}

#[derive(Clone)]
pub struct LocalRepo {
    pub root: PathBuf,
    pub owner: String,
    pub repo: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalDiffMode {
    MainBranch,
    Uncommitted,
}

#[tracing::instrument(skip_all)]
pub fn detect_local_repo() -> Result<Option<LocalRepo>> {
    detect_repo(None, true)
}

/// Detect a git repository containing `dir` with a GitHub remote.
#[tracing::instrument(skip_all)]
pub fn detect_local_repo_at(dir: &Path) -> Result<Option<LocalRepo>> {
    detect_repo(Some(dir), true)
}

/// Detect a git repository for `--local`, even when it has no GitHub remote.
#[tracing::instrument(skip_all)]
pub fn detect_local_git_repo() -> Result<Option<LocalRepo>> {
    detect_repo(None, false)
}

/// Detect a git repository containing `dir`, even when it has no GitHub remote.
#[tracing::instrument(skip_all)]
pub fn detect_local_git_repo_at(dir: &Path) -> Result<Option<LocalRepo>> {
    detect_repo(Some(dir), false)
}

fn detect_repo(dir: Option<&Path>, require_github_remote: bool) -> Result<Option<LocalRepo>> {
    let Some(root) = detect_git_root(dir)? else {
        return Ok(None);
    };

    detect_repo_at(root, require_github_remote)
}

fn detect_repo_at(root: PathBuf, require_github_remote: bool) -> Result<Option<LocalRepo>> {
    let github_repo = detect_github_remote(&root)?;
    if require_github_remote && github_repo.is_none() {
        return Ok(None);
    }

    Ok(Some(build_local_repo(root, github_repo)))
}

fn detect_git_root(dir: Option<&Path>) -> Result<Option<PathBuf>> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["rev-parse", "--show-toplevel"]);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    let output = cmd.output().context("Failed to run git rev-parse")?;

    if !output.status.success() {
        return Ok(None);
    }

    Ok(Some(PathBuf::from(
        String::from_utf8(output.stdout)?.trim(),
    )))
}

fn detect_github_remote(root: &Path) -> Result<Option<(String, String)>> {
    let output = std::process::Command::new("git")
        .args(["remote", "-v"])
        .current_dir(root)
        .output()
        .context("Failed to run git remote -v")?;

    if !output.status.success() {
        return Ok(None);
    }

    let remotes = String::from_utf8(output.stdout)?;
    Ok(remotes
        .lines()
        .filter(|line| line.contains("(fetch)"))
        .find_map(parse_remote_url))
}

fn build_local_repo(root: PathBuf, github_repo: Option<(String, String)>) -> LocalRepo {
    let (owner, repo) = github_repo.unwrap_or_else(|| {
        let repo = root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("repository")
            .to_string();
        ("local".to_string(), repo)
    });
    LocalRepo { root, owner, repo }
}

fn parse_remote_url(line: &str) -> Option<(String, String)> {
    let url = line.split_whitespace().nth(1)?;

    // SSH: git@github.com:owner/repo.git
    if let Some(path) = url.strip_prefix("git@github.com:") {
        return parse_owner_repo(path);
    }

    // HTTPS: https://github.com/owner/repo.git
    if let Some(rest) = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
    {
        return parse_owner_repo(rest);
    }

    // SSH with ssh:// prefix: ssh://git@github.com/owner/repo.git
    if let Some(rest) = url.strip_prefix("ssh://git@github.com/") {
        return parse_owner_repo(rest);
    }

    None
}

fn parse_owner_repo(path: &str) -> Option<(String, String)> {
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.splitn(2, '/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.to_string();
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some((owner, repo))
}

pub fn list_worktrees(local: &LocalRepo) -> Vec<(PathBuf, String)> {
    if local.root.as_os_str().is_empty() {
        return Vec::new();
    }
    let Ok(entries) = git_waku::git::worktree_list(&local.root) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|(path, branch)| Some((PathBuf::from(path), branch?)))
        .collect()
}

fn find_worktree_path(root: &std::path::Path, branch: &str) -> Option<PathBuf> {
    if root.as_os_str().is_empty() {
        return None;
    }
    let entries = git_waku::git::worktree_list(root).ok()?;
    entries
        .into_iter()
        .find(|(_, b)| b.as_deref() == Some(branch))
        .map(|(path, _)| PathBuf::from(path))
}

pub fn worktree_path_for_branch(local: &LocalRepo, branch: &str) -> Option<PathBuf> {
    find_worktree_path(&local.root, branch)
}

pub fn run_waku_background_hooks(worktree: &Path, hooks: &[String]) -> Result<()> {
    git_waku::cmd::create::background_hooks(worktree, hooks)
}

pub fn run_waku_background_fetch(
    root: &Path,
    worktree: &Path,
    merge_ref: Option<&str>,
) -> Result<()> {
    git_waku::cmd::create::background_fetch(root, worktree, merge_ref)
}

fn is_waku_background_hooks_spawn_not_found(err: &anyhow::Error) -> bool {
    let mentions_hooks = err.chain().any(|cause| {
        cause
            .to_string()
            .contains("failed to start background hooks")
    });
    mentions_hooks && has_not_found_io_error(err)
}

fn is_waku_background_spawn_not_found(err: &anyhow::Error) -> bool {
    let mentions_background = err.chain().any(|cause| {
        let text = cause.to_string();
        text.contains("failed to start background hooks")
            || text.contains("failed to start background fetch")
    });
    mentions_background && has_not_found_io_error(err)
}

fn has_not_found_io_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::NotFound)
    })
}

fn worktree_git_dir(wt_path: &Path) -> Option<PathBuf> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(wt_path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    Some(if path.is_absolute() {
        path
    } else {
        wt_path.join(path)
    })
}

fn spawn_waku_background_hooks_with_installed_exe(wt_path: &Path, hooks: &[String]) {
    let Ok(current_exe) = std::env::current_exe() else {
        return;
    };
    let executable = crate::background_agent::installed_executable(current_exe);
    let (stdout, stderr) = worktree_git_dir(wt_path)
        .map(|git_dir| git_dir.join("waku-post-create.log"))
        .and_then(|log_path| std::fs::File::create(log_path).ok())
        .and_then(|file| {
            let err_file = file.try_clone().ok()?;
            Some((
                std::process::Stdio::from(file),
                std::process::Stdio::from(err_file),
            ))
        })
        .unwrap_or_else(|| (std::process::Stdio::null(), std::process::Stdio::null()));

    if let Err(error) = std::process::Command::new(&executable)
        .arg("__background-hooks")
        .arg(wt_path)
        .arg("--")
        .args(hooks)
        .stdin(std::process::Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
    {
        tracing::warn!(
            %error,
            executable = %executable.display(),
            "waku_background_hooks_fallback_spawn_failed"
        );
    }
}

fn recover_waku_background_spawn_failure(
    root: &Path,
    branch: &str,
    result: Result<PathBuf>,
    spawn_hooks: impl FnOnce(&Path, &[String]),
) -> Result<PathBuf> {
    match result {
        Ok(path) => Ok(path),
        Err(err) if is_waku_background_spawn_not_found(&err) => {
            let Some(wt_path) = find_worktree_path(root, branch) else {
                return Err(err);
            };
            if is_waku_background_hooks_spawn_not_found(&err)
                && let Ok(config) = git_waku::config::Config::load(root)
            {
                let hooks: Vec<String> = config
                    .values("waku.hook.postcreate")
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                if !hooks.is_empty() {
                    spawn_hooks(&wt_path, &hooks);
                }
            }
            Ok(wt_path)
        }
        Err(err) => Err(err),
    }
}

fn run_waku_create(
    root: &Path,
    branch: &str,
    opts: git_waku::cmd::create::CreateOptions,
) -> Result<PathBuf> {
    let result = git_waku::cmd::create::run(branch, opts);
    recover_waku_background_spawn_failure(root, branch, result, |wt_path, hooks| {
        spawn_waku_background_hooks_with_installed_exe(wt_path, hooks);
    })
}

#[tracing::instrument(skip_all)]
pub fn ensure_worktree(local: &LocalRepo, branch: &str, log: &dyn Fn(&str)) -> Result<PathBuf> {
    if let Some(path) = find_worktree_path(&local.root, branch) {
        return Ok(path);
    }

    // Fetch the remote branch so that refs/remotes/origin/<branch> exists
    // before git-waku tries to create the worktree. Without this, waku
    // falls back to HEAD (= main) when the ref is missing locally.
    fetch_remote_branch(&local.root, branch, log);
    let from = if git_waku::git::remote_branch_exists(&local.root, branch) {
        format!("origin/{branch}")
    } else {
        "HEAD".to_string()
    };

    log(&format!("$ git waku new {branch}"));
    run_waku_create(
        &local.root,
        branch,
        git_waku::cmd::create::CreateOptions {
            quiet: true,
            root: Some(local.root.clone()),
            from: Some(from),
            no_fetch: true,
            ..Default::default()
        },
    )
    .context("Failed to create worktree")
}

/// Create a worktree for a GitHub pull request, including pull requests whose
/// head branch belongs to a fork and therefore does not exist on `origin`.
pub fn ensure_pull_request_worktree(
    local: &LocalRepo,
    branch: &str,
    number: u64,
    remote: &str,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    if let Some(path) = find_worktree_path(&local.root, branch) {
        return Ok(path);
    }

    let local_ref = format!("refs/rui/pull/{number}");
    fetch_pull_request_head(&local.root, remote, branch, number, &local_ref, log)?;

    log(&format!("$ git waku new {branch} --from {local_ref}"));
    run_waku_create(
        &local.root,
        branch,
        git_waku::cmd::create::CreateOptions {
            quiet: true,
            root: Some(local.root.clone()),
            from: Some(local_ref),
            no_fetch: true,
            ..Default::default()
        },
    )
    .with_context(|| format!("Failed to create worktree for PR #{number}"))
}

pub fn remote_names(root: &Path) -> Result<Vec<String>> {
    let output = std::process::Command::new("git")
        .args(["remote"])
        .current_dir(root)
        .output()
        .context("Failed to list Git remotes")?;
    if !output.status.success() {
        anyhow::bail!(
            "git remote failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?
        .lines()
        .map(str::to_string)
        .collect())
}

fn fetch_pull_request_head(
    root: &Path,
    remote: &str,
    branch: &str,
    number: u64,
    local_ref: &str,
    log: &dyn Fn(&str),
) -> Result<()> {
    let branch_ref = format!("refs/heads/{branch}");
    let branch_refspec = format!("+{branch_ref}:{local_ref}");
    let branch_output = fetch_refspec(root, remote, &branch_refspec, log)
        .context("Failed to run git fetch for pull request branch")?;
    if branch_output.status.success() {
        return Ok(());
    }

    let pull_ref = format!("refs/pull/{number}/head");
    let pull_refspec = format!("+{pull_ref}:{local_ref}");
    let pull_output = fetch_refspec(root, remote, &pull_refspec, log)
        .context("Failed to run git fetch for pull request ref")?;
    if pull_output.status.success() {
        return Ok(());
    }

    anyhow::bail!(
        "git fetch {remote} {branch_ref} and {pull_ref} failed: {}; {}",
        String::from_utf8_lossy(&branch_output.stderr).trim(),
        String::from_utf8_lossy(&pull_output.stderr).trim()
    );
}

fn fetch_refspec(
    root: &Path,
    remote: &str,
    refspec: &str,
    log: &dyn Fn(&str),
) -> Result<std::process::Output> {
    log(&format!("$ git fetch {remote} {refspec}"));
    std::process::Command::new("git")
        .args(["fetch", "--", remote, refspec])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("Failed to run git fetch for pull request")
}

fn fetch_remote_branch(root: &Path, branch: &str, log: &dyn Fn(&str)) {
    let has_remote_ref = std::process::Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}"),
        ])
        .current_dir(root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if has_remote_ref {
        return;
    }
    log(&format!("$ git fetch origin {branch}"));
    let _ = std::process::Command::new("git")
        // Fully qualified so an untrusted branch name cannot be parsed as an option.
        .args(["fetch", "origin", &format!("refs/heads/{branch}")])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn pull_worktree(path: &Path, branch: &str, log: &dyn Fn(&str)) -> Result<()> {
    log(&format!("$ git pull --ff-only origin {branch}"));
    let output = std::process::Command::new("git")
        // `git pull` forwards refspecs to an inner `git fetch` without `--`, so a
        // `--` separator is not enough; qualify the ref instead.
        .args([
            "pull",
            "--ff-only",
            "origin",
            &format!("refs/heads/{branch}"),
        ])
        .current_dir(path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .context("Failed to run git pull")?;
    if !output.status.success() {
        anyhow::bail!(
            "git pull --ff-only origin {branch} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

fn has_upstream(path: &Path) -> Result<bool> {
    let output = std::process::Command::new("git")
        .args([
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ])
        .current_dir(path)
        .output()
        .context("Failed to run git rev-parse for upstream")?;
    Ok(output.status.success())
}

#[tracing::instrument(skip_all)]
pub fn ensure_worktree_up_to_date(
    local: &LocalRepo,
    branch: &str,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    if let Some(path) = find_worktree_path(&local.root, branch) {
        if has_upstream(&path)? {
            pull_worktree(&path, branch, log)?;
        }
        return Ok(path);
    }

    ensure_worktree(local, branch, log)
}

/// Read the full content of a local file as a string.
/// Returns None if the file doesn't exist, is not under root, or is not valid UTF-8.
#[tracing::instrument(skip_all)]
pub fn read_file_content(root: &std::path::Path, path: &str) -> Option<String> {
    let content = std::fs::read_to_string(resolve_regular_file_under(root, path)?).ok()?;
    Some(crate::terminal_text::strip_control_chars(&content))
}

/// Canonicalize `root/path` and return it only if it stays under `root`
/// (symlinks resolved) and is a regular file.
fn resolve_regular_file_under(root: &std::path::Path, path: &str) -> Option<PathBuf> {
    let canonical = root.join(path).canonicalize().ok()?;
    let root_canonical = root.canonicalize().ok()?;
    if !canonical.starts_with(&root_canonical) || !canonical.metadata().ok()?.is_file() {
        return None;
    }
    Some(canonical)
}

/// Read lines from a local file.
/// `start` is 1-based line number, `count` is the number of lines to return.
/// Returns empty Vec if the file doesn't exist or the range is out of bounds.
pub fn read_file_lines(
    root: &std::path::Path,
    path: &str,
    start: usize,
    count: usize,
) -> Vec<String> {
    let Some(content) = read_file_content(root, path) else {
        return Vec::new();
    };
    content
        .lines()
        .skip(start.saturating_sub(1))
        .take(count)
        .map(str::to_string)
        .collect()
}

/// Read the full content of a git object via `git show {sha}:{path}`.
/// Returns None on failure or non-UTF-8 content.
#[tracing::instrument(skip_all)]
pub fn git_show_content(root: &std::path::Path, sha: &str, path: &str) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["show", &format!("{sha}:{path}")])
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let content = String::from_utf8(output.stdout).ok()?;
    Some(crate::terminal_text::strip_control_chars(&content))
}

/// Read lines from a git object via `git show {sha}:{path}`.
/// `start` is 1-based line number, `count` is the number of lines to return.
/// Returns empty Vec on failure.
pub fn git_show_lines(
    root: &std::path::Path,
    sha: &str,
    path: &str,
    start: usize,
    count: usize,
) -> Vec<String> {
    let Some(content) = git_show_content(root, sha, path) else {
        return Vec::new();
    };
    content
        .lines()
        .skip(start.saturating_sub(1))
        .take(count)
        .map(|l| l.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, AccessMode, CreateKind};
    use std::cell::RefCell;

    fn git(cwd: &Path, args: &[&str]) -> std::process::Output {
        let output = std::process::Command::new("git")
            .args(["-c", "commit.gpgSign=false"])
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn head_sha(cwd: &Path) -> String {
        String::from_utf8(git(cwd, &["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_string()
    }

    #[test]
    fn create_worktree_copies_only_files_selected_by_worktreeinclude() {
        let dir = repo_with_one_commit_on_main();
        let root = dir.path();
        git(root, &["config", "waku.worktrees.path", "worktrees"]);
        git(root, &["config", "waku.create.fetch", "false"]);
        git(
            root,
            &["config", "waku.create.from-default-branch", "false"],
        );
        git(root, &["config", "waku.worktreeinclude", "copy"]);
        std::fs::write(root.join(".gitignore"), "bin/\n*.log\n").unwrap();
        std::fs::write(root.join(".worktreeinclude"), "/bin/tool\n*.log\n").unwrap();
        std::fs::create_dir(root.join("bin")).unwrap();
        std::fs::create_dir(root.join("gen")).unwrap();
        std::fs::write(root.join("bin/tool"), "tool").unwrap();
        std::fs::write(root.join("bin/excluded"), "excluded").unwrap();
        std::fs::write(root.join("gen/debug.log"), "log").unwrap();
        std::fs::write(root.join("gen/untracked.txt"), "excluded").unwrap();

        let local = build_local_repo(root.to_path_buf(), None);
        let worktree = create_worktree(&local, "feature").unwrap();

        assert_eq!(
            std::fs::read_to_string(worktree.join("bin/tool")).unwrap(),
            "tool"
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join("gen/debug.log")).unwrap(),
            "log"
        );
        assert!(!worktree.join("bin/excluded").exists());
        assert!(!worktree.join("gen/untracked.txt").exists());
    }

    #[test]
    fn current_branch_returns_branch_name() {
        let dir = repo_with_one_commit_on_main();
        git(dir.path(), &["switch", "-c", "feature/x"]);
        assert_eq!(current_branch(dir.path()).unwrap(), "feature/x");
    }

    /// Tests must not depend on the state of the checkout they run in
    /// (detached CI checkouts, unpushed rewrites, tarballs without `.git`).
    fn repo_with_one_commit_on_main() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        std::fs::write(dir.path().join("app.txt"), "base\n").unwrap();
        git(dir.path(), &["add", "app.txt"]);
        git(dir.path(), &["commit", "-m", "base"]);
        dir
    }

    #[test]
    fn local_repo_uses_directory_name_without_github_remote() {
        let local = build_local_repo(PathBuf::from("/tmp/my-local-repo"), None);

        assert_eq!(local.owner, "local");
        assert_eq!(local.repo, "my-local-repo");
    }

    #[test]
    fn local_repo_keeps_github_remote_identity() {
        let local = build_local_repo(
            PathBuf::from("/tmp/my-local-repo"),
            Some(("octo".to_string(), "demo".to_string())),
        );

        assert_eq!(local.owner, "octo");
        assert_eq!(local.repo, "demo");
    }

    #[test]
    fn local_repo_detection_accepts_repository_without_github_remote() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        std::fs::write(dir.path().join("app.txt"), "base\n").unwrap();
        git(dir.path(), &["add", "app.txt"]);
        git(dir.path(), &["commit", "-m", "base"]);

        let local = detect_repo_at(dir.path().to_path_buf(), false)
            .unwrap()
            .unwrap();

        assert_eq!(local.root, dir.path());
        assert_eq!(local.owner, "local");
        assert_eq!(
            local.repo,
            dir.path().file_name().unwrap().to_str().unwrap()
        );
        assert!(
            detect_repo_at(dir.path().to_path_buf(), true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn ensure_worktree_up_to_date_pulls_existing_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let seed = dir.path().join("seed");
        let local_root = dir.path().join("local");
        let worktree = dir.path().join("feature-worktree");

        git(dir.path(), &["init", "--bare", origin.to_str().unwrap()]);
        git(dir.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );

        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);

        git(&seed, &["checkout", "-b", "feature"]);
        std::fs::write(seed.join("app.txt"), "feature v1\n").unwrap();
        git(&seed, &["commit", "-am", "feature v1"]);
        git(&seed, &["push", "-u", "origin", "feature"]);

        git(
            dir.path(),
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );
        git(
            &local_root,
            &["branch", "--track", "feature", "origin/feature"],
        );
        git(
            &local_root,
            &["worktree", "add", worktree.to_str().unwrap(), "feature"],
        );
        let before = head_sha(&worktree);

        git(&seed, &["checkout", "feature"]);
        std::fs::write(seed.join("app.txt"), "feature v2\n").unwrap();
        git(&seed, &["commit", "-am", "feature v2"]);
        let expected = head_sha(&seed);
        git(&seed, &["push", "origin", "feature"]);

        let local = LocalRepo {
            root: local_root,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let logs = RefCell::new(Vec::new());
        let refreshed = ensure_worktree_up_to_date(&local, "feature", &|msg: &str| {
            logs.borrow_mut().push(msg.to_string());
        })
        .unwrap();

        assert_eq!(
            refreshed.canonicalize().unwrap(),
            worktree.canonicalize().unwrap()
        );
        assert!(
            logs.borrow()
                .iter()
                .any(|line| line == "$ git pull --ff-only origin feature")
        );
        let after = head_sha(&worktree);
        assert_ne!(before, after);
        assert_eq!(after, expected);
    }

    #[test]
    fn ensure_worktree_up_to_date_keeps_existing_worktree_without_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let local_root = dir.path().join("local");
        let worktree = dir.path().join("feature-worktree");

        git(
            dir.path(),
            &["init", "-b", "main", local_root.to_str().unwrap()],
        );
        std::fs::write(local_root.join("app.txt"), "base\n").unwrap();
        git(&local_root, &["add", "app.txt"]);
        git(&local_root, &["commit", "-m", "base"]);
        git(&local_root, &["checkout", "-b", "feature"]);
        std::fs::write(local_root.join("app.txt"), "feature\n").unwrap();
        git(&local_root, &["commit", "-am", "feature"]);
        git(&local_root, &["checkout", "main"]);
        git(
            &local_root,
            &["worktree", "add", worktree.to_str().unwrap(), "feature"],
        );

        let local = LocalRepo {
            root: local_root,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let logs = RefCell::new(Vec::new());
        let refreshed = ensure_worktree_up_to_date(&local, "feature", &|msg: &str| {
            logs.borrow_mut().push(msg.to_string());
        })
        .unwrap();

        assert_eq!(
            refreshed.canonicalize().unwrap(),
            worktree.canonicalize().unwrap()
        );
        assert!(logs.borrow().is_empty());
    }

    #[test]
    fn ensure_worktree_keeps_existing_worktree_without_pull() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let seed = dir.path().join("seed");
        let local_root = dir.path().join("local");
        let worktree = dir.path().join("feature-worktree");

        git(dir.path(), &["init", "--bare", origin.to_str().unwrap()]);
        git(dir.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );

        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);

        git(&seed, &["checkout", "-b", "feature"]);
        std::fs::write(seed.join("app.txt"), "feature v1\n").unwrap();
        git(&seed, &["commit", "-am", "feature v1"]);
        git(&seed, &["push", "-u", "origin", "feature"]);

        git(
            dir.path(),
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );
        git(
            &local_root,
            &["branch", "--track", "feature", "origin/feature"],
        );
        git(
            &local_root,
            &["worktree", "add", worktree.to_str().unwrap(), "feature"],
        );

        git(&seed, &["checkout", "feature"]);
        std::fs::write(seed.join("app.txt"), "feature v2\n").unwrap();
        git(&seed, &["commit", "-am", "feature v2"]);
        git(&seed, &["push", "origin", "feature"]);

        let local = LocalRepo {
            root: local_root,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let logs = RefCell::new(Vec::new());
        let existing = ensure_worktree(&local, "feature", &|msg: &str| {
            logs.borrow_mut().push(msg.to_string());
        })
        .unwrap();

        assert_eq!(
            existing.canonicalize().unwrap(),
            worktree.canonicalize().unwrap()
        );
        assert!(logs.borrow().is_empty());
    }

    /// Bare origin + clone whose origin carries a branch named like an option.
    fn clone_with_option_like_branch(dir: &Path, branch: &str) -> (PathBuf, PathBuf) {
        let origin = dir.join("origin.git");
        let seed = dir.join("seed");
        let local_root = dir.join("local");
        git(dir, &["init", "--bare", origin.to_str().unwrap()]);
        git(dir, &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git(
            dir,
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );
        std::fs::write(seed.join("app.txt"), "ahead\n").unwrap();
        git(&seed, &["commit", "-am", "ahead"]);
        git(
            &seed,
            &["push", "origin", &format!("HEAD:refs/heads/{branch}")],
        );
        (seed, local_root)
    }

    #[test]
    fn fetch_remote_branch_treats_option_like_branch_as_ref() {
        let dir = tempfile::tempdir().unwrap();
        let (_seed, local_root) = clone_with_option_like_branch(dir.path(), "--dry-run");

        fetch_remote_branch(&local_root, "--dry-run", &|_| {});

        let fetched = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "refs/remotes/origin/--dry-run"])
            .current_dir(&local_root)
            .output()
            .unwrap();
        assert!(
            fetched.status.success(),
            "option-like branch must be fetched as a ref"
        );
    }

    #[test]
    fn pull_worktree_treats_option_like_branch_as_ref() {
        let dir = tempfile::tempdir().unwrap();
        let (seed, local_root) = clone_with_option_like_branch(dir.path(), "--dry-run");

        pull_worktree(&local_root, "--dry-run", &|_| {}).unwrap();

        assert_eq!(head_sha(&local_root), head_sha(&seed));
    }

    #[cfg(unix)]
    #[test]
    fn read_file_lines_refuses_symlink_escaping_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let outside = dir.path().join("secret.txt");
        std::fs::write(&outside, "secret\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link.txt")).unwrap();
        std::fs::write(root.join("ok.txt"), "one\ntwo\n").unwrap();

        assert!(read_file_lines(&root, "link.txt", 1, 10).is_empty());
        assert!(read_file_lines(&root, "../secret.txt", 1, 10).is_empty());
        assert_eq!(read_file_lines(&root, "ok.txt", 2, 10), vec!["two"]);
    }

    #[cfg(unix)]
    #[test]
    fn read_file_lines_refuses_non_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.path().join("zero")).unwrap();

        assert!(read_file_lines(dir.path(), "zero", 1, 10).is_empty());
        assert!(read_file_content(dir.path(), "zero").is_none());
    }

    #[test]
    fn ensure_worktree_fetches_remote_branch_before_creating() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let seed = dir.path().join("seed");
        let local_root = dir.path().join("local");

        // Create bare origin and seed repo
        git(dir.path(), &["init", "--bare", origin.to_str().unwrap()]);
        git(dir.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );

        // Push initial commit on main
        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);

        // Clone — only main exists at this point
        git(
            dir.path(),
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );

        // AFTER cloning, create feature branch on origin via seed
        git(&seed, &["checkout", "-b", "feature"]);
        std::fs::write(seed.join("app.txt"), "feature content\n").unwrap();
        git(&seed, &["commit", "-am", "feature commit"]);
        let expected_sha = head_sha(&seed);
        git(&seed, &["push", "-u", "origin", "feature"]);

        // Verify: local has no knowledge of the feature branch
        let has_remote_ref = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "refs/remotes/origin/feature"])
            .current_dir(&local_root)
            .output()
            .unwrap()
            .status
            .success();
        assert!(
            !has_remote_ref,
            "origin/feature should not exist locally yet"
        );

        let local = LocalRepo {
            root: local_root,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let logs = RefCell::new(Vec::new());
        let wt = ensure_worktree(&local, "feature", &|msg: &str| {
            logs.borrow_mut().push(msg.to_string());
        })
        .unwrap();

        // Worktree should contain the feature branch content, not main
        let content = std::fs::read_to_string(wt.join("app.txt")).unwrap();
        assert_eq!(
            content, "feature content\n",
            "worktree should have feature branch content, not main"
        );

        // HEAD of the worktree should match the feature branch commit
        let wt_sha = head_sha(&wt);
        assert_eq!(wt_sha, expected_sha);
    }

    #[test]
    fn ensure_pull_request_worktree_creates_fork_branch_from_pull_ref() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let seed = dir.path().join("seed");
        let local_root = dir.path().join("local");

        git(dir.path(), &["init", "--bare", origin.to_str().unwrap()]);
        git(dir.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);

        git(&seed, &["checkout", "-b", "fork-feature"]);
        std::fs::write(seed.join("app.txt"), "fork content\n").unwrap();
        git(&seed, &["commit", "-am", "fork commit"]);
        let expected_sha = head_sha(&seed);
        git(&seed, &["push", "origin", "HEAD:refs/pull/7/head"]);
        git(
            dir.path(),
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );
        git(
            &local_root,
            &["remote", "add", "upstream", origin.to_str().unwrap()],
        );

        let local = LocalRepo {
            root: local_root,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let wt =
            ensure_pull_request_worktree(&local, "fork-feature", 7, "upstream", &|_| {}).unwrap();

        assert_eq!(head_sha(&wt), expected_sha);
        assert_eq!(
            std::fs::read_to_string(wt.join("app.txt")).unwrap(),
            "fork content\n"
        );
    }

    #[test]
    fn ensure_pull_request_worktree_fetches_branch_from_selected_remote() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let fork = dir.path().join("fork.git");
        let seed = dir.path().join("seed");
        let local_root = dir.path().join("local");

        git(dir.path(), &["init", "--bare", origin.to_str().unwrap()]);
        git(dir.path(), &["init", "--bare", fork.to_str().unwrap()]);
        git(dir.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);

        git(&seed, &["checkout", "-b", "fork-feature"]);
        std::fs::write(seed.join("app.txt"), "origin branch\n").unwrap();
        git(&seed, &["commit", "-am", "origin branch"]);
        git(&seed, &["push", "origin", "fork-feature"]);
        git(&seed, &["checkout", "main"]);
        git(&seed, &["checkout", "-b", "fork-feature-upstream"]);
        std::fs::write(seed.join("app.txt"), "selected remote branch\n").unwrap();
        git(&seed, &["commit", "-am", "selected remote branch"]);
        let expected_sha = head_sha(&seed);
        git(
            &seed,
            &[
                "push",
                &fork.display().to_string(),
                "HEAD:refs/heads/fork-feature",
            ],
        );

        git(
            dir.path(),
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );
        git(
            &local_root,
            &["remote", "add", "upstream", fork.to_str().unwrap()],
        );

        let local = LocalRepo {
            root: local_root,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let wt =
            ensure_pull_request_worktree(&local, "fork-feature", 7, "upstream", &|_| {}).unwrap();

        assert_eq!(head_sha(&wt), expected_sha);
        assert_eq!(
            std::fs::read_to_string(wt.join("app.txt")).unwrap(),
            "selected remote branch\n"
        );
    }

    #[test]
    fn default_base_branch_falls_back_to_local_main() {
        let dir = repo_with_one_commit_on_main();

        assert_eq!(default_base_branch(dir.path()).unwrap(), "main");
    }

    #[test]
    fn file_reads_neutralize_terminal_control_chars() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        std::fs::write(dir.path().join("app.txt"), "ok\n\x1b]52;c;SGVsbG8=\x07\n").unwrap();
        git(dir.path(), &["add", "app.txt"]);
        git(dir.path(), &["commit", "-m", "base"]);
        let expected = "\u{FFFD}]52;c;SGVsbG8=\u{FFFD}";

        assert_eq!(read_file_lines(dir.path(), "app.txt", 2, 1), vec![expected]);
        assert_eq!(
            read_file_content(dir.path(), "app.txt").unwrap(),
            format!("ok\n{expected}\n")
        );
        assert_eq!(
            git_show_lines(dir.path(), "HEAD", "app.txt", 2, 1),
            vec![expected]
        );
    }

    #[test]
    fn default_base_branch_falls_back_to_current_local_branch() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "trunk"]);
        std::fs::write(dir.path().join("app.txt"), "base\n").unwrap();
        git(dir.path(), &["add", "app.txt"]);
        git(dir.path(), &["commit", "-m", "base"]);

        assert_eq!(default_base_branch(dir.path()).unwrap(), "trunk");
    }

    #[test]
    fn branch_matches_default_base_accepts_origin_prefix_and_bare_name() {
        assert!(branch_matches_default_base("main", "origin/main"));
        assert!(branch_matches_default_base("master", "origin/master"));
        assert!(branch_matches_default_base("main", "main"));
        assert!(!branch_matches_default_base("feature", "origin/main"));
        assert!(!branch_matches_default_base("main", "origin/master"));
        assert!(!branch_matches_default_base("", "origin/main"));
    }

    #[test]
    fn local_mode_diff_base_uses_head_on_default_branch() {
        assert_eq!(
            local_mode_diff_base(
                LocalDiffMode::MainBranch,
                "main",
                "origin/main",
                "mergebase",
                "headsha",
            ),
            "headsha"
        );
        assert_eq!(
            local_mode_diff_base(
                LocalDiffMode::MainBranch,
                "feature",
                "origin/main",
                "mergebase",
                "headsha",
            ),
            "mergebase"
        );
    }

    #[test]
    fn local_mode_diff_base_uses_head_for_uncommitted_mode() {
        assert_eq!(
            local_mode_diff_base(
                LocalDiffMode::Uncommitted,
                "feature",
                "origin/main",
                "mergebase",
                "headsha",
            ),
            "headsha"
        );
    }

    #[test]
    fn local_file_change_filter_ignores_access_events() {
        let paths = vec![PathBuf::from("src/main.rs")];
        let kind = notify::EventKind::Access(AccessKind::Close(AccessMode::Write));

        assert!(!should_refresh_local_change(
            &paths,
            &kind,
            Path::new(".git")
        ));
    }

    #[test]
    fn local_file_change_filter_ignores_git_paths() {
        let kind = notify::EventKind::Create(CreateKind::File);

        for path in [
            PathBuf::from(".git/index"),
            PathBuf::from(".git/index.lock"),
        ] {
            assert!(!should_refresh_local_change(
                &[path],
                &kind,
                Path::new(".git")
            ));
        }
    }

    #[test]
    fn local_file_change_filter_accepts_git_commit_metadata_paths() {
        let kind = notify::EventKind::Create(CreateKind::File);

        for path in [
            PathBuf::from(".git/HEAD"),
            PathBuf::from(".git/logs/HEAD"),
            PathBuf::from(".git/refs/heads/main"),
            PathBuf::from(".git/packed-refs"),
        ] {
            assert!(
                should_refresh_local_change(std::slice::from_ref(&path), &kind, Path::new(".git")),
                "expected git commit metadata change to refresh: {}",
                path.display()
            );
        }
    }

    #[test]
    fn local_file_change_filter_ignores_git_dirs_without_a_dot_git_component() {
        let git_dir = Path::new("/repos/app.git/worktrees/feature");
        let kind = notify::EventKind::Create(CreateKind::File);

        assert!(!should_refresh_local_change(
            &[git_dir.join("index")],
            &kind,
            git_dir
        ));
    }

    #[test]
    fn local_file_change_filter_ignores_git_commit_lock_paths() {
        let paths = [PathBuf::from(".git/refs/heads/main.lock")];
        let kind = notify::EventKind::Create(CreateKind::File);

        assert!(!should_refresh_local_change(
            &paths,
            &kind,
            Path::new(".git")
        ));
    }

    #[test]
    fn local_file_change_filter_accepts_worktree_paths() {
        let paths = vec![PathBuf::from(".git/HEAD"), PathBuf::from("src/main.rs")];
        let kind = notify::EventKind::Create(CreateKind::File);

        assert!(should_refresh_local_change(
            &paths,
            &kind,
            Path::new(".git")
        ));
    }

    fn watcher_reports_change(watcher: &mut LocalFileWatcher, mut change: impl FnMut()) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            change();
            std::thread::sleep(std::time::Duration::from_millis(50));
            if watcher.take_pending() {
                return true;
            }
        }
        false
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_skips_gitignored_directories() {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();

        for round in 0..10 {
            std::fs::write(
                dir.path().join("node_modules/pkg/index.js"),
                format!("{round}\n"),
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!watcher.take_pending());

        assert!(watcher_reports_change(&mut watcher, || {
            std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        }));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_watches_tracked_files_inside_gitignored_directories() {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), ".claude/\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".claude/skills")).unwrap();
        std::fs::create_dir_all(dir.path().join(".claude/worktrees/agent")).unwrap();
        std::fs::write(dir.path().join(".claude/skills/review.md"), "base\n").unwrap();
        git(dir.path(), &["add", "-f", ".claude/skills/review.md"]);
        git(dir.path(), &["commit", "-m", "skill"]);
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();
        let _ = watcher.take_pending();

        for round in 0..10 {
            std::fs::write(
                dir.path().join(".claude/worktrees/agent/file.rs"),
                format!("{round}\n"),
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!watcher.take_pending());

        let mut round = 0;
        assert!(watcher_reports_change(&mut watcher, || {
            round += 1;
            std::fs::write(
                dir.path().join(".claude/skills/review.md"),
                format!("{round}\n"),
            )
            .unwrap();
        }));
    }

    #[test]
    fn local_file_watcher_watches_directories_created_after_start() {
        let dir = repo_with_one_commit_on_main();
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();

        std::fs::create_dir_all(dir.path().join("added/nested")).unwrap();
        assert!(watcher_reports_change(&mut watcher, || {}));

        let mut round = 0;
        assert!(watcher_reports_change(&mut watcher, || {
            round += 1;
            std::fs::write(
                dir.path().join("added/nested/file.rs"),
                format!("{round}\n"),
            )
            .unwrap();
        }));
    }

    fn visited_directories(root: &Path, mut on_watch: impl FnMut(&Path)) -> Vec<PathBuf> {
        let mut visited = Vec::new();
        let mut tree = WatchedTree::new(root).unwrap();
        tree.watch_directories(vec![root.to_path_buf()], &mut |dir| {
            on_watch(dir);
            visited.push(dir.strip_prefix(root).unwrap().to_path_buf());
            Ok(())
        })
        .unwrap();
        visited
    }

    #[test]
    fn directory_walk_finds_directories_created_right_after_their_parent_is_watched() {
        let dir = repo_with_one_commit_on_main();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        let root = dir.path().to_path_buf();

        let visited = visited_directories(dir.path(), |watched| {
            if watched == root.join("a") {
                std::fs::create_dir(watched.join("late")).unwrap();
            }
        });

        assert!(visited.contains(&PathBuf::from("a/late")), "{visited:?}");
    }

    #[test]
    fn directory_walk_treats_colon_prefixed_names_as_literal_paths() {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), "x/\n").unwrap();
        std::fs::create_dir_all(dir.path().join(":(top)x")).unwrap();
        std::fs::create_dir_all(dir.path().join(":!scratch")).unwrap();
        std::fs::create_dir_all(dir.path().join("x")).unwrap();

        let visited = visited_directories(dir.path(), |_| {});

        assert!(visited.contains(&PathBuf::from(":(top)x")), "{visited:?}");
        assert!(visited.contains(&PathBuf::from(":!scratch")), "{visited:?}");
        assert!(!visited.contains(&PathBuf::from("x")), "{visited:?}");
    }

    fn repo_with_submodule_ignoring_build() -> (tempfile::TempDir, tempfile::TempDir) {
        let sub = repo_with_one_commit_on_main();
        std::fs::write(sub.path().join(".gitignore"), "build/\n").unwrap();
        std::fs::create_dir_all(sub.path().join("src")).unwrap();
        std::fs::write(sub.path().join("src/lib.rs"), "\n").unwrap();
        git(sub.path(), &["add", "."]);
        git(sub.path(), &["commit", "-m", "sub"]);
        let sup = repo_with_one_commit_on_main();
        git(
            sup.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                sub.path().to_str().unwrap(),
                "vendor/sub",
            ],
        );
        git(sup.path(), &["commit", "-m", "submodule"]);
        std::fs::create_dir_all(sup.path().join("vendor/sub/build/out")).unwrap();
        (sup, sub)
    }

    #[test]
    fn directory_walk_enters_submodules_with_their_own_ignore_rules() {
        let (sup, _sub) = repo_with_submodule_ignoring_build();

        let visited = visited_directories(sup.path(), |_| {});

        assert!(
            visited.contains(&PathBuf::from("vendor/sub/src")),
            "{visited:?}"
        );
        assert!(
            !visited.contains(&PathBuf::from("vendor/sub/build")),
            "{visited:?}"
        );
    }

    #[test]
    fn directory_walk_keeps_going_when_a_submodule_cannot_be_read() {
        let (sup, _sub) = repo_with_submodule_ignoring_build();
        std::fs::write(sup.path().join("vendor/sub/.git"), "gitdir: missing\n").unwrap();
        std::fs::create_dir_all(sup.path().join("src")).unwrap();

        let visited = visited_directories(sup.path(), |_| {});

        assert!(visited.contains(&PathBuf::from("src")), "{visited:?}");
    }

    fn applied_directories(tree: &mut WatchedTree, changes: TreeChanges) -> Vec<PathBuf> {
        let mut visited = Vec::new();
        let root = tree.root.clone();
        tree.apply(changes, &mut |dir| {
            visited.push(dir.strip_prefix(&root).unwrap().to_path_buf());
            Ok(())
        })
        .unwrap();
        visited.sort();
        visited
    }

    fn index_change() -> TreeChanges {
        TreeChanges {
            index_changed: true,
            ..TreeChanges::default()
        }
    }

    #[test]
    fn index_change_watches_only_newly_tracked_directories() {
        let dir = repo_ignoring_claude_dir();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut tree = WatchedTree::new(dir.path()).unwrap();
        tree.watch_directories(vec![dir.path().to_path_buf()], &mut |_| Ok(()))
            .unwrap();

        assert!(applied_directories(&mut tree, index_change()).is_empty());

        std::fs::create_dir_all(dir.path().join(".claude/skills")).unwrap();
        let created = TreeChanges {
            created_dirs: vec![dir.path().join(".claude")],
            ..TreeChanges::default()
        };
        assert!(applied_directories(&mut tree, created).is_empty());
        std::fs::write(dir.path().join(".claude/skills/x.md"), "0\n").unwrap();
        git(dir.path(), &["add", "-f", ".claude/skills/x.md"]);

        assert_eq!(
            applied_directories(&mut tree, index_change()),
            vec![PathBuf::from(".claude"), PathBuf::from(".claude/skills")]
        );
    }

    #[test]
    fn gitignore_change_rewalks_only_directories_it_unignores() {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), "gen/\nbuild/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("gen/sub")).unwrap();
        std::fs::create_dir_all(dir.path().join("build")).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut tree = WatchedTree::new(dir.path()).unwrap();
        tree.watch_directories(vec![dir.path().to_path_buf()], &mut |_| Ok(()))
            .unwrap();

        std::fs::write(dir.path().join(".gitignore"), "build/\n").unwrap();
        let changes = TreeChanges {
            ignore_rule_dirs: vec![dir.path().to_path_buf()],
            ..TreeChanges::default()
        };

        assert_eq!(
            applied_directories(&mut tree, changes),
            vec![PathBuf::from("gen"), PathBuf::from("gen/sub")]
        );
    }

    #[test]
    fn directory_walk_skips_nested_repositories_that_are_not_submodules() {
        let dir = repo_with_one_commit_on_main();
        let nested = dir.path().join("clone");
        std::fs::create_dir_all(nested.join("src")).unwrap();
        git(&nested, &["init", "-b", "main"]);

        let visited = visited_directories(dir.path(), |_| {});

        assert!(
            !visited.iter().any(|path| path.starts_with("clone")),
            "{visited:?}"
        );
    }

    #[cfg(target_os = "linux")]
    fn wakes_within(watcher: &LocalFileWatcher, timeout: std::time::Duration) -> bool {
        use std::future::Future;
        let notify = watcher.notification();
        let mut notified = std::pin::pin!(notify.notified());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if notified.as_mut().poll(&mut context).is_ready() {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(target_os = "linux")]
    fn settle(watcher: &mut LocalFileWatcher) {
        while wakes_within(watcher, std::time::Duration::from_millis(300)) {
            watcher.take_pending();
        }
    }

    fn repo_ignoring_claude_dir() -> tempfile::TempDir {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), ".claude/\n").unwrap();
        git(dir.path(), &["add", ".gitignore"]);
        git(dir.path(), &["commit", "-m", "ignore"]);
        dir
    }

    #[cfg(target_os = "linux")]
    fn reports_edits_to(watcher: &mut LocalFileWatcher, path: &Path) -> bool {
        let mut round = 0;
        watcher_reports_change(watcher, || {
            round += 1;
            std::fs::write(path, format!("{round}\n")).unwrap();
        })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_watches_force_added_directories_without_reloading() {
        let dir = repo_ignoring_claude_dir();
        std::fs::create_dir_all(dir.path().join(".claude/skills")).unwrap();
        std::fs::write(dir.path().join(".claude/skills/x.md"), "0\n").unwrap();
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();
        settle(&mut watcher);

        git(dir.path(), &["add", "-f", ".claude/skills/x.md"]);

        assert!(wakes_within(&watcher, std::time::Duration::from_secs(5)));
        assert!(!watcher.take_pending());
        assert!(reports_edits_to(
            &mut watcher,
            &dir.path().join(".claude/skills/x.md")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_watches_tracked_directories_created_by_checkout() {
        let dir = repo_ignoring_claude_dir();
        git(dir.path(), &["switch", "-c", "feature"]);
        std::fs::create_dir_all(dir.path().join(".claude/skills")).unwrap();
        std::fs::write(dir.path().join(".claude/skills/x.md"), "0\n").unwrap();
        git(dir.path(), &["add", "-f", ".claude/skills/x.md"]);
        git(dir.path(), &["commit", "-m", "skill"]);
        git(dir.path(), &["switch", "main"]);
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();
        settle(&mut watcher);

        let root = dir.path().to_path_buf();
        let checkout = std::thread::spawn(move || git(&root, &["switch", "feature"]));
        while !checkout.is_finished() {
            watcher.take_pending();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        checkout.join().unwrap();
        settle(&mut watcher);

        assert!(reports_edits_to(
            &mut watcher,
            &dir.path().join(".claude/skills/x.md")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_watches_directories_unignored_by_gitignore_edit() {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), "gen/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("gen/sub")).unwrap();
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();
        settle(&mut watcher);

        std::fs::write(dir.path().join(".gitignore"), "").unwrap();
        settle(&mut watcher);

        assert!(reports_edits_to(
            &mut watcher,
            &dir.path().join("gen/sub/f.rs")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_reports_edits_inside_submodules() {
        let (sup, _sub) = repo_with_submodule_ignoring_build();
        let mut watcher = LocalFileWatcher::new(sup.path()).unwrap();
        settle(&mut watcher);

        std::fs::write(sup.path().join("vendor/sub/build/out/a.o"), "0\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!watcher.take_pending());

        assert!(reports_edits_to(
            &mut watcher,
            &sup.path().join("vendor/sub/src/lib.rs")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_watches_index_of_linked_worktrees() {
        let main = repo_ignoring_claude_dir();
        let parent = tempfile::tempdir().unwrap();
        let worktree = parent.path().join("wt");
        git(
            main.path(),
            &["worktree", "add", "-b", "feat", worktree.to_str().unwrap()],
        );
        std::fs::create_dir_all(worktree.join(".claude/skills")).unwrap();
        std::fs::write(worktree.join(".claude/skills/x.md"), "0\n").unwrap();
        let mut watcher = LocalFileWatcher::new(&worktree).unwrap();
        settle(&mut watcher);

        git(&worktree, &["add", "-f", ".claude/skills/x.md"]);

        assert!(wakes_within(&watcher, std::time::Duration::from_secs(5)));
        assert!(!watcher.take_pending());
        assert!(reports_edits_to(
            &mut watcher,
            &worktree.join(".claude/skills/x.md")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_file_watcher_settles_after_git_rewrites_the_index() {
        let dir = repo_with_one_commit_on_main();
        std::fs::write(dir.path().join(".gitignore"), "gen/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("gen")).unwrap();
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();
        settle(&mut watcher);

        git(dir.path(), &["update-index", "--really-refresh"]);
        git(dir.path(), &["status", "--porcelain"]);
        if wakes_within(&watcher, std::time::Duration::from_secs(1)) {
            assert!(!watcher.take_pending());
        }

        assert!(!wakes_within(
            &watcher,
            std::time::Duration::from_millis(500)
        ));
    }

    #[test]
    fn local_file_watcher_reports_commits() {
        let dir = repo_with_one_commit_on_main();
        let mut watcher = LocalFileWatcher::new(dir.path()).unwrap();
        let _ = watcher.take_pending();

        let mut committed = false;
        assert!(watcher_reports_change(&mut watcher, || {
            if !committed {
                git(dir.path(), &["commit", "--allow-empty", "-m", "next"]);
                committed = true;
            }
        }));
    }

    #[test]
    fn merge_base_returns_sha() {
        let dir = repo_with_one_commit_on_main();
        let base_sha = current_commit(dir.path()).unwrap();
        git(dir.path(), &["switch", "-c", "feature"]);
        git(dir.path(), &["commit", "--allow-empty", "-m", "feature"]);

        assert_eq!(merge_base(dir.path(), "main", "HEAD").unwrap(), base_sha);
    }

    #[test]
    fn build_git_diff_args_prefers_histogram_algorithm() {
        let args = build_git_diff_args(12, "origin/main...HEAD");

        assert!(args.iter().any(|arg| arg == "--diff-algorithm=histogram"));
        assert!(args.iter().any(|arg| arg == "-U12"));
        assert_eq!(args.last().map(String::as_str), Some("origin/main...HEAD"));
    }

    #[test]
    fn local_generated_patterns_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let patterns = local_generated_patterns(dir.path());
        assert!(patterns.is_empty());
    }

    #[test]
    fn local_generated_patterns_parses_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".gitattributes"),
            "Cargo.lock linguist-generated\nvendor/** linguist-vendored=true\nsrc/*.rs diff\n",
        )
        .unwrap();
        let patterns = local_generated_patterns(dir.path());
        assert_eq!(
            patterns,
            vec![
                ("Cargo.lock".to_string(), true),
                ("vendor/**".to_string(), true)
            ]
        );
    }

    #[test]
    fn check_generated_attrs_with_root_gitattributes() {
        let dir = tempfile::tempdir().unwrap();
        // Initialize a git repo so git check-attr works
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        std::fs::write(
            dir.path().join(".gitattributes"),
            "Cargo.lock linguist-generated\n*.pb.go linguist-generated=true\n",
        )
        .unwrap();
        // Create the files so git can resolve them
        std::fs::write(dir.path().join("Cargo.lock"), "").unwrap();
        std::fs::write(dir.path().join("api.pb.go"), "").unwrap();
        std::fs::write(dir.path().join("main.rs"), "").unwrap();

        let paths = vec![
            "Cargo.lock".to_string(),
            "api.pb.go".to_string(),
            "main.rs".to_string(),
        ];
        let generated = check_generated_attrs(dir.path(), &paths);
        assert!(
            generated.contains("Cargo.lock"),
            "Cargo.lock should be generated"
        );
        assert!(
            generated.contains("api.pb.go"),
            "api.pb.go should be generated"
        );
        assert!(
            !generated.contains("main.rs"),
            "main.rs should not be generated"
        );
    }

    #[test]
    fn check_generated_attrs_with_subdir_gitattributes() {
        let dir = tempfile::tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        // Subdirectory .gitattributes
        std::fs::create_dir_all(dir.path().join("lib/generated")).unwrap();
        std::fs::write(
            dir.path().join("lib/generated/.gitattributes"),
            "* linguist-generated\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("lib/generated/output.rs"), "").unwrap();
        std::fs::write(dir.path().join("lib/hand_written.rs"), "").unwrap();

        let paths = vec![
            "lib/generated/output.rs".to_string(),
            "lib/hand_written.rs".to_string(),
        ];
        let generated = check_generated_attrs(dir.path(), &paths);
        assert!(
            generated.contains("lib/generated/output.rs"),
            "subdir file should be generated"
        );
        assert!(
            !generated.contains("lib/hand_written.rs"),
            "non-subdir file should not be generated"
        );
    }

    #[test]
    fn check_documentation_attrs_honors_subdir_override() {
        let dir = tempfile::tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        std::fs::write(
            dir.path().join(".gitattributes"),
            "*.go linguist-documentation\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("api/internal")).unwrap();
        std::fs::write(
            dir.path().join("api/internal/.gitattributes"),
            "* -linguist-documentation\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("api/reference.go"), "").unwrap();
        std::fs::write(dir.path().join("api/internal/schema.go"), "").unwrap();

        let paths = vec![
            "api/reference.go".to_string(),
            "api/internal/schema.go".to_string(),
        ];
        let matches = check_linguist_attrs(dir.path(), &paths);

        assert!(matches.documentation.contains("api/reference.go"));
        assert!(
            matches
                .documentation_disabled
                .contains("api/internal/schema.go")
        );
        assert!(!matches.documentation.contains("api/internal/schema.go"));
    }

    /// Full LocalReload flow: git diff with --src-prefix/--dst-prefix → parse → check_generated_attrs.
    /// Verifies that diff.mnemonicPrefix doesn't break path extraction or generated detection.
    #[test]
    fn local_reload_generated_detection_full_flow() {
        use crate::types::parse_git_diff;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        std::fs::write(
            root.join(".gitattributes"),
            "Cargo.lock linguist-generated\n",
        )
        .unwrap();
        std::fs::write(root.join("Cargo.lock"), "initial\n").unwrap();
        std::fs::write(root.join("src.rs"), "fn main() {}\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial"]);

        git(root, &["checkout", "-b", "feature"]);
        std::fs::write(root.join("Cargo.lock"), "updated\n").unwrap();
        std::fs::write(root.join("src.rs"), "fn main() { println!(\"hello\"); }\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "update"]);

        let merge_base_out = git(root, &["merge-base", "main", "HEAD"]);
        let merge_base = String::from_utf8(merge_base_out.stdout)
            .unwrap()
            .trim()
            .to_string();

        // Same flags as local_diff(): --src-prefix=a/ --dst-prefix=b/ to normalize prefixes
        let diff_out = git(
            root,
            &[
                "diff",
                "--no-color",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "-U3",
                &merge_base,
            ],
        );
        let diff_text = String::from_utf8(diff_out.stdout).unwrap();

        let mut files = parse_git_diff(&diff_text);
        assert_eq!(files.len(), 2);

        let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        let git_generated = check_generated_attrs(root, &paths);
        for file in &mut files {
            file.generated = git_generated.contains(&file.path);
        }

        let lock_file = files
            .iter()
            .find(|f| f.path == "Cargo.lock")
            .expect("Cargo.lock in diff");
        assert!(lock_file.generated, "Cargo.lock should be generated");

        let src_file = files
            .iter()
            .find(|f| f.path == "src.rs")
            .expect("src.rs in diff");
        assert!(!src_file.generated, "src.rs should not be generated");
    }

    #[test]
    fn list_commits_since_base_returns_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let seed = dir.path().join("seed");
        let local_root = dir.path().join("local");

        git(dir.path(), &["init", "--bare", origin.to_str().unwrap()]);
        git(dir.path(), &["init", "-b", "main", seed.to_str().unwrap()]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );

        std::fs::write(seed.join("app.txt"), "base\n").unwrap();
        git(&seed, &["add", "app.txt"]);
        git(&seed, &["commit", "-m", "base"]);
        git(&seed, &["push", "-u", "origin", "main"]);
        git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);

        git(&seed, &["checkout", "-b", "feature"]);
        std::fs::write(seed.join("app.txt"), "first\n").unwrap();
        git(&seed, &["commit", "-am", "first change"]);
        let first_sha = head_sha(&seed);
        std::fs::write(seed.join("app.txt"), "second\n").unwrap();
        git(&seed, &["commit", "-am", "second change"]);
        let second_sha = head_sha(&seed);
        git(&seed, &["push", "-u", "origin", "feature"]);

        git(
            dir.path(),
            &[
                "clone",
                origin.to_str().unwrap(),
                local_root.to_str().unwrap(),
            ],
        );
        git(&local_root, &["checkout", "feature"]);

        let base = merge_base(&local_root, "origin/main", "HEAD").unwrap();
        let commits = list_commits_since_base(&local_root, &base).unwrap();

        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].sha, first_sha);
        assert_eq!(commits[0].message_headline, "first change");
        assert_eq!(commits[1].sha, second_sha);
        assert_eq!(commits[1].message_headline, "second change");
    }

    #[test]
    fn local_diff_with_head_base_returns_only_uncommitted_changes() {
        use crate::types::parse_git_diff;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        std::fs::write(root.join("app.txt"), "base\n").unwrap();
        git(root, &["add", "app.txt"]);
        git(root, &["commit", "-m", "base"]);

        let local = LocalRepo {
            root: root.to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let head = current_commit(root).unwrap();

        std::fs::write(root.join("app.txt"), "base\nworktree\n").unwrap();
        std::fs::write(root.join("staged.txt"), "staged\n").unwrap();
        git(root, &["add", "staged.txt"]);
        std::fs::write(root.join("new.txt"), "untracked\n").unwrap();

        let diff_text = local_diff(&local, &head, None, 3, &|_| {}).unwrap();
        let files = parse_git_diff(&diff_text);
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();

        assert_eq!(paths, vec!["app.txt", "new.txt", "staged.txt"]);
    }

    #[test]
    fn local_diff_between_base_and_commit_returns_single_commit_changes() {
        use crate::types::parse_git_diff;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        std::fs::write(root.join("app.txt"), "base\n").unwrap();
        git(root, &["add", "app.txt"]);
        git(root, &["commit", "-m", "base"]);
        let base = current_commit(root).unwrap();

        git(root, &["checkout", "-b", "feature"]);
        std::fs::write(root.join("app.txt"), "feature\n").unwrap();
        git(root, &["commit", "-am", "feature commit"]);
        let head = current_commit(root).unwrap();

        let local = LocalRepo {
            root: root.to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let diff_text = local_diff(&local, &base, Some(&head), 3, &|_| {}).unwrap();
        let files = parse_git_diff(&diff_text);

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "app.txt");
        assert!(files[0].added > 0 || files[0].removed > 0);
    }
}

#[tracing::instrument(skip_all)]
pub fn current_branch(root: &std::path::Path) -> Result<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(root)
        .output()
        .context("Failed to run git rev-parse --abbrev-ref HEAD")?;
    if !output.status.success() {
        anyhow::bail!(
            "git rev-parse --abbrev-ref HEAD failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

#[tracing::instrument(skip_all)]
pub fn current_commit(root: &std::path::Path) -> Result<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .context("Failed to run git rev-parse HEAD")?;
    if !output.status.success() {
        anyhow::bail!(
            "git rev-parse HEAD failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

#[tracing::instrument(skip_all)]
pub fn default_base_branch(root: &std::path::Path) -> Result<String> {
    for candidate in ["origin/main", "origin/master", "main", "master"] {
        let status = std::process::Command::new("git")
            .args(["rev-parse", "--verify", candidate])
            .current_dir(root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .context("Failed to run git rev-parse --verify")?;
        if status.success() {
            return Ok(candidate.to_string());
        }
    }

    // A repository without a conventional default branch still has a useful
    // local diff when we compare the current branch with itself.
    current_branch(root)
}

/// Whether `branch` is the repository default branch (`main` / `master`).
///
/// `default_base_ref` may be either a remote-tracking ref (`origin/main`) or a
/// bare branch name (`main`), matching how callers store `base_ref_name`.
pub fn branch_matches_default_base(branch: &str, default_base_ref: &str) -> bool {
    let base_name = default_base_ref
        .strip_prefix("origin/")
        .unwrap_or(default_base_ref);
    !branch.is_empty() && branch == base_name
}

/// Pick the git diff base for a `--local` reload.
pub fn local_mode_diff_base<'a>(
    mode: LocalDiffMode,
    branch: &str,
    default_base_ref: &str,
    merge_base_sha: &'a str,
    head_sha: &'a str,
) -> &'a str {
    match mode {
        LocalDiffMode::Uncommitted => head_sha,
        LocalDiffMode::MainBranch => {
            if branch_matches_default_base(branch, default_base_ref) {
                head_sha
            } else {
                merge_base_sha
            }
        }
    }
}

#[tracing::instrument(skip_all)]
pub fn merge_base(root: &std::path::Path, base: &str, head: &str) -> Result<String> {
    let output = std::process::Command::new("git")
        .args(["merge-base", base, head])
        .current_dir(root)
        .output()
        .context("Failed to run git merge-base")?;
    if !output.status.success() {
        anyhow::bail!(
            "git merge-base failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

fn commit_exists(root: &std::path::Path, sha: &str) -> bool {
    std::process::Command::new("git")
        .args(["cat-file", "-t", sha])
        .current_dir(root)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn fetch_commit(root: &std::path::Path, sha: &str) -> Result<()> {
    let output = std::process::Command::new("git")
        .args(["fetch", "origin", "--", sha])
        .current_dir(root)
        .output()
        .context("Failed to run git fetch")?;
    if !output.status.success() {
        anyhow::bail!(
            "git fetch origin {sha} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[tracing::instrument(skip_all)]
pub fn local_diff(
    local: &LocalRepo,
    base_sha: &str,
    head_sha: Option<&str>,
    context_lines: usize,
    log: &dyn Fn(&str),
) -> Result<String> {
    if !commit_exists(&local.root, base_sha) {
        log(&format!(
            "$ git fetch origin {}",
            &base_sha[..base_sha.len().min(7)]
        ));
        fetch_commit(&local.root, base_sha)?;
    }

    let diff_spec = if let Some(head) = head_sha {
        if !commit_exists(&local.root, head) {
            log(&format!(
                "$ git fetch origin {}",
                &head[..head.len().min(7)]
            ));
            fetch_commit(&local.root, head)?;
        }
        format!("{base_sha}...{head}")
    } else {
        base_sha.to_string()
    };

    // For working tree diff, temporarily register untracked files so they
    // appear in the diff output.  We use a Drop guard to ensure the index
    // is always restored, even on panic.
    let _guard = if head_sha.is_none() {
        let out = std::process::Command::new("git")
            .args(["ls-files", "--others", "--exclude-standard"])
            .current_dir(&local.root)
            .output()
            .context("Failed to list untracked files")?;
        let files: Vec<String> = String::from_utf8(out.stdout)?
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| l.to_string())
            .collect();
        if !files.is_empty() {
            pathspec_stdin_cmd(&local.root, &["add", "--intent-to-add"], &files)?;
        }
        Some(IntentToAddGuard {
            root: &local.root,
            files,
        })
    } else {
        None
    };

    let output = std::process::Command::new("git")
        .args(build_git_diff_args(context_lines, &diff_spec))
        .current_dir(&local.root)
        .output()
        .context("Failed to run git diff")?;

    // Drop guard will run `git reset` when `_guard` goes out of scope.
    drop(_guard);

    if !output.status.success() {
        anyhow::bail!(
            "git diff failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    Ok(String::from_utf8(output.stdout)?)
}

fn build_git_diff_args(context_lines: usize, diff_spec: &str) -> Vec<String> {
    vec![
        "diff".to_string(),
        "--no-color".to_string(),
        "--diff-algorithm=histogram".to_string(),
        "--src-prefix=a/".to_string(),
        "--dst-prefix=b/".to_string(),
        format!("-U{context_lines}"),
        diff_spec.to_string(),
    ]
}

/// Return the commit SHA that last touched `path` at `line` in `rev`.
pub fn blame_line_sha(root: &std::path::Path, rev: &str, path: &str, line: u64) -> Option<String> {
    if line == 0 {
        return None;
    }
    let range = format!("{line},{line}");
    let output = std::process::Command::new("git")
        .args(["blame", "-L", &range, "-l", "--porcelain", rev, "--", path])
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let first = stdout.lines().next()?;
    // Porcelain: "<40-char-sha> <src> <dst> <num>"
    let sha = first.split_whitespace().next()?;
    if sha.len() < 7 {
        return None;
    }
    Some(sha.to_string())
}

/// Single-commit diff for one path between `parent` and `sha`.
#[tracing::instrument(skip_all)]
pub fn file_diff_between(
    root: &std::path::Path,
    parent: &str,
    sha: &str,
    path: &str,
) -> Option<crate::types::DiffFile> {
    let spec = format!("{parent}..{sha}");
    let output = std::process::Command::new("git")
        .args([
            "diff",
            "--no-color",
            "--diff-algorithm=histogram",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-U3",
            &spec,
            "--",
            path,
        ])
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    crate::types::parse_git_diff(&text)
        .into_iter()
        .find(|f| f.path == path || f.previous_path.as_deref() == Some(path))
}

#[tracing::instrument(skip_all)]
pub fn list_commits_since_base(
    root: &std::path::Path,
    base_sha: &str,
) -> Result<Vec<crate::types::PrCommit>> {
    let output = std::process::Command::new("git")
        .args([
            "log",
            "--reverse",
            "--format=%H%x1f%an%x1f%aI%x1f%s%x1e",
            &format!("{base_sha}..HEAD"),
        ])
        .current_dir(root)
        .output()
        .context("Failed to run git log")?;
    if !output.status.success() {
        anyhow::bail!(
            "git log failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let mut commits = Vec::new();
    let body = String::from_utf8(output.stdout)?;
    for record in body.split('\u{1e}') {
        let record = record.trim();
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\u{1f}');
        let sha = fields.next().unwrap_or("").to_string();
        let author = fields.next().unwrap_or("").to_string();
        let committed_at = fields.next().unwrap_or("").to_string();
        let message_headline = fields.next().unwrap_or("").to_string();
        if sha.is_empty() {
            continue;
        }
        let short_sha = sha.get(..7).unwrap_or(&sha).to_string();
        commits.push(crate::types::PrCommit {
            sha,
            short_sha,
            message_headline,
            author,
            committed_at,
        });
    }

    Ok(commits)
}

#[allow(dead_code)]
pub fn local_generated_patterns(root: &Path) -> Vec<(String, bool)> {
    local_linguist_patterns(root).generated
}

pub fn local_linguist_patterns(root: &Path) -> crate::types::GitAttributesPatterns {
    let path = root.join(".gitattributes");
    let Ok(content) = std::fs::read_to_string(path) else {
        return crate::types::GitAttributesPatterns::default();
    };
    crate::github::client::parse_linguist_patterns(&content)
}

#[derive(Debug, Default)]
pub struct LinguistAttrMatches {
    pub generated: std::collections::HashSet<String>,
    pub generated_disabled: std::collections::HashSet<String>,
    pub documentation: std::collections::HashSet<String>,
    pub documentation_disabled: std::collections::HashSet<String>,
}

/// Check which files are marked as linguist-generated or linguist-vendored
/// using `git check-attr`, which correctly handles `.gitattributes` at all
/// directory levels (not just the repo root).
///
/// Uses `-z` for NUL-delimited output (safe for paths with special chars)
/// and `--stdin` to avoid ARG_MAX limits.
#[tracing::instrument(skip_all)]
#[allow(dead_code)]
pub fn check_generated_attrs(root: &Path, paths: &[String]) -> std::collections::HashSet<String> {
    check_linguist_attrs(root, paths).generated
}

#[tracing::instrument(skip_all)]
pub fn check_linguist_attrs(root: &Path, paths: &[String]) -> LinguistAttrMatches {
    use std::collections::HashSet;
    use std::io::Write;

    if paths.is_empty() {
        return LinguistAttrMatches::default();
    }

    let Ok(mut child) = std::process::Command::new("git")
        .args([
            "check-attr",
            "-z",
            "--stdin",
            "linguist-generated",
            "linguist-vendored",
            "linguist-documentation",
        ])
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return LinguistAttrMatches::default();
    };

    if let Some(mut stdin) = child.stdin.take() {
        for path in paths {
            let _ = write!(stdin, "{path}\0");
        }
    }

    let Ok(output) = child.wait_with_output() else {
        return LinguistAttrMatches::default();
    };
    if !output.status.success() {
        return LinguistAttrMatches::default();
    }

    // -z output: path NUL attr NUL value NUL (repeating triplets)
    let parts: Vec<&[u8]> = output.stdout.split(|&b| b == 0).collect();
    let mut matches = LinguistAttrMatches {
        generated: HashSet::new(),
        generated_disabled: HashSet::new(),
        documentation: HashSet::new(),
        documentation_disabled: HashSet::new(),
    };
    for chunk in parts.chunks(3) {
        if chunk.len() == 3 {
            let attr = String::from_utf8_lossy(chunk[1]);
            let value = String::from_utf8_lossy(chunk[2]);
            let path = String::from_utf8_lossy(chunk[0]).into_owned();
            if value == "set" || value == "true" {
                if attr == "linguist-documentation" {
                    matches.documentation.insert(path);
                } else if attr == "linguist-generated" || attr == "linguist-vendored" {
                    matches.generated.insert(path);
                }
            } else if value == "unset" || value == "false" {
                if attr == "linguist-documentation" {
                    matches.documentation_disabled.insert(path);
                } else if attr == "linguist-generated" || attr == "linguist-vendored" {
                    matches.generated_disabled.insert(path);
                }
            }
        }
    }
    matches
}

/// Run a git command that accepts `--pathspec-from-file=-` to pass paths via stdin,
/// avoiding ARG_MAX limits.
fn pathspec_stdin_cmd(root: &Path, args: &[&str], paths: &[String]) -> Result<()> {
    use std::io::Write;

    let mut cmd_args: Vec<&str> = args.to_vec();
    cmd_args.push("--pathspec-from-file=-");

    let mut child = std::process::Command::new("git")
        .args(&cmd_args)
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("Failed to spawn git command")?;

    if let Some(mut stdin) = child.stdin.take() {
        for path in paths {
            let _ = writeln!(stdin, "{path}");
        }
    }

    let output = child
        .wait_with_output()
        .context("Failed to wait for git command")?;
    if !output.status.success() {
        anyhow::bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

/// RAII guard that resets intent-to-add files on drop.
struct IntentToAddGuard<'a> {
    root: &'a Path,
    files: Vec<String>,
}

impl Drop for IntentToAddGuard<'_> {
    fn drop(&mut self) {
        if !self.files.is_empty() {
            let _ = pathspec_stdin_cmd(self.root, &["reset", "--quiet"], &self.files);
        }
    }
}

pub fn create_worktree(local: &LocalRepo, branch: &str) -> Result<PathBuf> {
    run_waku_create(
        &local.root,
        branch,
        git_waku::cmd::create::CreateOptions {
            root: Some(local.root.clone()),
            quiet: true,
            ..Default::default()
        },
    )
}

pub fn resolve_tool_command(root: &Path, tool: &str) -> Result<(String, Vec<String>)> {
    let config = git_waku::config::Config::load(root)?;
    git_waku::cmd::tool_command(&config, tool, None)
}

/// Resolve `waku.command.<tool>` only when it is explicitly configured in Git
/// config, returning `None` instead of falling back to waku's built-in defaults.
pub fn configured_tool_command(root: &Path, tool: &str) -> Result<Option<(String, Vec<String>)>> {
    let config = git_waku::config::Config::load(root)?;
    resolve_configured_tool_command(&config, tool)
}

fn resolve_configured_tool_command(
    config: &git_waku::config::Config,
    tool: &str,
) -> Result<Option<(String, Vec<String>)>> {
    let key = format!("waku.command.{tool}");
    if !config.contains_key(&key) {
        return Ok(None);
    }
    git_waku::cmd::tool_command(config, tool, None).map(Some)
}

#[cfg(test)]
mod tool_command_tests {
    use super::resolve_configured_tool_command;
    use anyhow::Context;
    use git_waku::config::Config;

    #[test]
    fn configured_tool_command_returns_none_when_waku_key_is_unset() {
        let config = Config::from_entries(vec![(
            "waku.worktrees.path".to_string(),
            "/tmp/wt".to_string(),
        )]);
        assert_eq!(
            resolve_configured_tool_command(&config, "editor").unwrap(),
            None
        );
        assert_eq!(
            resolve_configured_tool_command(&config, "agent").unwrap(),
            None
        );
    }

    #[test]
    fn configured_tool_command_uses_explicit_waku_override() {
        let config = Config::from_entries(vec![
            (
                "waku.command.editor".to_string(),
                "code --wait --reuse-window".to_string(),
            ),
            (
                "waku.command.agent".to_string(),
                "claude --model sonnet".to_string(),
            ),
        ]);
        assert_eq!(
            resolve_configured_tool_command(&config, "editor").unwrap(),
            Some((
                "code".to_string(),
                vec!["--wait".to_string(), "--reuse-window".to_string()]
            ))
        );
        assert_eq!(
            resolve_configured_tool_command(&config, "agent").unwrap(),
            Some((
                "claude".to_string(),
                vec!["--model".to_string(), "sonnet".to_string()]
            ))
        );
    }

    #[test]
    fn recover_waku_background_spawn_failure_returns_created_worktree_and_restarts_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let worktree = dir.path().join("wt-feature");
        std::fs::create_dir(&root).unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "init",
            ],
            vec!["config", "waku.hook.postcreate.background", "true"],
            vec!["config", "--add", "waku.hook.postcreate", "echo first"],
            vec!["config", "--add", "waku.hook.postcreate", "echo second"],
            vec![
                "worktree",
                "add",
                "-b",
                "feature",
                worktree.to_str().unwrap(),
            ],
        ] {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let err: anyhow::Error = Err::<(), _>(std::io::Error::from(std::io::ErrorKind::NotFound))
            .context("failed to start background hooks")
            .unwrap_err();
        let mut spawned = None;
        let recovered = super::recover_waku_background_spawn_failure(
            &root,
            "feature",
            Err(err),
            |wt_path, hooks| {
                spawned = Some((wt_path.to_path_buf(), hooks.to_vec()));
            },
        )
        .unwrap();

        assert_eq!(
            recovered.canonicalize().unwrap(),
            worktree.canonicalize().unwrap()
        );
        let (spawned_wt, spawned_hooks) = spawned.expect("background hooks must be restarted");
        assert_eq!(
            spawned_wt.canonicalize().unwrap(),
            worktree.canonicalize().unwrap()
        );
        assert_eq!(spawned_hooks, vec!["echo first", "echo second"]);

        let unrelated: anyhow::Error =
            Err::<(), _>(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                .context("failed to start background hooks")
                .unwrap_err();
        assert!(
            super::recover_waku_background_spawn_failure(
                &root,
                "feature",
                Err(unrelated),
                |_, _| {
                    panic!("non-NotFound error must not be swallowed");
                }
            )
            .is_err()
        );
    }

    #[test]
    fn detect_local_git_repo_at_detects_nested_dir_and_github_remote() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nested = root.join("src/sub");
        std::fs::create_dir_all(&nested).unwrap();

        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "user.name", "test"],
            vec!["config", "commit.gpgSign", "false"],
        ] {
            let out = std::process::Command::new("git")
                .args(&args)
                .current_dir(root)
                .output()
                .unwrap();
            assert!(out.status.success());
        }

        // Without a GitHub remote, detect_local_repo_at returns None while detect_local_git_repo_at succeeds.
        assert!(super::detect_local_repo_at(&nested).unwrap().is_none());
        let local_only = super::detect_local_git_repo_at(&nested).unwrap().unwrap();
        assert_eq!(
            local_only.root.canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
        assert_eq!(local_only.owner, "local");

        // Adding a GitHub remote makes detect_local_repo_at succeed with parsed owner/repo.
        let out = std::process::Command::new("git")
            .args([
                "remote",
                "add",
                "origin",
                "https://github.com/Sixeight/rui.git",
            ])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(out.status.success());

        let with_remote = super::detect_local_repo_at(&nested).unwrap().unwrap();
        assert_eq!(with_remote.owner, "Sixeight");
        assert_eq!(with_remote.repo, "rui");
    }
}
