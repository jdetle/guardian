//! Deleting what an ordinary delete keeps: a worktree with unsaved work, temp files, caches
//! that have a cleaner of their own. Only ever for something a person picked by name, after
//! they were told what goes with it: [`plan_force`] says what would be lost and gives an id
//! for exactly that state, and [`force_delete`] refuses if the id no longer matches.

use super::*;
use std::hash::{Hash, Hasher};

/// What deleting something would take, worked out from what is on disk now.
#[derive(Clone, Debug, Serialize)]
pub struct ForcePlan {
    /// True when an ordinary delete keeps it, and only a forced one removes it.
    pub needs_force: bool,
    /// What would be lost, in words; empty when nothing but what comes back.
    pub loses: Vec<String>,
    /// Stands for the state `loses` was read from.
    pub id: String,
}

#[derive(Debug)]
enum How {
    /// An ordinary delete does it.
    Ordinary,
    /// `git worktree remove --force --force`: with uncommitted work, and locked ones too.
    Worktree { main: PathBuf },
    /// Remove these files and folders. Real paths, never symlinks.
    Entries(Vec<PathBuf>),
    /// Run these, in order; the last one has to succeed.
    Commands(&'static [&'static [&'static str]]),
}

struct Decided {
    how: How,
    loses: Vec<String>,
    id: String,
}

/// Caches an ordinary delete leaves to their own tool: (relative path, what is lost).
const CACHE_LOSES: &[(&str, &str)] = &[
    ("Library/Developer/CoreSimulator/Devices", "every iOS Simulator device, with the apps and data in it"),
    ("Library/Developer/Xcode/Archives", "every archived build, and with them the symbols that make crash reports from those builds readable"),
    (".rustup/toolchains", "every Rust toolchain: cargo and rustc stop working until you run rustup toolchain install stable"),
    ("Library/Containers/com.docker.docker/Data/vms", "every Docker image, container and volume, including any database kept in a volume"),
    (".ollama/models", "every downloaded Ollama model"),
    (".cache/huggingface", "every downloaded Hugging Face model and dataset (your sign-in is kept)"),
    (".Trash", "everything in the Trash, for good"),
];

/// Left in place when `.cache/huggingface` is emptied: the sign-in.
const HUGGINGFACE_KEEP: &[&str] = &["token", "stored_tokens"];

fn hashed(parts: impl Hash) -> String {
    // Fixed keys: the same state gives the same id in the next process.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// What `path` may never be: the home folder, or anything that holds it.
fn holds_home(path: &Path, home: &Path) -> bool {
    let real_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    home.starts_with(path) || real_home.starts_with(path)
}

/// Everything removing this worktree would lose, not only the first thing that keeps it.
fn worktree_loses(wt: &Linked) -> (Vec<String>, String) {
    let mut loses = Vec::new();
    let mut seen: Vec<(String, u64, i64, i64)> = Vec::new();
    if wt.locked {
        loses.push("it is locked with git worktree lock".to_string());
    }
    let status = git(
        &wt.path,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            "--ignored=traditional",
            "--ignore-submodules=none",
        ],
    );
    match &status {
        None => loses.push("git could not say what is unsaved in it, so any uncommitted work goes too".to_string()),
        Some(status) => {
            let changes = save::parse_status(status);
            let dirty: Vec<&str> = changes.iter().filter(|c| !c.ignored).map(|c| c.path.as_str()).collect();
            if !dirty.is_empty() {
                let shown = dirty.iter().take(5).copied().collect::<Vec<_>>().join(", ");
                let more = dirty.len().saturating_sub(5);
                loses.push(format!(
                    "{} uncommitted or untracked file{}: {shown}{}",
                    dirty.len(),
                    if dirty.len() == 1 { "" } else { "s" },
                    if more > 0 { format!(" and {more} more") } else { String::new() }
                ));
            }
            let mut kept_nowhere = Vec::new();
            for c in &changes {
                let rel = c.path.trim_end_matches('/');
                let full = wt.path.join(rel);
                // An edit to a file already listed changes its size or time, not the listing.
                if let Ok(m) = fs::symlink_metadata(&full) {
                    if !c.ignored {
                        seen.push((c.path.clone(), m.len(), m.mtime(), m.mtime_nsec()));
                    }
                }
                let regenerates = c.ignored && ignored_path_regenerates(&wt.path, rel);
                if c.ignored && !regenerates {
                    kept_nowhere.push(rel);
                }
                let nested = if regenerates {
                    nested_checkout(&full, 2, false)
                } else {
                    nested_checkout(&full, 6, true)
                };
                match nested {
                    Nested::None => {}
                    Nested::Checkout(inner) => loses.push(format!(
                        "another git checkout inside it, with any unsaved work of its own: {}",
                        inner.strip_prefix(&wt.path).unwrap_or(&inner).display()
                    )),
                    Nested::TooLarge => {
                        loses.push(format!("{rel}, which is too large to search for other git checkouts"))
                    }
                }
            }
            if !kept_nowhere.is_empty() {
                let shown = kept_nowhere.iter().take(5).copied().collect::<Vec<_>>().join(", ");
                let more = kept_nowhere.len().saturating_sub(5);
                loses.push(format!(
                    "files git ignores and keeps no copy of: {shown}{}",
                    if more > 0 { format!(" and {more} more") } else { String::new() }
                ));
            }
        }
    }
    match git(&wt.path, &["ls-files", "-v"]) {
        Some(flags)
            if flags
                .lines()
                .any(|l| l.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase())) =>
        {
            loses.push("any edits to files hidden from git status (skip-worktree or assume-unchanged)".to_string());
        }
        _ => {}
    }
    if wt.branch.is_none() {
        let unique = git(
            &wt.path,
            &["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"],
        )
        .and_then(|s| s.trim().parse::<u64>().ok());
        match unique {
            Some(0) => {}
            Some(n) => loses.push(format!("{n} commit{} on no branch", if n == 1 { "" } else { "s" })),
            None => loses.push("any commits made here that are on no branch".to_string()),
        }
    }
    let head = git(&wt.path, &["rev-parse", "HEAD"]);
    let id = hashed((&wt.path, &status, &head, &seen, &loses));
    (loses, id)
}

/// The temp entries `path` stands for: itself, or for a shared name ending in `*` every
/// entry listed under it. `None` when it is not at the top level of a temp folder.
fn temp_entries(path: &Path, home: &Path, roots: &[PathBuf]) -> Option<Vec<PathBuf>> {
    use std::os::unix::ffi::OsStrExt;
    let parent = path.parent()?;
    let root = roots.iter().find(|r| r.as_path() == parent)?;
    let name = path.file_name()?.as_bytes();
    // The same rules as the listing: this user's real files and folders, never a symlink.
    let all = temp_candidates(std::slice::from_ref(root), home, &[]);
    let mut found: Vec<PathBuf> = if fs::symlink_metadata(path).is_ok() {
        all.into_iter().map(|c| c.path).filter(|p| p == path).collect()
    } else {
        let prefix = name.strip_suffix(b"*")?;
        all.into_iter()
            .map(|c| c.path)
            .filter(|p| {
                let name = p.file_name().map_or(&[][..], |n| n.as_bytes());
                name.starts_with(prefix) && random_ending(name).is_some_and(|at| at <= prefix.len())
            })
            // A linked worktree is listed as one, on a line of its own.
            .filter(|p| !fs::symlink_metadata(p.join(".git")).is_ok_and(|m| m.is_file()))
            .collect()
    };
    found.retain(|p| !holds_home(p, home));
    found.sort();
    Some(found)
}

/// True when anything in `path` was modified in the last day. Gives up, saying no, after
/// looking at a good many: it is a warning, not a check.
fn modified_today(path: &Path) -> bool {
    let recent = |m: &fs::Metadata| {
        m.modified()
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_none_or(|age| age < Duration::from_secs(86_400))
    };
    let mut stack = vec![path.to_path_buf()];
    let mut looked = 0;
    while let Some(next) = stack.pop() {
        looked += 1;
        if looked > 20_000 {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(&next) else {
            continue;
        };
        if recent(&meta) {
            return true;
        }
        if meta.is_dir() {
            stack.extend(fs::read_dir(&next).into_iter().flatten().flatten().map(|e| e.path()));
        }
    }
    false
}

fn docker_running() -> bool {
    // Anything but a clear "no such process" counts as running.
    Command::new("/usr/bin/pgrep")
        .args(["-f", r"com\.docker\.(backend|virtualization)"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_or(true, |s| s.code() != Some(1))
}

fn decide(path: &Path, home: &Path, roots: &[PathBuf]) -> Result<Decided, String> {
    let decided = |how: How, loses: Vec<String>| {
        let id = hashed((path, format!("{how:?}"), &loses));
        Ok(Decided { how, loses, id })
    };
    if !path.is_absolute() {
        return Err("not an absolute path".to_string());
    }
    if holds_home(path, home) {
        return Err("it holds your home directory".to_string());
    }

    // A linked worktree, wherever it is: git itself vouches for what it is.
    let is_dir = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    let common = (is_dir && fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_file()))
        .then(|| git(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"]));
    let in_temp = path.parent().is_some_and(|p| roots.iter().any(|r| r == p));
    // One left in a temp folder after its repository was deleted is a temp folder like any
    // other.
    if let Some(common) = common.filter(|c| c.is_some() || !in_temp) {
        let common = common.ok_or("git could not identify the repository this worktree belongs to")?;
        let common = PathBuf::from(common.trim());
        let main = common.parent().ok_or("git reported no main checkout")?.to_path_buf();
        let real = fs::canonicalize(path).map_err(|e| e.to_string())?;
        let linked = linked_worktrees(&main)
            .into_iter()
            .find(|w| fs::canonicalize(&w.path).is_ok_and(|p| p == real))
            .ok_or("git does not list it as a linked worktree (a submodule is not deleted)")?;
        if fs::canonicalize(&common).map_or(true, |c| c.starts_with(&real)) {
            return Err("the repository it belongs to is inside it".to_string());
        }
        let (loses, id) = worktree_loses(&linked);
        let how = match plan_delete(path, home) {
            Ok(_) => How::Ordinary,
            Err(_) => How::Worktree { main },
        };
        return Ok(Decided { how, loses, id });
    }

    if plan_delete(path, home).is_ok() {
        return decided(How::Ordinary, Vec::new());
    }

    if let Some((rel, _, cost, ..)) = KNOWN.iter().find(|(rel, ..)| home.join(rel) == path) {
        let loses = CACHE_LOSES
            .iter()
            .find(|(known, _)| known == rel)
            .map_or_else(|| format!("nothing for good: {cost}"), |(_, text)| text.to_string());
        let how = match *rel {
            ".Trash" => How::Commands(&[&[
                "/usr/bin/osascript",
                "-e",
                "tell application \"Finder\" to empty trash",
            ]]),
            "Library/Developer/CoreSimulator/Devices" => How::Commands(&[
                &["/usr/bin/xcrun", "simctl", "shutdown", "all"],
                &["/usr/bin/xcrun", "simctl", "delete", "all"],
            ]),
            ".cache/huggingface" => {
                let real = guard_path(path, home)?;
                let mut entries: Vec<PathBuf> = fs::read_dir(&real)
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .filter(|e| !HUGGINGFACE_KEEP.iter().any(|k| e.file_name() == *k))
                    .map(|e| e.path())
                    .collect();
                entries.sort();
                How::Entries(entries)
            }
            rel => {
                if rel.contains("com.docker.docker") && docker_running() {
                    return Err("Docker is running and using it: quit Docker Desktop first (or, to keep volumes, run docker system prune -a)".to_string());
                }
                How::Entries(vec![guard_path(path, home)?])
            }
        };
        return decided(how, vec![loses]);
    }

    if let Some(entries) = temp_entries(path, home, roots) {
        if entries.is_empty() {
            return Err("it no longer exists".to_string());
        }
        let mut loses = Vec::new();
        let recent = entries.iter().filter(|p| modified_today(p)).count();
        if recent > 0 {
            loses.push(if entries.len() == 1 {
                "it changed in the last day, so something still running may be using it".to_string()
            } else {
                format!("{recent} of {} changed in the last day, so something still running may be using them", entries.len())
            });
        }
        for entry in entries.iter().filter(|p| p.is_dir()) {
            let checkout = if fs::symlink_metadata(entry.join(".git")).is_ok() {
                Some(entry.clone())
            } else if let Nested::Checkout(inner) = nested_checkout(entry, 6, false) {
                Some(inner)
            } else {
                None
            };
            if let Some(inner) = checkout {
                loses.push(format!(
                    "a git checkout, with any work in it saved nowhere else: {}",
                    inner.strip_prefix(path.parent().unwrap_or(path)).unwrap_or(&inner).display()
                ));
            }
        }
        return decided(How::Entries(entries), loses);
    }

    // A build or dependency folder an ordinary delete keeps.
    let why = plan_delete(path, home).err().unwrap_or_default();
    let real = guard_path(path, home)?;
    let known = path
        .parent()
        .zip(path.file_name().and_then(|n| n.to_str()))
        .is_some_and(|(parent, name)| classify_project_dir(parent, name).is_some());
    if !known {
        return Err(why);
    }
    decided(How::Entries(vec![real]), vec![format!("what kept it until now: {why}")])
}

/// Remove a file, or a folder and what is in it. Go keeps its module cache read-only, which
/// stops a plain delete: those folders are made writable and it is tried once more.
fn remove(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return fs::remove_file(path).map_err(|e| e.to_string());
    }
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            make_writable(path);
            fs::remove_dir_all(path).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

fn make_writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(meta.permissions().mode() | 0o700));
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        make_writable(&entry.path());
    }
}

fn run_commands(commands: &[&[&str]]) -> Result<(), String> {
    let mut last = Ok(());
    for command in commands {
        let output = Command::new(command[0])
            .args(&command[1..])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{} did not run: {e}", command[0]))?;
        last = if output.status.success() {
            Ok(())
        } else {
            let why = String::from_utf8_lossy(&output.stderr);
            Err(why.split_whitespace().collect::<Vec<_>>().join(" "))
        };
    }
    last
}

/// What deleting `path` would lose, and whether it takes a forced delete. Changes nothing.
pub fn plan_force(path: &Path, home: &Path, roots: &[PathBuf]) -> Result<ForcePlan, String> {
    let d = decide(path, home, roots)?;
    Ok(ForcePlan {
        needs_force: !matches!(d.how, How::Ordinary),
        loses: d.loses,
        id: d.id,
    })
}

/// Delete `path` even though an ordinary delete keeps it, if it is still as it was when
/// [`plan_force`] gave `id`.
pub fn force_delete(path: &Path, home: &Path, roots: &[PathBuf], id: &str) -> Result<Deleted, String> {
    const CHANGED: &str = "it has changed since you were asked; look again before deleting it";
    let before = decide(path, home, roots)?;
    if before.id != id {
        return Err(CHANGED.to_string());
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let size = |p: &Path| dir_size(p, deadline, &HashMap::new()).freed;
    let freed_bytes = match &before.how {
        How::Entries(entries) => entries.iter().map(|p| size(p)).sum(),
        _ => size(path),
    };
    // Measuring takes a while: look once more, and delete at once.
    let now = decide(path, home, roots)?;
    if now.id != id {
        return Err(CHANGED.to_string());
    }
    match now.how {
        How::Ordinary => return delete_target(path, home),
        How::Worktree { main } => {
            let output = git_command(&main)
                .args(["worktree", "remove", "--force", "--force"])
                .arg(path)
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                let why = String::from_utf8_lossy(&output.stderr);
                return Err(why.split_whitespace().collect::<Vec<_>>().join(" "));
            }
        }
        How::Entries(entries) => {
            let failed: Vec<String> = entries
                .iter()
                .filter_map(|p| remove(p).err().map(|why| format!("{}: {why}", p.display())))
                .collect();
            if let Some(first) = failed.first() {
                return Err(format!("{} of {} could not be deleted; {first}", failed.len(), entries.len()));
            }
        }
        How::Commands(commands) => run_commands(commands)?,
    }
    Ok(Deleted {
        path: path.to_path_buf(),
        freed_bytes,
    })
}
