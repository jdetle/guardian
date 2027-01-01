//! Finding and freeing disk space (`guardian disk`).
//!
//! Walks the home directory for git repositories and measures what is both large and cheap
//! to lose: build output and dependency folders inside projects, linked git worktrees,
//! package-manager downloads and tool caches. Each target is marked either as something that
//! comes back on its own or as something to look at first, with how long it has gone
//! untouched.
//!
//! It also lists what no tool made: apps with no sign of use, the data they keep, and
//! large files unread for months (`unused`). Those are only suggested, never deleted here.
//!
//! It also reports three things that fill a disk without being any of those: what is left
//! in the temp folders, grouped by name (deleted only when picked by name: something still running
//! may own it), the space swap files take, and how free space changed between the last two
//! scans, with how much of that change is in nothing it measures.
//!
//! Listing never deletes. Deleting (`guardian disk clean`, `guardian disk delete`) is a
//! separate, confirmed step with its own checks: a build folder is removed only if git tracks
//! nothing in it, and a worktree only through `git worktree remove` without `--force`, after
//! checking it holds no uncommitted files and no commits that exist nowhere else.
//!
//! The scan runs at throttled I/O priority inside a time budget: it is meant to be run on a
//! machine that is already short of disk and memory. What it learns is kept in
//! `~/.guardian/disk_index.json`, so the next scan measures only what is new, has changed or
//! has not been measured for a while, and a scan that ran out of time is carried on by the
//! next one. `guardiand` keeps that file fresh in the background (`guardian disk refresh`).
//!
//! Sizes are reported twice: what a folder occupies, and what deleting it would free. The
//! two differ when its files are clones of files elsewhere, as a bun or pnpm install's are.

mod force;
mod save;
mod unused;
pub use force::{force_delete, plan_force, ForcePlan};

pub use save::{plan_save, save_worktree, SaveOptions, SavePlan, Saved};

use crate::dir_list;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How much a removal costs the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Safety {
    /// Rebuilt, re-downloaded or re-creatable from what git already holds.
    Regenerates,
    /// May hold something not reproducible, or needs a choice (which models, which images).
    Review,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A tool's download or build cache outside any project.
    Cache,
    /// Build output or installed dependencies inside a project.
    Build,
    /// A linked git worktree.
    Worktree,
    /// Files and folders left in a temp folder (`$TMPDIR`, `/private/tmp`), grouped by name.
    /// Deleted only when a person picks them (`force`): something still running may own them.
    Temp,
    /// An installed app with no sign of use. This and the two below are never deleted by
    /// Guardian, forced or not: `remove` moves them to the Trash or shows them in Finder.
    App,
    /// The folder such an app keeps its data in.
    AppData,
    /// A large file of the user's own with no sign of use.
    File,
}

impl Kind {
    /// Only suggested: see [`unused`].
    pub fn is_unused(self) -> bool {
        matches!(self, Kind::App | Kind::AppData | Kind::File)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Target {
    pub path: PathBuf,
    /// The path with the home directory shown as `~`.
    pub display_path: String,
    pub kind: Kind,
    pub what: String,
    /// What removing it costs, in a few words.
    pub cost: String,
    /// The command that removes it by hand.
    pub remove: String,
    pub safety: Safety,
    /// What it occupies on disk.
    pub bytes: u64,
    /// What deleting it would free at once: `bytes`, less whatever its files share with
    /// copies elsewhere (clones) or have other names outside it (hard links).
    pub freed_bytes: u64,
    /// False when the time budget ran out mid-measurement: the sizes are then lower bounds.
    pub complete: bool,
    /// When it was measured, in seconds since 1970.
    pub measured_at: Option<u64>,
    /// Whole days since the project (or worktree) was last touched. `None` for tool caches.
    pub age_days: Option<u64>,
    /// The repository or worktree it belongs to, shown as `~/…`; for app data, the app.
    pub repo: Option<String>,
    /// A worktree's branch.
    pub branch: Option<String>,
    /// What was found when it was checked, e.g. "3 uncommitted or untracked files".
    pub note: Option<String>,
    /// True when `guardian disk delete` will remove it (after re-checking).
    pub deletable: bool,
    /// True for a worktree kept from deletion only by unsaved work that
    /// `guardian disk save --delete` can commit and push first.
    pub saveable: bool,
    /// Temp targets only: how many entries of the temp folder it stands for, measured or
    /// not. With more than one, `path` is not a folder but their shared name with `*`
    /// where the names differ.
    pub entry_count: Option<usize>,
    /// Temp targets only: the latest and the earliest modification time among those
    /// entries, in seconds since 1970. An entry's own time: a folder's does not move when
    /// files deeper inside it are written.
    pub newest_modified: Option<u64>,
    pub oldest_modified: Option<u64>,
}

/// How long something has gone untouched, in the bands a listing is grouped by. Declared
/// from the longest untouched to the most recent, which is also the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Staleness {
    /// 90 days or more.
    Quarter,
    /// 30 to 89 days.
    Month,
    /// 14 to 29 days.
    Fortnight,
    /// 7 to 13 days.
    Week,
    /// Touched in the last week, or with no way to tell.
    InUse,
}

impl Staleness {
    pub fn of(age_days: Option<u64>) -> Self {
        match age_days {
            Some(d) if d >= 90 => Self::Quarter,
            Some(d) if d >= 30 => Self::Month,
            Some(d) if d >= OLD_DAYS => Self::Fortnight,
            Some(d) if d >= 7 => Self::Week,
            _ => Self::InUse,
        }
    }

    pub fn heading(self) -> &'static str {
        match self {
            Self::Quarter => "Untouched 90 days or more",
            Self::Month => "Untouched 30 to 89 days",
            Self::Fortnight => "Untouched 14 to 29 days",
            Self::Week => "Untouched 7 to 13 days",
            Self::InUse => "Used in the last week",
        }
    }

    /// Untouched for [`OLD_DAYS`] or more: what deleting in bulk goes by.
    pub fn is_old(self) -> bool {
        self <= Self::Fortnight
    }
}

/// Stale things that belong together: everything in one project (a repository with its
/// worktrees and build folders), or among the tool caches, that has gone untouched for
/// about as long. Small on their own, they are listed and deleted as one.
#[derive(Clone, Debug, Serialize)]
pub struct Bundle {
    /// The project, as `~/…`, or "Tool caches".
    pub name: String,
    /// False for the bundle of tool caches.
    pub is_project: bool,
    pub staleness: Staleness,
    /// The band in words: "Untouched 30 to 89 days".
    pub heading: String,
    /// How stale it is and how much of it can go without a look, in a sentence.
    pub detail: String,
    /// What it is made of: "3 worktrees, 4 build folders".
    pub contents: String,
    /// What it occupies, and what deleting all of it would free. Each folder is counted
    /// once: a build folder inside a worktree of the bundle is part of the worktree.
    pub bytes: u64,
    pub freed_bytes: u64,
    /// The part of those that comes back on its own.
    pub regenerates_bytes: u64,
    pub regenerates_freed_bytes: u64,
    /// The longest and the shortest any of it has gone untouched, in days.
    pub oldest_days: u64,
    pub newest_days: u64,
    /// What `guardian disk delete` can remove now without a look: Guardian can delete it
    /// and it comes back on its own. Nothing here is inside anything else here.
    pub delete_paths: Vec<PathBuf>,
    /// What deleting `delete_paths` would free.
    pub deletable_freed_bytes: u64,
    /// How many of its folders are left out of `delete_paths`: they need a look first, or
    /// their own command.
    pub held_back: usize,
    /// The held-back worktrees whose unsaved work `guardian disk save --delete` can commit
    /// and push, after which they can go too.
    pub save_paths: Vec<PathBuf>,
    /// Its folders, the ones that free the most first.
    pub members: Vec<Target>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub volume: String,
    pub used_percent: f64,
    pub available_gb: f64,
    /// Stale things grouped by project and by how long they have gone untouched, the
    /// longest untouched first. Only bundles at or above the size floor.
    pub bundles: Vec<Bundle>,
    /// Everything not in a bundle, largest first; only targets at or above the size floor.
    /// Temp targets (`kind: "temp"`) are among them, and have a limit of their own: up to
    /// `--top` of them beside up to `--top` of the rest.
    pub targets: Vec<Target>,
    /// Candidates found but not measured before the time budget ran out.
    pub unmeasured: usize,
    /// Git repositories found (main checkouts, not counting their worktrees).
    pub repos_scanned: usize,
    /// What the targets of each kind occupy on disk.
    pub regenerates_bytes: u64,
    pub review_bytes: u64,
    /// What deleting all the targets of each kind would free at once.
    pub regenerates_freed_bytes: u64,
    pub review_freed_bytes: u64,
    /// False when the search for repositories ran out of time: there may be more to find.
    pub discovery_complete: bool,
    /// When the scan behind this report finished, in seconds since 1970.
    pub scanned_at: u64,
    /// True when this is a saved scan read back (`guardian disk --cached`), not a new one.
    pub from_cache: bool,
    /// Sizes taken from an earlier scan because nothing had changed since.
    pub reused: usize,
    /// Sizes shown from an earlier scan that were due for measuring again but not reached
    /// in time.
    pub outdated: usize,
    /// Places another scan still has work to do on: never measured, measured only in part,
    /// or due for measuring again and not reached.
    pub pending: usize,
    /// Disk space taken by swap files, in bytes, read when the report is made. It comes out
    /// of the same free space as the home folder; no deletion returns it, a restart does.
    /// `None` where it cannot be told (not macOS, or swap is on another disk).
    pub swap_bytes: Option<u64>,
    /// What deleting everything the scan has measured on the home volume would free, each
    /// folder counted once: also what is under the size floor or past `--top`, so it does
    /// not depend on either. Temp folders are part of it.
    pub listed_bytes: u64,
    /// What the temp targets occupy, and what deleting them would free. Not part of
    /// `review_bytes`: Guardian deletes them only when a person picks them.
    pub temp_bytes: u64,
    pub temp_freed_bytes: u64,
    /// What unused apps, their data and large untouched files occupy, and what removing
    /// them would free. Not part of `review_bytes`: Guardian only suggests them.
    pub unused_bytes: u64,
    pub unused_freed_bytes: u64,
    /// What changed between the scan before and this one. `None` until two scans have
    /// been saved.
    pub growth: Option<Growth>,
}

/// What changed on the disk between two saved scans, in bytes. Positive is more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Growth {
    /// When the earlier scan was saved, in seconds since 1970.
    pub since: u64,
    /// How long before this scan that was.
    pub seconds: u64,
    /// Free space on the home volume: negative when the disk filled up.
    pub free_change_bytes: i64,
    /// What Guardian measures on the home volume (see `listed_bytes`): folders measured in
    /// full by both scans, folders made since the earlier one and folders that have gone.
    /// A size reused from an earlier scan counts as unchanged until it is measured again,
    /// and files shared between copies count for nothing, as they do in what deleting
    /// would free.
    pub listed_change_bytes: i64,
    /// Swap files. Zero when either scan could not tell.
    pub swap_change_bytes: i64,
    /// The rest of the change in disk use: what is in nothing Guardian measures, nor in
    /// swap. Positive is new use somewhere Guardian does not look, or inside a folder
    /// whose saved size was reused. Negative is space that came back from elsewhere, or
    /// that same folder being measured again: its growth is then counted as listed with no
    /// matching fall in free space.
    pub unlisted_change_bytes: i64,
}

pub struct Options {
    /// Extra directories to search (the home directory is always searched).
    pub roots: Vec<PathBuf>,
    pub min_bytes: u64,
    pub top: usize,
    pub budget: Duration,
    /// Leave out project build folders and worktrees touched more recently than this.
    pub older_than_days: u64,
    /// A size from an earlier scan is measured again once it is this old, even if nothing
    /// looks to have changed. Zero measures everything afresh.
    pub max_age: Duration,
    /// Temp folders whose top-level entries are listed (see [`temp_roots`]). Empty lists
    /// none.
    pub temp_roots: Vec<PathBuf>,
    /// Look for unused apps and large untouched files too. They are asked of this Mac's
    /// Applications folder and Spotlight, not only of the home folder being searched.
    pub unused: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            min_bytes: 100 * 1024 * 1024,
            top: 15,
            budget: Duration::from_secs(45),
            older_than_days: 0,
            max_age: DEFAULT_MAX_AGE,
            temp_roots: Vec::new(),
            unused: false,
        }
    }
}

/// Untouched for this long counts as "old" when choosing what to delete in bulk.
pub const OLD_DAYS: u64 = 14;

/// Exit status of `guardian disk refresh` when it saved what it could but ran out of time
/// with places still to measure or to search: guardiand then runs it again soon.
pub const REFRESH_EXIT_MORE: i32 = 3;

/// How long a saved size stands in for measuring again when nothing looks to have changed.
pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(12 * 3600);

/// What a folder occupies, and what deleting it would give back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    /// Allocated on disk. A file with several names is counted once.
    pub bytes: u64,
    /// Freed at once by deleting the folder: `bytes`, less what its files share with clones
    /// or snapshots, and less files that have another name outside the folder.
    pub freed: u64,
    /// False when time ran out mid-measurement: both numbers are then lower bounds.
    pub complete: bool,
}

/// A place to look. Also what the index file stores, with its size once measured.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Candidate {
    path: PathBuf,
    kind: Kind,
    /// For a temp entry only "folder" or "file": its listing text is made per group.
    what: String,
    /// Empty for a temp entry. Not written to the index when empty, like the optional
    /// fields below: a temp folder can hold thousands of entries.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    cost: String,
    /// `None`: remove with `rm -rf <path>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remove: Option<String>,
    safety: Safety,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo: Option<PathBuf>,
    /// For a temp entry, when it was itself last modified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_touch: Option<SystemTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    deletable: bool,
    /// Its size when last measured; `None` until then.
    #[serde(default)]
    size: Option<Size>,
    /// When that was, in seconds since 1970.
    #[serde(default)]
    measured_at: Option<u64>,
    /// A worktree that git should be asked about when it is next measured. Never saved:
    /// each scan decides it anew.
    #[serde(skip)]
    needs_check: bool,
    /// A worktree kept from deletion by work that `guardian disk save` can commit and push.
    #[serde(default)]
    saveable: bool,
}

/// Well-known locations under the home directory:
/// (relative path, what, cost, removal command or "" for `rm -rf`, safety).
const KNOWN: &[(&str, &str, &str, &str, Safety)] = &[
    ("Library/Developer/Xcode/DerivedData", "Xcode build output", "rebuilt the next time you build in Xcode", "", Safety::Regenerates),
    ("Library/Developer/Xcode/iOS DeviceSupport", "Xcode device support files", "re-created when a device is next connected", "", Safety::Regenerates),
    ("Library/Developer/CoreSimulator/Caches", "iOS Simulator caches", "rebuilt when the Simulator next runs", "", Safety::Regenerates),
    ("Library/Developer/CoreSimulator/Devices", "iOS Simulator devices and their app data", "this command removes only simulators whose runtime is gone", "xcrun simctl delete unavailable", Safety::Review),
    ("Library/Developer/Xcode/Archives", "Xcode archives of past builds", "needed to re-symbolicate crashes from those builds", "", Safety::Review),
    ("Library/Application Support/Google/GoogleUpdater/crx_cache", "Google updater downloads", "kept to make the next Chrome update smaller; downloaded again when needed", "", Safety::Regenerates),
    ("Library/Caches/Homebrew", "Homebrew downloads", "re-downloaded when a formula is next installed", "brew cleanup -s", Safety::Regenerates),
    (".cargo/registry/cache", "Cargo crate downloads", "re-downloaded by the next cargo build (needs network)", "", Safety::Regenerates),
    (".cargo/registry/src", "Cargo unpacked crate sources", "unpacked again by the next cargo build", "", Safety::Regenerates),
    (".cargo/git/checkouts", "Cargo git dependency checkouts", "checked out again by the next cargo build", "", Safety::Regenerates),
    (".npm/_cacache", "npm download cache", "re-downloaded by the next npm install", "npm cache clean --force", Safety::Regenerates),
    ("Library/Caches/Yarn", "Yarn download cache", "re-downloaded by the next yarn install", "yarn cache clean", Safety::Regenerates),
    ("Library/pnpm/store", "pnpm package store", "this command removes only packages no project uses", "pnpm store prune", Safety::Regenerates),
    (".bun/install/cache", "Bun download cache", "re-downloaded by the next bun install", "bun pm cache rm", Safety::Regenerates),
    ("Library/Caches/pip", "pip download cache", "re-downloaded by the next pip install", "pip cache purge", Safety::Regenerates),
    (".cache/uv", "uv package cache", "re-downloaded by the next uv sync", "uv cache clean", Safety::Regenerates),
    ("Library/Caches/go-build", "Go build cache", "rebuilt by the next go build", "go clean -cache", Safety::Regenerates),
    ("go/pkg/mod", "Go module downloads", "re-downloaded by the next go build", "go clean -modcache", Safety::Regenerates),
    (".gradle/caches", "Gradle caches", "re-downloaded by the next Gradle build", "", Safety::Regenerates),
    (".m2/repository", "Maven local repository", "re-downloaded by the next Maven build", "", Safety::Regenerates),
    ("Library/Caches/ms-playwright", "Playwright browsers", "re-downloaded by npx playwright install", "", Safety::Regenerates),
    ("Library/Caches/Cypress", "Cypress binaries", "re-downloaded by the next Cypress install", "", Safety::Regenerates),
    (".cache/puppeteer", "Puppeteer browsers", "re-downloaded by the next Puppeteer install", "", Safety::Regenerates),
    (".rustup/toolchains", "Rust toolchains", "keep the ones you use: rustup toolchain list", "rustup toolchain uninstall <name>", Safety::Review),
    ("Library/Containers/com.docker.docker/Data/vms", "Docker Desktop disk (images, containers, volumes)", "removes unused images and build cache; volumes are kept", "docker system prune -a", Safety::Review),
    (".ollama/models", "Ollama models", "pick models to drop: ollama list", "ollama rm <model>", Safety::Review),
    (".cache/huggingface", "Hugging Face models and datasets", "pick what to drop interactively", "huggingface-cli delete-cache", Safety::Review),
    (".Trash", "Trash", "gone for good once emptied", "osascript -e 'tell application \"Finder\" to empty trash'", Safety::Review),
];

/// Top-level home folders that are never walked: app data, media, and the folders macOS
/// guards with a permission prompt (pass one with `--root` to include it deliberately).
const HOME_SKIP: &[&str] = &[
    "Library", "Applications", "Movies", "Music", "Pictures", "Public", "Desktop", "Documents",
    "Downloads",
];

/// How deep below the home directory a repository may sit.
const MAX_DEPTH: usize = 7;

/// Is `name` (inside `parent`) a build or dependency directory that can be recreated?
fn classify_project_dir(parent: &Path, name: &str) -> Option<(&'static str, &'static str, Safety)> {
    let dir = parent.join(name);
    let sibling = |f: &str| parent.join(f).exists();
    match name {
        "target" if sibling("Cargo.toml") || dir.join("CACHEDIR.TAG").exists() => Some((
            "Rust build output",
            "rebuilt by the next cargo build",
            Safety::Regenerates,
        )),
        "node_modules" => Some((
            "Node dependencies",
            "reinstalled by npm / pnpm / yarn install",
            Safety::Regenerates,
        )),
        ".next" | ".nuxt" | ".turbo" | ".parcel-cache" | ".svelte-kit" if sibling("package.json") => {
            Some(("JavaScript build cache", "rebuilt by the next build", Safety::Regenerates))
        }
        ".build" if sibling("Package.swift") => Some((
            "Swift build output",
            "rebuilt by the next swift build",
            Safety::Regenerates,
        )),
        "DerivedData" => Some((
            "Xcode build output",
            "rebuilt the next time you build in Xcode",
            Safety::Regenerates,
        )),
        "Pods" if sibling("Podfile") => Some((
            "CocoaPods dependencies",
            "reinstalled by pod install",
            Safety::Regenerates,
        )),
        ".venv" | "venv" if dir.join("pyvenv.cfg").exists() => Some((
            "Python virtual environment",
            "recreate it and reinstall its packages",
            Safety::Review,
        )),
        _ => None,
    }
}

#[derive(Default)]
struct Found {
    candidates: Vec<Candidate>,
    /// Main checkouts (`.git` is a directory); their linked worktrees are asked of git.
    repos: Vec<PathBuf>,
}

/// Walk `root` for git repositories and for build / dependency folders, without entering
/// the latter. `skip_top` names children of `root` that are not walked. False when
/// `deadline` passed before the walk was done.
fn walk(root: &Path, skip_top: &[&str], skip: &HashSet<PathBuf>, deadline: Instant, out: &mut Found) -> bool {
    let mut stack: Vec<(PathBuf, usize, Option<PathBuf>)> = vec![(root.to_path_buf(), 0, None)];
    while let Some((dir, depth, inherited)) = stack.pop() {
        if Instant::now() >= deadline {
            return false;
        }
        let repo = match fs::symlink_metadata(dir.join(".git")) {
            Ok(meta) => {
                if meta.is_dir() {
                    out.repos.push(dir.clone());
                }
                Some(dir.clone())
            }
            Err(_) => inherited,
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Symlinks are never followed: the target may be anywhere.
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if let Some((what, cost, safety)) = classify_project_dir(&dir, name) {
                let path = entry.path();
                let last_touch = newest(&[
                    newest_shallow(&path),
                    repo.as_deref().and_then(repo_activity),
                ]);
                out.candidates.push(Candidate {
                    path,
                    kind: Kind::Build,
                    what: what.to_string(),
                    cost: cost.to_string(),
                    remove: None,
                    safety,
                    repo: repo.clone(),
                    last_touch,
                    branch: None,
                    note: None,
                    deletable: true,
                    size: None,
                    measured_at: None,
                    needs_check: false,
                    saveable: false,
                });
                continue;
            }
            // Hidden directories (.git, editor state) hold no projects worth the walk.
            if name.starts_with('.') || depth + 1 >= MAX_DEPTH {
                continue;
            }
            if depth == 0 && skip_top.contains(&name) {
                continue;
            }
            if skip.contains(&entry.path()) {
                continue;
            }
            stack.push((entry.path(), depth + 1, repo.clone()));
        }
    }
    true
}

fn newest(times: &[Option<SystemTime>]) -> Option<SystemTime> {
    times.iter().flatten().max().copied()
}

fn mtime(path: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(path).ok()?.modified().ok()
}

/// Newest modification time of `dir` and its immediate children.
fn newest_shallow(dir: &Path) -> Option<SystemTime> {
    let mut best = mtime(dir);
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten().take(256) {
            best = newest(&[best, entry.metadata().ok().and_then(|m| m.modified().ok())]);
        }
    }
    best
}

/// The git directory of a checkout: `.git` itself, or where a worktree's `.git` file points.
fn git_dir_of(checkout: &Path) -> Option<PathBuf> {
    let dot_git = checkout.join(".git");
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return Some(dot_git);
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    let target = Path::new(target);
    Some(if target.is_absolute() {
        target.to_path_buf()
    } else {
        checkout.join(target)
    })
}

/// When a checkout was last worked in: the newest of git's own bookkeeping files, which
/// change on commit, checkout, add and (usually) status.
fn repo_activity(checkout: &Path) -> Option<SystemTime> {
    let git_dir = git_dir_of(checkout)?;
    newest(&[
        mtime(&git_dir.join("index")),
        mtime(&git_dir.join("HEAD")),
        mtime(&git_dir.join("logs/HEAD")),
    ])
}

/// A `git -C dir` command that answers about `dir` and nothing else: variables that would
/// point git at some other repository are dropped.
fn git_command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
        cmd.env_remove(var);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
    cmd
}

/// Longest any one question to git may take. A git that hangs (a network volume, a stale
/// lock) then counts as "git could not answer", which every caller takes as a reason not
/// to delete.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);

/// Run git in `dir`; `Some(stdout)` on success. Never takes optional locks, so asking for
/// status does not rewrite the index (which would make the checkout look freshly used).
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = git_command(dir);
    cmd.args(args).env("GIT_OPTIONAL_LOCKS", "0");
    output_of(cmd, GIT_TIMEOUT)
}

/// What `cmd` prints, if it succeeds within `timeout`; it is stopped after that.
fn output_of(mut cmd: Command, timeout: Duration) -> Option<String> {
    use std::io::Read;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on another thread, so a long answer never stalls the command on a full pipe.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = reader.join().ok()?;
    status
        .success()
        .then(|| String::from_utf8_lossy(&out).to_string())
}

/// One linked worktree as git lists it.
struct Linked {
    path: PathBuf,
    branch: Option<String>,
    locked: bool,
}

/// Linked worktrees of the main checkout at `main` (not the main checkout itself).
fn linked_worktrees(main: &Path) -> Vec<Linked> {
    let Some(text) = git(main, &["worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for block in text.split("\n\n") {
        let mut path = None;
        let mut branch = None;
        let mut locked = false;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.trim_start_matches("refs/heads/").to_string());
            } else if line == "locked" || line.starts_with("locked ") {
                locked = true;
            }
        }
        if let Some(path) = path {
            all.push(Linked { path, branch, locked });
        }
    }
    // The first entry is always the main checkout.
    all.into_iter().skip(1).collect()
}

/// Is this git-ignored path (relative to `worktree`) something that comes back on its own:
/// build output, installed dependencies or a tool's scratch files?
fn ignored_path_regenerates(worktree: &Path, rel: &str) -> bool {
    const SCRATCH: &[&str] = &[
        ".DS_Store",
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".eslintcache",
        ".swiftpm",
    ];
    let path = worktree.join(rel);
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if SCRATCH.contains(&name) || name.ends_with(".pyc") || name.ends_with(".tsbuildinfo") {
        return true;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    matches!(
        classify_project_dir(parent, name),
        Some((_, _, Safety::Regenerates))
    )
}

/// What a look inside a folder for other git checkouts found.
enum Nested {
    None,
    /// Another checkout: a repository, or a linked worktree, with its own `.git`.
    Checkout(PathBuf),
    /// Too much in there to be sure.
    TooLarge,
}

/// Look in `dir` and down to `max_depth` below it for a git checkout. Used on folders git
/// ignores: nothing git reports about the checkout around them says what such a folder
/// holds, and removing the checkout around it deletes it. A worktree made from inside a
/// worktree sits in exactly such a place, as does a dependency cloned for editing.
/// `strict`: there being more below `max_depth` counts as too large to be sure, rather
/// than as nothing found.
fn nested_checkout(dir: &Path, max_depth: usize, strict: bool) -> Nested {
    const MAX_DIRS: usize = 20_000;
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((at, depth)) = stack.pop() {
        if fs::symlink_metadata(at.join(".git")).is_ok() {
            return Nested::Checkout(at);
        }
        visited += 1;
        if visited > MAX_DIRS {
            return if strict { Nested::TooLarge } else { Nested::None };
        }
        let Ok(entries) = fs::read_dir(&at) else {
            continue;
        };
        for entry in entries.flatten() {
            // Symlinks are not followed: what they point at is not deleted with this.
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            if depth + 1 > max_depth {
                if strict {
                    return Nested::TooLarge;
                }
                continue;
            }
            stack.push((entry.path(), depth + 1));
        }
    }
    Nested::None
}

/// What deleting a worktree would lose, beyond what git keeps.
struct WorktreeState {
    safety: Safety,
    deletable: bool,
    note: String,
    /// What keeps it from being deleted is work `guardian disk save` can commit and push.
    saveable: bool,
}

fn worktree_state(wt: &Linked) -> WorktreeState {
    let blocked = |note: String| WorktreeState {
        safety: Safety::Review,
        deletable: false,
        note,
        saveable: false,
    };
    // Uncommitted files, or commits on no branch: work that a commit and a push would keep.
    let unsaved = |note: String| WorktreeState {
        saveable: true,
        ..blocked(note)
    };
    if wt.locked {
        return blocked("locked with git worktree lock".to_string());
    }
    // Spelled out rather than left to the user's git config: with
    // `status.showUntrackedFiles=no`, a bare `git status` (and the check inside
    // `git worktree remove`) reports a worktree full of new files as clean.
    // `-z`: without it git quotes and escapes any name that is not plain ASCII, and a path
    // read that way names nothing on disk.
    let Some(status) = git(
        &wt.path,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            "--ignored=traditional",
            "--ignore-submodules=none",
        ],
    ) else {
        return blocked("could not be checked for unsaved work".to_string());
    };
    let changes = save::parse_status(&status);
    let dirty = changes.iter().filter(|c| !c.ignored).count();
    if dirty > 0 {
        return unsaved(format!(
            "{dirty} uncommitted or untracked file{}",
            if dirty == 1 { "" } else { "s" }
        ));
    }
    // Files flagged skip-worktree or assume-unchanged are left out of `git status`, edits
    // and all.
    let Some(flags) = git(&wt.path, &["ls-files", "-v"]) else {
        return blocked("could not be checked for unsaved work".to_string());
    };
    if flags
        .lines()
        .any(|l| l.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase()))
    {
        return blocked(
            "holds files hidden from git status (skip-worktree or assume-unchanged)".to_string(),
        );
    }
    if wt.branch.is_none() {
        // Detached HEAD: commits made here may be on no branch at all.
        let unique = git(
            &wt.path,
            &["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"],
        )
        .and_then(|s| s.trim().parse::<u64>().ok());
        match unique {
            Some(0) => {}
            Some(n) => {
                return unsaved(format!(
                    "{n} commit{} only here (detached HEAD)",
                    if n == 1 { " exists" } else { "s exist" }
                ))
            }
            None => return blocked("could not be checked for unsaved commits".to_string()),
        }
    }
    // Ignored files are deleted with the worktree and git keeps no copy: local settings
    // (.env), databases, notes. Build output and dependencies are the exception.
    let ignored: Vec<String> = changes
        .iter()
        .filter(|c| c.ignored)
        .map(|c| c.path.trim_end_matches('/').to_string())
        .collect();
    let (regenerating, kept_nowhere): (Vec<String>, Vec<String>) = ignored
        .into_iter()
        .partition(|p| ignored_path_regenerates(&wt.path, p));
    // Dependencies come back, but not a package cloned into them to be patched: its top
    // levels are looked at (`node_modules/pkg`, `node_modules/@scope/pkg`).
    for folder in &regenerating {
        if let Nested::Checkout(inner) = nested_checkout(&wt.path.join(folder), 2, false) {
            let shown = inner.strip_prefix(&wt.path).unwrap_or(&inner).to_string_lossy().to_string();
            return blocked(format!(
                "{shown} is a git checkout of its own inside it; removing this worktree would delete it and any unsaved work in it"
            ));
        }
    }
    // An ignored folder can hold a whole other checkout, unsaved work and all, and
    // `git worktree remove` deletes it without a word.
    for ignored in &kept_nowhere {
        match nested_checkout(&wt.path.join(ignored), 6, true) {
            Nested::None => {}
            Nested::Checkout(inner) => {
                let shown = inner.strip_prefix(&wt.path).unwrap_or(&inner).to_string_lossy().to_string();
                return blocked(format!(
                    "{shown} is another git checkout inside it, in a folder git ignores; removing this worktree would delete it and any unsaved work in it"
                ));
            }
            Nested::TooLarge => {
                return blocked(format!(
                    "{ignored} is ignored by git and too large to check for other git checkouts inside it"
                ));
            }
        }
    }
    if let Some(first) = kept_nowhere.first() {
        let n = kept_nowhere.len();
        return WorktreeState {
            safety: Safety::Review,
            deletable: true,
            saveable: false,
            note: match n {
                1 => format!("no uncommitted work, but {first} is ignored by git and would be lost"),
                2 => format!("no uncommitted work, but {first} and 1 other ignored item would be lost"),
                _ => format!(
                    "no uncommitted work, but {first} and {} other ignored items would be lost",
                    n - 1
                ),
            },
        };
    }
    WorktreeState {
        safety: Safety::Regenerates,
        deletable: true,
        saveable: false,
        note: match &wt.branch {
            Some(b) => format!("no uncommitted work; branch {b} stays in the repository"),
            None => "no uncommitted work; its commits are on other branches".to_string(),
        },
    }
}

/// What a worktree says until git has been asked about it.
const UNCHECKED: &str = "not yet checked for unsaved work";
const LOCKED: &str = "locked with git worktree lock";

/// List the linked worktrees of `main`. Whether each holds unsaved work is not asked here:
/// that takes git a second or more per worktree, so it is done with the measuring
/// (`check_worktree`), where it is budgeted, carried on by the next scan, and skipped for a
/// worktree that has not changed. False when `deadline` passed before the listing was done.
fn worktree_candidates(main: &Path, home: &Path, deadline: Instant, out: &mut Vec<Candidate>) -> bool {
    for wt in linked_worktrees(main) {
        if Instant::now() >= deadline {
            return false;
        }
        if !wt.path.is_dir() {
            continue;
        }
        // Until checked, a worktree is not offered for deletion.
        let state = WorktreeState {
            safety: Safety::Review,
            deletable: false,
            saveable: false,
            note: if wt.locked { LOCKED } else { UNCHECKED }.to_string(),
        };
        let deletable = false;
        out.push(Candidate {
            needs_check: !wt.locked,
            saveable: false,
            remove: Some(format!(
                "git -C {} worktree remove {}",
                shell_path(main, home),
                shell_path(&wt.path, home)
            )),
            last_touch: newest(&[repo_activity(&wt.path), mtime(&wt.path)]),
            path: wt.path,
            kind: Kind::Worktree,
            what: "Git worktree".to_string(),
            cost: "re-create it with git worktree add".to_string(),
            safety: state.safety,
            repo: Some(main.to_path_buf()),
            branch: wt.branch,
            note: Some(state.note),
            deletable,
            size: None,
            measured_at: None,
        });
    }
    true
}

/// Ask git whether deleting this worktree would lose anything, and record the answer.
fn check_worktree(c: &mut Candidate, home: &Path) {
    let state = worktree_state(&Linked {
        path: c.path.clone(),
        branch: c.branch.clone(),
        locked: false,
    });
    // A worktree outside the home folder is listed, with its command, but deleted
    // only by a forced delete (see `guard_path`).
    c.deletable = state.deletable && guard_path(&c.path, home).is_ok();
    c.safety = state.safety;
    c.note = Some(state.note);
    c.saveable = state.saveable;
    c.needs_check = false;
}

/// Disk space used under `root` (allocated blocks, so sparse files such as Docker's disk
/// image count for what they really occupy). Stays on one volume, never follows symlinks.
/// Directories in `known` are not walked again: their recorded size is added instead.
/// `complete` is false in the result when `deadline` passed first.
fn dir_size(root: &Path, deadline: Instant, known: &HashMap<PathBuf, Size>) -> Size {
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return Size { bytes: 0, freed: 0, complete: true };
    };
    let device = root_meta.dev();
    let own = root_meta.blocks().saturating_mul(512);
    let mut size = Size { bytes: own, freed: own, complete: true };
    if !root_meta.file_type().is_dir() {
        return size;
    }
    // Files with more than one name (hard links), by inode: names seen under `root`, names
    // in all, and the space the file would free. Cargo's build output is full of these.
    let mut linked: HashMap<u64, (u64, u64, u64)> = HashMap::new();
    let (mut buf, mut entries) = (Vec::new(), Vec::new());
    let mut stack = vec![root.to_path_buf()];
    let mut seen: u32 = 0;
    'walk: while let Some(dir) = stack.pop() {
        if !dir_list::list(&dir, &mut buf, &mut entries) {
            continue;
        }
        for entry in entries.drain(..) {
            seen = seen.wrapping_add(1);
            if seen % 512 == 0 && Instant::now() >= deadline {
                size.complete = false;
                break 'walk;
            }
            if entry.device != device {
                continue;
            }
            if entry.is_dir {
                let path = dir.join(&entry.name);
                if let Some(inner) = known.get(&path) {
                    size.bytes = size.bytes.saturating_add(inner.bytes);
                    size.freed = size.freed.saturating_add(inner.freed);
                    size.complete &= inner.complete;
                    continue;
                }
                stack.push(path);
            } else if entry.links > 1 {
                let names = linked.entry(entry.inode).or_insert_with(|| {
                    size.bytes = size.bytes.saturating_add(entry.allocated);
                    (0, entry.links, entry.private)
                });
                names.0 += 1;
            } else {
                size.bytes = size.bytes.saturating_add(entry.allocated);
                size.freed = size.freed.saturating_add(entry.private);
            }
        }
    }
    // A file with several names is freed only once every one of them is gone, so it counts
    // only when all of them are inside this folder.
    for (seen_here, in_all, private) in linked.values() {
        if seen_here >= in_all {
            size.freed = size.freed.saturating_add(*private);
        }
    }
    size
}

/// `path` as the user would type it: `~/…` under the home directory.
pub fn display_path(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rel) if rel.as_os_str().is_empty() => "~".to_string(),
        Ok(rel) => format!("~/{}", rel.to_string_lossy()),
        Err(_) => path.to_string_lossy().to_string(),
    }
}

/// `path` quoted for pasting into a shell.
pub fn shell_path(path: &Path, home: &Path) -> String {
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "/._-+@".contains(c))
    };
    let escape = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            if matches!(c, '"' | '\\' | '$' | '`') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    // Inside double quotes an interactive shell still expands `!`; single quotes do not.
    let single = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    match path.strip_prefix(home) {
        Ok(rel) => {
            let rel = rel.to_string_lossy();
            if plain(&rel) {
                format!("~/{rel}")
            } else if rel.contains('!') {
                format!("\"$HOME\"/{}", single(&rel))
            } else {
                format!("\"$HOME/{}\"", escape(&rel))
            }
        }
        Err(_) => {
            let full = path.to_string_lossy();
            if plain(&full) {
                full.to_string()
            } else if full.contains('!') {
                single(&full)
            } else {
                format!("\"{}\"", escape(&full))
            }
        }
    }
}

pub fn human_size(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", b / MB)
    }
}

/// "3 hours ago", for a length of time in seconds.
pub fn ago_text(secs: u64) -> String {
    let (n, unit) = match secs {
        0..=89 => return "just now".to_string(),
        90..=5_399 => ((secs + 30) / 60, "minute"),
        5_400..=129_599 => ((secs + 1_800) / 3_600, "hour"),
        _ => ((secs + 43_200) / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Ask the kernel to treat this process's disk I/O as background work.
fn throttle_io() {
    extern "C" {
        fn setiopolicy_np(iotype: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
    }
    const IOPOL_TYPE_DISK: libc::c_int = 0;
    const IOPOL_SCOPE_PROCESS: libc::c_int = 0;
    // "Utility": yields to interactive work without the heavy delays of full throttling,
    // which made a scan of a few dozen repositories take minutes.
    const IOPOL_UTILITY: libc::c_int = 4;
    // Best effort: a failure only means the scan runs at normal priority.
    unsafe {
        setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_PROCESS, IOPOL_UTILITY);
    }
}

/// What a search for places to look turned up.
struct Discovery {
    candidates: Vec<Candidate>,
    /// Main checkouts found.
    repos: usize,
    /// False when `deadline` passed before everywhere had been searched.
    complete: bool,
}

fn candidates(home: &Path, opts: &Options, deadline: Instant) -> Discovery {
    let mut found = Found::default();
    for (rel, what, cost, remove, safety) in KNOWN {
        let path = home.join(rel);
        if !path.exists() {
            continue;
        }
        // When something was last added or removed at its top level. Only for caches that
        // refill themselves: a toolchain or a model is not stale for having been installed
        // long ago, and nothing records when it was last used.
        let last_touch = (*safety == Safety::Regenerates)
            .then(|| newest_shallow(&path))
            .flatten();
        found.candidates.push(Candidate {
            path,
            kind: Kind::Cache,
            what: what.to_string(),
            cost: cost.to_string(),
            // Only caches removed by plain deletion are ones Guardian deletes itself; the
            // rest have a tool that knows how to do it properly.
            deletable: remove.is_empty() && *safety == Safety::Regenerates,
            remove: (!remove.is_empty()).then(|| remove.to_string()),
            safety: *safety,
            repo: None,
            last_touch,
            branch: None,
            note: None,
            size: None,
            measured_at: None,
            needs_check: false,
            saveable: false,
        });
    }

    // Tool caches are listed whole; nothing inside one is a project's build folder.
    let caches: HashSet<PathBuf> = KNOWN.iter().map(|(rel, ..)| home.join(rel)).collect();
    let mut complete = walk(home, HOME_SKIP, &caches, deadline, &mut found);
    for root in &opts.roots {
        complete &= walk(root, &[], &caches, deadline, &mut found);
    }

    let mut repos = std::mem::take(&mut found.repos);
    repos.sort();
    repos.dedup();
    // Listing worktrees is quick and has time of its own: a walk that used up the search's
    // share must not mean that no worktree is listed at all.
    let listing_deadline = deadline.max(Instant::now()) + opts.budget / 6;
    for main in &repos {
        // Checked here too: asking git for a repository's worktrees is the slow part, and
        // is not worth starting once the time is up.
        if Instant::now() >= listing_deadline {
            complete = false;
            break;
        }
        complete &= worktree_candidates(main, home, listing_deadline, &mut found.candidates);
    }

    // The same directory can be reached twice (an extra root inside the home directory).
    let mut seen = HashSet::new();
    found.candidates.retain(|c| seen.insert(c.path.clone()));
    Discovery {
        candidates: found.candidates,
        repos: repos.len(),
        complete,
    }
}

// ---------------------------------------------------------------------------------------
// Temp folders
// ---------------------------------------------------------------------------------------

/// The temp folders `guardian disk` lists the contents of, resolved and without repeats:
/// `$TMPDIR`, the per-user temp folder macOS itself names (inside a sandbox `$TMPDIR` is
/// often set to somewhere else), and `/private/tmp`.
pub fn temp_roots() -> Vec<PathBuf> {
    let mut named: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("TMPDIR").map(PathBuf::from) {
        if dir.is_absolute() {
            named.push(dir);
        }
    }
    named.extend(user_temp_dir());
    named.push(PathBuf::from("/private/tmp"));
    named.push(PathBuf::from("/tmp"));
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in named {
        let Ok(real) = fs::canonicalize(&dir) else {
            continue;
        };
        if real.is_dir() && !roots.contains(&real) {
            roots.push(real);
        }
    }
    roots
}

/// The current user's temp folder as macOS names it, whatever `$TMPDIR` says.
#[cfg(target_os = "macos")]
fn user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    // <unistd.h>. Declared here rather than taken from the libc crate, as in `dir_list`.
    const CS_DARWIN_USER_TEMP_DIR: libc::c_int = 65537;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    let len = unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    // The length includes the terminating NUL; zero is an error, more than the buffer a
    // path that did not fit.
    if len == 0 || len > buf.len() {
        return None;
    }
    buf.truncate(len - 1);
    Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
}

#[cfg(not(target_os = "macos"))]
fn user_temp_dir() -> Option<PathBuf> {
    None
}

/// The top-level entries of the temp folders in `roots`, as places to measure. Only this
/// user's real files and folders (a symlink's target may be anywhere) on the home folder's
/// volume, and nothing that `listed` already covers: an entry that is, holds or is inside
/// something found by the search is left to that listing.
fn temp_candidates(roots: &[PathBuf], home: &Path, listed: &[Candidate]) -> Vec<Candidate> {
    let Ok(home_device) = fs::metadata(home).map(|m| m.dev()) else {
        return Vec::new();
    };
    // The roots are resolved paths; `$HOME` may reach the home folder through a symlink.
    let real_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let me = unsafe { libc::geteuid() };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        // Never the home folder or anything above it, whatever `$TMPDIR` is set to: what
        // is at the top of those is not temp files.
        if home.starts_with(root) || real_home.starts_with(root) || root.to_str().is_none() {
            continue;
        }
        let on_home_volume = |meta: &fs::Metadata| meta.dev() == home_device;
        if !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir() && on_home_volume(&m)) {
            continue;
        }
        let near: Vec<&Path> = listed
            .iter()
            .map(|c| c.path.as_path())
            .filter(|p| p.starts_with(root) || root.starts_with(p))
            .collect();
        // The temp folder is itself inside something listed.
        if near.iter().any(|p| root.starts_with(p)) {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            // A temp folder can be written to by anything, `/private/tmp` by any user. A
            // name that is not text cannot be saved or printed as JSON, and one with
            // control characters, or characters that are invisible or reorder what is
            // shown, cannot be shown in a terminal or put in a command safely: left out.
            let name = entry.file_name();
            if !name.to_str().is_some_and(showable_name) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let is_dir = meta.is_dir();
            if !(is_dir || meta.is_file()) || !on_home_volume(&meta) {
                continue;
            }
            // Another user's files are not this user's to look into or remove.
            if meta.uid() != me {
                continue;
            }
            // One temp folder inside another is listed by its own entries.
            if roots.iter().any(|r| r != root && r.starts_with(&path)) {
                continue;
            }
            if near.iter().any(|p| p.starts_with(&path)) || !seen.insert(path.clone()) {
                continue;
            }
            // Agents and scripts clone and add worktrees under temp folders too.
            let checkout = is_dir && fs::symlink_metadata(path.join(".git")).is_ok();
            out.push(Candidate {
                path,
                kind: Kind::Temp,
                what: if is_dir { TEMP_FOLDER } else { TEMP_FILE }.to_string(),
                cost: String::new(),
                remove: None,
                safety: Safety::Review,
                repo: None,
                last_touch: meta.modified().ok(),
                branch: None,
                note: checkout.then(|| TEMP_CHECKOUT.to_string()),
                deletable: false,
                size: None,
                measured_at: None,
                needs_check: false,
                saveable: false,
            });
        }
    }
    out
}

/// A name that shows as what it is: no control characters, and none of the invisible or
/// direction-changing ones that make a name read as another.
fn showable_name(name: &str) -> bool {
    !name.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    })
}

/// What a temp entry's `what` records in the index.
const TEMP_FOLDER: &str = "folder";
const TEMP_FILE: &str = "file";
/// A temp entry's note when it is a git checkout. Whether its work is saved is not looked
/// into here: a forced delete says so before it is asked for.
const TEMP_CHECKOUT: &str = "a git checkout, which may hold work saved nowhere else";

/// Where the random ending that `mkdtemp` and `mktemp` give a name starts: after a
/// separator (`.`, `_` or `-`) that is followed by six or more letters or digits and
/// nothing else. `None` for a name with no such ending.
fn random_ending(name: &[u8]) -> Option<usize> {
    let run = name.iter().rev().take_while(|b| b.is_ascii_alphanumeric()).count();
    let at = name.len() - run;
    (run >= 6 && at > 0 && matches!(name[at - 1], b'.' | b'_' | b'-')).then_some(at)
}

/// A temp path as it is shown: under `$TMPDIR` when that is where it is.
fn temp_display(path: &Path, home: &Path, tmpdir: Option<&Path>) -> String {
    match tmpdir.and_then(|t| path.strip_prefix(t).ok()) {
        Some(rel) if !rel.as_os_str().is_empty() => format!("$TMPDIR/{}", rel.to_string_lossy()),
        _ => display_path(path, home),
    }
}

/// `text` as one single-quoted shell word.
fn shell_single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The temp entries in `entries` as listing rows: one for each set of entries in a folder
/// whose names are the same once a random ending is removed, and one for each entry that
/// shares its name with no other. An entry not yet measured counts as one of its set and
/// makes the set's size a lower bound; a set with nothing measured is not listed.
/// `tmpdir` is `$TMPDIR`, resolved.
fn temp_targets(entries: &[&Candidate], home: &Path, tmpdir: Option<&Path>) -> Vec<Target> {
    use std::os::unix::ffi::OsStrExt;
    // By folder and by the name up to the random ending; a name without one (the flag is
    // false) stands alone, and is kept apart from a stem spelled the same.
    let mut groups: HashMap<(PathBuf, Vec<u8>, bool), Vec<&Candidate>> = HashMap::new();
    for c in entries {
        let (Some(parent), Some(name)) = (c.path.parent(), c.path.file_name()) else {
            continue;
        };
        let name = name.as_bytes();
        let key = match random_ending(name) {
            Some(at) => (name[..at].to_vec(), true),
            None => (name.to_vec(), false),
        };
        groups
            .entry((parent.to_path_buf(), key.0, key.1))
            .or_default()
            .push(*c);
    }

    let now = SystemTime::now();
    let ago = |time: SystemTime| ago_text(now.duration_since(time).unwrap_or_default().as_secs());
    let mut targets = Vec::new();
    for ((parent, stem, _), mut members) in groups {
        let sizes: Vec<Size> = members.iter().filter_map(|c| c.size).collect();
        if sizes.is_empty() {
            continue;
        }
        members.sort_by(|a, b| a.path.cmp(&b.path));
        let count = members.len();
        let times: Vec<SystemTime> = members.iter().filter_map(|c| c.last_touch).collect();
        let (newest, oldest) = (times.iter().max().copied(), times.iter().min().copied());
        let folders = members.iter().filter(|c| c.what == TEMP_FOLDER).count();
        let checkouts = members.iter().filter(|c| c.note.is_some()).count();
        let (path, what, cost, remove, said) = if count == 1 {
            let path = members[0].path.clone();
            let what = if folders == 1 { "Temp folder" } else { "Temp file" };
            let remove = format!("rm -rf {}", shell_path(&path, home));
            (path, what.to_string(), TEMP_COST_ONE, remove, members[0].note.clone())
        } else {
            // The names differ from the stem on. Random endings share nothing; a word that
            // only looks like one (`.tmpAbC123`) shares its start, which is kept.
            let endings: Vec<&[u8]> = members
                .iter()
                .map(|c| &c.path.file_name().map_or(&[][..], |n| n.as_bytes())[stem.len()..])
                .collect();
            let shared = (0..endings[0].len())
                .take_while(|&i| endings.iter().all(|e| e.get(i) == Some(&endings[0][i])))
                .count();
            let mut pattern = stem.clone();
            pattern.extend_from_slice(&endings[0][..shared]);
            pattern.push(b'*');
            let path = parent.join(std::ffi::OsStr::from_bytes(&pattern));
            let what = match folders {
                0 => format!("{count} temp files"),
                n if n == count => format!("{count} temp folders"),
                _ => format!("{count} temp files and folders"),
            };
            let dates = match (newest, oldest) {
                (Some(newest), Some(oldest)) => {
                    Some(format!("newest modified {}, oldest {}", ago(newest), ago(oldest)))
                }
                _ => None,
            };
            let held = match checkouts {
                0 => None,
                1 => Some("1 is a git checkout, which may hold work saved nowhere else".to_string()),
                n => Some(format!("{n} are git checkouts, which may hold work saved nowhere else")),
            };
            let said: Vec<String> = dates.into_iter().chain(held).collect();
            let said = (!said.is_empty()).then(|| said.join("; "));
            let remove = temp_group_remove(&parent, &stem, &endings[0][..shared], home);
            (path, what, TEMP_COST_MANY, remove, said)
        };
        // The warning is part of the note, so that it is shown wherever a note is.
        let note = match said {
            Some(said) => format!("{said}; {cost}"),
            None => cost.to_string(),
        };
        targets.push(Target {
            display_path: temp_display(&path, home, tmpdir),
            path,
            kind: Kind::Temp,
            what,
            cost: cost.to_string(),
            remove,
            safety: Safety::Review,
            bytes: sizes.iter().map(|s| s.bytes).sum(),
            freed_bytes: sizes.iter().map(|s| s.freed.min(s.bytes)).sum(),
            // A lower bound while any of them is unmeasured or measured in part.
            complete: sizes.len() == count && sizes.iter().all(|s| s.complete),
            // As old as the oldest measurement in it.
            measured_at: members.iter().filter_map(|c| c.measured_at).min(),
            age_days: age_days(newest),
            repo: None,
            branch: None,
            note: Some(note),
            deletable: false,
            saveable: false,
            entry_count: Some(count),
            newest_modified: newest.map(unix_secs),
            oldest_modified: oldest.map(unix_secs),
        });
    }
    targets
}

/// The command shown beside several temp entries listed under one name. It removes
/// exactly what the name stands for in `folder`: real files and folders (never a symlink)
/// named `stem`, then `shared` (what the endings listed have in common), then letters or
/// digits to make an ending of six or more. Of those it leaves any that is a git checkout
/// or holds anything modified in the last day: a folder's own date does not move when
/// files deeper inside it are written.
fn temp_group_remove(folder: &Path, stem: &[u8], shared: &[u8], home: &Path) -> String {
    // A basic regular expression, as `find -regex` reads one, matched against the path.
    let mut regex = String::from(".*/");
    for c in String::from_utf8_lossy(stem).chars() {
        if matches!(c, '.' | '[' | '\\' | '*' | '^' | '$') {
            regex.push('\\');
        }
        regex.push(c);
    }
    // Letters and digits: nothing in it to escape.
    regex.push_str(&String::from_utf8_lossy(shared));
    match 6usize.saturating_sub(shared.len()) {
        0 => regex.push_str("[A-Za-z0-9]*"),
        more => regex.push_str(&format!("[A-Za-z0-9]\\{{{more},\\}}")),
    }
    format!(
        "find {} -mindepth 1 -maxdepth 1 \\( -type d -o -type f \\) -regex {} ! -exec test -e {{}}/.git \\; ! -exec sh -c 'find \"$1\" -mmin -1440 | grep -q .' sh {{}} \\; -exec rm -rf {{}} +",
        shell_path(folder, home),
        shell_single_quoted(&regex)
    )
}

const TEMP_COST_ONE: &str =
    "something still running may be using it, so check first; Guardian deletes temp files only when you pick them";
const TEMP_COST_MANY: &str =
    "something still running may be using them, so check first; the command leaves git checkouts and any that hold something modified in the last day; Guardian deletes temp files only when you pick them";

// ---------------------------------------------------------------------------------------
// Swap, and what changed between two scans
// ---------------------------------------------------------------------------------------

/// Where macOS keeps its swap files: a volume of its own in the same container as the home
/// folder's, so what they take comes out of the same free space.
const SWAP_VOLUME: &str = "/System/Volumes/VM";

/// Disk space the swap files take from the home volume's free space. `None` where there
/// is no such volume, it cannot be read, or it is not on the disk `home` is on.
fn swap_disk_bytes(home: &Path) -> Option<u64> {
    use crate::sampler::disk::volume_bytes;
    let dir = Path::new(SWAP_VOLUME);
    // Volumes that share a container all report the container's size.
    if volume_bytes(dir)?.total != volume_bytes(home)?.total {
        return None;
    }
    swap_files_bytes(dir)
}

/// What the swap files in `dir` occupy. Counted file by file: asking the volume how much
/// of it is used gets the whole container's answer, and a sleep image kept beside them is
/// not swap and does not go away on a restart.
fn swap_files_bytes(dir: &Path) -> Option<u64> {
    let mut total = 0u64;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("swapfile") {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(entry.path()) {
            if meta.is_file() {
                total = total.saturating_add(meta.blocks().saturating_mul(512));
            }
        }
    }
    Some(total)
}

/// `now - before`, for sizes.
fn signed_change(now: u64, before: u64) -> i64 {
    if now >= before {
        i64::try_from(now - before).unwrap_or(i64::MAX)
    } else {
        -i64::try_from(before - now).unwrap_or(i64::MAX)
    }
}

/// What the scan before this one saved, to tell what has changed since.
struct Baseline {
    /// When it was saved, in seconds since 1970.
    at: u64,
    free: Option<u64>,
    swap: Option<u64>,
    /// Every size it had measured in full.
    sizes: HashMap<PathBuf, Size>,
}

impl Baseline {
    fn of(index: &Index, home: &Path) -> Self {
        Self {
            at: index.scanned_at,
            free: index.free_bytes,
            swap: index.swap_bytes,
            sizes: complete_sizes(&index.entries, home),
        }
    }
}

/// The entries that take their space from the volume `home` is on, which is the one free
/// space is read from. Everything under `home` is taken to, and every temp entry (they are
/// only listed from that volume); a folder found through `--root` is asked.
fn on_home_volume<'a>(entries: &'a [Candidate], home: &Path) -> impl Iterator<Item = &'a Candidate> {
    let device = |path: &Path| fs::metadata(path).map(|m| m.dev()).ok();
    let home_device = device(home);
    let home = home.to_path_buf();
    entries.iter().filter(move |c| {
        c.kind == Kind::Temp || c.path.starts_with(&home) || (home_device.is_some() && device(&c.path) == home_device)
    })
}

/// The sizes in `entries` that were measured in full, on the home folder's volume.
fn complete_sizes(entries: &[Candidate], home: &Path) -> HashMap<PathBuf, Size> {
    on_home_volume(entries, home)
        .filter_map(|c| Some((c.path.clone(), c.size.filter(|s| s.complete)?)))
        .collect()
}

/// What deleting everything measured in `entries` on the home folder's volume would free,
/// each folder counted once: a build folder inside a measured worktree is part of the
/// worktree's size.
fn listed_total(entries: &[Candidate], home: &Path) -> u64 {
    let sized: HashMap<&Path, Size> = on_home_volume(entries, home)
        .filter_map(|c| Some((c.path.as_path(), c.size?)))
        .collect();
    sized
        .iter()
        .filter(|(path, _)| !path.ancestors().skip(1).any(|a| sized.contains_key(a)))
        .fold(0u64, |sum, (_, size)| sum.saturating_add(size.freed.min(size.bytes)))
}

/// How much what deleting would free changed between two sets of sizes measured in full.
/// Counted: a place in both; a place only in `after` that `is_new` (made since `before`
/// was saved, not merely found or measured for the first time); a place only in `before`
/// that `is_gone` from the disk. A place inside another that is counted is part of it.
fn listed_change(
    before: &HashMap<PathBuf, Size>,
    after: &HashMap<PathBuf, Size>,
    is_new: &dyn Fn(&Path) -> bool,
    is_gone: &dyn Fn(&Path) -> bool,
) -> i64 {
    let freed = |size: &Size| size.freed.min(size.bytes);
    let mut changes: HashMap<&Path, i64> = HashMap::new();
    for (path, now) in after {
        match before.get(path) {
            Some(then) => {
                changes.insert(path, signed_change(freed(now), freed(then)));
            }
            None if is_new(path) => {
                changes.insert(path, signed_change(freed(now), 0));
            }
            None => {}
        }
    }
    for (path, then) in before {
        if !after.contains_key(path) && is_gone(path) {
            changes.insert(path, signed_change(0, freed(then)));
        }
    }
    changes
        .iter()
        .filter(|(path, _)| !path.ancestors().skip(1).any(|a| changes.contains_key(a)))
        .fold(0i64, |sum, (_, change)| sum.saturating_add(*change))
}

impl Growth {
    /// The change from a scan saved at `since` to one at `now`: free space and swap as
    /// `(then, now)`, and what [`listed_change`] found.
    fn between(since: u64, now: u64, free: (u64, u64), swap: (Option<u64>, Option<u64>), listed_change_bytes: i64) -> Self {
        let free_change_bytes = signed_change(free.1, free.0);
        let swap_change_bytes = match swap {
            (Some(then), Some(now)) => signed_change(now, then),
            _ => 0,
        };
        Self {
            since,
            seconds: now.saturating_sub(since),
            free_change_bytes,
            listed_change_bytes,
            swap_change_bytes,
            // Whatever of the change in use is in neither.
            unlisted_change_bytes: 0i64
                .saturating_sub(free_change_bytes)
                .saturating_sub(listed_change_bytes)
                .saturating_sub(swap_change_bytes),
        }
    }

    /// One line for the listing. `saved`: the listing is of a saved scan, so the change is
    /// between that scan and the one before it, not up to now.
    pub fn text(&self, saved: bool) -> String {
        const MB: u64 = 1024 * 1024;
        let moved = |bytes: i64| match bytes {
            b if b.unsigned_abs() < MB => "unchanged".to_string(),
            b if b > 0 => format!("up {}", human_size(b.unsigned_abs())),
            b => format!("down {}", human_size(b.unsigned_abs())),
        };
        let span = match ago_text(self.seconds) {
            ago if ago == "just now" => "moments".to_string(),
            ago => ago.trim_end_matches(" ago").to_string(),
        };
        let lead = if saved {
            format!("Between the last two saved scans ({span} apart)")
        } else {
            format!("Since the previous scan ({span} earlier)")
        };
        // Only new use is called out. A negative remainder is as often a folder measured
        // again after its saved size had gone stale as space that really came back.
        let rest = if self.unlisted_change_bytes >= 100 * MB as i64 {
            format!(
                ", and {} of new use is in neither",
                human_size(self.unlisted_change_bytes.unsigned_abs())
            )
        } else {
            String::new()
        };
        format!(
            "{lead}: free space {}; what Guardian measures {}, swap {}{rest}.",
            moved(self.free_change_bytes),
            moved(self.listed_change_bytes),
            moved(self.swap_change_bytes)
        )
    }
}

fn age_days(last_touch: Option<SystemTime>) -> Option<u64> {
    let elapsed = SystemTime::now().duration_since(last_touch?).unwrap_or_default();
    Some(elapsed.as_secs() / 86_400)
}

fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn unix_now() -> u64 {
    unix_secs(SystemTime::now())
}

/// A directory itself, not a symlink to one.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

// ---------------------------------------------------------------------------------------
// The index: what earlier scans found and measured
// ---------------------------------------------------------------------------------------

/// Raised when what an entry records changes, so that a scan saved by an older Guardian is
/// measured again rather than read with gaps. 2: worktrees record whether their unsaved
/// work can be committed and pushed. 3: a worktree holding another checkout in an ignored
/// folder is no longer recorded as deletable. Temp entries, free space, swap and growth
/// (0.14) did not raise it: an index without them is read as having none yet, and the next
/// scan adds them without measuring everything else again. That holds one way only. A
/// Guardian before 0.14 cannot read an index that holds temp entries: it takes it for no
/// index, as it does one of another version, and scans from nothing.
const INDEX_VERSION: u32 = 3;

/// While measuring, the index is written out this often, so a scan that is stopped part-way
/// keeps most of what it measured.
const SAVE_EVERY: Duration = Duration::from_secs(15);

/// Everything the last scan knew: each place it found, with its size if it has been
/// measured. Read only to save measuring again and to list without scanning; whether
/// something may be deleted is always decided afresh from the disk (`plan_delete`).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Index {
    version: u32,
    /// The home directory it describes; an index for another one is ignored.
    home: PathBuf,
    /// When it was written, in seconds since 1970.
    scanned_at: u64,
    discovery_complete: bool,
    repos_scanned: usize,
    entries: Vec<Candidate>,
    /// Free space on the home volume when it was written, in bytes. This and the fields
    /// below are missing from an index written before 0.14.
    #[serde(default)]
    free_bytes: Option<u64>,
    /// What the swap files took then.
    #[serde(default)]
    swap_bytes: Option<u64>,
    /// What had changed since the scan before it.
    #[serde(default)]
    growth: Option<Growth>,
}

/// Where the index is kept: `~/.guardian/disk_index.json`.
pub fn index_path() -> PathBuf {
    crate::config::guardian_dir().join("disk_index.json")
}

/// The index in `file`, if there is one this version wrote for `home`.
fn load_index(file: &Path, home: &Path) -> Option<Index> {
    let text = fs::read_to_string(file).ok()?;
    let index: Index = serde_json::from_str(&text).ok()?;
    (index.version == INDEX_VERSION && index.home == home).then_some(index)
}

/// Write the index whole or not at all: readers never see half a file.
fn save_index(file: &Path, index: &Index) -> std::io::Result<()> {
    let json = match serde_json::to_vec(index) {
        Ok(json) => json,
        Err(_) => {
            // JSON cannot hold a path that is not valid UTF-8. Leave such places out rather
            // than save nothing: they are found and measured again by each scan.
            let utf8 = |p: &Path| p.to_str().is_some();
            let mut plain = index.clone();
            plain
                .entries
                .retain(|c| utf8(&c.path) && c.repo.as_deref().map_or(true, utf8));
            serde_json::to_vec(&plain)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?
        }
    };
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    let result = fs::write(&tmp, json).and_then(|()| fs::rename(&tmp, file));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Held by the one scan allowed to write the index. Released when dropped, or when the
/// process ends however it ends.
struct IndexLock(fs::File);

impl IndexLock {
    /// `None` when another scan holds it, or the lock file cannot be made.
    fn try_take(index_file: &Path) -> Option<Self> {
        use std::os::fd::AsRawFd;
        if let Some(dir) = index_file.parent() {
            fs::create_dir_all(dir).ok()?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(index_file.with_extension("lock"))
            .ok()?;
        let taken = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        if !taken {
            return None;
        }
        // A scan stopped in the middle of saving leaves its half-written file behind. With
        // the lock held no scan is saving, so any such file is abandoned.
        if let (Some(dir), Some(name)) = (index_file.parent(), index_file.file_name().and_then(|n| n.to_str())) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let leftover = entry
                    .file_name()
                    .to_str()
                    .is_some_and(|f| f.starts_with(&format!("{name}.")) && f.ends_with(".tmp"));
                if leftover {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Some(Self(file))
    }
}

/// Find and measure targets under `home`. Read-only, and remembers nothing between calls.
pub fn survey_home(home: &Path, opts: &Options) -> Report {
    survey_with(home, opts, None, &mut |_| {}).0
}

/// Find targets under `home` and measure the ones `prior` has no current size for: those
/// never measured, changed since, measured only in part, or measured longer ago than
/// `opts.max_age`. Returns the report and the index to keep for next time; `save` is also
/// handed the index every so often while measuring.
fn survey_with(
    home: &Path,
    opts: &Options,
    prior: Option<Index>,
    save: &mut dyn FnMut(&Index),
) -> (Report, Index) {
    let started = Instant::now();
    let deadline = started + opts.budget;
    // Finding things may use at most a third of the budget; measuring gets the rest. If the
    // last search was cut short it gets two thirds: measuring is carried on by the next
    // scan, a search is not, so a search that never finishes never finds what is past it.
    let search_cut_short = prior.as_ref().is_some_and(|p| !p.discovery_complete);
    let discovery_deadline = started + if search_cut_short { opts.budget * 2 / 3 } else { opts.budget / 3 };

    let found = candidates(home, opts, discovery_deadline);
    let discovery_complete = found.complete;
    let mut repos_scanned = found.repos;
    let mut entries = found.candidates;
    let baseline = prior.as_ref().map(|prior| Baseline::of(prior, home));

    // What the scan before knew about each place, taken out as it is matched up.
    let mut earlier: HashMap<PathBuf, Candidate> = HashMap::new();
    if let Some(prior) = prior {
        earlier = prior
            .entries
            .into_iter()
            .map(|c| (c.path.clone(), c))
            .collect();
        for c in &mut entries {
            if let Some(before) = earlier.remove(&c.path) {
                c.size = before.size;
                c.measured_at = before.measured_at;
                if c.needs_check && before.kind != Kind::Worktree {
                    // Listed as something else last time (a temp entry, while the search
                    // had not reached its repository): git has said nothing yet, so ask.
                    c.measured_at = None;
                } else if c.needs_check {
                    // What git said last time stands until the worktree is measured again.
                    c.safety = before.safety;
                    c.deletable = before.deletable;
                    c.saveable = before.saveable;
                    if before.note.as_deref() == Some(LOCKED) {
                        // Locked then, not now: ask git this time.
                        c.measured_at = None;
                    } else {
                        c.note = before.note;
                    }
                }
            }
        }
        if !discovery_complete {
            // A search cut short says nothing about the places it did not reach: keep what
            // an earlier search found there, as long as it still exists.
            // A worktree only for as long as it has the `.git` file of one.
            // Temp folders are listed in full by every scan: an entry not found this time
            // is gone, or is covered by something else now.
            let still_there = |c: &Candidate| {
                c.kind != Kind::Temp
                    && !c.kind.is_unused()
                    && is_real_dir(&c.path)
                    && (c.kind != Kind::Worktree
                        || fs::symlink_metadata(c.path.join(".git")).is_ok_and(|m| m.is_file()))
            };
            let mut kept: Vec<Candidate> = earlier.values().filter(|c| still_there(c)).cloned().collect();
            for c in &mut kept {
                // Whether it is still locked cannot be told without listing it; a locked
                // one stays as it was noted.
                c.needs_check = c.kind == Kind::Worktree && c.note.as_deref() != Some(LOCKED);
            }
            kept.sort_by(|a, b| a.path.cmp(&b.path));
            entries.extend(kept);
            repos_scanned = repos_scanned.max(prior.repos_scanned);
        }
    }

    // Temp folders last, so that nothing found or kept above is listed a second time as a
    // temp entry. Reading the top level of a few folders is quick and, like listing
    // worktrees, is done even when the search ran out of time.
    let mut temp = temp_candidates(&opts.temp_roots, home, &entries);
    for c in &mut temp {
        if let Some(before) = earlier.remove(&c.path) {
            c.size = before.size;
            c.measured_at = before.measured_at;
        }
    }
    entries.extend(temp);

    // Like temp entries, listed in full by every scan.
    if opts.unused {
        let mut idle = unused::candidates(home, opts, &entries, earlier.values(), deadline);
        for c in &mut idle {
            if let Some(before) = earlier.remove(&c.path) {
                c.size = before.size;
                c.measured_at = before.measured_at;
            }
        }
        entries.extend(idle);
    }

    let due = plan_measuring(&mut entries, opts.max_age, unix_now());

    // No single folder may use more than this much of the budget; it then reports a lower
    // bound instead of starving everything after it.
    let per_target = (opts.budget / 8).max(Duration::from_secs(2));
    let index_of = |entries: &[Candidate]| {
        let scanned_at = unix_now();
        let free_bytes = crate::sampler::disk::volume_bytes(home).map(|v| v.available);
        let swap_bytes = swap_disk_bytes(home);
        // Against the scan this one started from, if that one recorded its free space.
        let growth = baseline.as_ref().and_then(|before| {
            // Made since then, as the file system dates it: not merely found or measured
            // for the first time. Where it keeps no such date, nothing counts as new.
            let is_new = |path: &Path| {
                fs::symlink_metadata(path)
                    .and_then(|m| m.created())
                    .is_ok_and(|born| unix_secs(born) >= before.at)
            };
            let is_gone = |path: &Path| {
                fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            };
            let listed = listed_change(&before.sizes, &complete_sizes(entries, home), &is_new, &is_gone);
            Some(Growth::between(
                before.at,
                scanned_at,
                (before.free?, free_bytes?),
                (before.swap, swap_bytes),
                listed,
            ))
        });
        Index {
            version: INDEX_VERSION,
            home: home.to_path_buf(),
            scanned_at,
            discovery_complete,
            repos_scanned,
            entries: entries.to_vec(),
            free_bytes,
            swap_bytes,
            growth,
        }
    };

    // Sizes that stand: a worktree being measured adds these in rather than walking them.
    let mut sizes: HashMap<PathBuf, Size> = entries
        .iter()
        .zip(&due)
        .filter(|(_, due)| !**due)
        .filter_map(|(c, _)| Some((c.path.clone(), c.size?)))
        .collect();
    let reused = sizes.len();
    let mut outdated = 0usize;
    let mut reached = vec![false; entries.len()];
    let mut last_save = Instant::now();
    for i in 0..entries.len() {
        if !due[i] {
            continue;
        }
        if Instant::now() >= deadline {
            // Not reached this time. An earlier size, if there is one, is still shown.
            outdated += usize::from(entries[i].size.is_some());
            continue;
        }
        if entries[i].needs_check {
            check_worktree(&mut entries[i], home);
        }
        let before = entries[i].size;
        // Something that ran out of time before is given all the time that is left.
        let limit = match before {
            Some(size) if !size.complete => deadline,
            _ => deadline.min(Instant::now() + per_target),
        };
        let mut size = dir_size(&entries[i].path, limit, &sizes);
        if let Some(old) = before {
            // Two lower bounds: the larger one says more.
            if !size.complete && !old.complete && old.bytes > size.bytes {
                size = old;
            }
        }
        sizes.insert(entries[i].path.clone(), size);
        entries[i].size = Some(size);
        entries[i].measured_at = Some(unix_now());
        reached[i] = true;
        if last_save.elapsed() >= SAVE_EVERY {
            save(&index_of(&entries));
            last_save = Instant::now();
        }
    }

    let index = index_of(&entries);
    let mut report = report_from(home, opts, &index, false);
    report.reused = reused;
    report.outdated = outdated;
    report.pending = (0..entries.len())
        .filter(|&i| (due[i] && !reached[i]) || entries[i].size.map_or(true, |s| !s.complete))
        .count();
    (report, index)
}

/// Put `entries` in the order they should be measured and say which of them need it: those
/// never measured, measured only in part, measured `max_age` or longer ago, or touched since
/// they were measured. `now` is in seconds since 1970.
fn plan_measuring(entries: &mut Vec<Candidate>, max_age: Duration, now: u64) -> Vec<bool> {
    let stale = |c: &Candidate| match (c.size, c.measured_at) {
        (Some(size), Some(at)) => {
            !size.complete
                || now.saturating_sub(at) >= max_age.as_secs()
                || c.last_touch.is_some_and(|t| unix_secs(t) > at)
        }
        _ => true,
    };

    let worktree_touch: HashMap<PathBuf, Option<SystemTime>> = entries
        .iter()
        .filter(|c| c.kind == Kind::Worktree)
        .map(|c| (c.path.clone(), c.last_touch))
        .collect();
    // The worktree a build folder is inside, or the entry's own path.
    let group_of = |c: &Candidate| match (&c.kind, &c.repo) {
        (Kind::Build, Some(repo)) if worktree_touch.contains_key(repo) => repo.clone(),
        _ => c.path.clone(),
    };
    // A worktree's size is built from the sizes of the build folders inside it, so it is
    // measured again whenever one of them is, and after them. Per worktree with such a
    // folder: the latest time any of those folders was measured (0 for never).
    let mut inner_due: HashMap<PathBuf, u64> = HashMap::new();
    for c in entries.iter() {
        if c.kind == Kind::Build && worktree_touch.contains_key(&group_of(c)) && stale(c) {
            let latest = inner_due.entry(group_of(c)).or_insert(0);
            *latest = (*latest).max(c.measured_at.unwrap_or(0));
        }
    }
    let inner = |c: &Candidate| match c.kind {
        Kind::Worktree => inner_due.get(&c.path).copied(),
        _ => None,
    };
    // A folder inside a worktree is not measured again just because the worktree is: its
    // saved size is added in.
    let due_of = |c: &Candidate| stale(c) || inner(c).is_some();

    // Measuring order, for when the budget runs out first. What has never been measured
    // comes first, then what was measured longest ago, so that successive scans work
    // through everything rather than repeating the same start. Within that: tool caches
    // (few and large), then unused apps and files (fewer still), then projects from the
    // longest untouched to the most recent, since stale ones are what will actually be deleted. A worktree comes after the build
    // folders inside it that are being measured. Temp entries come after all of those:
    // they are only listed, and there can be thousands of them.
    let unknown_touch = SystemTime::now();
    let order = |c: &Candidate| {
        let group = group_of(c);
        let touched = match worktree_touch.get(&group) {
            Some(worktree) => *worktree,
            None => c.last_touch,
        };
        (
            c.measured_at.unwrap_or(0).max(inner(c).unwrap_or(0)),
            match c.kind {
                Kind::Cache => 0u8,
                Kind::App | Kind::AppData | Kind::File => 1,
                Kind::Build | Kind::Worktree => 2,
                Kind::Temp => 3,
            },
            touched.unwrap_or(unknown_touch),
            group,
            c.kind == Kind::Worktree,
        )
    };
    // The sort borrows `entries` whole, so each entry's key is worked out first.
    let mut keyed: Vec<_> = std::mem::take(entries)
        .into_iter()
        .map(|c| (order(&c), due_of(&c), c))
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let due = keyed.iter().map(|(_, due, _)| *due).collect();
    *entries = keyed.into_iter().map(|(_, _, c)| c).collect();
    due
}

/// One measured place on its way into a report: the listing row, and what decides which
/// bundle it belongs to.
struct Row {
    target: Target,
    /// The main checkout it belongs to: a worktree's repository, a build folder's
    /// repository (its worktree's, when it is inside one). `None` for tool caches.
    project: Option<PathBuf>,
    /// The worktree a build folder is inside, if that worktree was measured too.
    inside: Option<PathBuf>,
    staleness: Staleness,
}

/// "3 worktrees, 4 build folders": what a bundle is made of.
fn contents_text(members: &[&Row]) -> String {
    let count = |kind: Kind| members.iter().filter(|m| m.target.kind == kind).count();
    let part = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    [
        part(count(Kind::Worktree), "worktree", "worktrees"),
        part(count(Kind::Build), "build folder", "build folders"),
        part(count(Kind::Cache), "cache", "caches"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// Group the rows that have gone untouched for a week or more into bundles, one per
/// project and age band, and return them with the rows left over. A bundle smaller than
/// the size floor is not made; its rows are handed back to be listed on their own.
fn bundle_stale(rows: Vec<Row>, home: &Path, min_bytes: u64) -> (Vec<Bundle>, Vec<Row>) {
    let mut groups: HashMap<(Staleness, Option<PathBuf>), Vec<Row>> = HashMap::new();
    let mut alone = Vec::new();
    for row in rows {
        if row.staleness == Staleness::InUse {
            alone.push(row);
        } else {
            groups
                .entry((row.staleness, row.project.clone()))
                .or_default()
                .push(row);
        }
    }

    let mut bundles = Vec::new();
    for ((staleness, project), mut rows) in groups {
        rows.sort_by(|a, b| {
            (b.target.freed_bytes, b.target.bytes, &a.target.path)
                .cmp(&(a.target.freed_bytes, a.target.bytes, &b.target.path))
        });
        let worktrees: HashSet<&PathBuf> = rows
            .iter()
            .filter(|r| r.target.kind == Kind::Worktree)
            .map(|r| &r.target.path)
            .collect();
        let goes_now = |r: &Row| r.target.deletable && r.target.safety == Safety::Regenerates;
        // Worktrees that would be deleted take the build folders inside them along.
        let going: HashSet<&PathBuf> = rows
            .iter()
            .filter(|r| r.target.kind == Kind::Worktree && goes_now(r))
            .map(|r| &r.target.path)
            .collect();
        // A build folder inside a worktree of this bundle is part of that worktree's size.
        let top_level: Vec<&Row> = rows
            .iter()
            .filter(|r| !r.inside.as_ref().is_some_and(|w| worktrees.contains(w)))
            .collect();
        let delete: Vec<&Row> = rows
            .iter()
            .filter(|r| goes_now(r) && !r.inside.as_ref().is_some_and(|w| going.contains(w)))
            .collect();
        let bytes: u64 = top_level.iter().map(|r| r.target.bytes).sum();
        if bytes < min_bytes {
            alone.extend(rows);
            continue;
        }
        // A folder inside a worktree is dated by the worktree, as it is banded by it.
        let ages: Vec<u64> = top_level.iter().filter_map(|r| r.target.age_days).collect();
        let delete_paths: Vec<PathBuf> = delete.iter().map(|r| r.target.path.clone()).collect();
        // Shown: everything counted, and anything inside a kept worktree that can still go.
        let members: Vec<Target> = rows
            .iter()
            .filter(|r| {
                !r.inside.as_ref().is_some_and(|w| worktrees.contains(w)) || delete_paths.contains(&r.target.path)
            })
            .map(|r| r.target.clone())
            .collect();
        let mut bundle = Bundle {
            name: match &project {
                Some(project) => display_path(project, home),
                None => "Tool caches".to_string(),
            },
            is_project: project.is_some(),
            staleness,
            heading: staleness.heading().to_string(),
            detail: String::new(),
            contents: contents_text(&top_level),
            bytes,
            freed_bytes: top_level.iter().map(|r| r.target.freed_bytes).sum(),
            regenerates_bytes: top_level
                .iter()
                .filter(|r| r.target.safety == Safety::Regenerates)
                .map(|r| r.target.bytes)
                .sum(),
            regenerates_freed_bytes: top_level
                .iter()
                .filter(|r| r.target.safety == Safety::Regenerates)
                .map(|r| r.target.freed_bytes)
                .sum(),
            oldest_days: ages.iter().copied().max().unwrap_or(0),
            newest_days: ages.iter().copied().min().unwrap_or(0),
            deletable_freed_bytes: delete.iter().map(|r| r.target.freed_bytes).sum(),
            held_back: top_level
                .iter()
                .filter(|r| !delete_paths.contains(&r.target.path))
                .count(),
            save_paths: top_level
                .iter()
                .filter(|r| r.target.saveable)
                .map(|r| r.target.path.clone())
                .collect(),
            delete_paths,
            members,
        };
        bundle.detail = bundle.detail_text();
        bundles.push(bundle);
    }
    // The longest untouched first; among those, what frees the most right now, then what
    // would free the most once its held-back folders have been looked at.
    bundles.sort_by(|a, b| {
        (a.staleness, b.deletable_freed_bytes, b.freed_bytes, b.bytes, &a.name).cmp(&(
            b.staleness,
            a.deletable_freed_bytes,
            a.freed_bytes,
            a.bytes,
            &b.name,
        ))
    });
    (bundles, alone)
}

/// The listing for what `index` holds: filtered, bundled, sorted and totalled as `opts` asks.
fn report_from(home: &Path, opts: &Options, index: &Index, from_cache: bool) -> Report {
    let worktrees: HashMap<&PathBuf, &Candidate> = index
        .entries
        .iter()
        .filter(|c| c.kind == Kind::Worktree)
        .map(|c| (&c.path, c))
        .collect();

    let mut rows = Vec::new();
    let mut temp: Vec<&Candidate> = Vec::new();
    let mut unmeasured = 0usize;
    for c in &index.entries {
        if c.kind == Kind::Temp {
            // Listed by name, not one by one, and never bundled: see `temp_targets`.
            unmeasured += usize::from(c.size.is_none());
            temp.push(c);
            continue;
        }
        let Some(size) = c.size else {
            unmeasured += 1;
            continue;
        };
        let saveable = c.saveable && !c.deletable;
        let remove = if saveable {
            // `git worktree remove` would refuse it; this saves its work first.
            format!("guardian disk save --delete {}", shell_path(&c.path, home))
        } else {
            c.remove
                .clone()
                .unwrap_or_else(|| format!("rm -rf {}", shell_path(&c.path, home)))
        };
        // The worktree a build folder is inside, if that worktree has been measured. By
        // path, not by repository: a folder in a submodule or a nested repository belongs
        // to that, but is on disk inside the worktree and counted in its size.
        let inside = match c.kind {
            // A worktree made inside another is on disk inside it too.
            Kind::Build | Kind::Worktree => worktrees
                .values()
                .filter(|w| w.size.is_some() && w.path != c.path && c.path.starts_with(&w.path))
                .map(|w| w.path.clone())
                .max_by_key(|w| w.as_os_str().len()),
            Kind::Cache | Kind::Temp | Kind::App | Kind::AppData | Kind::File => None,
        };
        let project = match c.kind {
            Kind::Cache | Kind::Temp | Kind::App | Kind::AppData | Kind::File => None,
            Kind::Worktree => c.repo.clone(),
            Kind::Build => match inside.as_ref().and_then(|w| worktrees.get(w)) {
                Some(worktree) => worktree.repo.clone(),
                None => c
                    .repo
                    .clone()
                    .or_else(|| c.path.parent().map(Path::to_path_buf)),
            },
        };
        let age = age_days(c.last_touch);
        let staleness = match inside.as_ref().and_then(|w| worktrees.get(w)) {
            // Only suggested, so never part of a bundle that can be deleted as one.
            _ if c.kind.is_unused() => Staleness::InUse,
            // A build folder is as stale as the worktree around it, so the two stay together.
            Some(worktree) => Staleness::of(age_days(worktree.last_touch)),
            None => Staleness::of(age),
        };
        rows.push(Row {
            target: Target {
                display_path: display_path(&c.path, home),
                kind: c.kind,
                what: c.what.clone(),
                cost: c.cost.clone(),
                remove,
                safety: c.safety,
                bytes: size.bytes,
                freed_bytes: size.freed.min(size.bytes),
                complete: size.complete,
                measured_at: c.measured_at,
                age_days: age,
                repo: c.repo.as_deref().map(|r| display_path(r, home)),
                branch: c.branch.clone(),
                note: c.note.clone(),
                deletable: c.deletable,
                saveable,
                path: c.path.clone(),
                entry_count: None,
                newest_modified: None,
                oldest_modified: None,
            },
            project,
            inside,
            staleness,
        });
    }

    if opts.older_than_days > 0 {
        rows.retain(|r| {
            r.target.kind == Kind::Cache
                || r.target.age_days.is_some_and(|d| d >= opts.older_than_days)
        });
    }

    let (mut bundles, alone) = bundle_stale(rows, home, opts.min_bytes);

    // Everything not bundled is listed on its own, by what deleting gives back; among
    // equals, by what is on disk.
    let worktree_paths: Vec<&PathBuf> = worktrees.keys().copied().collect();
    let by_size = |a: &Target, b: &Target| (b.freed_bytes, b.bytes, &a.path).cmp(&(a.freed_bytes, a.bytes, &b.path));
    let mut targets: Vec<Target> = alone.into_iter().map(|r| r.target).collect();
    targets.retain(|t| t.bytes >= opts.min_bytes);
    targets.sort_by(by_size);
    // Apart from the rest for the same reasons as temp folders, below.
    let (mut unused_listed, mut targets): (Vec<Target>, Vec<Target>) =
        targets.into_iter().partition(|t| t.kind.is_unused());
    let unused_bytes: u64 = unused_listed.iter().map(|t| t.bytes).sum();
    let unused_freed_bytes: u64 = unused_listed.iter().map(|t| t.freed_bytes).sum();
    unused_listed.truncate(opts.top.max(1));

    // Temp folders are listed and totalled apart from what can be deleted: they neither
    // take a place in the list from something that can go, nor count as space to free.
    let tmpdir = std::env::var_os("TMPDIR").and_then(|dir| fs::canonicalize(dir).ok());
    let mut temp_listed: Vec<Target> = temp_targets(&temp, home, tmpdir.as_deref())
        .into_iter()
        .filter(|t| opts.older_than_days == 0 || t.age_days.is_some_and(|d| d >= opts.older_than_days))
        .filter(|t| t.bytes >= opts.min_bytes)
        .collect();
    temp_listed.sort_by(by_size);
    let temp_bytes: u64 = temp_listed.iter().map(|t| t.bytes).sum();
    let temp_freed_bytes: u64 = temp_listed.iter().map(|t| t.freed_bytes).sum();
    temp_listed.truncate(opts.top.max(1));

    // A build folder inside a listed worktree is already part of that worktree's size.
    let listed_worktrees: HashSet<&PathBuf> = targets
        .iter()
        .filter(|t| t.kind == Kind::Worktree)
        .map(|t| &t.path)
        .collect();
    let counted_once = |t: &&Target| {
        !worktree_paths
            .iter()
            .any(|w| listed_worktrees.contains(w) && t.path != **w && t.path.starts_with(w))
    };
    let sum = |s: Safety, of: fn(&Target) -> u64| -> u64 {
        targets
            .iter()
            .filter(counted_once)
            .filter(|t| t.safety == s)
            .map(of)
            .sum()
    };
    let on_disk: fn(&Target) -> u64 = |t| t.bytes;
    let freed: fn(&Target) -> u64 = |t| t.freed_bytes;
    let bundled = |of: fn(&Bundle) -> u64| -> u64 { bundles.iter().map(of).sum() };
    let regenerates_bytes = sum(Safety::Regenerates, on_disk) + bundled(|b| b.regenerates_bytes);
    let review_bytes = sum(Safety::Review, on_disk) + bundled(|b| b.bytes - b.regenerates_bytes);
    let regenerates_freed_bytes =
        sum(Safety::Regenerates, freed) + bundled(|b| b.regenerates_freed_bytes);
    let review_freed_bytes =
        sum(Safety::Review, freed) + bundled(|b| b.freed_bytes - b.regenerates_freed_bytes);
    targets.truncate(opts.top.max(1));
    bundles.truncate(opts.top.max(1));
    targets.extend(temp_listed);
    targets.extend(unused_listed);
    targets.sort_by(by_size);

    let (volume, used_percent, available_gb) =
        crate::sampler::disk::sample_volume_containing(home)
            .map(|(v, _total, avail, used)| (v, used, avail))
            .unwrap_or_else(|| (home.to_string_lossy().to_string(), 0.0, 0.0));

    Report {
        volume,
        used_percent,
        available_gb,
        bundles,
        targets,
        unmeasured,
        repos_scanned: index.repos_scanned,
        regenerates_bytes,
        review_bytes,
        regenerates_freed_bytes,
        review_freed_bytes,
        discovery_complete: index.discovery_complete,
        scanned_at: index.scanned_at,
        from_cache,
        reused: 0,
        outdated: 0,
        pending: index
            .entries
            .iter()
            .filter(|c| c.size.map_or(true, |s| !s.complete))
            .count(),
        swap_bytes: swap_disk_bytes(home),
        listed_bytes: listed_total(&index.entries, home),
        temp_bytes,
        temp_freed_bytes,
        unused_bytes,
        unused_freed_bytes,
        growth: index.growth,
    }
}

/// Survey `home`, starting from the index in `index_file` and writing it back. Two scans
/// never write at once: one that finds another already writing still scans, unless
/// `only_as_writer`, when it returns `None` and leaves the other to it.
fn survey_saved(home: &Path, opts: &Options, index_file: &Path, only_as_writer: bool) -> Option<Report> {
    let lock = IndexLock::try_take(index_file);
    if lock.is_none() && only_as_writer {
        return None;
    }
    let prior = load_index(index_file, home);
    let mut save = |index: &Index| {
        if lock.is_some() {
            // Best effort: a scan that cannot save is still a scan.
            let _ = save_index(index_file, index);
        }
    };
    let (report, index) = survey_with(home, opts, prior, &mut save);
    save(&index);
    Some(report)
}

/// The last saved scan of `home`, without looking at the disk beyond checking that each
/// place still exists. `None` when there is no saved scan.
fn cached_at(home: &Path, opts: &Options, index_file: &Path) -> Option<Report> {
    let mut index = load_index(index_file, home)?;
    index.entries.retain(|c| match c.kind {
        // A temp entry may be a file. Never a symlink: one put where an entry was is not it.
        Kind::Temp | Kind::File => fs::symlink_metadata(&c.path).is_ok_and(|m| m.is_dir() || m.is_file()),
        _ => is_real_dir(&c.path),
    });
    Some(report_from(home, opts, &index, true))
}

/// `(used percent, GB available)` on the volume holding `home`.
pub fn volume_usage(home: &Path) -> Option<(f64, f64)> {
    crate::sampler::disk::sample_volume_containing(home).map(|(_, _, avail, used)| (used, avail))
}

/// Survey the current user's home directory at throttled I/O priority, measuring only what
/// the saved index has no current size for, and save what was learned.
pub fn survey(opts: &Options) -> Option<Report> {
    let home = dirs::home_dir()?;
    throttle_io();
    survey_saved(&home, opts, &index_path(), false)
}

/// What a background refresh did.
pub enum Refresh {
    Done(Report),
    /// Another scan was already running; nothing was done.
    Busy,
}

/// Bring the saved index up to date. For running unattended: gives way to a scan that is
/// already under way.
pub fn refresh(opts: &Options) -> Option<Refresh> {
    let home = dirs::home_dir()?;
    throttle_io();
    Some(match survey_saved(&home, opts, &index_path(), true) {
        Some(report) => Refresh::Done(report),
        None => Refresh::Busy,
    })
}

/// The last saved scan, at once and without scanning. `None` when nothing has been saved.
pub fn cached(opts: &Options) -> Option<Report> {
    cached_at(&dirs::home_dir()?, opts, &index_path())
}

impl Target {
    /// What deleting it would free, as text; `+` marks a lower bound.
    pub fn size_text(&self) -> String {
        if self.complete {
            human_size(self.freed_bytes)
        } else {
            format!("{}+", human_size(self.freed_bytes))
        }
    }

    /// Said when a good part of what it occupies would not come back: its files are clones
    /// of files elsewhere (a bun or pnpm install and the cache it came from), are held by a
    /// snapshot, or have other names outside it.
    pub fn shared_text(&self) -> Option<String> {
        let shared = self.bytes.saturating_sub(self.freed_bytes);
        if shared < (self.bytes / 10).max(10 * 1024 * 1024) {
            return None;
        }
        Some(format!(
            "{} in size, of which {} is shared with other copies and freed only when they go too",
            human_size(self.bytes),
            human_size(shared)
        ))
    }

    /// "untouched 34 days", or nothing for tool caches.
    pub fn age_text(&self) -> Option<String> {
        let days = self.age_days?;
        // A cache's date is when its top level last changed, which is not when it was
        // last read.
        Some(match (self.kind, days) {
            (Kind::Cache, 0) => "added to today".to_string(),
            (Kind::Cache, 1) => "nothing new for 1 day".to_string(),
            (Kind::Cache, n) => format!("nothing new for {n} days"),
            // A temp entry's date is its own modification time (for several, the newest
            // of them): for a folder, when something directly in it was last added or
            // removed, not when a file deeper inside was last written.
            (Kind::Temp, 0) => "modified today".to_string(),
            (Kind::Temp, 1) => "last modified 1 day ago".to_string(),
            (Kind::Temp, n) => format!("last modified {n} days ago"),
            (Kind::App | Kind::AppData | Kind::File, 1) => "no sign of use for 1 day".to_string(),
            (Kind::App | Kind::AppData | Kind::File, n) => format!("no sign of use for {n} days"),
            (_, 0) => "used today".to_string(),
            (_, 1) => "untouched 1 day".to_string(),
            (_, n) => format!("untouched {n} days"),
        })
    }

    /// Something that comes back on its own and has not been touched for [`OLD_DAYS`].
    pub fn is_old_and_safe(&self) -> bool {
        self.deletable
            && self.safety == Safety::Regenerates
            && self.kind != Kind::Cache
            && self.age_days.is_some_and(|d| d >= OLD_DAYS)
    }

    /// One listing entry: what it is, where, how stale, what was found.
    fn describe(&self) -> String {
        let mut line = format!("{} ({})", self.what, self.display_path);
        let mut details: Vec<String> = Vec::new();
        // Several temp entries say when the newest and the oldest changed instead.
        let dated_by_note = self.kind == Kind::Temp && self.entry_count.is_some_and(|n| n > 1);
        if let Some(age) = self.age_text().filter(|_| !dated_by_note) {
            details.push(age);
        }
        if let Some(note) = &self.note {
            details.push(note.clone());
        }
        if self.note.is_none() && (details.is_empty() || self.kind == Kind::Cache) {
            details.push(self.cost.clone());
        }
        line.push_str(&format!("\n             {}", details.join("; ")));
        if let Some(shared) = self.shared_text() {
            line.push_str(&format!("\n             {shared}"));
        }
        line
    }
}

impl Bundle {
    /// "untouched 35 to 56 days"; for tool caches, "nothing new for 35 to 56 days".
    pub fn ages_text(&self) -> String {
        let lead = if self.is_project { "untouched" } else { "nothing new for" };
        if self.oldest_days == self.newest_days {
            format!("{lead} {} days", self.oldest_days)
        } else {
            format!("{lead} {} to {} days", self.newest_days, self.oldest_days)
        }
    }

    /// How stale it is, how much of it can go without a look, and what is held back.
    pub fn detail_text(&self) -> String {
        let held_freed = human_size(self.freed_bytes.saturating_sub(self.deletable_freed_bytes));
        let now = match self.delete_paths.len() {
            0 => "nothing in it can be deleted without a look".to_string(),
            1 => "1 folder can be deleted now".to_string(),
            n => format!("{n} folders can be deleted now"),
        };
        let held = match self.held_back {
            0 => String::new(),
            1 => format!("; 1 more ({held_freed}) needs a look or its own command"),
            n => format!("; {n} more ({held_freed}) need a look or their own command"),
        };
        let saveable = match self.save_paths.len() {
            0 => String::new(),
            1 => "; 1 of those holds unsaved work that can be committed and pushed first".to_string(),
            n => format!("; {n} of those hold unsaved work that can be committed and pushed first"),
        };
        format!("{}; {now}{held}{saveable}", self.ages_text())
    }
}

impl Report {
    /// True when another scan would find or measure more: places are pending, or the
    /// search for repositories was cut short.
    pub fn work_left(&self) -> bool {
        self.pending > 0 || !self.discovery_complete
    }

    pub fn render(&self) -> String {
        let mut out = format!(
            "Disk: {:.1}% used, {:.1} GB free on {}\nScanned {} git repositor{} and the usual tool caches.\n\n",
            self.used_percent,
            self.available_gb,
            self.volume,
            self.repos_scanned,
            if self.repos_scanned == 1 { "y" } else { "ies" }
        );
        // Under the two lines above, before the blank line that ends them.
        let mut also = String::new();
        if let Some(swap) = self.swap_bytes.filter(|b| *b >= 100 * 1024 * 1024) {
            also.push_str(&format!(
                "Swap takes {} of this disk. No deletion returns it; a restart does.\n",
                human_size(swap)
            ));
        }
        // Under a saved scan the change is not up to now: it is said with the scan.
        if let Some(growth) = self.growth.filter(|_| !self.from_cache) {
            also.push_str(&format!("{}\n", growth.text(false)));
        }
        out.insert_str(out.len() - 1, &also);
        if self.from_cache {
            out.push_str(&format!(
                "From the scan saved {}; `guardian disk` without --cached brings it up to date.\n",
                ago_text(unix_now().saturating_sub(self.scanned_at))
            ));
            if let Some(growth) = &self.growth {
                out.push_str(&format!("{}\n", growth.text(true)));
            }
            out.push('\n');
        }
        if self.targets.is_empty() && self.bundles.is_empty() {
            out.push_str("Nothing large enough to list was found.\n");
        } else {
            out.push_str("Stale things first, bundled by project; then the rest, largest first. Sizes are what deleting would free; a bundle's is what can be deleted now. This listing deletes nothing; `guardian disk clean` offers to.\n\n");
        }
        let mut heading = None;
        for b in &self.bundles {
            if heading != Some(b.staleness) {
                if heading.is_some() {
                    out.push('\n');
                }
                out.push_str(&format!("{}\n", b.staleness.heading()));
                heading = Some(b.staleness);
            }
            out.push_str(&format!(
                "  {:>9}  {}: {}\n             {}\n",
                human_size(b.deletable_freed_bytes),
                b.name,
                b.contents,
                b.detail_text()
            ));
            for m in b.members.iter().take(3) {
                out.push_str(&format!(
                    "             {:>9}  {} ({})\n",
                    m.size_text(),
                    m.what,
                    m.display_path
                ));
            }
            if b.members.len() > 3 {
                out.push_str(&format!("                        and {} more\n", b.members.len() - 3));
            }
            if !b.delete_paths.is_empty() {
                out.push_str("             $ guardian disk clean    (offers this bundle as one choice)\n");
            }
        }
        if heading.is_some() {
            out.push('\n');
        }
        for (label, safety) in [
            ("Comes back on its own", Some(Safety::Regenerates)),
            ("Look before deleting", Some(Safety::Review)),
            ("Not used lately (your call: Guardian never deletes these)", None),
        ] {
            let group: Vec<&Target> = self
                .targets
                .iter()
                .filter(|t| if t.kind.is_unused() { safety.is_none() } else { safety == Some(t.safety) })
                .collect();
            if group.is_empty() {
                continue;
            }
            out.push_str(&format!("{label}\n"));
            for t in group {
                out.push_str(&format!(
                    "  {:>9}  {}\n             $ {}\n",
                    t.size_text(),
                    t.describe(),
                    t.remove
                ));
            }
            out.push('\n');
        }
        if self.regenerates_bytes + self.review_bytes > 0 {
            out.push_str(&format!(
                "Found: {} that comes back on its own, {} to look at first.\n",
                human_size(self.regenerates_freed_bytes),
                human_size(self.review_freed_bytes)
            ));
        }
        if self.temp_bytes > 0 {
            out.push_str(&format!(
                "Temp folders: {} more, which Guardian deletes only when you pick them.\n",
                human_size(self.temp_freed_bytes)
            ));
        }
        if self.unused_bytes > 0 {
            out.push_str(&format!(
                "Not used lately: {} more in apps, their data and large files. What goes to the Trash takes space until you empty it.\n",
                human_size(self.unused_freed_bytes)
            ));
        }
        let shared = (self.regenerates_bytes + self.review_bytes)
            .saturating_sub(self.regenerates_freed_bytes + self.review_freed_bytes);
        if shared >= 100 * 1024 * 1024 {
            out.push_str(&format!(
                "Folder sizes add up to {} more than that: those files are shared between copies (cloned dependency folders and the cache they came from) and are freed only when every copy is deleted.\n",
                human_size(shared)
            ));
        }
        let listed = self.targets.iter().chain(self.bundles.iter().flat_map(|b| &b.members));
        if listed.into_iter().any(|t| !t.complete) {
            out.push_str("Sizes ending in + ran out of time and are lower bounds.\n");
        }
        if self.unmeasured > 0 {
            out.push_str(&format!(
                "{} more recently used places were not measured in time (oldest are measured first); run it again to carry on from here, or give it longer with --seconds 120.\n",
                self.unmeasured
            ));
        }
        if self.outdated > 0 {
            out.push_str(&format!(
                "{} sizes are from an earlier scan and were not measured again in time; run it again to carry on.\n",
                self.outdated
            ));
        }
        if !self.discovery_complete {
            out.push_str("The search for repositories ran out of time, so there may be more to find; give it longer with --seconds 120.\n");
        }
        out
    }
}

// ---------------------------------------------------------------------------------------
// Deleting
// ---------------------------------------------------------------------------------------

/// How a target would be removed, decided afresh from what is on disk right now.
#[derive(Debug)]
enum Plan {
    /// Delete the directory at this path (the checked path with symlinks resolved).
    Directory { real: PathBuf },
    /// `git worktree remove` (never `--force`), run in the main checkout.
    Worktree { main: PathBuf },
}

#[derive(Clone, Debug, Serialize)]
pub struct Deleted {
    pub path: PathBuf,
    pub freed_bytes: u64,
}

/// Refuse anything that is not a real directory at least two levels below `home`.
fn guard_path(path: &Path, home: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("not an absolute path".to_string());
    }
    let meta = fs::symlink_metadata(path).map_err(|_| "it no longer exists".to_string())?;
    if !meta.file_type().is_dir() {
        return Err("it is not a directory (symlinks are never deleted through)".to_string());
    }
    let real = fs::canonicalize(path).map_err(|e| e.to_string())?;
    let real_home = fs::canonicalize(home).map_err(|e| e.to_string())?;
    let below = real
        .strip_prefix(&real_home)
        .map_err(|_| "it is outside your home directory".to_string())?;
    if below.components().count() < 2 {
        return Err("it is too close to the top of your home directory".to_string());
    }
    Ok(real)
}

/// Decide whether `path` may be deleted, re-checking everything; nothing is trusted from an
/// earlier scan.
fn plan_delete(path: &Path, home: &Path) -> Result<Plan, String> {
    let real = guard_path(path, home)?;

    // A linked worktree: `.git` is a file.
    if fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_file()) {
        let common = git(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .ok_or("git could not identify the repository this worktree belongs to")?;
        let main = Path::new(common.trim())
            .parent()
            .ok_or("git reported no main checkout")?
            .to_path_buf();
        let wanted = fs::canonicalize(path).map_err(|e| e.to_string())?;
        let linked = linked_worktrees(&main)
            .into_iter()
            .find(|w| fs::canonicalize(&w.path).is_ok_and(|p| p == wanted))
            .ok_or("git does not list it as a linked worktree (a submodule is not deleted)")?;
        let state = worktree_state(&linked);
        if !state.deletable {
            return Err(state.note);
        }
        return Ok(Plan::Worktree { main });
    }

    // A known tool cache that is removed by plain deletion.
    let is_plain_cache = KNOWN.iter().any(|(rel, _, _, remove, safety)| {
        remove.is_empty() && *safety == Safety::Regenerates && home.join(rel) == path
    });
    if is_plain_cache {
        return Ok(Plan::Directory { real });
    }

    // A folder with a repository of its own is a checkout, whatever it is called.
    if fs::symlink_metadata(path.join(".git")).is_ok() {
        return Err("it is a git checkout of its own".to_string());
    }

    // Build output or dependencies inside a project.
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Err("not a path Guardian recognizes".to_string());
    };
    let Some((_, _, safety)) = classify_project_dir(parent, name) else {
        return Err("it is not a build folder, dependency folder, worktree or cache Guardian knows".to_string());
    };
    // A dependency cloned for editing is a checkout of its own, with work in it. A folder
    // that needs a look (a virtual environment) is searched well down; one that comes back
    // on its own, at its top levels, where such a clone sits (`node_modules/pkg`).
    let found = if safety == Safety::Review {
        nested_checkout(path, 6, true)
    } else {
        nested_checkout(path, 2, false)
    };
    match found {
        Nested::None => {}
        Nested::Checkout(inner) if inner == path => {}
        Nested::Checkout(inner) => {
            return Err(format!(
                "{} inside it is a git checkout of its own",
                inner.strip_prefix(path).unwrap_or(&inner).display()
            ))
        }
        Nested::TooLarge => return Err("it is too large to check for git checkouts inside it".to_string()),
    }
    // Never delete anything git tracks: that is source, whatever the folder is called.
    // Whether the folder is in a checkout is read from disk, not asked of git: a git that
    // is missing or refuses to run must stop the delete, not pass for "not a repository".
    let in_checkout = parent
        .ancestors()
        .any(|dir| fs::symlink_metadata(dir.join(".git")).is_ok());
    if in_checkout || git(parent, &["rev-parse", "--is-inside-work-tree"]).is_some() {
        let tracked = git(parent, &["ls-files", "--", name])
            .ok_or("git could not say whether it holds tracked files")?;
        if !tracked.trim().is_empty() {
            return Err("git tracks files inside it".to_string());
        }
    }
    Ok(Plan::Directory { real })
}

/// Why `path` cannot be deleted by Guardian, or `None` if it can.
pub fn why_not_deletable(path: &Path, home: &Path) -> Option<String> {
    plan_delete(path, home).err()
}

/// Delete one target after re-checking it. Returns the space it occupied.
pub fn delete_target(path: &Path, home: &Path) -> Result<Deleted, String> {
    // Refuse early, before spending time measuring something that will not be deleted.
    plan_delete(path, home)?;
    // What the delete will give back, not what the folder occupies: clones of files kept
    // elsewhere free nothing.
    let freed_bytes = dir_size(path, Instant::now() + Duration::from_secs(20), &HashMap::new()).freed;
    // Measuring can take a while, so the checks are run again and the delete follows at once.
    match plan_delete(path, home)? {
        Plan::Directory { real } => fs::remove_dir_all(real).map_err(|e| e.to_string())?,
        Plan::Worktree { main } => {
            let output = git_command(&main)
                .args(["-c", "status.showUntrackedFiles=normal", "worktree", "remove"])
                .arg(path)
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                let why = String::from_utf8_lossy(&output.stderr);
                return Err(why.split_whitespace().collect::<Vec<_>>().join(" "));
            }
        }
    }
    Ok(Deleted {
        path: path.to_path_buf(),
        freed_bytes,
    })
}

/// Parse an answer to "delete which?" about a numbered list of `count` choices: numbers
/// (`1 3 5`, `2,4`, `1-3`), or `old` for the choices at the indices in `old`.
/// `Ok(None)` means nothing was chosen.
pub fn parse_selection(input: &str, count: usize, old: &[usize]) -> Result<Option<Vec<usize>>, String> {
    let input = input.trim().to_lowercase();
    if input.is_empty() || input == "n" || input == "no" || input == "q" {
        return Ok(None);
    }
    if input == "old" {
        return Ok((!old.is_empty()).then(|| old.to_vec()));
    }
    let mut picked = Vec::new();
    for part in input.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()) {
        let (from, to) = match part.split_once('-') {
            Some((a, b)) => (a, b),
            None => (part, part),
        };
        let parse = |s: &str| {
            s.parse::<usize>()
                .ok()
                .filter(|n| (1..=count).contains(n))
                .ok_or_else(|| format!("`{part}` is not a number from 1 to {count}"))
        };
        let (from, to) = (parse(from)?, parse(to)?);
        if from > to {
            return Err(format!("`{part}` runs backwards"));
        }
        picked.extend((from..=to).map(|n| n - 1));
    }
    picked.sort_unstable();
    picked.dedup();
    Ok((!picked.is_empty()).then_some(picked))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system temp dir standing in for a home directory,
    /// removed on drop. Nothing outside it is touched.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            // The code under test runs git as the process finds it. Without this it would
            // read the developer's own git configuration (global ignores, signing, URL
            // rewrites, hooks) and the tests would pass or fail by what is in it.
            static NO_HOST_GIT_CONFIG: std::sync::Once = std::sync::Once::new();
            NO_HOST_GIT_CONFIG.call_once(|| {
                std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
                std::env::set_var("GIT_CONFIG_SYSTEM", "/dev/null");
            });
            let dir = std::env::temp_dir().join(format!("guardian-disk-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            // Temp dirs are reached through a symlink on macOS; the code compares real paths.
            Self(fs::canonicalize(&dir).unwrap())
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }

        fn file(&self, rel: &str, bytes: usize) {
            let path = self.path(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![b'x'; bytes]).unwrap();
        }

        /// Run git inside `rel`, isolated from the user's own git configuration.
        fn git(&self, rel: &str, args: &[&str]) {
            let dir = self.path(rel);
            fs::create_dir_all(&dir).unwrap();
            let output = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .expect("git is required for these tests");
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        /// Make `rel` look last changed `days` ago: the folder and what is directly in it.
        fn age(&self, rel: &str, days: u64) {
            let when = SystemTime::now() - Duration::from_secs(days * 86_400 + 3_600);
            let dir = self.path(rel);
            let set = |path: &Path| {
                if fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink()) {
                    fs::File::open(path).unwrap().set_modified(when).unwrap();
                }
            };
            if dir.is_dir() {
                for entry in fs::read_dir(&dir).unwrap().flatten() {
                    set(&entry.path());
                }
            }
            set(&dir);
        }

        /// Make the checkout at `rel` look last worked in `days` ago. `git_dir` is its git
        /// directory, relative to the scratch home: `<rel>/.git`, or for a linked worktree
        /// `<main>/.git/worktrees/<name>`.
        fn age_checkout(&self, rel: &str, git_dir: &str, days: u64) {
            self.age(&format!("{git_dir}/logs"), days);
            self.age(git_dir, days);
            self.age(rel, days);
        }

        /// A repository at `rel` with one commit, pushed to a bare repository beside it that
        /// stands in for its remote (`origin`). Its identity, signing and hooks are set in
        /// the repository itself, so saving there does not depend on this machine's git
        /// configuration, and nothing ever leaves the scratch folder.
        fn repo_with_remote(&self, rel: &str) -> PathBuf {
            self.repo(rel);
            let remote = format!("{rel}-remote.git");
            self.git(&remote, &["init", "-q", "--bare"]);
            let no_hooks = self.path(".no-hooks");
            for (key, value) in [
                ("user.name", "t"),
                ("user.email", "t@example.invalid"),
                ("commit.gpgsign", "false"),
                ("core.hooksPath", no_hooks.to_str().unwrap()),
            ] {
                self.git(rel, &["config", key, value]);
            }
            let remote = self.path(&remote);
            self.git(rel, &["remote", "add", "origin", remote.to_str().unwrap()]);
            self.git(rel, &["push", "-q", "-u", "origin", "main"]);
            remote
        }

        /// What `rev` names in the repository or worktree at `dir`; empty if nothing.
        fn rev(&self, dir: &Path, rev: &str) -> String {
            let output = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["rev-parse", "-q", "--verify", rev])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }

        /// A repository at `rel` with one commit.
        fn repo(&self, rel: &str) {
            self.git(rel, &["init", "-q"]);
            self.file(&format!("{rel}/README.md"), 10);
            self.git(rel, &["add", "README.md"]);
            self.git(rel, &["commit", "-q", "-m", "first"]);
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    fn none() -> HashMap<PathBuf, Size> {
        HashMap::new()
    }

    fn small_floor() -> Options {
        Options {
            min_bytes: 1,
            top: 50,
            ..Options::default()
        }
    }

    fn find<'a>(report: &'a Report, display: &str) -> &'a Target {
        report
            .targets
            .iter()
            .find(|t| t.display_path == display)
            .unwrap_or_else(|| panic!("{display} not in {:?}", report.targets.iter().map(|t| &t.display_path).collect::<Vec<_>>()))
    }

    // --- measuring ---

    #[test]
    fn measures_a_tree() {
        let s = Scratch::new("size");
        s.file("a/one.bin", 200_000);
        s.file("a/b/two.bin", 300_000);
        let Size { bytes, freed, complete } = settled(&s.0, |size| size.freed == size.bytes);
        assert!(complete);
        assert_eq!(freed, bytes, "nothing here is shared");
        assert!((500_000..2_000_000).contains(&bytes), "{bytes}");
    }

    #[test]
    fn missing_path_is_zero() {
        assert_eq!(
            dir_size(Path::new("/nonexistent/guardian/xyz"), far(), &none()),
            Size { bytes: 0, freed: 0, complete: true }
        );
    }

    #[test]
    fn symlinks_are_not_followed_when_measuring() {
        let s = Scratch::new("symlink");
        s.file("big/data.bin", 1_000_000);
        s.file("small/note.txt", 10);
        std::os::unix::fs::symlink(s.path("big"), s.path("small/link")).unwrap();
        let bytes = dir_size(&s.path("small"), far(), &none()).bytes;
        assert!(bytes < 500_000, "{bytes}");
    }

    #[test]
    fn already_measured_folders_are_reused_not_walked() {
        let s = Scratch::new("reuse");
        s.file("wt/src/a.rs", 1_000);
        s.file("wt/node_modules/dep/x.js", 500_000);
        let mut known = none();
        known.insert(s.path("wt/node_modules"), Size { bytes: 7_000_000, freed: 3_000_000, complete: false });
        let Size { bytes, freed, complete } = dir_size(&s.path("wt"), far(), &known);
        assert!((7_000_000..7_200_000).contains(&bytes), "{bytes}");
        assert!((3_000_000..3_200_000).contains(&freed), "{freed}");
        assert!(!complete, "an incomplete inner size makes the outer one a lower bound");
    }

    // --- finding ---

    #[test]
    fn finds_build_folders_in_repos_anywhere_under_home() {
        let s = Scratch::new("projects");
        s.repo("github/org/app");
        s.file("github/org/app/Cargo.toml", 10);
        s.file("github/org/app/target/debug/app", 300_000);
        s.repo("work/web");
        s.file("work/web/package.json", 10);
        s.file("work/web/node_modules/dep/index.js", 200_000);
        // Nested node_modules belongs to the outer one, not a second target.
        s.file("work/web/node_modules/dep/node_modules/inner/i.js", 50_000);
        // A directory merely called target, with no Cargo project around it, is left alone.
        s.file("github/notes/target/plan.md", 400_000);
        // Folders macOS guards, and app data, are not walked.
        s.file("Documents/proj/node_modules/x.js", 900_000);
        s.file("Library/thing/node_modules/x.js", 900_000);

        let report = survey_home(&s.0, &small_floor());
        let paths: Vec<&str> = report.targets.iter().map(|t| t.display_path.as_str()).collect();
        assert_eq!(paths, vec!["~/github/org/app/target", "~/work/web/node_modules"]);
        assert_eq!(report.repos_scanned, 2);

        let target = find(&report, "~/github/org/app/target");
        assert_eq!(target.kind, Kind::Build);
        assert_eq!(target.repo.as_deref(), Some("~/github/org/app"));
        assert_eq!(target.age_days, Some(0));
        assert_eq!(target.remove, "rm -rf ~/github/org/app/target");
        assert!(target.deletable);
        assert_eq!(report.unmeasured, 0);
    }

    #[test]
    fn extra_roots_are_searched_on_request() {
        let s = Scratch::new("roots");
        s.file("Documents/proj/package.json", 10);
        s.file("Documents/proj/node_modules/x.js", 300_000);
        assert!(survey_home(&s.0, &small_floor()).targets.is_empty());
        let with_root = Options {
            roots: vec![s.path("Documents")],
            ..small_floor()
        };
        let report = survey_home(&s.0, &with_root);
        assert_eq!(report.targets.len(), 1);
        assert_eq!(report.targets[0].display_path, "~/Documents/proj/node_modules");
    }

    #[test]
    fn known_cache_uses_its_own_removal_command() {
        let s = Scratch::new("known");
        s.file(".npm/_cacache/blob", 200_000);
        s.file(".ollama/models/m.bin", 300_000);
        s.file("Library/Caches/ms-playwright/chromium/bin", 250_000);
        let report = survey_home(&s.0, &small_floor());
        let npm = find(&report, "~/.npm/_cacache");
        assert_eq!(npm.remove, "npm cache clean --force");
        assert_eq!(npm.safety, Safety::Regenerates);
        assert!(!npm.deletable, "npm has its own cleaner; Guardian does not delete it");
        assert_eq!(npm.age_text().as_deref(), Some("added to today"));
        let ollama = find(&report, "~/.ollama/models");
        assert_eq!(ollama.safety, Safety::Review);
        assert!(!ollama.deletable);
        assert_eq!(ollama.age_days, None, "a model is not stale for having been downloaded long ago");
        let playwright = find(&report, "~/Library/Caches/ms-playwright");
        assert!(playwright.deletable);
        assert!(report.regenerates_bytes >= 450_000);
        assert!(report.review_bytes >= 300_000);
    }

    #[test]
    fn size_floor_top_limit_and_age_filter_apply() {
        let s = Scratch::new("floor");
        s.file(".npm/_cacache/blob", 50_000);
        s.file(".cache/uv/blob", 900_000);
        s.file("Library/Caches/pip/blob", 600_000);
        s.file("code/web/node_modules/x.js", 700_000);
        let floor = Options {
            min_bytes: 400_000,
            ..small_floor()
        };
        let paths: Vec<String> = survey_home(&s.0, &floor)
            .targets
            .into_iter()
            .map(|t| t.display_path)
            .collect();
        assert_eq!(paths, vec!["~/.cache/uv", "~/code/web/node_modules", "~/Library/Caches/pip"]);

        let top_one = Options {
            top: 1,
            ..small_floor()
        };
        let report = survey_home(&s.0, &top_one);
        assert_eq!(report.targets.len(), 1);
        // Totals still cover everything found, not just what is listed.
        assert!(report.regenerates_bytes >= 2_200_000);

        // Just created, so "older than a week" leaves the project folder out; caches stay.
        let old_only = Options {
            older_than_days: 7,
            ..small_floor()
        };
        let report = survey_home(&s.0, &old_only);
        assert!(report.targets.iter().all(|t| t.kind == Kind::Cache));
        assert!(!report.targets.is_empty());
    }

    #[test]
    fn exhausted_budget_reports_unmeasured_places() {
        let s = Scratch::new("budget");
        s.file(".npm/_cacache/blob", 50_000);
        s.file(".cache/uv/blob", 50_000);
        let no_time = Options {
            budget: Duration::ZERO,
            ..small_floor()
        };
        let report = survey_home(&s.0, &no_time);
        assert!(report.targets.is_empty());
        assert_eq!(report.unmeasured, 2);
        assert!(report.render().contains("2 more recently used places were not measured"));
    }

    // --- worktrees ---

    #[test]
    fn clean_worktree_is_offered_and_a_dirty_one_is_not() {
        let s = Scratch::new("worktrees");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt-clean"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "wip", "../app-wt-dirty"]);
        s.file("code/app-wt-clean/package.json", 10);
        s.git("code/app-wt-clean", &["add", "package.json"]);
        s.git("code/app-wt-clean", &["commit", "-q", "-m", "pkg"]);
        s.file("code/app-wt-clean/node_modules/dep/x.js", 400_000);
        fs::write(s.path("code/app-wt-clean/.gitignore"), "node_modules\n").unwrap();
        s.git("code/app-wt-clean", &["add", ".gitignore"]);
        s.git("code/app-wt-clean", &["commit", "-q", "-m", "ignore"]);
        s.file("code/app-wt-dirty/notes.txt", 100);

        let report = survey_home(&s.0, &small_floor());
        assert_eq!(report.repos_scanned, 1, "worktrees are not counted as repositories");

        let clean = find(&report, "~/code/app-wt-clean");
        assert_eq!(clean.kind, Kind::Worktree);
        assert_eq!(clean.safety, Safety::Regenerates);
        assert!(clean.deletable);
        assert_eq!(clean.branch.as_deref(), Some("feature"));
        assert_eq!(clean.repo.as_deref(), Some("~/code/app"));
        assert!(clean.note.as_deref().unwrap().contains("branch feature stays"), "{:?}", clean.note);
        assert_eq!(clean.remove, "git -C ~/code/app worktree remove ~/code/app-wt-clean");
        assert!(clean.bytes >= 400_000, "the worktree's size includes its node_modules");

        let dirty = find(&report, "~/code/app-wt-dirty");
        assert_eq!(dirty.safety, Safety::Review);
        assert!(!dirty.deletable);
        assert!(dirty.saveable, "its unsaved work can be committed and pushed");
        assert!(!clean.saveable, "nothing to save in a clean one");
        assert_eq!(dirty.note.as_deref(), Some("1 uncommitted or untracked file"));

        // The node_modules inside the listed worktree is not counted a second time.
        let inner = find(&report, "~/code/app-wt-clean/node_modules");
        assert!(report.regenerates_bytes < clean.bytes + inner.bytes);
    }

    #[test]
    fn worktree_with_env_file_needs_a_look() {
        let s = Scratch::new("envfile");
        s.repo("code/app");
        fs::write(s.path("code/app/.gitignore"), ".env*\n").unwrap();
        s.git("code/app", &["add", ".gitignore"]);
        s.git("code/app", &["commit", "-q", "-m", "ignore env"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.file("code/app-wt/.env.local", 20);
        let report = survey_home(&s.0, &small_floor());
        let wt = find(&report, "~/code/app-wt");
        assert_eq!(wt.safety, Safety::Review);
        assert!(wt.deletable);
        assert!(wt.note.as_deref().unwrap().contains(".env"), "{:?}", wt.note);
        assert!(!wt.is_old_and_safe());
    }

    #[test]
    fn detached_worktree_with_commits_found_nowhere_else_is_kept() {
        let s = Scratch::new("detached");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "--detach", "../app-wt"]);
        s.file("code/app-wt/new.txt", 10);
        s.git("code/app-wt", &["add", "new.txt"]);
        s.git("code/app-wt", &["commit", "-q", "-m", "only here"]);
        let report = survey_home(&s.0, &small_floor());
        let wt = find(&report, "~/code/app-wt");
        assert!(!wt.deletable);
        assert_eq!(wt.note.as_deref(), Some("1 commit exists only here (detached HEAD)"));
        assert!(delete_target(&s.path("code/app-wt"), &s.0).is_err());
        assert!(s.path("code/app-wt/new.txt").exists());
    }

    // --- deleting ---

    #[test]
    fn deletes_a_clean_worktree_through_git_and_keeps_its_branch() {
        let s = Scratch::new("delwt");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.file("code/app-wt/extra.txt", 10);

        // Untracked file: refused, nothing removed.
        let err = delete_target(&s.path("code/app-wt"), &s.0).unwrap_err();
        assert!(err.contains("1 uncommitted or untracked file"), "{err}");
        assert!(s.path("code/app-wt/extra.txt").exists());

        fs::remove_file(s.path("code/app-wt/extra.txt")).unwrap();
        delete_target(&s.path("code/app-wt"), &s.0).unwrap();
        assert!(!s.path("code/app-wt").exists());
        assert!(linked_worktrees(&s.path("code/app")).is_empty());
        let branches = git(&s.path("code/app"), &["branch", "--list", "feature"]).unwrap();
        assert!(branches.contains("feature"), "the branch must survive: {branches:?}");
    }

    #[test]
    fn deletes_a_build_folder_but_never_one_with_tracked_files() {
        let s = Scratch::new("delbuild");
        s.repo("code/app");
        s.file("code/app/Cargo.toml", 10);
        s.file("code/app/target/debug/app", 300_000);
        let done = delete_target(&s.path("code/app/target"), &s.0).unwrap();
        assert!(done.freed_bytes >= 300_000);
        assert!(!s.path("code/app/target").exists());
        assert!(s.path("code/app/Cargo.toml").exists());

        // Someone committed a folder called node_modules: that is source now.
        s.repo("code/odd");
        s.file("code/odd/node_modules/vendored.js", 100);
        s.git("code/odd", &["add", "-f", "node_modules/vendored.js"]);
        s.git("code/odd", &["commit", "-q", "-m", "vendored"]);
        let err = delete_target(&s.path("code/odd/node_modules"), &s.0).unwrap_err();
        assert_eq!(err, "git tracks files inside it");
        assert!(s.path("code/odd/node_modules/vendored.js").exists());
    }

    #[test]
    fn build_folder_is_kept_when_git_cannot_answer() {
        let s = Scratch::new("gitfails");
        // A checkout git cannot read: `.git` is there, but it is not a repository.
        s.file("code/broken/.git/garbage", 10);
        s.file("code/broken/package.json", 10);
        s.file("code/broken/node_modules/dep/x.js", 100);
        let err = delete_target(&s.path("code/broken/node_modules"), &s.0).unwrap_err();
        assert_eq!(err, "git could not say whether it holds tracked files");
        assert!(s.path("code/broken/node_modules/dep/x.js").exists());
    }

    #[test]
    fn untracked_files_count_even_when_git_is_configured_to_hide_them() {
        let s = Scratch::new("hideuntracked");
        s.repo("code/app");
        s.git("code/app", &["config", "status.showUntrackedFiles", "no"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.file("code/app-wt/unsaved.txt", 10);
        let report = survey_home(&s.0, &small_floor());
        let wt = find(&report, "~/code/app-wt");
        assert!(!wt.deletable, "{:?}", wt.note);
        assert_eq!(wt.note.as_deref(), Some("1 uncommitted or untracked file"));
        assert!(delete_target(&s.path("code/app-wt"), &s.0).is_err());
        assert!(s.path("code/app-wt/unsaved.txt").exists());
    }

    #[test]
    fn ignored_files_anywhere_in_a_worktree_need_a_look() {
        let s = Scratch::new("ignored");
        s.repo("code/app");
        s.file("code/app/apps/web/index.js", 10);
        fs::write(s.path("code/app/.gitignore"), ".env*\n*.sqlite\nnode_modules\n.DS_Store\n").unwrap();
        s.git("code/app", &["add", ".gitignore", "apps/web/index.js"]);
        s.git("code/app", &["commit", "-q", "-m", "app"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "deps", "../app-wt-deps"]);
        s.file("code/app-wt/apps/web/.env.local", 20);
        s.file("code/app-wt/dev.sqlite", 20);
        // Only dependencies and scratch files: nothing to look at.
        s.file("code/app-wt-deps/node_modules/dep/x.js", 20);
        s.file("code/app-wt-deps/.DS_Store", 20);

        let report = survey_home(&s.0, &small_floor());
        let wt = find(&report, "~/code/app-wt");
        assert_eq!(wt.safety, Safety::Review);
        assert!(wt.deletable);
        assert!(!wt.is_old_and_safe());
        let note = wt.note.as_deref().unwrap();
        assert!(note.contains("1 other ignored item would be lost"), "{note}");

        let deps = find(&report, "~/code/app-wt-deps");
        assert_eq!(deps.safety, Safety::Regenerates, "{:?}", deps.note);
    }

    #[test]
    fn folder_with_its_own_repository_is_never_a_build_folder() {
        let s = Scratch::new("nested");
        s.repo("code/app");
        s.file("code/app/package.json", 10);
        // A clone that happens to be called node_modules.
        s.repo("code/app/node_modules");
        let err = delete_target(&s.path("code/app/node_modules"), &s.0).unwrap_err();
        assert_eq!(err, "it is a git checkout of its own");
        assert!(s.path("code/app/node_modules/README.md").exists());
    }

    #[test]
    fn worktree_with_files_hidden_from_status_is_kept() {
        let s = Scratch::new("skipworktree");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.git("code/app-wt", &["update-index", "--skip-worktree", "README.md"]);
        s.file("code/app-wt/README.md", 500);
        let report = survey_home(&s.0, &small_floor());
        let wt = find(&report, "~/code/app-wt");
        assert!(!wt.deletable);
        assert!(wt.note.as_deref().unwrap().contains("hidden from git status"), "{:?}", wt.note);
        assert!(delete_target(&s.path("code/app-wt"), &s.0).is_err());
    }

    #[test]
    fn refuses_everything_it_does_not_recognize() {
        let s = Scratch::new("refuse");
        s.repo("code/app");
        s.file("code/app/src/main.rs", 10);
        s.file("code/app/Cargo.toml", 10);
        s.file("code/app/target/x", 10);
        s.file(".npm/_cacache/blob", 10);
        std::os::unix::fs::symlink(s.path("code/app/target"), s.path("code/app/link")).unwrap();

        let refused = |rel: &str| delete_target(&s.path(rel), &s.0).is_err();
        assert!(refused("code/app/src"), "source folder");
        assert!(refused("code/app"), "a whole repository");
        assert!(refused("code"), "too close to home");
        assert!(refused("code/app/link"), "a symlink to a build folder");
        assert!(refused(".npm/_cacache"), "npm has its own cleaner");
        assert!(refused("code/app/missing"), "nothing there");
        assert!(delete_target(&s.0, &s.0).is_err(), "home itself");
        assert!(delete_target(Path::new("/usr/local/target"), &s.0).is_err(), "outside home");
        assert!(delete_target(Path::new("relative/target"), &s.0).is_err(), "relative path");
        // Everything is still there.
        assert!(s.path("code/app/src/main.rs").exists());
        assert!(s.path("code/app/target/x").exists());
        assert!(s.path(".npm/_cacache/blob").exists());
    }

    #[test]
    fn deletes_a_plain_cache() {
        let s = Scratch::new("delcache");
        s.file("Library/Caches/ms-playwright/chromium/bin", 100_000);
        delete_target(&s.path("Library/Caches/ms-playwright"), &s.0).unwrap();
        assert!(!s.path("Library/Caches/ms-playwright").exists());
        assert!(s.path("Library/Caches").exists());
    }

    // --- choosing ---

    fn target(age: Option<u64>, safety: Safety, kind: Kind, deletable: bool) -> Target {
        Target {
            path: PathBuf::from("/x"),
            display_path: "~/x".to_string(),
            kind,
            what: "w".to_string(),
            cost: "c".to_string(),
            remove: "r".to_string(),
            safety,
            bytes: 1,
            freed_bytes: 1,
            complete: true,
            measured_at: None,
            age_days: age,
            repo: None,
            branch: None,
            note: None,
            deletable,
            saveable: false,
            entry_count: None,
            newest_modified: None,
            oldest_modified: None,
        }
    }

    #[test]
    fn selection_parsing() {
        // Five choices; the first and fourth are what `old` stands for.
        let pick = |input: &str| parse_selection(input, 5, &[0, 3]);
        assert_eq!(pick(""), Ok(None));
        assert_eq!(pick("  n "), Ok(None));
        assert_eq!(pick("1 3"), Ok(Some(vec![0, 2])));
        assert_eq!(pick("3,1,1"), Ok(Some(vec![0, 2])));
        assert_eq!(pick("2-4"), Ok(Some(vec![1, 2, 3])));
        assert_eq!(pick("OLD"), Ok(Some(vec![0, 3])));
        assert_eq!(parse_selection("old", 5, &[]), Ok(None), "nothing old to pick");
        assert!(pick("0").is_err());
        assert!(pick("6").is_err());
        assert!(pick("4-2").is_err());
        assert!(pick("all").is_err());
        assert!(pick("y").is_err(), "a stray yes selects nothing");
    }

    #[test]
    fn old_and_safe_is_two_weeks_untouched_and_not_a_shared_cache() {
        let old = |age, safety, kind, deletable| target(age, safety, kind, deletable).is_old_and_safe();
        assert!(old(Some(40), Safety::Regenerates, Kind::Build, true));
        assert!(old(Some(30), Safety::Regenerates, Kind::Worktree, true));
        assert!(!old(Some(2), Safety::Regenerates, Kind::Build, true));
        assert!(!old(Some(90), Safety::Review, Kind::Worktree, true));
        assert!(!old(Some(90), Safety::Regenerates, Kind::Build, false));
        assert!(!old(Some(90), Safety::Regenerates, Kind::Cache, true));
    }

    // --- text ---

    #[test]
    fn paths_are_quoted_for_the_shell() {
        let home = Path::new("/Users/me");
        assert_eq!(shell_path(Path::new("/Users/me/a/b-c_d.e"), home), "~/a/b-c_d.e");
        assert_eq!(
            shell_path(Path::new("/Users/me/Library/Developer/Xcode/iOS DeviceSupport"), home),
            "\"$HOME/Library/Developer/Xcode/iOS DeviceSupport\""
        );
        assert_eq!(
            shell_path(Path::new("/Users/me/we$ird\"dir"), home),
            "\"$HOME/we\\$ird\\\"dir\""
        );
        assert_eq!(shell_path(Path::new("/opt/x y"), home), "\"/opt/x y\"");
        assert_eq!(shell_path(Path::new("/Users/me/a!b/it's"), home), "\"$HOME\"/'a!b/it'\\''s'");
        assert_eq!(shell_path(Path::new("/opt/x!y"), home), "'/opt/x!y'");
        assert_eq!(display_path(Path::new("/Users/me/a b"), home), "~/a b");
        assert_eq!(display_path(Path::new("/opt/x"), home), "/opt/x");
    }

    #[test]
    fn sizes_and_ages_read_naturally() {
        assert_eq!(human_size(5 * 1024 * 1024 * 1024 + 300 * 1024 * 1024), "5.3 GB");
        assert_eq!(human_size(250 * 1024 * 1024), "250 MB");
        let t = |age| target(age, Safety::Regenerates, Kind::Build, true);
        assert_eq!(t(Some(0)).age_text().as_deref(), Some("used today"));
        assert_eq!(t(Some(1)).age_text().as_deref(), Some("untouched 1 day"));
        assert_eq!(t(Some(34)).age_text().as_deref(), Some("untouched 34 days"));
        assert_eq!(t(None).age_text(), None);
    }

    #[test]
    fn listing_groups_by_safety_and_says_it_deletes_nothing() {
        let s = Scratch::new("render");
        s.file(".npm/_cacache/blob", 200_000);
        s.file(".Trash/old.bin", 300_000);
        s.file("code/web/node_modules/x.js", 300_000);
        let text = survey_home(&s.0, &small_floor()).render();
        let own = text.find("Comes back on its own").unwrap();
        let look = text.find("Look before deleting").unwrap();
        assert!(own < look, "{text}");
        assert!(text.contains("This listing deletes nothing"), "{text}");
        assert!(text.contains("$ npm cache clean --force"), "{text}");
        assert!(text.contains("to empty trash"), "{text}");
        assert!(text.contains("used today"), "{text}");
    }

    // --- saving unsaved work before a worktree goes ---

    #[test]
    fn saving_commits_and_pushes_and_then_the_worktree_can_go() {
        let s = Scratch::new("save");
        let remote = s.repo_with_remote("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        let wt = s.path("code/app-wt");
        s.file("code/app-wt/src/new.rs", 100);
        fs::write(wt.join("README.md"), "changed\n").unwrap();
        assert!(why_not_deletable(&wt, &s.0).unwrap().contains("2 uncommitted or untracked files"));

        // Planning says what would happen and changes nothing.
        let plan = plan_save(&wt, &s.0).unwrap();
        assert_eq!((plan.branch.as_str(), plan.new_branch), ("feature", false));
        assert_eq!((plan.remote.as_str(), plan.remote_branch.as_str()), ("origin", "feature"));
        assert!(!plan.beside && !plan.up_to_date, "not on the remote yet: it goes up under its own name");
        assert_eq!(plan.files, vec!["README.md", "src/new.rs"]);
        assert!(why_not_deletable(&wt, &s.0).is_some());
        assert_eq!(s.rev(&remote, "refs/heads/feature"), "", "nothing pushed yet");

        let saved = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap();
        assert_eq!((saved.branch.as_str(), saved.committed_files, saved.pushed_to.as_str()), ("feature", 2, "origin/feature"));
        let head = s.rev(&wt, "HEAD");
        assert_eq!(s.rev(&remote, "refs/heads/feature"), head, "the remote has the commit");
        assert!(!head.is_empty());
        let subject = git(&wt, &["log", "-1", "--format=%s"]).unwrap();
        assert_eq!(subject.trim(), save::COMMIT_MESSAGE);

        // Saved, so it may be deleted, and the work outlives it.
        assert_eq!(why_not_deletable(&wt, &s.0), None);
        delete_target(&wt, &s.0).unwrap();
        assert!(!wt.exists());
        assert_eq!(s.rev(&remote, "refs/heads/feature"), head);

        // Saving again where nothing is uncommitted just makes sure the branch is pushed.
        s.git("code/app", &["worktree", "add", "-q", "-b", "tidy", "../app-wt-tidy"]);
        let saved = save_worktree(&s.path("code/app-wt-tidy"), &s.0, &SaveOptions::default()).unwrap();
        assert_eq!((saved.committed_files, saved.pushed_to.as_str()), (0, "origin/tidy"));
        assert_eq!(s.rev(&remote, "refs/heads/tidy"), s.rev(&s.path("code/app-wt-tidy"), "HEAD"));
        // And once the remote has it, there is nothing left to do.
        assert!(plan_save(&s.path("code/app-wt-tidy"), &s.0).unwrap().up_to_date);
        let again = save_worktree(&s.path("code/app-wt-tidy"), &s.0, &SaveOptions::default()).unwrap();
        assert_eq!((again.committed_files, again.pushed_to.as_str()), (0, "origin/tidy"));
    }

    #[test]
    fn saving_never_pushes_onto_the_branch_it_was_started_from() {
        let s = Scratch::new("save-upstream");
        let remote = s.repo_with_remote("code/app");
        let main_before = s.rev(&remote, "refs/heads/main");
        // Started from origin/main, so git records origin/main as what it follows: the
        // usual way an agent's worktree is made.
        s.git("code/app", &["worktree", "add", "-q", "-b", "mine", "../app-wt", "origin/main"]);
        let wt = s.path("code/app-wt");
        assert_eq!(git(&wt, &["config", "--get", "branch.mine.merge"]).unwrap().trim(), "refs/heads/main");
        s.file("code/app-wt/notes.txt", 10);

        let plan = plan_save(&wt, &s.0).unwrap();
        assert_eq!((plan.branch.as_str(), plan.remote_branch.as_str(), plan.new_branch), ("mine", "mine", false));
        assert!(!plan.beside, "there is no origin/mine yet");
        let saved = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap();
        assert_eq!(saved.pushed_to, "origin/mine");
        assert_eq!(s.rev(&remote, "refs/heads/mine"), s.rev(&wt, "HEAD"));
        assert_eq!(s.rev(&remote, "refs/heads/main"), main_before, "main is untouched");
        assert_eq!(
            git(&wt, &["config", "--get", "branch.mine.merge"]).unwrap().trim(),
            "refs/heads/main",
            "what it follows is left as it was set"
        );

        // origin/mine is now a branch on the remote, as a pull request's is. More work is
        // not added to it: it goes beside it, and a later save beside that.
        let pushed = s.rev(&remote, "refs/heads/mine");
        s.file("code/app-wt/more.txt", 10);
        let plan = plan_save(&wt, &s.0).unwrap();
        assert!(plan.beside);
        assert_eq!(plan.remote_branch, "guardian-save/mine");
        assert_eq!(save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap().pushed_to, "origin/guardian-save/mine");
        assert_eq!(s.rev(&remote, "refs/heads/guardian-save/mine"), s.rev(&wt, "HEAD"));
        assert_eq!(s.rev(&remote, "refs/heads/mine"), pushed, "the branch on the remote is as it was");
        assert_eq!(s.rev(&remote, "refs/heads/main"), main_before);
        s.file("code/app-wt/even-more.txt", 10);
        assert_eq!(plan_save(&wt, &s.0).unwrap().remote_branch, "guardian-save/mine-2");
    }

    #[test]
    fn a_fork_is_pushed_to_and_not_the_repository_it_follows() {
        let s = Scratch::new("save-fork");
        let upstream = s.repo_with_remote("code/app");
        // `origin` stands for the original; the user's fork is where pushes go.
        s.git("code/fork.git", &["init", "-q", "--bare"]);
        let fork = s.path("code/fork.git");
        s.git("code/app", &["remote", "add", "fork", fork.to_str().unwrap()]);
        s.git("code/app", &["config", "remote.pushDefault", "fork"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "feat", "../app-wt", "origin/main"]);
        let wt = s.path("code/app-wt");
        s.file("code/app-wt/x.txt", 10);
        assert_eq!(plan_save(&wt, &s.0).unwrap().remote, "fork");
        let saved = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap();
        assert_eq!(saved.pushed_to, "fork/feat");
        assert_eq!(s.rev(&fork, "refs/heads/feat"), s.rev(&wt, "HEAD"));
        assert_eq!(s.rev(&upstream, "refs/heads/feat"), "", "nothing went to the original");
    }

    #[test]
    fn work_on_a_shared_branch_is_saved_on_a_branch_of_its_own() {
        let s = Scratch::new("save-shared");
        let remote = s.repo_with_remote("code/app");
        s.git("code/app", &["branch", "develop"]);
        s.git("code/app", &["push", "-q", "-u", "origin", "develop"]);
        let develop_before = s.rev(&remote, "refs/heads/develop");
        s.git("code/app", &["worktree", "add", "-q", "../app-wt", "develop"]);
        let wt = s.path("code/app-wt");
        s.file("code/app-wt/hotfix.txt", 10);

        let plan = plan_save(&wt, &s.0).unwrap();
        assert_eq!((plan.branch.as_str(), plan.new_branch), ("guardian-save/app-wt", true));
        assert_eq!(plan.from_branch.as_deref(), Some("develop"));
        let saved = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap();
        assert_eq!(saved.pushed_to, "origin/guardian-save/app-wt");
        assert_eq!(s.rev(&remote, "refs/heads/guardian-save/app-wt"), s.rev(&wt, "HEAD"));
        assert_eq!(s.rev(&remote, "refs/heads/develop"), develop_before, "develop is untouched");
        assert_eq!(s.rev(&s.path("code/app"), "refs/heads/develop"), develop_before, "here too");
        assert_eq!(why_not_deletable(&wt, &s.0), None);
    }

    #[test]
    fn saving_a_detached_head_gives_its_commits_a_branch() {
        let s = Scratch::new("save-detached");
        let remote = s.repo_with_remote("code/app");
        s.git("code/app", &["worktree", "add", "-q", "--detach", "../app wt"]);
        let wt = s.path("code/app wt");
        s.file("code/app wt/idea.txt", 10);
        s.git("code/app wt", &["add", "idea.txt"]);
        s.git("code/app wt", &["commit", "-q", "-m", "an idea"]);
        let report = survey_home(&s.0, &small_floor());
        let listed = find(&report, "~/code/app wt");
        assert!(listed.note.as_deref().unwrap().contains("only here (detached HEAD)"), "{:?}", listed.note);
        assert!(listed.saveable && !listed.deletable);

        let plan = plan_save(&wt, &s.0).unwrap();
        assert_eq!((plan.branch.as_str(), plan.new_branch), ("guardian-save/app-wt", true));
        assert!(plan.files.is_empty());
        let saved = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap();
        assert_eq!(saved.pushed_to, "origin/guardian-save/app-wt");
        assert_eq!(s.rev(&remote, "refs/heads/guardian-save/app-wt"), s.rev(&wt, "HEAD"));
        assert_eq!(why_not_deletable(&wt, &s.0), None);
    }

    #[test]
    fn saving_refuses_what_a_plain_commit_would_get_wrong() {
        let s = Scratch::new("save-refuse");
        s.repo_with_remote("code/app");
        let refused = |rel: &str| plan_save(&s.path(rel), &s.0).expect_err(rel);

        assert!(refused("code/app").contains("not a linked git worktree"));

        // A new file that looks like credentials would be published by a push.
        s.git("code/app", &["worktree", "add", "-q", "-b", "a", "../wt-secret"]);
        s.file("code/wt-secret/.env.example", 10);
        assert!(plan_save(&s.path("code/wt-secret"), &s.0).is_ok(), "a template is fine");
        s.file("code/wt-secret/.env", 10);
        s.file("code/wt-secret/deploy/server.pem", 10);
        let why = refused("code/wt-secret");
        assert!(why.contains(".env") && why.contains("deploy/server.pem") && why.contains("credentials"), "{why}");
        let before = s.rev(&s.path("code/wt-secret"), "HEAD");
        assert!(save_worktree(&s.path("code/wt-secret"), &s.0, &SaveOptions::default()).is_err());
        assert_eq!(s.rev(&s.path("code/wt-secret"), "HEAD"), before, "nothing was committed");
        assert!(why_not_deletable(&s.path("code/wt-secret"), &s.0).is_some(), "and it is still kept");

        // A merge under way: committing would conclude it.
        s.git("code/app", &["worktree", "add", "-q", "-b", "b", "../wt-merging"]);
        s.file("code/app/.git/worktrees/wt-merging/MERGE_HEAD", 41);
        assert!(refused("code/wt-merging").contains("under way"));

        // A repository inside it would be committed as a pointer, without its contents.
        s.git("code/app", &["worktree", "add", "-q", "-b", "c", "../wt-nested"]);
        s.repo("code/wt-nested/vendor/lib");
        assert!(refused("code/wt-nested").contains("git repository of its own"));

        // Files hidden from status would be left out of the commit.
        s.git("code/app", &["worktree", "add", "-q", "-b", "d", "../wt-hidden"]);
        s.git("code/wt-hidden", &["update-index", "--skip-worktree", "README.md"]);
        assert!(refused("code/wt-hidden").contains("hidden from git status"));

        // A dependency folder nobody told git to ignore is not work in progress.
        s.git("code/app", &["worktree", "add", "-q", "-b", "f", "../wt-deps"]);
        s.file("code/wt-deps/web/package.json", 2);
        s.file("code/wt-deps/web/node_modules/dep/index.js", 10);
        let why = refused("code/wt-deps");
        assert!(why.contains("web/node_modules is not ignored by git"), "{why}");

        // A key in a file with an ordinary name.
        s.git("code/app", &["worktree", "add", "-q", "-b", "g", "../wt-key"]);
        let key = ["-----BEGIN RSA ", "PRIVATE KEY-----\nMIIE\n"].concat();
        fs::write(s.path("code/wt-key/notes.txt"), key).unwrap();
        assert!(refused("code/wt-key").contains("notes.txt looks like credentials"));

        // Staging a file does not make it safe to publish: the same checks apply.
        s.git("code/app", &["worktree", "add", "-q", "-b", "h", "../wt-staged"]);
        s.file("code/wt-staged/.env", 10);
        s.git("code/wt-staged", &["add", "-f", ".env"]);
        assert!(refused("code/wt-staged").contains(".env looks like credentials"));

        // Nor is an edit to a file git already has, if the edit adds a key.
        s.git("code/app", &["worktree", "add", "-q", "-b", "i", "../wt-edited"]);
        let token = ["token = \"ghp", "_0123456789abcdefghijklmnopqrstuvwxyz\"\n"].concat();
        fs::write(s.path("code/wt-edited/README.md"), token).unwrap();
        assert!(refused("code/wt-edited").contains("README.md looks like credentials"));

        // A push setting that points somewhere other than a remote of the repository.
        s.git("code/app", &["worktree", "add", "-q", "-b", "j", "../wt-elsewhere"]);
        s.git("code/app", &["config", "branch.j.pushRemote", "https://example.invalid/elsewhere.git"]);
        s.file("code/wt-elsewhere/x.txt", 10);
        let why = refused("code/wt-elsewhere");
        assert!(why.contains("pushRemote") && why.contains("push it yourself"), "{why}");

        // Nowhere to push to.
        s.repo("code/lonely");
        s.git("code/lonely", &["worktree", "add", "-q", "-b", "e", "../wt-lonely"]);
        s.file("code/wt-lonely/x.txt", 10);
        assert!(refused("code/wt-lonely").contains("no remote"));

        // Outside the home folder.
        assert!(plan_save(Path::new("/tmp"), &s.0).is_err());
    }

    #[test]
    fn a_push_that_fails_keeps_the_commit_and_says_so() {
        let s = Scratch::new("save-nopush");
        let remote = s.repo_with_remote("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        let wt = s.path("code/app-wt");
        s.file("code/app-wt/work.txt", 10);
        // The remote answers, and refuses the push.
        let hook = remote.join("hooks/pre-receive");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\necho 'pushes are closed' >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

        let why = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap_err();
        assert!(why.contains("is committed to branch feature, which stays in the repository"), "{why}");
        assert!(why.contains("the push to origin did not go through"), "{why}");
        let subject = git(&wt, &["log", "-1", "--format=%s"]).unwrap();
        assert_eq!(subject.trim(), save::COMMIT_MESSAGE, "the work is in a commit, on its branch");
        assert!(wt.join("work.txt").exists());
        assert_eq!(s.rev(&remote, "refs/heads/feature"), "", "and nothing reached the remote");

        // A remote that cannot be reached at all is found out before anything is committed.
        s.git("code/app", &["worktree", "add", "-q", "-b", "other", "../app-wt-2"]);
        s.file("code/app-wt-2/work.txt", 10);
        fs::remove_dir_all(&remote).unwrap();
        let before = s.rev(&s.path("code/app-wt-2"), "HEAD");
        let why = save_worktree(&s.path("code/app-wt-2"), &s.0, &SaveOptions::default()).unwrap_err();
        assert!(why.contains("could not be reached"), "{why}");
        assert_eq!(s.rev(&s.path("code/app-wt-2"), "HEAD"), before);
    }

    #[test]
    fn a_save_commits_what_was_shown_or_nothing() {
        let s = Scratch::new("save-id");
        let remote = s.repo_with_remote("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        let wt = s.path("code/app-wt");
        s.file("code/app-wt/shown.txt", 10);
        let shown = plan_save(&wt, &s.0).unwrap();
        assert_eq!(plan_save(&wt, &s.0).unwrap().id, shown.id, "the same plan has the same id");

        // Something appears between being asked and saying yes.
        s.file("code/app-wt/appeared.txt", 10);
        let agreed = SaveOptions { expected_id: Some(shown.id.clone()), ..SaveOptions::default() };
        let why = save_worktree(&wt, &s.0, &agreed).unwrap_err();
        assert!(why.contains("changed since you were asked"), "{why}");
        assert_eq!(s.rev(&remote, "refs/heads/feature"), "");
        assert!(why_not_deletable(&wt, &s.0).is_some(), "nothing was committed");

        fs::remove_file(wt.join("appeared.txt")).unwrap();
        assert_eq!(plan_save(&wt, &s.0).unwrap().id, shown.id, "back as it was shown");

        // The same files, but one of them edited since.
        fs::write(wt.join("shown.txt"), "something else entirely\n").unwrap();
        let why = save_worktree(&wt, &s.0, &agreed).unwrap_err();
        assert!(why.contains("changed since you were asked"), "{why}");
        assert_eq!(s.rev(&remote, "refs/heads/feature"), "");

        let agreed = SaveOptions { expected_id: Some(plan_save(&wt, &s.0).unwrap().id), ..SaveOptions::default() };
        assert!(save_worktree(&wt, &s.0, &agreed).is_ok());
    }

    #[test]
    fn commit_hooks_run_unless_told_not_to() {
        let s = Scratch::new("save-hooks");
        let remote = s.repo_with_remote("code/app");
        let hooks = s.path("hooks");
        fs::create_dir_all(&hooks).unwrap();
        fs::write(hooks.join("pre-commit"), "#!/bin/sh\necho 'secret scanner says no' >&2\nexit 1\n").unwrap();
        fs::set_permissions(hooks.join("pre-commit"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        s.git("code/app", &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        // A detached HEAD, so that a branch is made before the commit is tried.
        s.git("code/app", &["worktree", "add", "-q", "--detach", "../app-wt"]);
        let wt = s.path("code/app-wt");
        s.file("code/app-wt/work.txt", 10);
        let head = s.rev(&wt, "HEAD");

        let why = save_worktree(&wt, &s.0, &SaveOptions::default()).unwrap_err();
        assert!(why.contains("a commit hook may have refused it") && why.contains("secret scanner says no"), "{why}");
        // Left as it was found: still detached at the same commit, nothing staged, no
        // branch left behind, nothing pushed.
        assert_eq!(s.rev(&wt, "HEAD"), head);
        assert_eq!(git(&wt, &["symbolic-ref", "-q", "HEAD"]), None, "still detached");
        assert_eq!(s.rev(&wt, "refs/heads/guardian-save/app-wt"), "");
        assert_eq!(git(&wt, &["status", "--porcelain"]).unwrap().trim(), "?? work.txt");
        assert_eq!(s.rev(&remote, "refs/heads/guardian-save/app-wt"), "");

        let skip = SaveOptions { no_verify: true, ..SaveOptions::default() };
        let saved = save_worktree(&wt, &s.0, &skip).unwrap();
        assert_eq!(saved.pushed_to, "origin/guardian-save/app-wt");
    }

    #[test]
    fn ignored_files_that_a_commit_cannot_save_are_named_in_the_plan() {
        let s = Scratch::new("save-ignored");
        s.repo_with_remote("code/app");
        fs::write(s.path("code/app/.gitignore"), "node_modules\nlocal.db\n").unwrap();
        s.git("code/app", &["add", ".gitignore"]);
        s.git("code/app", &["commit", "-q", "-m", "ignore"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.file("code/app-wt/local.db", 10);
        s.file("code/app-wt/node_modules/dep/x.js", 10);
        s.file("code/app-wt/work.txt", 10);
        let plan = plan_save(&s.path("code/app-wt"), &s.0).unwrap();
        assert_eq!(plan.files, vec!["work.txt"]);
        assert_eq!(plan.ignored, vec!["local.db"], "dependencies come back; the database does not");
    }

    // --- what a delete must not take with it ---

    #[test]
    fn a_worktree_holding_another_checkout_in_an_ignored_folder_is_kept() {
        let s = Scratch::new("nested-checkout");
        s.repo("code/app");
        fs::write(s.path("code/app/.gitignore"), ".nested/\n.env\n").unwrap();
        s.git("code/app", &["add", ".gitignore"]);
        s.git("code/app", &["commit", "-q", "-m", "ignore"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "outer", "../outer"]);
        // A worktree made from inside a worktree, in a folder git ignores, with work in it.
        s.git("code/outer", &["worktree", "add", "-q", "-b", "inner", ".nested/inner"]);
        s.file("code/outer/.nested/inner/unsaved.txt", 10);

        let report = survey_home(&s.0, &small_floor());
        let outer = find(&report, "~/code/outer");
        assert!(!outer.deletable && !outer.saveable);
        let note = outer.note.as_deref().unwrap();
        assert!(note.contains(".nested/inner is another git checkout inside it"), "{note}");
        assert!(delete_target(&s.path("code/outer"), &s.0).is_err());
        assert!(s.path("code/outer/.nested/inner/unsaved.txt").exists());

        // An ignored file is still only something to look at first.
        s.git("code/app", &["worktree", "add", "-q", "-b", "plain", "../plain"]);
        s.file("code/plain/.env", 10);
        assert_eq!(why_not_deletable(&s.path("code/plain"), &s.0), None);
    }

    #[test]
    fn an_ignored_folder_with_an_unusual_name_is_still_looked_into() {
        let s = Scratch::new("nested-name");
        s.repo("code/app");
        fs::write(s.path("code/app/.gitignore"), "caf\u{e9} notes/\n").unwrap();
        s.git("code/app", &["add", ".gitignore"]);
        s.git("code/app", &["commit", "-q", "-m", "ignore"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "outer", "../outer"]);
        // git prints this name quoted and escaped unless asked not to.
        s.repo("code/outer/caf\u{e9} notes/inner");
        s.file("code/outer/caf\u{e9} notes/inner/unsaved.txt", 10);
        let why = why_not_deletable(&s.path("code/outer"), &s.0).expect("the checkout inside is found");
        assert!(why.contains("caf\u{e9} notes/inner is another git checkout inside it"), "{why}");
    }

    #[test]
    fn a_package_cloned_into_dependencies_to_be_patched_is_kept() {
        let s = Scratch::new("nested-deps");
        s.repo("code/app");
        fs::write(s.path("code/app/.gitignore"), "node_modules\n").unwrap();
        s.git("code/app", &["add", ".gitignore"]);
        s.git("code/app", &["commit", "-q", "-m", "ignore"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.file("code/app-wt/node_modules/plain/index.js", 10);
        assert_eq!(why_not_deletable(&s.path("code/app-wt"), &s.0), None);
        assert_eq!(why_not_deletable(&s.path("code/app-wt/node_modules"), &s.0), None);

        s.repo("code/app-wt/node_modules/@scope/patched");
        let why = why_not_deletable(&s.path("code/app-wt"), &s.0).unwrap();
        assert!(why.contains("node_modules/@scope/patched is a git checkout of its own inside it"), "{why}");
        let why = why_not_deletable(&s.path("code/app-wt/node_modules"), &s.0).unwrap();
        assert!(why.contains("@scope/patched inside it is a git checkout of its own"), "{why}");
    }

    #[test]
    fn a_virtual_environment_holding_a_cloned_dependency_is_kept() {
        let s = Scratch::new("nested-venv");
        s.file("code/app/.venv/pyvenv.cfg", 10);
        s.file("code/app/.venv/lib/site.py", 10);
        assert_eq!(why_not_deletable(&s.path("code/app/.venv"), &s.0), None);
        // `pip install -e git+…` clones here, and the clone gets edited.
        s.repo("code/app/.venv/src/somelib");
        let why = why_not_deletable(&s.path("code/app/.venv"), &s.0).unwrap();
        assert!(why.contains("src/somelib inside it is a git checkout of its own"), "{why}");
    }

    #[test]
    fn nothing_inside_a_tool_cache_is_listed_as_a_projects_folder() {
        let s = Scratch::new("cache-insides");
        s.file("go/pkg/mod/github.com/a/b@v1/package.json", 2);
        s.file("go/pkg/mod/github.com/a/b@v1/node_modules/x.js", 300_000);
        s.file("code/web/node_modules/x.js", 300_000);
        let report = survey_home(&s.0, &small_floor());
        assert_eq!(listed(&report), vec!["~/code/web/node_modules", "~/go/pkg/mod"]);
    }

    #[test]
    fn a_folder_in_a_repository_nested_in_a_worktree_is_counted_once() {
        let s = Scratch::new("nested-count");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        // A repository of its own inside the worktree, with dependencies installed.
        s.repo("code/app-wt/vendor/lib");
        s.file("code/app-wt/vendor/lib/node_modules/dep/x.js", 600_000);
        s.age_checkout("code/app-wt", "code/app/.git/worktrees/app-wt", 20);
        let report = survey_home(&s.0, &small_floor());
        let b = bundle(&report, "~/code/app", Staleness::Fortnight);
        let wt = b.members.iter().find(|m| m.display_path == "~/code/app-wt").unwrap();
        assert!(wt.bytes >= 600_000);
        assert_eq!(b.bytes, wt.bytes, "what is inside the worktree is not added to it again");
        assert_eq!(b.contents, "1 worktree");
    }

    // --- stale things, bundled ---

    fn bundle<'a>(report: &'a Report, name: &str, staleness: Staleness) -> &'a Bundle {
        report
            .bundles
            .iter()
            .find(|b| b.name == name && b.staleness == staleness)
            .unwrap_or_else(|| {
                panic!(
                    "no {staleness:?} bundle {name} in {:?}",
                    report.bundles.iter().map(|b| (&b.name, b.staleness)).collect::<Vec<_>>()
                )
            })
    }

    #[test]
    fn ages_fall_into_bands() {
        assert_eq!(Staleness::of(None), Staleness::InUse);
        assert_eq!(Staleness::of(Some(6)), Staleness::InUse);
        assert_eq!(Staleness::of(Some(7)), Staleness::Week);
        assert_eq!(Staleness::of(Some(13)), Staleness::Week);
        assert_eq!(Staleness::of(Some(14)), Staleness::Fortnight);
        assert_eq!(Staleness::of(Some(30)), Staleness::Month);
        assert_eq!(Staleness::of(Some(89)), Staleness::Month);
        assert_eq!(Staleness::of(Some(90)), Staleness::Quarter);
        assert!(Staleness::Quarter < Staleness::Month && Staleness::Week < Staleness::InUse);
        assert!(Staleness::Fortnight.is_old() && !Staleness::Week.is_old());
    }

    #[test]
    fn stale_folders_are_bundled_by_project_the_longest_untouched_first() {
        let s = Scratch::new("bundles");
        // Untouched for two months: two folders, each too small to list on its own.
        s.repo("code/old-app");
        s.file("code/old-app/web/package.json", 10);
        s.file("code/old-app/web/node_modules/x.js", 300_000);
        s.file("code/old-app/api/node_modules/x.js", 350_000);
        s.age("code/old-app/web/node_modules", 60);
        s.age("code/old-app/api/node_modules", 75);
        // A folder is as fresh as the latest sign of work in its repository.
        s.age_checkout("code/old-app", "code/old-app/.git", 75);
        // Untouched for three weeks.
        s.repo("code/mid-app");
        s.file("code/mid-app/Cargo.toml", 10);
        s.file("code/mid-app/target/debug/app", 700_000);
        s.age("code/mid-app/target", 20);
        s.age_checkout("code/mid-app", "code/mid-app/.git", 20);
        // In use.
        s.repo("code/live-app");
        s.file("code/live-app/node_modules/x.js", 900_000);
        // Tool caches nothing has been added to for six weeks: one Guardian deletes, one
        // with a cleaner of its own.
        s.file("Library/Caches/ms-playwright/chromium/bin", 800_000);
        s.age("Library/Caches/ms-playwright", 45);
        s.file(".cache/uv/blob", 600_000);
        s.age(".cache/uv", 45);

        let opts = Options {
            min_bytes: 500_000,
            top: 50,
            ..Options::default()
        };
        let report = survey_home(&s.0, &opts);
        let order: Vec<(&str, Staleness)> = report.bundles.iter().map(|b| (b.name.as_str(), b.staleness)).collect();
        assert_eq!(
            order,
            vec![
                ("Tool caches", Staleness::Month),
                ("~/code/old-app", Staleness::Month),
                ("~/code/mid-app", Staleness::Fortnight),
            ],
            "longest untouched first; within a band, what frees the most"
        );
        assert_eq!(listed(&report), vec!["~/code/live-app/node_modules"], "what is in use is listed on its own");

        let old = bundle(&report, "~/code/old-app", Staleness::Month);
        assert_eq!(old.contents, "2 build folders");
        assert_eq!((old.newest_days, old.oldest_days), (60, 75));
        assert_eq!(old.delete_paths.len(), 2);
        assert_eq!(old.held_back, 0);
        assert!(old.is_project);
        assert!(old.freed_bytes >= 650_000 && old.freed_bytes == old.deletable_freed_bytes);
        assert_eq!(old.members[0].display_path, "~/code/old-app/api/node_modules", "largest first");
        assert_eq!(old.ages_text(), "untouched 60 to 75 days");

        let caches = bundle(&report, "Tool caches", Staleness::Month);
        assert!(!caches.is_project);
        assert_eq!(caches.contents, "2 caches");
        assert_eq!(caches.delete_paths, vec![s.path("Library/Caches/ms-playwright")]);
        assert_eq!(caches.held_back, 1, "uv has its own cleaner");
        assert_eq!(caches.ages_text(), "nothing new for 45 days");

        // The totals cover bundles and single folders alike.
        assert!(report.regenerates_bytes >= 300_000 + 350_000 + 700_000 + 900_000 + 800_000 + 600_000);

        let text = report.render();
        let month = text.find("Untouched 30 to 89 days").unwrap();
        let fortnight = text.find("Untouched 14 to 29 days").unwrap();
        let single = text.find("Comes back on its own").unwrap();
        assert!(month < fortnight && fortnight < single, "{text}");
        assert!(text.contains("~/code/old-app: 2 build folders"), "{text}");
        assert!(text.contains("untouched 60 to 75 days; 2 folders can be deleted now\n"), "{text}");
        assert!(text.contains("1 folder can be deleted now; 1 more ("), "{text}");
        assert!(text.contains(") needs a look or its own command"), "{text}");
    }

    #[test]
    fn a_bundle_too_small_to_list_hands_its_folders_back() {
        let s = Scratch::new("bundle-floor");
        s.file("code/app/node_modules/x.js", 300_000);
        s.age("code/app/node_modules", 40);
        let big_floor = Options {
            min_bytes: 5_000_000,
            ..small_floor()
        };
        let report = survey_home(&s.0, &big_floor);
        assert!(report.bundles.is_empty() && report.targets.is_empty());
        // With a floor it clears, it is a bundle of one.
        let report = survey_home(&s.0, &small_floor());
        assert_eq!(report.bundles.len(), 1);
        assert_eq!(report.bundles[0].contents, "1 build folder");
        assert!(report.targets.is_empty());
    }

    #[test]
    fn a_stale_worktree_is_bundled_with_what_is_inside_it() {
        let s = Scratch::new("bundle-worktrees");
        s.repo("code/app");
        fs::write(s.path("code/app/.gitignore"), "node_modules\n").unwrap();
        s.git("code/app", &["add", ".gitignore"]);
        s.git("code/app", &["commit", "-q", "-m", "ignore"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "done", "../app-wt-done"]);
        s.git("code/app", &["worktree", "add", "-q", "-b", "wip", "../app-wt-wip"]);
        s.file("code/app-wt-done/node_modules/dep/x.js", 400_000);
        s.file("code/app-wt-wip/node_modules/dep/x.js", 500_000);
        s.file("code/app-wt-wip/notes.txt", 100);
        s.age_checkout("code/app-wt-done", "code/app/.git/worktrees/app-wt-done", 20);
        s.age_checkout("code/app-wt-wip", "code/app/.git/worktrees/app-wt-wip", 22);

        let report = survey_home(&s.0, &small_floor());
        let b = bundle(&report, "~/code/app", Staleness::Fortnight);
        assert_eq!(b.contents, "2 worktrees", "the folders inside them are part of them");
        // The clean worktree goes whole. The one with unsaved work stays, but the
        // dependencies inside it can still go.
        assert_eq!(
            b.delete_paths,
            vec![s.path("code/app-wt-wip/node_modules"), s.path("code/app-wt-done")]
        );
        assert_eq!(b.held_back, 1);
        assert_eq!(b.save_paths, vec![s.path("code/app-wt-wip")]);
        assert!(b.detail.contains("1 of those holds unsaved work that can be committed and pushed first"), "{}", b.detail);
        let wip = b.members.iter().find(|m| m.display_path == "~/code/app-wt-wip").unwrap();
        assert_eq!(wip.remove, "guardian disk save --delete ~/code/app-wt-wip");
        let shown: Vec<&str> = b.members.iter().map(|m| m.display_path.as_str()).collect();
        assert_eq!(shown, vec!["~/code/app-wt-wip", "~/code/app-wt-wip/node_modules", "~/code/app-wt-done"]);
        assert!(b.freed_bytes >= 900_000, "both worktrees, each counted once: {}", b.freed_bytes);
        assert!(b.freed_bytes < 1_400_000, "{}", b.freed_bytes);
    }

    #[test]
    fn time_since_a_scan_reads_naturally() {
        assert_eq!(ago_text(30), "just now");
        assert_eq!(ago_text(90), "2 minutes ago");
        assert_eq!(ago_text(3_600), "60 minutes ago");
        assert_eq!(ago_text(7_200), "2 hours ago");
        assert_eq!(ago_text(3 * 86_400), "3 days ago");
    }

    // --- space shared with other copies ---

    /// Measure `path`, again if need be until `want` holds or a few seconds pass. Seen once
    /// in a few dozen runs of these tests: a file written a moment ago, with many other
    /// tests writing at the same time, briefly reports none of its space as its own.
    fn settled(path: &Path, want: impl Fn(&Size) -> bool) -> Size {
        let mut size = dir_size(path, far(), &none());
        for _ in 0..60 {
            if want(&size) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            size = dir_size(path, far(), &none());
        }
        size
    }

    /// Clone `from` to `to` the way bun and pnpm install from their caches. False on a
    /// volume that cannot clone (anything but APFS).
    fn clone_file(from: &Path, to: &Path) -> bool {
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        Command::new("cp")
            .arg("-c")
            .arg(from)
            .arg(to)
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|st| st.success())
    }

    #[test]
    fn a_file_with_two_names_counts_once_and_frees_only_if_both_are_inside() {
        let s = Scratch::new("links");
        s.file("tree/a.bin", 400_000);
        fs::hard_link(s.path("tree/a.bin"), s.path("tree/a-again.bin")).unwrap();
        s.file("tree/b.bin", 300_000);
        fs::hard_link(s.path("tree/b.bin"), s.path("b-elsewhere.bin")).unwrap();
        let size = settled(&s.path("tree"), |size| size.freed >= 400_000);
        assert!(size.complete);
        assert!((700_000..800_000).contains(&size.bytes), "a and b, once each: {}", size.bytes);
        assert!((400_000..500_000).contains(&size.freed), "only a comes back: {}", size.freed);
    }

    #[test]
    fn cloned_dependencies_are_sized_by_what_deleting_them_frees() {
        let s = Scratch::new("clones");
        s.file("pkg-cache/big.bin", 12_000_000);
        if !clone_file(&s.path("pkg-cache/big.bin"), &s.path("code/web/node_modules/big.bin")) {
            eprintln!("skipped: this volume cannot clone files");
            return;
        }
        s.file("code/web/node_modules/own.js", 500_000);

        settled(&s.path("code/web/node_modules"), |size| size.freed >= 500_000);
        let report = survey_home(&s.0, &small_floor());
        let t = find(&report, "~/code/web/node_modules");
        assert!(t.bytes >= 12_500_000, "{}", t.bytes);
        assert!((500_000..700_000).contains(&t.freed_bytes), "{}", t.freed_bytes);
        assert_eq!(report.regenerates_freed_bytes, t.freed_bytes);
        assert!(report.regenerates_bytes >= 12_500_000);
        let shared = t.shared_text().expect("most of it is shared");
        assert!(shared.contains("shared with other copies"), "{shared}");
        assert!(report.render().contains("shared with other copies"));

        let deleted = delete_target(&s.path("code/web/node_modules"), &s.0).unwrap();
        assert!(deleted.freed_bytes < 700_000, "the clone frees nothing: {}", deleted.freed_bytes);
        assert!(s.path("pkg-cache/big.bin").exists());
    }

    #[test]
    fn a_folder_that_shares_nothing_says_nothing_about_sharing() {
        let mut t = target(Some(1), Safety::Regenerates, Kind::Build, true);
        t.bytes = 500 * 1024 * 1024;
        t.freed_bytes = t.bytes;
        assert_eq!(t.shared_text(), None);
        // A little sharing is not worth a line.
        t.freed_bytes = t.bytes - 5 * 1024 * 1024;
        assert_eq!(t.shared_text(), None);
        t.freed_bytes = 0;
        assert_eq!(t.size_text(), "0 MB");
        assert!(t.shared_text().unwrap().starts_with("500 MB in size, of which 500 MB is shared"));
    }

    // --- the saved index ---

    fn index_file(s: &Scratch) -> PathBuf {
        s.path(".guardian/disk_index.json")
    }

    fn listed(report: &Report) -> Vec<&str> {
        let mut paths: Vec<&str> = report.targets.iter().map(|t| t.display_path.as_str()).collect();
        paths.sort_unstable();
        paths
    }

    /// Make `dir` look modified a few seconds from now: later than any scan so far.
    fn touch_later(dir: &Path) {
        fs::File::open(dir)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
    }

    #[test]
    fn a_second_scan_measures_only_what_changed() {
        let s = Scratch::new("index-reuse");
        s.file(".npm/_cacache/blob", 200_000);
        s.file(".cache/uv/blob", 300_000);
        s.file("code/web/node_modules/x.js", 400_000);
        let index = index_file(&s);

        let first = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        assert_eq!((first.reused, first.unmeasured, first.outdated), (0, 0, 0));
        assert_eq!(first.targets.len(), 3);
        assert!(first.discovery_complete && !first.from_cache);

        let second = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        assert_eq!(second.reused, 3, "nothing changed, so nothing is measured again");
        assert_eq!(listed(&second), listed(&first));

        s.file("code/web/node_modules/y.js", 600_000);
        touch_later(&s.path("code/web/node_modules"));
        let third = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        assert_eq!(third.reused, 2, "only the folder that changed is measured again");
        assert!(find(&third, "~/code/web/node_modules").bytes >= 1_000_000);
        assert_eq!(
            find(&third, "~/.npm/_cacache").measured_at,
            find(&first, "~/.npm/_cacache").measured_at
        );

        let afresh = Options {
            max_age: Duration::ZERO,
            ..small_floor()
        };
        assert_eq!(survey_saved(&s.0, &afresh, &index, false).unwrap().reused, 0);
    }

    #[test]
    fn a_scan_with_no_time_keeps_what_earlier_scans_found() {
        let s = Scratch::new("index-cut");
        s.file(".npm/_cacache/blob", 200_000);
        s.file("code/web/node_modules/x.js", 400_000);
        s.file("code/api/node_modules/x.js", 400_000);
        let index = index_file(&s);
        survey_saved(&s.0, &small_floor(), &index, false).unwrap();

        fs::remove_dir_all(s.path("code/api/node_modules")).unwrap();
        s.file(".cache/uv/blob", 300_000);
        // No time to search the home folder or to measure anything.
        let no_time = Options {
            budget: Duration::ZERO,
            max_age: Duration::ZERO,
            ..small_floor()
        };
        let report = survey_saved(&s.0, &no_time, &index, false).unwrap();
        assert!(!report.discovery_complete);
        assert_eq!(
            listed(&report),
            vec!["~/.npm/_cacache", "~/code/web/node_modules"],
            "found earlier and still there; the deleted folder is dropped"
        );
        assert_eq!(report.unmeasured, 1, "the new cache is known but not yet measured");
        assert_eq!(report.outdated, 2);
        assert_eq!(report.pending, 3);
        assert!(report.work_left());
        let text = report.render();
        assert!(text.contains("2 sizes are from an earlier scan"), "{text}");
        assert!(text.contains("there may be more to find"), "{text}");

        // The next scan with time carries on: it measures the new cache and searches again.
        let report = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        assert!(report.discovery_complete);
        assert_eq!(
            listed(&report),
            vec!["~/.cache/uv", "~/.npm/_cacache", "~/code/web/node_modules"]
        );
        assert_eq!((report.unmeasured, report.outdated, report.pending), (0, 0, 0));
        assert!(!report.work_left());
    }

    #[test]
    fn never_measured_goes_first_then_the_longest_unmeasured() {
        let now = 1_000_000;
        let at = |secs: u64| UNIX_EPOCH + Duration::from_secs(secs);
        let c = |path: &str, kind: Kind, repo: Option<&str>, measured: Option<u64>, touched: Option<u64>| Candidate {
            path: PathBuf::from(path),
            kind,
            what: String::new(),
            cost: String::new(),
            remove: None,
            safety: Safety::Regenerates,
            repo: repo.map(PathBuf::from),
            last_touch: touched.map(at),
            branch: None,
            note: None,
            deletable: true,
            size: measured.map(|_| Size { bytes: 1, freed: 1, complete: true }),
            measured_at: measured,
            needs_check: false,
            saveable: false,
        };
        let mut entries = vec![
            c("/h/.cache/recent", Kind::Cache, None, Some(now - 10), None),
            c("/h/.cache/old", Kind::Cache, None, Some(now - 90_000), None),
            c("/h/wt", Kind::Worktree, Some("/h/main"), Some(now - 20), Some(100)),
            c("/h/wt/node_modules", Kind::Build, Some("/h/wt"), None, Some(100)),
            c("/h/new/target", Kind::Build, Some("/h/new"), None, Some(50)),
            c("/h/edited/target", Kind::Build, Some("/h/edited"), Some(now - 30), Some(now - 5)),
            c("/h/settled/target", Kind::Build, Some("/h/settled"), Some(now - 40), Some(now - 500)),
            c("/t/run-AbCdEf1", Kind::Temp, None, None, Some(10)),
        ];
        let due = plan_measuring(&mut entries, DEFAULT_MAX_AGE, now);
        let planned: Vec<(&str, bool)> = entries
            .iter()
            .map(|c| c.path.to_str().unwrap())
            .zip(due.iter().copied())
            .collect();
        assert_eq!(
            planned,
            vec![
                // Never measured, longest untouched first.
                ("/h/new/target", true),
                ("/h/wt/node_modules", true),
                // A temp entry never measured: after those, however long untouched.
                ("/t/run-AbCdEf1", true),
                // Measured longer ago than a saved size is trusted for.
                ("/h/.cache/old", true),
                // Measured recently and untouched since: its size stands.
                ("/h/settled/target", false),
                // Touched after it was measured.
                ("/h/edited/target", true),
                // Measured again because a folder inside it is, and after that folder.
                ("/h/wt", true),
                ("/h/.cache/recent", false),
            ]
        );
    }

    #[test]
    fn a_size_measured_in_part_is_measured_again() {
        let s = Scratch::new("index-part");
        s.file(".npm/_cacache/blob", 200_000);
        let index = index_file(&s);
        survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        let mut saved = load_index(&index, &s.0).unwrap();
        saved.entries[0].size = Some(Size { bytes: 5, freed: 5, complete: false });
        save_index(&index, &saved).unwrap();

        let saved_report = cached_at(&s.0, &small_floor(), &index).unwrap();
        assert_eq!(saved_report.pending, 1, "a size measured in part is work left over");

        let report = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        assert_eq!((report.reused, report.pending), (0, 0));
        let npm = find(&report, "~/.npm/_cacache");
        assert!(npm.complete && npm.bytes >= 200_000);
    }

    #[test]
    fn only_one_scan_writes_the_index() {
        let s = Scratch::new("index-lock");
        s.file(".npm/_cacache/blob", 200_000);
        let index = index_file(&s);
        let held = IndexLock::try_take(&index).expect("the first to ask gets it");
        assert!(IndexLock::try_take(&index).is_none());

        assert!(
            survey_saved(&s.0, &small_floor(), &index, true).is_none(),
            "a background refresh gives way to a scan already running"
        );
        let report = survey_saved(&s.0, &small_floor(), &index, false).expect("a listing still scans");
        assert_eq!(report.targets.len(), 1);
        assert!(!index.exists(), "but writes nothing while another scan holds the index");

        drop(held);
        // Other tests start git in this same process, and a child being started holds a
        // copy of every open file for an instant, the lock included. A real scan is the
        // only thing its process does, so there the lock goes when the scan does.
        let mut saved = None;
        for _ in 0..100 {
            saved = survey_saved(&s.0, &small_floor(), &index, true);
            if saved.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saved.is_some(), "once the other scan is done, a refresh runs");
        assert!(index.exists());
    }

    #[test]
    fn cached_listing_reads_the_saved_scan_without_measuring() {
        let s = Scratch::new("index-cached");
        s.file(".npm/_cacache/blob", 200_000);
        s.file("code/web/node_modules/x.js", 400_000);
        let index = index_file(&s);
        assert!(cached_at(&s.0, &small_floor(), &index).is_none(), "nothing saved yet");
        survey_saved(&s.0, &small_floor(), &index, false).unwrap();

        // Neither change is measured; a folder that has gone is simply left out.
        s.file("code/web/node_modules/y.js", 900_000);
        fs::remove_dir_all(s.path(".npm/_cacache")).unwrap();
        let report = cached_at(&s.0, &small_floor(), &index).unwrap();
        assert!(report.from_cache);
        assert_eq!(listed(&report), vec!["~/code/web/node_modules"]);
        assert!(report.targets[0].bytes < 900_000);
        assert!(report.render().contains("From the scan saved just now"));

        // An index for another home directory, or from another version, is not used.
        let elsewhere = Scratch::new("index-cached-other");
        assert!(cached_at(&elsewhere.0, &small_floor(), &index).is_none());
        let mut saved = load_index(&index, &s.0).unwrap();
        saved.version += 1;
        save_index(&index, &saved).unwrap();
        assert!(cached_at(&s.0, &small_floor(), &index).is_none());
        assert!(survey_saved(&s.0, &small_floor(), &index, false).unwrap().reused == 0);
    }

    #[test]
    fn a_worktree_is_checked_again_only_once_it_has_been_touched() {
        let s = Scratch::new("index-worktree");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        s.file("code/app-wt/src/lib.rs", 10);
        s.git("code/app-wt", &["add", "src/lib.rs"]);
        s.git("code/app-wt", &["commit", "-q", "-m", "src"]);
        let index = index_file(&s);

        let first = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        let wt = find(&first, "~/code/app-wt");
        assert!(wt.deletable && wt.note.as_deref().unwrap().contains("no uncommitted work"), "{:?}", wt.note);

        // A new file in a folder that already existed moves none of the times a scan looks
        // at, so the next scan keeps what git said rather than asking again...
        s.file("code/app-wt/src/scratch.rs", 10);
        let second = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        assert_eq!(find(&second, "~/code/app-wt").note, wt.note);
        // ...which is why deleting never goes by the listing: it asks git there and then.
        let why = why_not_deletable(&s.path("code/app-wt"), &s.0).expect("unsaved work is found");
        assert!(why.contains("1 uncommitted or untracked file"), "{why}");

        // Once the worktree shows any sign of use, the scan asks git again.
        touch_later(&s.path("code/app-wt"));
        let third = survey_saved(&s.0, &small_floor(), &index, false).unwrap();
        let wt = find(&third, "~/code/app-wt");
        assert!(!wt.deletable);
        assert_eq!(wt.note.as_deref(), Some("1 uncommitted or untracked file"));

        // So does a scan told to trust nothing saved.
        fs::remove_file(s.path("code/app-wt/src/scratch.rs")).unwrap();
        let afresh = Options {
            max_age: Duration::ZERO,
            ..small_floor()
        };
        let fourth = survey_saved(&s.0, &afresh, &index, false).unwrap();
        assert!(find(&fourth, "~/code/app-wt").deletable);
    }

    #[test]
    fn a_worktree_not_yet_checked_is_never_offered() {
        let s = Scratch::new("index-unchecked");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../app-wt"]);
        // Time to find it (two thirds of nothing is still nothing to measure with).
        let found = candidates(&s.0, &small_floor(), far());
        let wt = found
            .candidates
            .iter()
            .find(|c| c.kind == Kind::Worktree)
            .expect("the worktree is listed");
        assert!(found.complete);
        assert!(!wt.deletable && wt.safety == Safety::Review);
        assert_eq!(wt.note.as_deref(), Some(UNCHECKED));
        assert!(wt.needs_check);
    }

    #[test]
    fn a_half_written_index_left_by_a_stopped_scan_is_cleared_away() {
        let s = Scratch::new("index-leftover");
        s.file(".npm/_cacache/blob", 200_000);
        s.file(".guardian/disk_index.json.4242.tmp", 10);
        s.file(".guardian/something-else.tmp", 10);
        survey_saved(&s.0, &small_floor(), &index_file(&s), false).unwrap();
        assert!(!s.path(".guardian/disk_index.json.4242.tmp").exists());
        assert!(s.path(".guardian/something-else.tmp").exists());
        assert!(index_file(&s).exists());
    }

    #[test]
    fn a_path_that_json_cannot_hold_is_left_out_of_the_saved_index() {
        use std::os::unix::ffi::OsStringExt;
        let s = Scratch::new("index-utf8");
        let entry = |path: PathBuf| Candidate {
            path,
            kind: Kind::Build,
            what: String::new(),
            cost: String::new(),
            remove: None,
            safety: Safety::Regenerates,
            repo: None,
            last_touch: None,
            branch: None,
            note: None,
            deletable: true,
            size: Some(Size { bytes: 1, freed: 1, complete: true }),
            measured_at: Some(1),
            needs_check: false,
            saveable: false,
        };
        let not_utf8 = PathBuf::from(std::ffi::OsString::from_vec(b"/h/caf\xe9/target".to_vec()));
        let index = Index {
            version: INDEX_VERSION,
            home: s.0.clone(),
            scanned_at: 1,
            discovery_complete: true,
            repos_scanned: 0,
            entries: vec![entry(not_utf8), entry(PathBuf::from("/h/plain/target"))],
            free_bytes: None,
            swap_bytes: None,
            growth: None,
        };
        save_index(&index_file(&s), &index).unwrap();
        let saved = load_index(&index_file(&s), &s.0).unwrap();
        let paths: Vec<&Path> = saved.entries.iter().map(|c| c.path.as_path()).collect();
        assert_eq!(paths, vec![Path::new("/h/plain/target")]);
    }

    #[test]
    fn a_broken_index_file_is_ignored_and_replaced() {
        let s = Scratch::new("index-broken");
        s.file(".npm/_cacache/blob", 200_000);
        s.file(".guardian/disk_index.json", 0);
        fs::write(index_file(&s), "{ not json").unwrap();
        let report = survey_saved(&s.0, &small_floor(), &index_file(&s), false).unwrap();
        assert_eq!((report.targets.len(), report.reused), (1, 0));
        assert!(load_index(&index_file(&s), &s.0).is_some());
    }

    // --- forced deletes ---

    fn force(s: &Scratch, rel: &str) -> (ForcePlan, Result<Deleted, String>) {
        let roots = [s.path("tmp")];
        let plan = plan_force(&s.path(rel), &s.0, &roots).unwrap();
        let done = force_delete(&s.path(rel), &s.0, &roots, &plan.id);
        (plan, done)
    }

    fn repo_with_worktree(s: &Scratch) {
        s.file("code/app/a.txt", 10);
        s.git("code/app", &["init", "-q"]);
        s.git("code/app", &["add", "."]);
        s.git("code/app", &["commit", "-qm", "a"]);
        s.git("code/app", &["worktree", "add", "-q", "../wt", "-b", "side"]);
    }

    #[test]
    fn a_forced_delete_says_what_goes_and_removes_a_worktree_with_unsaved_work() {
        let s = Scratch::new("force-wt");
        repo_with_worktree(&s);
        s.file("code/wt/new.txt", 5);
        s.git("code/app", &["worktree", "lock", "../wt"]);
        assert!(delete_target(&s.path("code/wt"), &s.0).is_err(), "an ordinary delete keeps it");
        let (plan, done) = force(&s, "code/wt");
        assert!(plan.needs_force);
        assert!(plan.loses.iter().any(|l| l.contains("new.txt")), "{:?}", plan.loses);
        assert!(plan.loses.iter().any(|l| l.contains("locked")), "{:?}", plan.loses);
        done.unwrap();
        assert!(!s.path("code/wt").exists());
        assert!(s.path("code/app/a.txt").exists());
        assert!(git(&s.path("code/app"), &["rev-parse", "side"]).is_some(), "its branch stays");
    }

    #[test]
    fn a_forced_delete_refuses_when_the_worktree_changed_after_asking() {
        let s = Scratch::new("force-changed");
        repo_with_worktree(&s);
        s.file("code/wt/new.txt", 5);
        let wt = s.path("code/wt");
        let id = plan_force(&wt, &s.0, &[]).unwrap().id;
        assert_eq!(plan_force(&wt, &s.0, &[]).unwrap().id, id, "the same state has the same id");
        // The same file, edited: git status prints exactly what it did before.
        s.file("code/wt/new.txt", 50);
        assert!(force_delete(&wt, &s.0, &[], &id).unwrap_err().contains("changed"));
        assert!(wt.join("new.txt").exists());
        // The same for a file in a new folder, which git lists only by the folder, and for
        // an ignored one, which an ordinary delete would take too.
        s.file("code/wt/dir/a.rs", 5);
        let id = plan_force(&wt, &s.0, &[]).unwrap().id;
        s.file("code/wt/dir/a.rs", 50);
        assert!(force_delete(&wt, &s.0, &[], &id).is_err());
        fs::remove_dir_all(wt.join("dir")).unwrap();
        fs::remove_file(wt.join("new.txt")).unwrap();
        s.file("code/app/.git/info/exclude", 0);
        fs::write(s.path("code/app/.git/info/exclude"), ".env\n").unwrap();
        s.file("code/wt/.env", 5);
        let plan = plan_force(&wt, &s.0, &[]).unwrap();
        assert!(!plan.needs_force && plan.loses[0].contains(".env"), "{plan:?}");
        s.file("code/wt/.env", 50);
        assert!(force_delete(&wt, &s.0, &[], &plan.id).is_err());
    }

    #[test]
    fn a_forced_delete_keeps_source_in_a_folder_named_like_build_output() {
        let s = Scratch::new("force-source");
        repo_with_worktree(&s);
        // A repository of its own, called node_modules.
        s.file("code/app/package.json", 5);
        s.git("code/app/node_modules", &["init", "-q"]);
        assert!(plan_force(&s.path("code/app/node_modules"), &s.0, &[]).is_err());
        fs::remove_dir_all(s.path("code/app/node_modules")).unwrap();
        // Files git tracks.
        s.file("code/app/node_modules/kept.js", 5);
        s.git("code/app", &["add", "-f", "."]);
        assert!(plan_force(&s.path("code/app/node_modules"), &s.0, &[]).is_err());
        s.git("code/app", &["rm", "-rq", "--cached", "node_modules"]);
        // A package cloned into it: named, and deleted only when forced.
        s.git("code/app/node_modules/pkg", &["init", "-q"]);
        s.file("code/app/node_modules/pkg/fix.js", 5);
        let (plan, done) = force(&s, "code/app/node_modules");
        assert!(plan.needs_force && plan.loses[0].contains("pkg: 1 uncommitted"), "{plan:?}");
        done.unwrap();
    }

    #[test]
    fn a_forced_delete_says_a_worktree_has_submodules() {
        let s = Scratch::new("force-sub");
        repo_with_worktree(&s);
        s.file("code/lib/l.txt", 5);
        s.git("code/lib", &["init", "-q"]);
        s.git("code/lib", &["add", "."]);
        s.git("code/lib", &["commit", "-qm", "l"]);
        let lib = s.path("code/lib");
        s.git("code/wt", &["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", lib.to_str().unwrap(), "sub"]);
        s.git("code/wt", &["commit", "-qm", "sub"]);
        let (plan, done) = force(&s, "code/wt");
        assert!(plan.needs_force && plan.loses[0].contains("submodules"), "{plan:?}");
        done.unwrap();
        assert!(!s.path("code/wt").exists());
    }

    #[test]
    fn a_forced_delete_never_takes_a_main_checkout_or_an_unknown_folder() {
        let s = Scratch::new("force-main");
        repo_with_worktree(&s);
        s.file("code/notes/n.txt", 5);
        s.file("tmp/x/y.txt", 5);
        let roots = [s.path("tmp")];
        for rel in ["code/app", "code/notes", "code", "tmp", "tmp/x/y.txt", ""] {
            assert!(plan_force(&s.path(rel), &s.0, &roots).is_err(), "{rel:?}");
        }
        assert!(plan_force(Path::new("/"), &s.0, &roots).is_err());
    }

    #[test]
    fn a_forced_delete_removes_exactly_the_temp_entries_a_row_stands_for() {
        let s = Scratch::new("force-temp");
        s.file("tmp/run-AbC123/f", 10);
        s.file("tmp/run-XyZ789/f", 10);
        s.file("tmp/run-short/f", 10);
        s.file("tmp/other/f", 10);
        s.file("code/outside/f", 10);
        std::os::unix::fs::symlink(s.path("code/outside"), s.path("tmp/run-Lnk456")).unwrap();
        s.git("tmp/run-XyZ789", &["init", "-q"]);
        let (plan, done) = force(&s, "tmp/run-*");
        assert!(plan.loses.iter().any(|l| l.contains("git checkout") && l.contains("run-XyZ789")), "{:?}", plan.loses);
        assert!(plan.loses.iter().any(|l| l.contains("2 of 2 changed in the last day")), "{:?}", plan.loses);
        done.unwrap();
        assert!(!s.path("tmp/run-AbC123").exists() && !s.path("tmp/run-XyZ789").exists());
        for kept in ["tmp/run-short/f", "tmp/other/f", "tmp/run-Lnk456", "code/outside/f"] {
            assert!(fs::symlink_metadata(s.path(kept)).is_ok(), "{kept}");
        }
        force(&s, "tmp/other").1.unwrap();
        // A worktree whose repository is gone.
        s.file("tmp/orphan/f", 10);
        fs::write(s.path("tmp/orphan/.git"), "gitdir: /nonexistent/.git/worktrees/orphan").unwrap();
        force(&s, "tmp/orphan").1.unwrap();
        assert!(!s.path("tmp/orphan").exists());
        assert!(!s.path("tmp/other").exists());
        assert!(plan_force(&s.path("tmp/run-Lnk456"), &s.0, &[s.path("tmp")]).is_err(), "never a symlink");
    }

    #[test]
    fn a_forced_delete_empties_caches_that_have_their_own_tool() {
        use std::os::unix::fs::PermissionsExt;
        let s = Scratch::new("force-cache");
        // Go makes its module cache read-only.
        s.file("go/pkg/mod/m/f.go", 10);
        fs::set_permissions(s.path("go/pkg/mod/m"), fs::Permissions::from_mode(0o555)).unwrap();
        assert!(delete_target(&s.path("go/pkg/mod"), &s.0).is_err());
        force(&s, "go/pkg/mod").1.unwrap();
        assert!(!s.path("go/pkg/mod").exists());
        // The Hugging Face sign-in sits beside the models.
        s.file(".cache/huggingface/hub/model", 10);
        s.file(".cache/huggingface/token", 10);
        force(&s, ".cache/huggingface").1.unwrap();
        assert!(!s.path(".cache/huggingface/hub").exists());
        assert!(s.path(".cache/huggingface/token").exists());
        s.file(".rustup/toolchains/stable/bin/rustc", 10);
        let (plan, done) = force(&s, ".rustup/toolchains");
        assert!(plan.loses[0].contains("cargo"));
        done.unwrap();
        assert!(!s.path(".rustup/toolchains").exists());
    }

    // --- temp folders ---

    /// Scan options that list what is in the scratch home's `tmp` folder.
    fn temp_opts(s: &Scratch) -> Options {
        Options {
            temp_roots: vec![s.path("tmp")],
            ..small_floor()
        }
    }

    /// The temp targets of a report, by path.
    fn temp_listed(report: &Report) -> Vec<&Target> {
        let mut temp: Vec<&Target> = report.targets.iter().filter(|t| t.kind == Kind::Temp).collect();
        temp.sort_by(|a, b| a.path.cmp(&b.path));
        temp
    }

    fn temp_paths(report: &Report) -> Vec<PathBuf> {
        temp_listed(report).iter().map(|t| t.path.clone()).collect()
    }

    const WARN_ONE: &str = "something still running may be using it, so check first; Guardian deletes temp files only when you pick them";
    const WARN_MANY: &str = "something still running may be using them, so check first; the command leaves git checkouts and any that hold something modified in the last day; Guardian deletes temp files only when you pick them";

    /// The command listed beside several temp entries in `~/tmp` named `stem` and a
    /// random ending; `stem` as a regular expression.
    fn group_command(stem: &str) -> String {
        group_command_matching(&format!("{stem}[A-Za-z0-9]\\{{6,\\}}"))
    }

    /// The same, for names matching the regular expression `name`.
    fn group_command_matching(name: &str) -> String {
        format!(
            "find ~/tmp -mindepth 1 -maxdepth 1 \\( -type d -o -type f \\) -regex '.*/{name}' ! -exec test -e {{}}/.git \\; ! -exec sh -c 'find \"$1\" -mmin -1440 | grep -q .' sh {{}} \\; -exec rm -rf {{}} +"
        )
    }

    fn temp_at<'a>(report: &'a Report, path: &Path) -> &'a Target {
        temp_listed(report)
            .into_iter()
            .find(|t| t.path == path)
            .unwrap_or_else(|| panic!("{} not in {:?}", path.display(), temp_paths(report)))
    }

    /// A scan of the scratch home that is sure to have saved its index. In these tests
    /// the lock can be busy for an instant after the scan before has let go of it (see
    /// `only_one_scan_writes_the_index`), and a scan that finds it busy saves nothing.
    fn saved_scan(s: &Scratch, opts: &Options) -> Report {
        for _ in 0..200 {
            if let Some(report) = survey_saved(&s.0, opts, &index_file(s), true) {
                return report;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the index lock never came free");
    }

    /// An index entry for something with no sign of use for 40 days, 10 MB in size.
    fn unused_entry(path: PathBuf, kind: Kind) -> Candidate {
        Candidate {
            path,
            kind,
            what: "Something unused".to_string(),
            cost: String::new(),
            remove: Some("trash it".to_string()),
            safety: Safety::Review,
            repo: None,
            last_touch: Some(SystemTime::now() - Duration::from_secs(40 * 86_400)),
            branch: None,
            note: Some("your call".to_string()),
            deletable: false,
            size: Some(Size { bytes: 10 << 20, freed: 10 << 20, complete: true }),
            measured_at: Some(unix_now()),
            needs_check: false,
            saveable: false,
        }
    }

    #[test]
    fn unused_things_are_listed_apart_and_never_bundled_or_deleted() {
        let s = Scratch::new("unused-report");
        s.file("Movies/film.mov", 4096);
        s.file("Applications/Old.app/Contents/MacOS/Old", 4096);
        let (film, old) = (s.path("Movies/film.mov"), s.path("Applications/Old.app"));
        let mut index = survey_with(&s.0, &small_floor(), None, &mut |_| {}).1;
        index.entries = vec![unused_entry(film.clone(), Kind::File), unused_entry(old.clone(), Kind::App)];
        save_index(&index_file(&s), &index).unwrap();
        let report = cached_at(&s.0, &small_floor(), &index_file(&s)).unwrap();
        assert!(report.bundles.is_empty());
        assert_eq!(report.targets.len(), 2);
        assert_eq!((report.unused_freed_bytes, report.review_bytes), (20 << 20, 0));
        let text = report.render();
        assert!(text.contains("Not used lately (your call"), "{text}");
        assert!(text.contains("no sign of use for 40 days; your call"), "{text}");
        assert!(!text.contains("Look before deleting"), "{text}");
        for path in [&film, &old] {
            assert!(delete_target(path, &s.0).is_err());
            assert!(plan_force(path, &s.0, &[]).unwrap_err().contains("Trash yourself"));
            assert!(path.exists());
        }
    }

    #[test]
    fn a_scan_short_of_time_measures_unused_things_before_projects() {
        let fresh = |path: &str, kind| Candidate { size: None, measured_at: None, ..unused_entry(PathBuf::from(path), kind) };
        let mut entries = vec![
            fresh("/t/tmp", Kind::Temp),
            fresh("/t/repo/target", Kind::Build),
            fresh("/t/film.mov", Kind::File),
            fresh("/t/cache", Kind::Cache),
        ];
        plan_measuring(&mut entries, DEFAULT_MAX_AGE, unix_now());
        let order: Vec<Kind> = entries.iter().map(|c| c.kind).collect();
        assert_eq!(order, [Kind::Cache, Kind::File, Kind::Build, Kind::Temp]);
    }

    #[test]
    fn a_random_ending_starts_after_a_separator() {
        let at = |name: &str| random_ending(name.as_bytes());
        assert_eq!(at("tm-e2e-db-AbC123"), Some(10));
        assert_eq!(at("build.a1b2c3d4"), Some(6));
        assert_eq!(at("job_0123456"), Some(4));
        assert_eq!(at(".tmpAbC123"), Some(1));
        // Too short, no separator before it, something after it, a space before it.
        assert_eq!(at("tm-e2e-db-AbC12"), None);
        assert_eq!(at("AbC123xyz"), None);
        assert_eq!(at("report-AbC123.txt"), None);
        assert_eq!(at("node-compile-cache"), None);
        assert_eq!(at("name AbC1234"), None);
        assert_eq!(at(""), None);
        // A word passes for one. What is listed under a shared name is decided by whether
        // anything shares it: see the tests below.
        assert_eq!(at("scratch-release"), Some(8));
    }

    #[test]
    fn temp_entries_are_listed_by_name_without_the_random_ending() {
        let s = Scratch::new("temp-groups");
        s.file("tmp/tm-e2e-db-AbC123/data.bin", 300_000);
        s.file("tmp/tm-e2e-db-Zz9Yy8/data.bin", 200_000);
        s.file("tmp/tm-e2e-db-Qq7Ww6/data.bin", 100_000);
        s.age("tmp/tm-e2e-db-Zz9Yy8", 3);
        // Ends in a word that only looks random, and shares its name with nothing.
        s.file("tmp/scratch-release/x.bin", 150_000);
        s.file("tmp/plain/x.bin", 120_000);
        s.age("tmp/plain", 40);
        s.file("tmp/dump.sqlite", 400_000);
        // A symlink named like the others, to something large: not an entry, not measured.
        s.file("elsewhere/big.bin", 2_000_000);
        std::os::unix::fs::symlink(s.path("elsewhere"), s.path("tmp/tm-e2e-db-Link99")).unwrap();

        let report = survey_home(&s.0, &temp_opts(&s));
        assert_eq!(
            temp_paths(&report),
            vec![
                s.path("tmp/dump.sqlite"),
                s.path("tmp/plain"),
                s.path("tmp/scratch-release"),
                s.path("tmp/tm-e2e-db-*"),
            ]
        );
        assert_eq!(report.targets.len(), 4, "nothing else is listed, the symlink's target included");
        assert!(report.bundles.is_empty(), "temp entries are never bundled, however stale");

        let group = temp_at(&report, &s.path("tmp/tm-e2e-db-*"));
        assert_eq!(group.entry_count, Some(3), "the symlink is not one of them");
        assert_eq!(group.what, "3 temp folders");
        assert!((600_000..800_000).contains(&group.bytes), "{}", group.bytes);
        assert!(group.complete);
        assert_eq!(group.safety, Safety::Review);
        assert!(!group.deletable && !group.saveable && !group.is_old_and_safe());
        let (newest, oldest) = (group.newest_modified.unwrap(), group.oldest_modified.unwrap());
        assert!(newest - oldest >= 3 * 86_400, "{newest} {oldest}");
        assert_eq!(group.age_days, Some(0), "dated by the newest of them");
        assert_eq!(
            group.note,
            Some(format!("newest modified just now, oldest 3 days ago; {WARN_MANY}"))
        );
        assert_eq!(group.cost, WARN_MANY);
        assert_eq!(group.remove, group_command("tm-e2e-db-"));

        let alone = temp_at(&report, &s.path("tmp/scratch-release"));
        assert_eq!(alone.entry_count, Some(1), "one entry keeps its own name");
        assert_eq!(alone.what, "Temp folder");
        assert_eq!(alone.remove, "rm -rf ~/tmp/scratch-release");
        assert_eq!(alone.note.as_deref(), Some(WARN_ONE), "the warning is shown wherever a note is");
        assert_eq!(alone.newest_modified, alone.oldest_modified);

        let plain = temp_at(&report, &s.path("tmp/plain"));
        assert_eq!(plain.age_days, Some(40));
        assert_eq!(plain.age_text().as_deref(), Some("last modified 40 days ago"));

        let file = temp_at(&report, &s.path("tmp/dump.sqlite"));
        assert_eq!(file.what, "Temp file");
        assert!(file.bytes >= 400_000);

        // Totalled on their own, not as space that deleting would free.
        let all: u64 = temp_listed(&report).iter().map(|t| t.bytes).sum();
        assert_eq!((report.temp_bytes, report.temp_freed_bytes), (all, all));
        assert_eq!((report.review_bytes, report.regenerates_bytes), (0, 0));
        assert!(report.render().contains("\nTemp folders: 1 MB more, which Guardian deletes only when you pick them.\n"));

        // The size floor is for the entries together: each of the three is under this one.
        let floor = Options {
            min_bytes: 550_000,
            ..temp_opts(&s)
        };
        assert_eq!(temp_paths(&survey_home(&s.0, &floor)), vec![s.path("tmp/tm-e2e-db-*")]);
        // And the age filter goes by the newest.
        let old = Options {
            older_than_days: 14,
            ..temp_opts(&s)
        };
        assert_eq!(temp_paths(&survey_home(&s.0, &old)), vec![s.path("tmp/plain")]);
    }

    #[test]
    fn names_that_share_more_than_a_stem_keep_what_they_share() {
        let s = Scratch::new("temp-labels");
        // What Rust's tempfile makes: the "random ending" starts at the dot.
        s.file("tmp/.tmpAbC123/a", 100_000);
        s.file("tmp/.tmpXyZ789/a", 100_000);
        // Two words after the same stem share a name once the ending is removed.
        s.file("tmp/backup-january/a", 100_000);
        s.file("tmp/backup-october/a", 100_000);
        // Characters `find -name` would read as a pattern.
        s.file("tmp/odd[1]-AbCdEf1/a", 100_000);
        s.file("tmp/odd[1]-AbCdEf2/a", 100_000);
        // A file and a folder.
        s.file("tmp/log-AbCdEf1", 100_000);
        s.file("tmp/log-Zyxwvu2/a", 100_000);
        // The same stem in another folder is another group.
        s.file("tmp2/log-Qrstuv3/a", 100_000);

        let opts = Options {
            temp_roots: vec![s.path("tmp"), s.path("tmp2")],
            ..small_floor()
        };
        let report = survey_home(&s.0, &opts);
        assert_eq!(
            temp_paths(&report),
            vec![
                s.path("tmp/.tmp*"),
                s.path("tmp/backup-*"),
                s.path("tmp/log-*"),
                s.path("tmp/odd[1]-AbCdEf*"),
                s.path("tmp2/log-Qrstuv3"),
            ]
        );
        // The command goes by the stem and the shape of the ending, not by the label: it
        // matches what the name stands for and nothing else that starts the same way.
        let remove = |path: &str| temp_at(&report, &s.path(path)).remove.clone();
        // The command matches what the name shown stands for, not everything after the stem.
        assert_eq!(remove("tmp/.tmp*"), group_command_matching("\\.tmp[A-Za-z0-9]\\{3,\\}"));
        assert_eq!(remove("tmp/odd[1]-AbCdEf*"), group_command_matching("odd\\[1]-AbCdEf[A-Za-z0-9]*"));
        assert_eq!(temp_at(&report, &s.path("tmp/log-*")).what, "2 temp files and folders");
        assert_eq!(temp_at(&report, &s.path("tmp/backup-*")).entry_count, Some(2));
    }

    #[test]
    fn a_temp_entry_that_is_listed_some_other_way_is_left_to_that() {
        let s = Scratch::new("temp-covered");
        // Found by the search for build folders: the entry holding it is not listed too.
        s.file("tmp/proj/node_modules/x.js", 300_000);
        s.file("tmp/other-AbCdEf1/x", 200_000);
        let report = survey_home(&s.0, &temp_opts(&s));
        assert_eq!(temp_paths(&report), vec![s.path("tmp/other-AbCdEf1")]);
        assert_eq!(find(&report, "~/tmp/proj/node_modules").kind, Kind::Build);

        let paths = |roots: &[PathBuf]| {
            let mut paths: Vec<PathBuf> = temp_candidates(roots, &s.0, &[]).into_iter().map(|c| c.path).collect();
            paths.sort();
            paths
        };
        // The home folder, anything above it and a folder that is not there are not temp
        // folders, whatever names them.
        let above = s.0.parent().unwrap().to_path_buf();
        assert!(paths(&[s.0.clone(), above, s.path("missing")]).is_empty());
        // One temp folder inside another: its entries are listed, and it is not itself one.
        s.file("tmp/inner/deep-AbCdEf1/x", 1_000);
        assert_eq!(
            paths(&[s.path("tmp"), s.path("tmp/inner"), s.path("tmp")]),
            vec![s.path("tmp/inner/deep-AbCdEf1"), s.path("tmp/other-AbCdEf1"), s.path("tmp/proj")]
        );
    }

    #[test]
    fn a_worktree_first_listed_as_a_temp_entry_is_asked_about_once_it_is_found() {
        let s = Scratch::new("temp-then-worktree");
        s.repo("code/app");
        s.git("code/app", &["worktree", "add", "-q", "-b", "feature", "../../tmp/wt-AbCdEf1"]);
        s.file("tmp/wt-AbCdEf1/blob", 300_000);
        let (index, opts) = (index_file(&s), temp_opts(&s));
        let first = saved_scan(&s, &opts);
        let found = find(&first, "~/tmp/wt-AbCdEf1");
        assert_eq!(found.kind, Kind::Worktree, "found through its repository, so not a temp entry");
        let said = found.note.clone();

        // As a scan would have saved it had the search stopped short of the repository.
        let mut saved = load_index(&index, &s.0).unwrap();
        let entry = saved.entries.iter_mut().find(|c| c.path == s.path("tmp/wt-AbCdEf1")).unwrap();
        entry.kind = Kind::Temp;
        entry.what = TEMP_FOLDER.to_string();
        entry.note = Some(TEMP_CHECKOUT.to_string());
        (entry.safety, entry.deletable, entry.saveable) = (Safety::Review, false, false);
        save_index(&index, &saved).unwrap();

        let second = saved_scan(&s, &opts);
        let found = find(&second, "~/tmp/wt-AbCdEf1");
        assert_eq!(found.kind, Kind::Worktree);
        assert_eq!(found.note, said, "what git says of it, not what was noted of a temp entry");
        assert!(temp_paths(&second).is_empty());
    }

    #[test]
    fn a_git_checkout_in_a_temp_folder_is_pointed_out() {
        let s = Scratch::new("temp-checkout");
        s.repo("tmp/clone");
        s.file("tmp/clone/blob", 200_000);
        s.repo("tmp/wt-AbCdEf1");
        s.file("tmp/wt-Zyxwvu2/blob", 200_000);
        let report = survey_home(&s.0, &temp_opts(&s));
        let clone = temp_at(&report, &s.path("tmp/clone"));
        assert_eq!(
            clone.note,
            Some(format!("a git checkout, which may hold work saved nowhere else; {WARN_ONE}"))
        );
        let text = clone.describe();
        assert!(
            text.contains("modified today; a git checkout, which may hold work saved nowhere else; something still running"),
            "{text}"
        );
        let group = temp_at(&report, &s.path("tmp/wt-*"));
        assert_eq!(
            group.note,
            Some(format!(
                "newest modified just now, oldest just now; 1 is a git checkout, which may hold work saved nowhere else; {WARN_MANY}"
            ))
        );
        assert!(!clone.deletable && !group.deletable);
    }

    #[test]
    fn guardian_never_deletes_temp_files() {
        let s = Scratch::new("temp-keep");
        s.file("tmp/run-AbCdEf1/blob", 300_000);
        s.file("tmp/run-Zyxwvu2/blob", 300_000);
        s.file("tmp/alone/blob", 300_000);
        s.age("tmp/alone", 60);
        let report = survey_home(&s.0, &temp_opts(&s));
        let temp = temp_listed(&report);
        assert_eq!(temp.len(), 2);
        for t in temp {
            assert!(!t.deletable && !t.saveable && !t.is_old_and_safe(), "{}", t.display_path);
            assert!(why_not_deletable(&t.path, &s.0).is_some());
            assert!(delete_target(&t.path, &s.0).is_err());
        }
        for kept in ["tmp/run-AbCdEf1/blob", "tmp/run-Zyxwvu2/blob", "tmp/alone/blob"] {
            assert!(s.path(kept).exists(), "{kept}");
        }
    }

    #[test]
    fn names_that_cannot_be_shown_or_saved_are_left_out() {
        use std::os::unix::ffi::OsStringExt;
        let s = Scratch::new("temp-names");
        s.file("tmp/fine-AbCdEf1/x", 1_000);
        fs::create_dir_all(s.path("tmp/escape\u{1b}[2J-AbCdEf1")).unwrap();
        fs::create_dir_all(s.path("tmp/line\nbreak-AbCdEf1")).unwrap();
        // Shown right to left, this one reads as another name.
        fs::create_dir_all(s.path("tmp/safe\u{202e}gpj.exe-AbCdEf1")).unwrap();
        fs::create_dir_all(s.path("tmp/zero\u{200b}width-AbCdEf1")).unwrap();
        let not_text = std::ffi::OsString::from_vec(b"caf\xe9-AbCdEf1".to_vec());
        // APFS refuses a name that is not UTF-8; other file systems take it.
        let _ = fs::create_dir_all(s.path("tmp").join(not_text));
        let listed: Vec<PathBuf> = temp_candidates(&[s.path("tmp")], &s.0, &[]).into_iter().map(|c| c.path).collect();
        assert_eq!(listed, vec![s.path("tmp/fine-AbCdEf1")]);
        // So a report with temp folders in it can always be printed as JSON.
        let report = survey_home(&s.0, &temp_opts(&s));
        assert!(serde_json::to_string(&report).is_ok());
    }

    #[test]
    fn temp_paths_are_shown_under_tmpdir_when_that_is_where_they_are() {
        let home = Path::new("/Users/x");
        let tmp = Path::new("/private/var/folders/ab/T");
        let shown = |path: &str, tmpdir| temp_display(Path::new(path), home, tmpdir);
        assert_eq!(shown("/private/var/folders/ab/T/run-*", Some(tmp)), "$TMPDIR/run-*");
        assert_eq!(shown("/private/tmp/run-*", Some(tmp)), "/private/tmp/run-*");
        assert_eq!(shown("/private/var/folders/ab/T/run-*", None), "/private/var/folders/ab/T/run-*");
        assert_eq!(shown("/Users/x/tmp/a", None), "~/tmp/a");
    }

    #[test]
    fn the_temp_folders_are_real_and_named_once() {
        let roots = temp_roots();
        // Where this machine has a temp folder at all, it is one of them.
        if let Ok(tmp) = fs::canonicalize(std::env::temp_dir()) {
            assert!(!tmp.is_dir() || roots.contains(&tmp), "{roots:?}");
        }
        for root in &roots {
            assert!(root.is_absolute() && is_real_dir(root), "{root:?}");
            assert_eq!(&fs::canonicalize(root).unwrap(), root);
        }
        let unique: HashSet<&PathBuf> = roots.iter().collect();
        assert_eq!(unique.len(), roots.len());
    }

    #[test]
    fn temp_sizes_are_saved_and_the_saved_listing_has_them() {
        let s = Scratch::new("temp-index");
        s.file("tmp/run-AbCdEf1/blob", 300_000);
        s.file("tmp/run-Zyxwvu2/blob", 300_000);
        s.file("tmp/note.txt", 5_000);
        let (index, opts) = (index_file(&s), temp_opts(&s));

        let first = saved_scan(&s, &opts);
        assert_eq!((first.reused, first.unmeasured, first.pending), (0, 0, 0));
        assert_eq!(temp_paths(&first), vec![s.path("tmp/note.txt"), s.path("tmp/run-*")]);

        let second = saved_scan(&s, &opts);
        assert_eq!(second.reused, 3, "nothing changed, so nothing is measured again");

        s.file("tmp/run-Zyxwvu2/more", 600_000);
        touch_later(&s.path("tmp/run-Zyxwvu2"));
        let third = saved_scan(&s, &opts);
        assert_eq!(third.reused, 2, "only the entry that changed is measured again");
        assert!(temp_at(&third, &s.path("tmp/run-*")).bytes >= 1_200_000);

        // The saved listing measures nothing and leaves out what has gone.
        fs::remove_dir_all(s.path("tmp/run-AbCdEf1")).unwrap();
        let saved = cached_at(&s.0, &opts, &index).unwrap();
        assert!(saved.from_cache);
        assert_eq!(temp_paths(&saved), vec![s.path("tmp/note.txt"), s.path("tmp/run-Zyxwvu2")]);
        assert_eq!(temp_at(&saved, &s.path("tmp/run-Zyxwvu2")).entry_count, Some(1));
        // A symlink put where an entry was is not that entry.
        fs::remove_file(s.path("tmp/note.txt")).unwrap();
        std::os::unix::fs::symlink(s.path("tmp/run-Zyxwvu2"), s.path("tmp/note.txt")).unwrap();
        let saved = cached_at(&s.0, &opts, &index).unwrap();
        assert_eq!(temp_paths(&saved), vec![s.path("tmp/run-Zyxwvu2")]);

        // A scan that is not given the temp folder forgets what was in it.
        let without = saved_scan(&s, &small_floor());
        assert!(temp_paths(&without).is_empty());
        assert!(load_index(&index, &s.0).unwrap().entries.is_empty());
    }

    #[test]
    fn the_command_beside_a_group_removes_only_what_is_stale_and_in_it() {
        let s = Scratch::new("temp-command");
        let old = ["run-AbCdEf1", "run-Zyxwvu2", "run-File999"];
        let kept = [
            "run-Fresh123",     // modified today
            "run-Deep4567",     // old itself, a file deep inside written today
            "run-Git89012",     // a git checkout
            "run-keep",         // not a random ending
            "run-final.d",      // something after the ending
            "run-AbCdEf1.bak",
            "other-AbCdEf1",    // another name
        ];
        for name in old.iter().chain(&kept).filter(|n| **n != "run-File999") {
            s.file(&format!("tmp/{name}/sub/data"), 1_000);
        }
        s.file("tmp/run-File999", 1_000);
        fs::create_dir_all(s.path("tmp/run-Git89012/.git")).unwrap();
        let aged = |rel: &str| {
            let when = SystemTime::now() - Duration::from_secs(3 * 86_400);
            fs::File::open(s.path(rel)).unwrap().set_modified(when).unwrap();
        };
        for name in old.iter().chain(&kept).filter(|n| **n != "run-Fresh123") {
            aged(&format!("tmp/{name}"));
            if *name != "run-File999" {
                aged(&format!("tmp/{name}/sub"));
                if *name != "run-Deep4567" {
                    aged(&format!("tmp/{name}/sub/data"));
                }
            }
        }
        aged("tmp/run-Git89012/.git");
        // A symlink named like the rest, as old as them, to a folder elsewhere: not one of
        // them, and neither it nor what it points to is the command's to remove.
        s.file("elsewhere/data", 1_000);
        aged("elsewhere/data");
        aged("elsewhere");
        std::os::unix::fs::symlink(s.path("elsewhere"), s.path("tmp/run-Link3456")).unwrap();
        let dated = Command::new("/usr/bin/touch")
            .args(["-h", "-t", "202001010000"])
            .arg(s.path("tmp/run-Link3456"))
            .status()
            .unwrap();
        assert!(dated.success());
        aged("tmp");

        let report = survey_home(&s.0, &temp_opts(&s));
        let group = temp_at(&report, &s.path("tmp/run-*"));
        assert_eq!(group.entry_count, Some(6), "the three old ones, the fresh, the deep and the checkout");
        assert!(group.remove.starts_with("find ~/tmp "), "{}", group.remove);
        // Run as it would be pasted, with `~` standing for the scratch home and nothing
        // else of this machine in reach.
        let output = Command::new("/bin/sh")
            .arg("-c")
            .arg(&group.remove)
            .env_clear()
            .env("HOME", &s.0)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&s.0)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        for name in old {
            assert!(!s.path("tmp").join(name).exists(), "{name} is stale and should have gone");
        }
        for name in kept {
            assert!(s.path("tmp").join(name).exists(), "{name} should have been left");
        }
        assert!(fs::symlink_metadata(s.path("tmp/run-Link3456")).is_ok(), "the symlink should have been left");
        assert!(s.path("elsewhere/data").exists());
    }

    #[test]
    fn a_group_with_an_entry_not_yet_measured_is_a_lower_bound() {
        let s = Scratch::new("temp-partial");
        s.file("tmp/run-AbCdEf1/blob", 300_000);
        s.file("tmp/run-Zyxwvu2/blob", 300_000);
        s.file("tmp/lone-Qrstuv3/blob", 300_000);
        let (index, opts) = (index_file(&s), temp_opts(&s));
        saved_scan(&s, &opts);
        let mut saved = load_index(&index, &s.0).unwrap();
        for c in &mut saved.entries {
            if c.path != s.path("tmp/run-AbCdEf1") {
                (c.size, c.measured_at) = (None, None);
            }
        }
        save_index(&index, &saved).unwrap();

        let report = cached_at(&s.0, &opts, &index).unwrap();
        assert_eq!(temp_paths(&report), vec![s.path("tmp/run-*")], "a name with nothing measured is not listed");
        let group = temp_at(&report, &s.path("tmp/run-*"));
        assert_eq!(group.entry_count, Some(2), "the unmeasured entry is one of them");
        assert!(!group.complete, "so the size is a lower bound");
        assert!(group.size_text().ends_with('+'));
        assert!((300_000..400_000).contains(&group.bytes), "{}", group.bytes);
        assert_eq!((report.unmeasured, report.pending), (2, 2));
    }

    #[test]
    fn temp_folders_take_no_place_from_what_can_be_deleted() {
        let s = Scratch::new("temp-top");
        s.file(".npm/_cacache/blob", 200_000);
        s.file(".cache/uv/blob", 100_000);
        s.file("tmp/big-AbCdEf1/blob", 900_000);
        s.file("tmp/bigger/blob", 1_200_000);
        let one = Options {
            top: 1,
            ..temp_opts(&s)
        };
        let report = survey_home(&s.0, &one);
        let listed: Vec<(Kind, &str)> = report.targets.iter().map(|t| (t.kind, t.display_path.as_str())).collect();
        assert_eq!(listed.len(), 2, "one of each: {listed:?}");
        assert_eq!(listed[1], (Kind::Cache, "~/.npm/_cacache"));
        assert_eq!(report.targets[0].path, s.path("tmp/bigger"));
        // The totals are of everything at or above the floor, listed or not.
        assert!(report.temp_bytes >= 2_100_000, "{}", report.temp_bytes);
        assert!(report.regenerates_bytes >= 300_000);
    }

    #[test]
    fn a_folder_kept_from_an_earlier_search_still_covers_its_temp_entry() {
        let s = Scratch::new("temp-kept");
        s.file("tmp/proj/node_modules/x.js", 300_000);
        s.file("tmp/other-AbCdEf1/x", 200_000);
        let opts = temp_opts(&s);
        let first = saved_scan(&s, &opts);
        assert_eq!(temp_paths(&first), vec![s.path("tmp/other-AbCdEf1")]);
        // No time to search: the build folder is kept from the scan before, and the temp
        // entry holding it is still left to that listing.
        let no_time = Options {
            budget: Duration::ZERO,
            ..opts
        };
        let second = saved_scan(&s, &no_time);
        assert!(!second.discovery_complete);
        assert_eq!(temp_paths(&second), vec![s.path("tmp/other-AbCdEf1")]);
        assert_eq!(find(&second, "~/tmp/proj/node_modules").kind, Kind::Build);
    }

    #[test]
    fn a_home_folder_reached_through_a_symlink_is_still_never_a_temp_folder() {
        let s = Scratch::new("temp-home-link");
        s.file("real/Documents/thesis.txt", 1_000);
        std::os::unix::fs::symlink(s.path("real"), s.path("link")).unwrap();
        // `$HOME` names the link; `$TMPDIR`, resolved, the folder itself.
        assert!(temp_candidates(&[s.path("real")], &s.path("link"), &[]).is_empty());
        assert!(temp_candidates(&[s.0.clone()], &s.path("link"), &[]).is_empty());
    }

    // --- swap, and what changed between two scans ---

    #[test]
    fn swap_is_what_the_swap_files_occupy() {
        let s = Scratch::new("swap");
        s.file("vm/swapfile0", 300_000);
        s.file("vm/swapfile1", 300_000);
        s.file("vm/sleepimage", 900_000);
        fs::create_dir_all(s.path("vm/swapfile-folder")).unwrap();
        fs::create_dir_all(s.path("empty")).unwrap();
        // A file written a moment ago can report less than it will occupy.
        let mut bytes = swap_files_bytes(&s.path("vm")).unwrap();
        for _ in 0..60 {
            if bytes >= 600_000 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            bytes = swap_files_bytes(&s.path("vm")).unwrap();
        }
        assert!((600_000..700_000).contains(&bytes), "{bytes}");
        assert_eq!(swap_files_bytes(&s.path("empty")), Some(0));
        assert_eq!(swap_files_bytes(&s.path("missing")), None);
    }

    fn sized(list: &[(&str, u64)]) -> HashMap<PathBuf, Size> {
        list.iter()
            .map(|(path, freed)| (PathBuf::from(path), Size { bytes: *freed, freed: *freed, complete: true }))
            .collect()
    }

    #[test]
    fn the_change_in_what_is_listed_counts_each_place_once() {
        let before = sized(&[
            ("/h/a/target", 100),
            ("/h/wt", 500),
            ("/h/wt/node_modules", 300),
            ("/h/gone", 40),
            ("/h/unreached", 70),
            ("/h/old-wt", 90),
            ("/h/old-wt/target", 60),
        ]);
        let after = sized(&[
            ("/h/a/target", 160),
            ("/h/wt", 450),
            ("/h/wt/node_modules", 200),
            ("/t/new-AbCdEf1", 25),
            ("/h/found", 900),
            ("/h/new-wt", 80),
            ("/h/new-wt/target", 50),
        ]);
        let is_new = |p: &Path| p.starts_with("/t/new-AbCdEf1") || p.starts_with("/h/new-wt");
        let is_gone = |p: &Path| p.starts_with("/h/gone") || p.starts_with("/h/old-wt");
        // The build folder grew by 60. The worktree shrank by 50, and the folder inside it
        // is part of that. A temp folder made since: 25. A new worktree, with the build
        // folder in it: 80. A folder that is gone: 40; a worktree that is gone, with the
        // build folder in it: 90. Found for the first time (900) and no longer measured
        // in full (70) say nothing about what changed.
        assert_eq!(listed_change(&before, &after, &is_new, &is_gone), 60 - 50 + 25 + 80 - 40 - 90);
        assert_eq!(listed_change(&before, &before, &|_| true, &|_| true), 0);
        assert_eq!(listed_change(&before, &sized(&[]), &|_| false, &|_| false), 0);
        assert_eq!(listed_change(&sized(&[]), &after, &|_| false, &|_| false), 0);

        // A size is what deleting would free, never more than what is on disk.
        let mut shared = sized(&[("/h/a/target", 0)]);
        shared.get_mut(Path::new("/h/a/target")).unwrap().freed = 999;
        assert_eq!(listed_change(&before, &shared, &|_| false, &|_| false), -100);
    }

    #[test]
    fn only_sizes_measured_in_full_are_compared_and_the_total_counts_folders_once() {
        let entry = |path: &str, kind: Kind, size: Option<Size>| Candidate {
            path: PathBuf::from(path),
            kind,
            what: String::new(),
            cost: String::new(),
            remove: None,
            safety: Safety::Review,
            repo: None,
            last_touch: None,
            branch: None,
            note: None,
            deletable: false,
            size,
            measured_at: size.map(|_| 1),
            needs_check: false,
            saveable: false,
        };
        let size = |bytes: u64, freed: u64, complete: bool| Some(Size { bytes, freed, complete });
        let entries = vec![
            entry("/h/wt", Kind::Worktree, size(500, 400, true)),
            entry("/h/wt/node_modules", Kind::Build, size(300, 100, true)),
            entry("/h/.cache/uv", Kind::Cache, size(200, 200, false)),
            entry("/t/run-AbCdEf1", Kind::Temp, size(50, 50, true)),
            entry("/t/never", Kind::Temp, None),
            // Found through `--root` on a disk that is not the home folder's (here, one
            // that cannot be asked): free space is not read from there.
            entry("/elsewhere/proj/target", Kind::Build, size(7_000, 7_000, true)),
        ];
        let home = Path::new("/h");
        let mut complete: Vec<PathBuf> = complete_sizes(&entries, home).into_keys().collect();
        complete.sort();
        assert_eq!(
            complete,
            vec![PathBuf::from("/h/wt"), PathBuf::from("/h/wt/node_modules"), PathBuf::from("/t/run-AbCdEf1")]
        );
        // The worktree with what is in it, a lower bound for the cache, the temp folder.
        assert_eq!(listed_total(&entries, home), 400 + 200 + 50);
    }

    #[test]
    fn growth_is_the_change_in_use_less_what_is_listed_and_swap() {
        const GB: u64 = 1 << 30;
        let gb = |n: i64| n * GB as i64;
        // 3 GB less free: 1 GB of it in what is measured, 1 GB in swap, 1 GB in neither.
        let growth = Growth::between(1_000, 8_200, (10 * GB, 7 * GB), (Some(2 * GB), Some(3 * GB)), gb(1));
        assert_eq!(
            growth,
            Growth {
                since: 1_000,
                seconds: 7_200,
                free_change_bytes: gb(-3),
                listed_change_bytes: gb(1),
                swap_change_bytes: gb(1),
                unlisted_change_bytes: gb(1),
            }
        );
        assert_eq!(
            growth.text(false),
            "Since the previous scan (2 hours earlier): free space down 3.0 GB; what Guardian measures up 1.0 GB, swap up 1.0 GB, and 1.0 GB of new use is in neither."
        );
        // Under a saved scan it is not a change up to now.
        assert_eq!(
            growth.text(true),
            "Between the last two saved scans (2 hours apart): free space down 3.0 GB; what Guardian measures up 1.0 GB, swap up 1.0 GB, and 1.0 GB of new use is in neither."
        );

        // 2 GB more free after 2.5 GB was deleted: half a gigabyte went somewhere else.
        // Swap that either scan could not tell counts as unchanged.
        let freed = Growth::between(1_000, 1_030, (7 * GB, 9 * GB), (None, Some(3 * GB)), -gb(5) / 2);
        assert_eq!((freed.swap_change_bytes, freed.unlisted_change_bytes), (0, gb(1) / 2));
        assert_eq!(
            freed.text(false),
            "Since the previous scan (moments earlier): free space up 2.0 GB; what Guardian measures down 2.5 GB, swap unchanged, and 512 MB of new use is in neither."
        );

        // Less use than what is measured accounts for is in the numbers but not called
        // out: it is as often a folder measured late as space that came back.
        let returned = Growth::between(1_000, 90_000, (7 * GB, 10 * GB), (Some(GB), Some(GB)), 0);
        assert_eq!(returned.unlisted_change_bytes, gb(-3));
        assert_eq!(
            returned.text(false),
            "Since the previous scan (25 hours earlier): free space up 3.0 GB; what Guardian measures unchanged, swap unchanged."
        );

        // Nothing moved, and a clock that went backwards.
        let still = Growth::between(2_000, 1_000, (7 * GB, 7 * GB), (Some(GB), Some(GB)), 0);
        assert_eq!((still.seconds, still.unlisted_change_bytes), (0, 0));
        assert_eq!(
            still.text(false),
            "Since the previous scan (moments earlier): free space unchanged; what Guardian measures unchanged, swap unchanged."
        );
    }

    #[test]
    fn a_scan_reports_what_changed_since_the_one_before() {
        let s = Scratch::new("growth");
        s.file("tmp/keep-AbCdEf1/blob", 300_000);
        s.file("tmp/drop-Zyxwvu2/blob", 200_000);
        let own = |size: &Size| size.freed == size.bytes;
        settled(&s.path("tmp/keep-AbCdEf1"), own);
        settled(&s.path("tmp/drop-Zyxwvu2"), own);
        let (index, opts) = (index_file(&s), temp_opts(&s));

        let first = saved_scan(&s, &opts);
        assert_eq!(first.growth, None, "there is no scan to compare the first with");
        assert!((500_000..700_000).contains(&first.listed_bytes), "{}", first.listed_bytes);

        let second = saved_scan(&s, &opts);
        let growth = second.growth.expect("the second scan is compared with the first");
        assert_eq!(growth.since, first.scanned_at);
        assert_eq!(growth.listed_change_bytes, 0);
        let rest = |g: &Growth| -g.free_change_bytes - g.listed_change_bytes - g.swap_change_bytes;
        assert_eq!(growth.unlisted_change_bytes, rest(&growth));

        // One folder made and one deleted since: both are counted, though neither is in
        // both scans.
        s.file("tmp/made-Qrstuv3/blob", 600_000);
        settled(&s.path("tmp/made-Qrstuv3"), own);
        fs::remove_dir_all(s.path("tmp/drop-Zyxwvu2")).unwrap();
        let third = saved_scan(&s, &opts);
        let growth = third.growth.unwrap();
        assert_eq!(growth.since, second.scanned_at);
        assert!((300_000..500_000).contains(&growth.listed_change_bytes), "{growth:?}");
        assert_eq!(growth.unlisted_change_bytes, rest(&growth));
        assert_eq!(third.listed_bytes as i64 - second.listed_bytes as i64, growth.listed_change_bytes);

        // The saved listing has the same, without scanning.
        let saved = cached_at(&s.0, &opts, &index).unwrap();
        assert_eq!((saved.growth, saved.listed_bytes), (third.growth, third.listed_bytes));
    }

    #[test]
    fn an_index_saved_before_free_space_was_recorded_is_still_read() {
        let s = Scratch::new("growth-old-index");
        s.file(".npm/_cacache/blob", 200_000);
        let index = index_file(&s);
        saved_scan(&s, &small_floor());
        let mut raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&index).unwrap()).unwrap();
        for key in ["free_bytes", "swap_bytes", "growth"] {
            assert!(raw.as_object_mut().unwrap().remove(key).is_some(), "{key} is saved");
        }
        fs::write(&index, raw.to_string()).unwrap();

        let old = load_index(&index, &s.0).expect("read without them");
        assert_eq!((old.free_bytes, old.swap_bytes, old.growth), (None, None, None));
        let report = saved_scan(&s, &small_floor());
        assert_eq!(report.reused, 1, "and nothing is measured again because of it");
        assert_eq!(report.growth, None, "it recorded no free space to compare with");
        assert!(saved_scan(&s, &small_floor()).growth.is_some());
    }

    #[test]
    fn the_listing_and_the_json_carry_swap_growth_and_temp_folders() {
        let s = Scratch::new("render-extra");
        s.file("tmp/run-AbCdEf1/blob", 300_000);
        s.file("tmp/run-Zyxwvu2/blob", 300_000);
        s.file(".npm/_cacache/blob", 200_000);
        let mut report = survey_home(&s.0, &temp_opts(&s));
        const GB: u64 = 1 << 30;
        report.swap_bytes = Some(7 * GB);
        report.growth = Some(Growth::between(1_000, 8_200, (10 * GB, 7 * GB), (Some(GB), Some(GB)), 0));

        let text = report.render();
        let head: Vec<&str> = text.lines().take(5).collect();
        assert!(head[0].starts_with("Disk: "), "{text}");
        assert!(head[1].starts_with("Scanned 0 git repositories"), "{text}");
        assert_eq!(head[2], "Swap takes 7.0 GB of this disk. No deletion returns it; a restart does.");
        assert_eq!(
            head[3],
            "Since the previous scan (2 hours earlier): free space down 3.0 GB; what Guardian measures unchanged, swap unchanged, and 3.0 GB of new use is in neither."
        );
        assert_eq!(head[4], "");
        assert!(text.contains("Look before deleting\n"), "{text}");
        assert!(text.contains("  2 temp folders ("), "{text}");
        assert!(
            text.contains(&format!("             newest modified just now, oldest just now; {WARN_MANY}\n")),
            "{text}"
        );
        assert!(text.contains(&format!("$ {}\n", group_command("run-"))), "{text}");
        assert!(text.contains("\nFound: 0 MB that comes back on its own, 0 MB to look at first.\n"), "{text}");
        assert!(text.contains("\nTemp folders: 1 MB more, which Guardian deletes only when you pick them.\n"), "{text}");

        // A saved scan says the change with the scan it belongs to, not under the free
        // space of this moment.
        report.from_cache = true;
        let saved = report.render();
        let lines: Vec<&str> = saved.lines().take(6).collect();
        assert_eq!(lines[2], "Swap takes 7.0 GB of this disk. No deletion returns it; a restart does.");
        assert_eq!(lines[3], "");
        assert!(lines[4].starts_with("From the scan saved "), "{saved}");
        assert!(lines[5].starts_with("Between the last two saved scans (2 hours apart): free space down 3.0 GB;"), "{saved}");
        report.from_cache = false;

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["swap_bytes"], 7 * GB);
        assert_eq!(json["listed_bytes"], report.listed_bytes);
        assert_eq!(json["temp_bytes"], report.temp_bytes);
        assert_eq!(json["temp_freed_bytes"], report.temp_freed_bytes);
        assert_eq!(json["review_bytes"], 0, "temp folders are not counted as space to free");
        assert_eq!(json["growth"]["unlisted_change_bytes"], 3 * GB);
        assert_eq!(json["growth"]["free_change_bytes"], -3 * GB as i64);
        let temp = json["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["kind"] == "temp")
            .expect("a temp target");
        assert_eq!((&temp["safety"], &temp["deletable"], &temp["entry_count"]), (&"review".into(), &false.into(), &2.into()));
        assert!(temp["newest_modified"].is_u64() && temp["oldest_modified"].is_u64());
        let cache = json["targets"].as_array().unwrap().iter().find(|t| t["kind"] == "cache").unwrap();
        assert!(cache["entry_count"].is_null() && cache["newest_modified"].is_null());
        // Everything that was there before still is.
        for key in [
            "volume", "used_percent", "available_gb", "bundles", "targets", "unmeasured", "repos_scanned",
            "regenerates_bytes", "review_bytes", "regenerates_freed_bytes", "review_freed_bytes",
            "discovery_complete", "scanned_at", "from_cache", "reused", "outdated", "pending",
        ] {
            assert!(!json[key].is_null(), "{key}");
        }
        assert!(json["regenerates_bytes"].as_u64().unwrap() >= 200_000);
        for key in [
            "path", "display_path", "kind", "what", "cost", "remove", "safety", "bytes", "freed_bytes",
            "complete", "measured_at", "deletable", "saveable",
        ] {
            assert!(!temp[key].is_null(), "{key}");
        }

        // Nothing is said of swap that is not there, or of a change with nothing to compare.
        report.swap_bytes = Some(50 * 1024 * 1024);
        report.growth = None;
        let text = report.render();
        assert!(!text.contains("Swap takes") && !text.contains("Since the previous scan"), "{text}");
        report.swap_bytes = None;
        assert_eq!(serde_json::to_value(&report).unwrap()["swap_bytes"], serde_json::Value::Null);
    }
}
