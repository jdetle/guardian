//! What a disk fills with that no tool made: apps nobody opens any more, the data they
//! keep, and large files that have sat unread for months.
//!
//! Unlike build output these do not come back by themselves, and "unused" can only be
//! inferred. So several signs of use are read and the most recent one counts, something
//! with no history to go by is left out, and Guardian never deletes any of it: each row
//! carries a command that moves it to the Trash, or shows it in Finder.
//!
//! Large files are found by asking Spotlight, not by walking: `Desktop`, `Documents` and
//! `Downloads` are where they are, and listing those folders makes macOS ask the user for
//! permission. Only the metadata of what Spotlight names is read.

use super::*;

/// An app with no sign of use for this long is listed.
pub(super) const APP_DAYS: u64 = 30;
/// A large file with no sign of use for this long is listed.
pub(super) const FILE_DAYS: u64 = 90;
/// The smallest file asked about, whatever the size floor: below this there are too many.
const MIN_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// The size floor the index is filled to, so that a scan with a higher one (`--min-mb`)
/// does not leave the next listing short.
const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Longest any one command may take to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Folders macOS shows as a single document. What is in one is not a file of its own.
const PACKAGES: &[&str] = &[
    "app", "bundle", "framework", "photoslibrary", "imovielibrary", "fcpbundle", "logicx", "band",
    "musiclibrary", "tvlibrary", "sparsebundle", "xcarchive", "utm", "pvm", "vmwarevm",
];

/// Disk images and installers: once the app is installed, usually nothing needs them.
const INSTALLERS: &[&str] = &["dmg", "pkg", "mpkg", "xip"];

/// Libraries kept as ordinary folders: what is in one belongs to the app that manages it.
const MEDIA_LIBRARIES: &[&str] = &["Music/Music", "Music/iTunes", "Movies/TV"];

/// The apps, app data and files in `home` that show no sign of use, for the index.
/// `earlier` is what the scan before knew. Whatever cannot be told by `deadline` is left out.
pub(super) fn candidates<'a>(
    home: &Path,
    opts: &Options,
    listed: &[Candidate],
    earlier: impl Iterator<Item = &'a Candidate>,
    deadline: Instant,
) -> Vec<Candidate> {
    let now = SystemTime::now();
    let mut out = Vec::new();
    // Not knowing what is running, nothing can be said about any app.
    if let Some(programs) = running(deadline) {
        let paths = app_paths(home);
        out = app_candidates(installed_apps(&paths, deadline), home, &programs, now);
        let left: Vec<Candidate> = earlier
            .filter(|c| !out.iter().any(|o| o.path == c.path))
            .filter_map(|c| left_behind(c, &paths, &programs, now))
            .collect();
        out.extend(left);
    }
    let floor = opts.min_bytes.clamp(MIN_FILE_BYTES, MAX_FILE_BYTES);
    let files: Vec<PathBuf> = large_files(home, floor, deadline)
        .into_iter()
        .filter(|p| is_loose_file(p, home) && !listed.iter().any(|c| p.starts_with(&c.path)))
        // Spotlight can still name a file that has gone, and then answers for none of them.
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        .collect();
    // Without Spotlight's dates a file opened yesterday can look untouched, so list none.
    let opened = attribute(&files, "kMDItemLastUsedDate", deadline).unwrap_or_default();
    for (path, opened) in files.into_iter().zip(opened) {
        out.extend(file_candidate(path, opened.as_deref().and_then(spotlight_date), home, now));
    }
    out
}

/// An earlier scan's app data whose app has gone since, if it still shows no sign of use.
/// With the app no longer there to lead to it, this is the one place it is still known.
/// An app that was only moved or renamed still writes to its data, or runs.
fn left_behind(c: &Candidate, installed: &[PathBuf], programs: &[PathBuf], now: SystemTime) -> Option<Candidate> {
    let app = Path::new(c.repo.as_deref().filter(|_| c.kind == Kind::AppData)?);
    if !is_real_dir(&c.path) || fs::symlink_metadata(app).is_ok() {
        return None;
    }
    let name = app.file_name()?;
    if installed.iter().any(|p| p.file_name() == Some(name))
        || programs.iter().any(|p| p.iter().any(|part| part == name))
    {
        return None;
    }
    let used = newest(&[c.last_touch, newest_shallow(&c.path)])?;
    unused_for(used, now, APP_DAYS).then(|| Candidate {
        last_touch: Some(used),
        note: Some(ORPHANED.to_string()),
        ..c.clone()
    })
}

/// Said about app data once its app has gone.
const ORPHANED: &str =
    "its app is no longer installed; holds the settings and anything else that app saved, so check there is nothing you want";

fn blank(path: PathBuf, kind: Kind, what: String, note: String, used: SystemTime) -> Candidate {
    Candidate {
        path,
        kind,
        what,
        cost: String::new(),
        remove: None,
        safety: Safety::Review,
        repo: None,
        last_touch: Some(used),
        branch: None,
        note: Some(note),
        deletable: false,
        size: None,
        measured_at: None,
        needs_check: false,
        saveable: false,
    }
}

/// Untouched for `days` or more by `now`. A date in the future counts as in use.
fn unused_for(used: SystemTime, now: SystemTime, days: u64) -> bool {
    now.duration_since(used).is_ok_and(|age| age.as_secs() >= days * 86_400)
}

/// Whether the command line can move it to the Trash: this user owns it. An app installed
/// by an administrator or the App Store takes a password, which Finder asks for.
fn is_mine(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.uid() == unsafe { libc::geteuid() })
}

/// `trash` came with macOS 14; before that, Finder is the way.
fn trash(path: &Path, home: &Path) -> String {
    if cfg!(test) || Path::new("/usr/bin/trash").exists() {
        format!("trash {}", shell_path(path, home))
    } else {
        show_in_finder(path, home)
    }
}

fn show_in_finder(path: &Path, home: &Path) -> String {
    format!("open -R {}", shell_path(path, home))
}

/// What `cmd` prints, if it answers soon enough and before `deadline`.
fn ask(cmd: Command, deadline: Instant) -> Option<String> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then(|| output_of(cmd, left.min(ANSWER_TIMEOUT)))?
}

// --- apps ---

/// An installed app and what Spotlight knows of it.
#[derive(Clone, Debug, Default)]
struct App {
    path: PathBuf,
    id: Option<String>,
    /// When it was last opened, and when it was put (or updated) here.
    opened: Option<SystemTime>,
    added: Option<SystemTime>,
}

/// Apps in the two Applications folders and one level of folders inside them.
fn app_paths(home: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in [PathBuf::from("/Applications"), home.join("Applications")] {
        for path in folders_in(&root) {
            if has_extension(&path, &["app"]) {
                paths.push(path);
            } else {
                paths.extend(folders_in(&path).into_iter().filter(|p| has_extension(p, &["app"])));
            }
        }
    }
    paths
}

/// What Spotlight knows of the apps at `paths`. Empty when it has no record of any app
/// being opened: it is off, or was rebuilt, and an app without a record then says nothing.
fn installed_apps(paths: &[PathBuf], deadline: Instant) -> Vec<App> {
    let (Some(ids), Some(opened), Some(added)) = (
        attribute(paths, "kMDItemCFBundleIdentifier", deadline),
        attribute(paths, "kMDItemLastUsedDate", deadline),
        attribute(paths, "kMDItemDateAdded", deadline),
    ) else {
        return Vec::new();
    };
    if opened.iter().all(Option::is_none) {
        return Vec::new();
    }
    let date = |text: Option<String>| text.as_deref().and_then(spotlight_date);
    paths
        .iter()
        .cloned()
        .zip(ids)
        .zip(opened.into_iter().zip(added))
        .map(|((path, id), (opened, added))| App { path, id, opened: date(opened), added: date(added) })
        .collect()
}

/// The real folders directly in `dir`, by name.
fn folders_in(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(showable_name))
        .map(|e| e.path())
        .filter(|p| is_real_dir(p))
        .collect();
    found.sort();
    found
}

/// The folder an app keeps its data in, when it is named exactly as the app or its
/// identifier is. A near match could be another app's.
fn data_folder(app: &App, home: &Path) -> Option<PathBuf> {
    let support = home.join("Library/Application Support");
    let name = app.path.file_stem()?.to_str()?;
    [Some(name), app.id.as_deref()]
        .into_iter()
        .flatten()
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.'))
        .map(|n| support.join(n))
        .find(|p| is_real_dir(p))
}

/// The most recent sign that an app was used. Spotlight's record of it being opened is not
/// enough alone: it misses apps started at login and is lost when the index is rebuilt.
fn last_sign_of_use(app: &App, home: &Path) -> Option<SystemTime> {
    let mut signs = vec![app.opened, app.added];
    // Starting an app reads its program file.
    for program in fs::read_dir(app.path.join("Contents/MacOS")).into_iter().flatten().flatten() {
        signs.push(fs::symlink_metadata(program.path()).ok().and_then(|m| m.accessed().ok()));
    }
    let library = home.join("Library");
    if let Some(id) = &app.id {
        signs.push(mtime(&library.join(format!("Preferences/{id}.plist"))));
        signs.push(mtime(&library.join(format!("Saved Application State/{id}.savedState"))));
    }
    signs.push(data_folder(app, home).and_then(|dir| newest_shallow(&dir)));
    newest(&signs)
}

/// Whether the command-line developer tools are the ones inside this app.
fn holds_developer_tools(app: &Path) -> bool {
    fs::read_link("/var/db/xcode_select_link").is_ok_and(|tools| tools.starts_with(app))
}

/// `programs` are the paths of what is running now.
fn app_candidates(apps: Vec<App>, home: &Path, programs: &[PathBuf], now: SystemTime) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let (mut idle, mut kept) = (Vec::new(), HashSet::new());
    for app in apps {
        let used = last_sign_of_use(&app, home).filter(|t| unused_for(*t, now, APP_DAYS));
        match used {
            Some(used) if !programs.iter().any(|p| p.starts_with(&app.path)) => idle.push((app, used)),
            // Two apps (or two copies of one) can share a data folder: one in use keeps it.
            _ => kept.extend(data_folder(&app, home)),
        }
    }
    for (app, used) in idle {
        let name = app.path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let from_store = app.path.join("Contents/_MASReceipt").exists();
        let mut note = if from_store {
            "can be installed again from the App Store".to_string()
        } else {
            "can be downloaded again from its maker; keep any licence key".to_string()
        };
        if app.opened.is_none() {
            note.push_str("; macOS has no record of it being opened, so be sure you do not use it");
        }
        let remove = if holds_developer_tools(&app.path) {
            note.push_str("; git, cc and swift on this Mac run from inside it, so switch to the stand-alone tools before removing it");
            if Path::new("/Library/Developer/CommandLineTools/usr/bin").is_dir() {
                "sudo xcode-select --switch /Library/Developer/CommandLineTools".to_string()
            } else {
                "xcode-select --install".to_string()
            }
        } else if is_mine(&app.path) {
            trash(&app.path, home)
        } else {
            note.push_str("; drag it to the Trash in Finder, which asks for your password");
            show_in_finder(&app.path, home)
        };
        let data = data_folder(&app, home).filter(|d| !kept.contains(d) && !out.iter().any(|c| c.path == *d));
        if let Some(data) = data {
            let mut c = blank(
                data.clone(),
                Kind::AppData,
                format!("Data kept by {name}"),
                format!("settings and anything else {name} saved, such as history; not downloaded again, so remove it only if you are done with the app"),
                used,
            );
            c.remove = Some(trash(&data, home));
            c.repo = Some(app.path.clone());
            out.push(c);
        }
        let mut c = blank(app.path, Kind::App, format!("App: {name}"), note, used);
        c.remove = Some(remove);
        out.push(c);
    }
    out
}

/// The program file of everything running. `None` when `ps` did not say.
fn running(deadline: Instant) -> Option<Vec<PathBuf>> {
    let mut ps = Command::new("/bin/ps");
    ps.args(["-axo", "comm="]);
    let listed = ask(ps, deadline)?;
    Some(listed.lines().map(|l| PathBuf::from(l.trim())).collect())
}

// --- files ---

fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| wanted.iter().any(|w| e.eq_ignore_ascii_case(w)))
}

/// Files under `home` of `floor` bytes or more, as Spotlight has them.
fn large_files(home: &Path, floor: u64, deadline: Instant) -> Vec<PathBuf> {
    let mut find = Command::new("/usr/bin/mdfind");
    find.arg("-0").arg("-onlyin").arg(home).arg(format!("kMDItemFSSize >= {floor}"));
    let found = ask(find, deadline).unwrap_or_default();
    found.split('\0').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
}

/// iCloud Drive's files, inside the otherwise skipped `Library`.
const ICLOUD: &str = "Library/Mobile Documents";

/// Whether a file is one the user put somewhere, and not part of something larger: an
/// app's own data, a hidden folder's, a project's, or a package's.
fn is_loose_file(path: &Path, home: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(home) else {
        return false;
    };
    if rel.starts_with("Library") && !rel.starts_with(ICLOUD) {
        return false;
    }
    if MEDIA_LIBRARIES.iter().any(|dir| rel.starts_with(dir)) {
        return false;
    }
    let plain = rel.components().all(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| !name.starts_with('.') && name != "node_modules" && showable_name(name))
    });
    let inside = |dir: &Path| {
        has_extension(dir, PACKAGES) || fs::symlink_metadata(dir.join(".git")).is_ok()
    };
    plain && !path.ancestors().skip(1).take_while(|dir| *dir != home).any(inside)
}

/// True for a file whose content is only in iCloud: it shows a size and takes no space.
fn is_only_in_cloud(meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as _;
        const SF_DATALESS: u32 = 0x4000_0000;
        if meta.st_flags() & SF_DATALESS != 0 {
            return true;
        }
    }
    meta.blocks() == 0
}

fn file_candidate(path: PathBuf, opened: Option<SystemTime>, home: &Path, now: SystemTime) -> Option<Candidate> {
    let meta = fs::symlink_metadata(&path).ok().filter(|m| m.is_file())?;
    if is_only_in_cloud(&meta) {
        return None;
    }
    // Reading a file does not always move its access time, so what Spotlight saw counts too.
    let used = newest(&[opened, meta.accessed().ok(), meta.modified().ok(), meta.created().ok()])?;
    let in_icloud = path.starts_with(home.join(ICLOUD));
    let installer = has_extension(&path, INSTALLERS) && path.starts_with(home.join("Downloads"));
    if !unused_for(used, now, if installer { OLD_DAYS } else { FILE_DAYS }) {
        return None;
    }
    let (what, note, remove) = if in_icloud {
        (
            "Large file in iCloud Drive",
            "in Finder, right-click it and choose Remove Download: it stays in iCloud and comes back when opened",
            show_in_finder(&path, home),
        )
    } else if installer {
        (
            "Downloaded installer",
            "not needed once what it installs is installed; can usually be downloaded again",
            trash(&path, home),
        )
    } else {
        (
            "Large file",
            "nothing here says it is saved elsewhere: copy it to another disk or to cloud storage first",
            show_in_finder(&path, home),
        )
    };
    let mut c = blank(path, Kind::File, what.to_string(), note.to_string(), used);
    c.remove = Some(remove);
    Some(c)
}

// --- Spotlight ---

/// One Spotlight attribute of each of `paths`, in their order. `None` when Spotlight did
/// not answer for every one of them: which answer is whose is then not known.
fn attribute(paths: &[PathBuf], name: &str, deadline: Instant) -> Option<Vec<Option<String>>> {
    let mut all = Vec::new();
    for some in paths.chunks(200) {
        let mut mdls = Command::new("/usr/bin/mdls");
        mdls.args(["-raw", "-name", name]).args(some);
        all.extend(raw_values(&ask(mdls, deadline)?, some.len())?);
    }
    Some(all)
}

/// What `mdls -raw` prints for `count` files: values with a NUL between them, `(null)`
/// for none.
fn raw_values(text: &str, count: usize) -> Option<Vec<Option<String>>> {
    let values: Vec<Option<String>> = text
        .trim_end_matches('\0')
        .split('\0')
        .map(|v| v.trim())
        .map(|v| (v != "(null)" && !v.is_empty()).then(|| v.to_string()))
        .collect();
    (values.len() == count).then_some(values)
}

/// A date as Spotlight prints it: `2026-09-23 17:07:03 +0000`.
fn spotlight_date(text: &str) -> Option<SystemTime> {
    let at = chrono::DateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S %z").ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(at.timestamp()).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("guardian-unused-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(fs::canonicalize(dir).unwrap())
        }

        /// A file with something in it, on disk.
        fn file(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, vec![7u8; 64 * 1024]).unwrap();
            path
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Everything a test makes was used just now; it is judged from this many days on.
    fn in_days(days: u64) -> SystemTime {
        SystemTime::now() + Duration::from_secs(days * 86_400 + 60)
    }

    fn app(home: &Home, name: &str) -> App {
        home.file(&format!("Applications/{name}.app/Contents/MacOS/{name}"));
        App {
            path: home.0.join(format!("Applications/{name}.app")),
            id: Some(format!("com.example.{name}")),
            ..App::default()
        }
    }

    #[test]
    fn an_app_with_no_sign_of_use_is_listed_with_its_data() {
        let home = Home::new("app");
        let old = app(&home, "Sketchy");
        home.file("Library/Application Support/Sketchy/history.db");
        home.file("Library/Application Support/Sketchy Pro/history.db");
        let found = app_candidates(vec![old.clone()], &home.0, &[], in_days(APP_DAYS));
        let paths: Vec<_> = found.iter().map(|c| c.path.clone()).collect();
        assert_eq!(paths, [home.0.join("Library/Application Support/Sketchy"), old.path.clone()]);
        assert_eq!(found[1].remove.as_deref(), Some("trash ~/Applications/Sketchy.app"));
        assert!(found.iter().all(|c| !c.deletable && c.safety == Safety::Review));
        assert!(app_candidates(vec![old], &home.0, &[], in_days(APP_DAYS - 1)).is_empty());
    }

    #[test]
    fn any_recent_sign_of_use_keeps_an_app_off_the_list() {
        let home = Home::new("signs");
        let now = in_days(100);
        let quiet = app(&home, "Quiet");
        assert_eq!(app_candidates(vec![quiet.clone()], &home.0, &[], now).len(), 1);

        let program = quiet.path.join("Contents/MacOS/Quiet");
        assert!(app_candidates(vec![quiet.clone()], &home.0, &[program], now).is_empty(), "running");
        // A neighbour whose name only starts the same is another app.
        let other = home.0.join("Applications/Quiet.app2/Contents/MacOS/x");
        assert_eq!(app_candidates(vec![quiet.clone()], &home.0, &[other], now).len(), 1);

        let opened = App { opened: Some(now - Duration::from_secs(86_400)), ..quiet.clone() };
        assert!(app_candidates(vec![opened], &home.0, &[], now).is_empty(), "opened");
        let added = App { added: Some(now - Duration::from_secs(86_400)), ..quiet.clone() };
        assert!(app_candidates(vec![added], &home.0, &[], now).is_empty(), "just installed");

        let settings = home.file("Library/Preferences/com.example.Quiet.plist");
        let file = fs::File::options().write(true).open(settings).unwrap();
        file.set_modified(now - Duration::from_secs(86_400)).unwrap();
        assert!(app_candidates(vec![quiet], &home.0, &[], now).is_empty(), "settings written");
    }

    #[test]
    fn data_two_apps_share_is_kept_while_one_is_in_use_and_listed_once() {
        let home = Home::new("shared");
        let data = home.file("Library/Application Support/Twin/a.db").parent().unwrap().to_path_buf();
        let (one, mut two) = (app(&home, "Twin"), app(&home, "Twin"));
        let program = home.file("Applications/Old/Twin.app/Contents/MacOS/Twin");
        two.path = home.0.join("Applications/Old/Twin.app");
        let rows = |programs: &[PathBuf]| {
            app_candidates(vec![one.clone(), two.clone()], &home.0, programs, in_days(100))
                .iter()
                .filter(|c| c.path == data)
                .count()
        };
        assert_eq!(rows(&[]), 1);
        assert_eq!(rows(&[program]), 0);
    }

    #[test]
    fn data_left_by_an_app_is_listed_only_if_the_app_is_gone_and_the_data_idle() {
        let home = Home::new("left");
        let old = app(&home, "Gone");
        home.file("Library/Application Support/Gone/a.db");
        let now = in_days(APP_DAYS);
        let data = app_candidates(vec![old.clone()], &home.0, &[], now).remove(0);
        assert_eq!(data.kind, Kind::AppData);
        assert!(left_behind(&data, &[], &[], now).is_none(), "still installed");
        fs::remove_dir_all(&old.path).unwrap();
        let kept = left_behind(&data, &[], &[], now).expect("kept");
        assert!(kept.note.unwrap().contains("no longer installed"));
        let moved = home.0.join("Applications/Tools/Gone.app");
        assert!(left_behind(&data, &[moved.clone()], &[], now).is_none(), "moved");
        let program = moved.join("Contents/MacOS/Gone");
        assert!(left_behind(&data, &[], &[program], now).is_none(), "running elsewhere");
        let earlier = in_days(APP_DAYS - 1);
        assert!(left_behind(&data, &[], &[], earlier).is_none(), "data written since");
    }

    #[test]
    fn nothing_is_asked_once_time_is_up() {
        assert!(running(Instant::now()).is_none());
        assert!(running(Instant::now() + Duration::from_secs(10)).is_some_and(|p| !p.is_empty()));
    }

    #[test]
    fn a_large_file_is_listed_only_after_months_and_says_to_copy_it() {
        let home = Home::new("file");
        let film = home.file("Movies/holiday film.mov");
        assert!(file_candidate(film.clone(), None, &home.0, in_days(FILE_DAYS - 1)).is_none());
        let now = in_days(FILE_DAYS);
        let c = file_candidate(film.clone(), None, &home.0, now).unwrap();
        assert!(c.note.unwrap().contains("copy it to another disk"));
        assert_eq!(c.remove.as_deref(), Some("open -R \"$HOME/Movies/holiday film.mov\""));
        assert!(file_candidate(film, Some(now), &home.0, now).is_none(), "opened today");
    }

    #[test]
    fn installers_and_icloud_files_have_their_own_way_out() {
        let home = Home::new("kinds");
        let now = in_days(OLD_DAYS);
        let dmg = home.file("Downloads/Tool-1.0.DMG");
        let c = file_candidate(dmg, None, &home.0, now).unwrap();
        assert_eq!((c.what.as_str(), c.remove.as_deref()), ("Downloaded installer", Some("trash ~/Downloads/Tool-1.0.DMG")));
        // Elsewhere a disk image may be the user's own.
        let vault = home.file("Documents/vault.dmg");
        assert!(file_candidate(vault, None, &home.0, now).is_none());
        let cloud = home.file("Library/Mobile Documents/com~apple~CloudDocs/talk.mov");
        let c = file_candidate(cloud, None, &home.0, in_days(FILE_DAYS)).unwrap();
        assert!(c.note.unwrap().contains("Remove Download"));
    }

    #[test]
    fn a_file_that_takes_no_space_here_is_not_listed() {
        let home = Home::new("cloud");
        let path = home.0.join("evicted.mov");
        fs::File::create(&path).unwrap().set_len(1 << 30).unwrap();
        assert!(file_candidate(path, None, &home.0, in_days(400)).is_none());
    }

    #[test]
    fn files_that_belong_to_something_are_not_loose() {
        let home = Home::new("loose");
        home.file("code/app/.git/HEAD");
        let loose = |rel: &str| is_loose_file(&home.0.join(rel), &home.0);
        assert!(loose("Downloads/a.zip"));
        assert!(loose("Library/Mobile Documents/com~apple~CloudDocs/a.mov"));
        for part in [
            "code/app/assets/a.mp4",
            "Library/Application Support/X/a.db",
            ".cache/a.bin",
            "Desktop/work/node_modules/x/a.node",
            "Pictures/Photos.photoslibrary/originals/a.heic",
            "Music/Music/Media.localized/a.m4a",
        ] {
            assert!(!loose(part), "{part}");
        }
        assert!(!is_loose_file(Path::new("/elsewhere/a.zip"), &home.0));
    }

    #[test]
    fn spotlight_answers_are_read_only_when_there_is_one_for_each() {
        let two = raw_values("(null)\u{0}2026-09-23 17:07:03 +0000", 2).unwrap();
        assert_eq!(two[0], None);
        assert_eq!(spotlight_date(two[1].as_deref().unwrap()).map(unix_secs), Some(1_790_183_223));
        assert!(raw_values("(null)", 2).is_none());
        assert!(spotlight_date("yesterday").is_none());
    }
}
