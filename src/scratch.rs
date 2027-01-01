//! Per-command disposable storage. There is deliberately no "adopt this path"
//! or age-based reaper: a path from a previous process isn't proof of ownership.
use std::ffi::{CString, OsString};
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(crate) struct Scratch {
    path: PathBuf,
    // Hold the original inode throughout the command, including final checks.
    dir: File,
}

impl Scratch {
    pub(crate) fn new() -> io::Result<Self> {
        let base = crate::config::guardian_dir().join("scratch");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&base)?;
        let meta = fs::symlink_metadata(&base)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "expected private Guardian scratch directory",
            ));
        }
        let template = base.canonicalize()?.join("run-XXXXXXXX");
        let mut bytes = CString::new(template.as_os_str().as_bytes())?.into_bytes_with_nul();
        // mkdtemp creates a fresh directory atomically with mode 0700.
        if unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        bytes.pop();
        let path = PathBuf::from(OsString::from_vec(bytes));
        Ok(Self {
            dir: File::open(&path)?,
            path,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn original(&self) -> io::Result<bool> {
        let now = fs::symlink_metadata(&self.path)?;
        let held = self.dir.metadata()?;
        Ok(now.is_dir()
            && now.dev() == held.dev()
            && now.ino() == held.ino()
            && now.mode() & 0o077 == 0
            && self.path.canonicalize()? == self.path)
    }

    fn idle(&self) -> io::Result<bool> {
        // Require a positive observation of our own descriptor. Include cwd and
        // mapped files and avoid traversing an untrusted tree with lsof +D.
        let out = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-F0pn"])
            .output()?;
        if !out.status.success() || !out.stderr.is_empty() {
            return Ok(false);
        }
        let own = format!("p{}", std::process::id());
        let mut ours = false;
        let mut seen = false;
        for field in out.stdout.split(|&b| b == 0) {
            let field = field.strip_prefix(b"\n").unwrap_or(field);
            if field.starts_with(b"p") {
                ours = field == own.as_bytes();
            }
            if let Some(name) = field.strip_prefix(b"n") {
                let path = Path::new(std::ffi::OsStr::from_bytes(name));
                if ours && path == self.path {
                    seen = true;
                } else if path.starts_with(&self.path) {
                    return Ok(false);
                }
            }
        }
        Ok(seen)
    }

    fn cleanup(&self, group: i32) -> io::Result<()> {
        if !self.original()? {
            return Err(io::Error::other("directory changed"));
        }
        if group <= 0
            || unsafe { libc::kill(-group, 0) } == 0
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        {
            return Err(io::Error::other("job group may still be active"));
        }
        if !self.idle()? || !self.original()? {
            return Err(io::Error::other("could not verify exclusive use"));
        }
        check_tree(&self.path, self.dir.metadata()?.dev())?;
        if !self.original()? {
            return Err(io::Error::other("directory changed"));
        }
        fs::remove_dir_all(&self.path)
    }

    pub(crate) fn finish(self, group: i32, success: bool) {
        let result = if success {
            self.cleanup(group)
        } else {
            Err(io::Error::other("command failed"))
        };
        if let Err(e) = result {
            eprintln!("Guardian kept {} ({e})", self.path.display());
        }
    }
}

fn check_tree(path: &Path, device: u64) -> io::Result<()> {
    let mut pending = vec![path.to_owned()];
    while let Some(at) = pending.pop() {
        for item in fs::read_dir(at)? {
            let entry = item?;
            let meta = entry.metadata()?;
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if meta.dev() != device
                || meta.uid() != unsafe { libc::geteuid() }
                || !(meta.is_dir() || meta.is_file() && meta.nlink() == 1)
                || matches!(
                    name.as_str(),
                    ".keep"
                        | "cachedir.tag"
                        | "cache"
                        | ".git"
                        | ".hg"
                        | ".svn"
                        | ".ssh"
                        | ".aws"
                        | ".cache"
                        | ".cargo"
                        | ".npm"
                        | ".bun"
                        | "node_modules"
                        | ".venv"
                        | "credentials"
                        | "id_rsa"
                        | "id_ed25519"
                )
                || name.starts_with(".env")
                || [
                    ".db", ".sqlite", ".sqlite3", ".key", ".pem", ".p12", ".dump", ".age", ".rs",
                    ".swift", ".py", ".ts", ".tsx", ".patch", ".diff",
                ]
                .iter()
                .any(|ext| name.ends_with(ext))
            {
                return Err(io::Error::other("protected, linked or unexpected contents"));
            }
            if meta.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> Result<i32, String> {
    let (program, args) = args.split_first().ok_or("missing scratch command")?;
    let scratch = Scratch::new().map_err(|e| e.to_string())?;
    eprintln!("Guardian scratch: {}", scratch.path.display());
    let mut child = Command::new(program)
        .args(args)
        .env("GUARDIAN_SCRATCH", scratch.path())
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start command: {e}"))?;
    let pid = child.id() as i32;
    let status = child.wait().map_err(|e| e.to_string())?;
    scratch.finish(pid, status.success());
    Ok(status.code().unwrap_or(1))
}
