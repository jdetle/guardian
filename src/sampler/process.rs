use std::mem;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub total_count: u32,
    pub max_proc_per_uid: u32,
    pub cursor_process_count: u32,
}

impl ProcessInfo {
    pub fn sample() -> Option<Self> {
        let total = count_user_processes()?;
        let max = max_proc_per_uid()?;
        let cursor = count_processes_by_name("Cursor");

        Some(Self {
            total_count: total,
            max_proc_per_uid: max,
            cursor_process_count: cursor,
        })
    }

    pub fn usage_ratio(&self) -> f64 {
        if self.max_proc_per_uid == 0 {
            return 0.0;
        }
        self.total_count as f64 / self.max_proc_per_uid as f64
    }
}

fn count_user_processes() -> Option<u32> {
    let uid = unsafe { libc::getuid() };
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_UID, uid as i32];
    let mut size: usize = 0;

    let ret = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ret != 0 || size == 0 {
        return None;
    }

    // kinfo_proc is 648 bytes on macOS arm64 / 648 on x86_64
    const KINFO_PROC_SIZE: usize = 648;
    let count = size / KINFO_PROC_SIZE;
    Some(count as u32)
}

fn max_proc_per_uid() -> Option<u32> {
    let mut value: i32 = 0;
    let mut len = mem::size_of::<i32>();
    let name = b"kern.maxprocperuid\0";
    let ret = unsafe {
        libc::sysctlbyname(
            name.as_ptr() as *const libc::c_char,
            &mut value as *mut i32 as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ret == 0 {
        Some(value as u32)
    } else {
        None
    }
}

/// Which coding-agent app a process belongs to (matched on the executable path from `ps -o comm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentFamily {
    Cursor,
    Claude,
    Codex,
}

/// Classify an executable path. Path-based so unrelated binaries that merely start with
/// "Cursor" (e.g. macOS `CursorUIViewService`) are not counted.
pub fn classify_agent(comm: &str) -> Option<AgentFamily> {
    let comm = comm.trim();
    if comm.is_empty() {
        return None;
    }
    let basename = comm.rsplit('/').next().unwrap_or(comm);
    if comm.contains("/Cursor.app/") {
        return Some(AgentFamily::Cursor);
    }
    // The native Claude Code CLI runs as `~/.local/share/claude/versions/<version>` (the
    // `claude` on PATH is a symlink to it), so its basename is a version number.
    if comm.contains("/Claude.app/")
        || comm.contains("/claude-code/")
        || comm.contains("/claude/versions/")
        || basename == "claude"
    {
        return Some(AgentFamily::Claude);
    }
    if comm.contains("/Codex.app/") || basename == "codex" || basename.starts_with("codex-") {
        return Some(AgentFamily::Codex);
    }
    None
}

/// Resident memory (MB) summed per agent family.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentRss {
    pub cursor_mb: u64,
    pub claude_mb: u64,
    pub codex_mb: u64,
}

impl AgentRss {
    pub fn total_mb(&self) -> u64 {
        self.cursor_mb + self.claude_mb + self.codex_mb
    }

}

/// One process from `ps`: resident memory, recent CPU share and executable path.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessRow {
    pub rss_kb: u64,
    pub cpu_percent: f64,
    pub comm: String,
}

/// An app's processes added together (`state.json` → `top_apps`).
#[derive(Clone, Debug, PartialEq)]
pub struct AppUsage {
    pub name: String,
    pub memory_mb: u64,
    pub cpu_percent: f64,
    pub processes: u32,
}

/// Every process on the machine, from one `ps` call per sample.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessTable {
    pub rows: Vec<ProcessRow>,
}

impl ProcessTable {
    /// Best-effort: an empty table when `ps` cannot be run.
    pub fn sample() -> Self {
        let output = Command::new("ps").args(["-axo", "rss=,pcpu=,comm="]).output();
        let Ok(output) = output else {
            return Self::default();
        };
        if !output.status.success() {
            return Self::default();
        }
        Self::parse(&String::from_utf8_lossy(&output.stdout))
    }

    /// Parse `ps -axo rss=,pcpu=,comm=` output: RSS in kilobytes, CPU percent, then the
    /// executable path (which may contain spaces). Lines that do not fit are skipped.
    pub fn parse(text: &str) -> Self {
        let mut rows = Vec::new();
        for line in text.lines() {
            let line = line.trim_start();
            let Some((rss, rest)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let Some((cpu, comm)) = rest.trim_start().split_once(char::is_whitespace) else {
                continue;
            };
            let Ok(rss_kb) = rss.parse::<u64>() else {
                continue;
            };
            // Some locales print the decimal point as a comma.
            let Ok(cpu_percent) = cpu.replace(',', ".").parse::<f64>() else {
                continue;
            };
            let comm = comm.trim();
            if comm.is_empty() {
                continue;
            }
            rows.push(ProcessRow {
                rss_kb,
                cpu_percent,
                comm: comm.to_string(),
            });
        }
        Self { rows }
    }

    /// Resident memory per coding agent.
    pub fn agent_rss(&self) -> AgentRss {
        let (mut cursor_kb, mut claude_kb, mut codex_kb) = (0u64, 0u64, 0u64);
        for row in &self.rows {
            match classify_agent(&row.comm) {
                Some(AgentFamily::Cursor) => cursor_kb += row.rss_kb,
                Some(AgentFamily::Claude) => claude_kb += row.rss_kb,
                Some(AgentFamily::Codex) => codex_kb += row.rss_kb,
                None => {}
            }
        }
        AgentRss {
            cursor_mb: cursor_kb / 1024,
            claude_mb: claude_kb / 1024,
            codex_mb: codex_kb / 1024,
        }
    }

    /// The `limit` apps holding the most resident memory, largest first. A browser's or an
    /// editor's helper processes are counted with the app they belong to.
    pub fn top_apps(&self, limit: usize) -> Vec<AppUsage> {
        let mut by_app: std::collections::HashMap<String, AppUsage> = std::collections::HashMap::new();
        for row in &self.rows {
            let name = app_name(&row.comm);
            let entry = by_app.entry(name.clone()).or_insert(AppUsage {
                name,
                memory_mb: 0,
                cpu_percent: 0.0,
                processes: 0,
            });
            // Kilobytes until the sum is complete, so small helpers are not rounded away.
            entry.memory_mb += row.rss_kb;
            entry.cpu_percent += row.cpu_percent;
            entry.processes += 1;
        }
        let mut apps: Vec<AppUsage> = by_app
            .into_values()
            .map(|mut app| {
                app.memory_mb /= 1024;
                app.cpu_percent = (app.cpu_percent * 10.0).round() / 10.0;
                app
            })
            .filter(|app| app.memory_mb > 0)
            .collect();
        // Name breaks ties so the order does not shuffle between samples.
        apps.sort_by(|a, b| b.memory_mb.cmp(&a.memory_mb).then_with(|| a.name.cmp(&b.name)));
        apps.truncate(limit);
        apps
    }
}

/// Longest app name published; `state.json` is read by hooks and shown in a fixed-width list.
const MAX_APP_NAME_CHARS: usize = 48;

/// The name a person would recognize for the app an executable belongs to: the outermost
/// `.app` bundle on its path, a coding agent's product name, or else the executable's name.
pub fn app_name(comm: &str) -> String {
    let comm = comm.trim();
    let basename = comm.rsplit('/').next().unwrap_or(comm);
    let bundle = comm
        .split('/')
        .find_map(|part| part.strip_suffix(".app"))
        .filter(|name| !name.is_empty());
    let name = match classify_agent(comm) {
        Some(AgentFamily::Cursor) => "Cursor",
        Some(AgentFamily::Codex) => "Codex",
        // The desktop app and the CLI are different products that share a name.
        Some(AgentFamily::Claude) if comm.contains("/Claude.app/") => "Claude",
        Some(AgentFamily::Claude) => "Claude Code",
        None => bundle.unwrap_or(basename),
    };
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_APP_NAME_CHARS)
        .collect()
}

fn count_processes_by_name(name_prefix: &str) -> u32 {
    let output = Command::new("ps")
        .args(["-u", &unsafe { libc::getuid() }.to_string(), "-o", "comm="])
        .output()
        .ok();

    let Some(output) = output else { return 0 };
    let text = String::from_utf8_lossy(&output.stdout);

    text.lines()
        .filter(|line| {
            let basename = line.rsplit('/').next().unwrap_or(line).trim();
            basename.starts_with(name_prefix)
        })
        .count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_cursor_app_processes() {
        assert_eq!(
            classify_agent("/Applications/Cursor.app/Contents/Frameworks/Cursor Helper (Renderer).app/Contents/MacOS/Cursor Helper (Renderer)"),
            Some(AgentFamily::Cursor)
        );
    }

    #[test]
    fn system_cursor_ui_service_is_not_cursor() {
        assert_eq!(
            classify_agent("/System/Library/PrivateFrameworks/TextInputUIMacHelper.framework/Versions/A/XPCServices/CursorUIViewService.xpc/Contents/MacOS/CursorUIViewService"),
            None
        );
    }

    #[test]
    fn classifies_claude_desktop_and_cli() {
        assert_eq!(
            classify_agent("/Applications/Claude.app/Contents/MacOS/Claude"),
            Some(AgentFamily::Claude)
        );
        assert_eq!(
            classify_agent("/Users/me/Library/Application Support/Claude/claude-code/2.1.0/abc/claude.app/Contents/MacOS/claude"),
            Some(AgentFamily::Claude)
        );
        assert_eq!(classify_agent("/Users/me/.local/bin/claude"), Some(AgentFamily::Claude));
        assert_eq!(classify_agent("claude"), Some(AgentFamily::Claude));
        // Native installer: the running binary is named after its version.
        assert_eq!(
            classify_agent("/Users/me/.local/share/claude/versions/2.1.251"),
            Some(AgentFamily::Claude)
        );
    }

    #[test]
    fn classifies_codex() {
        assert_eq!(
            classify_agent("/Applications/Codex.app/Contents/MacOS/Codex"),
            Some(AgentFamily::Codex)
        );
        assert_eq!(classify_agent("/opt/homebrew/bin/codex"), Some(AgentFamily::Codex));
        assert_eq!(classify_agent("codex-aarch64-apple-darwin"), Some(AgentFamily::Codex));
    }

    #[test]
    fn unrelated_processes_are_ignored() {
        assert_eq!(classify_agent("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"), None);
        assert_eq!(classify_agent("/usr/bin/claudette"), None);
        assert_eq!(classify_agent(""), None);
    }

    #[test]
    fn sums_rss_per_family_in_megabytes() {
        let ps = "  2048   1.0 /Applications/Claude.app/Contents/MacOS/Claude\n\
                  1024   0.0 /Users/me/.local/bin/claude\n\
                  4096  12.5 /Applications/Cursor.app/Contents/MacOS/Cursor\n\
                   512   0.0 /usr/sbin/cfprefsd\n\
                  garbage line here\n\
                  3072   0.3 /Applications/Codex.app/Contents/MacOS/Codex\n";
        let rss = ProcessTable::parse(ps).agent_rss();
        assert_eq!(rss.claude_mb, 3);
        assert_eq!(rss.cursor_mb, 4);
        assert_eq!(rss.codex_mb, 3);
        assert_eq!(rss.total_mb(), 10);
    }

    #[test]
    fn empty_ps_output_is_zero() {
        assert_eq!(ProcessTable::parse("").agent_rss(), AgentRss::default());
        assert!(ProcessTable::parse("").top_apps(5).is_empty());
    }

    #[test]
    fn parses_paths_with_spaces_and_comma_decimals() {
        let table = ProcessTable::parse(
            " 10240  3,5 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n\
             \n\
             notanumber 1.0 /bin/zsh\n\
             2048 nope /bin/zsh\n\
             4096\n",
        );
        assert_eq!(
            table.rows,
            vec![ProcessRow {
                rss_kb: 10240,
                cpu_percent: 3.5,
                comm: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".to_string(),
            }]
        );
    }

    #[test]
    fn names_apps_by_their_outermost_bundle() {
        assert_eq!(
            app_name("/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)"),
            "Google Chrome"
        );
        assert_eq!(
            app_name("/Applications/Cursor.app/Contents/Frameworks/Cursor Helper (Renderer).app/Contents/MacOS/Cursor Helper (Renderer)"),
            "Cursor"
        );
        assert_eq!(app_name("/Applications/Claude.app/Contents/MacOS/Claude"), "Claude");
        assert_eq!(app_name("/Users/me/.local/share/claude/versions/2.1.251"), "Claude Code");
        assert_eq!(app_name("/opt/homebrew/bin/codex"), "Codex");
        assert_eq!(app_name("/usr/sbin/cfprefsd"), "cfprefsd");
        assert_eq!(app_name("kernel_task"), "kernel_task");
    }

    #[test]
    fn app_names_are_bounded_and_printable() {
        let long = format!("/tmp/{}\u{7}", "x".repeat(200));
        let name = app_name(&long);
        assert_eq!(name.chars().count(), MAX_APP_NAME_CHARS);
        assert!(name.chars().all(|c| !c.is_control()));
    }

    #[test]
    fn top_apps_sums_helpers_and_sorts_by_memory() {
        let ps = "\
            204800  2.0 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n\
            409600  5.5 /Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)\n\
            512000  1.0 /Users/me/.local/share/claude/versions/2.1.251\n\
            102400  0.0 /usr/libexec/logd\n\
               100  0.0 /usr/bin/tiny\n";
        let top = ProcessTable::parse(ps).top_apps(2);
        assert_eq!(
            top,
            vec![
                AppUsage { name: "Google Chrome".into(), memory_mb: 600, cpu_percent: 7.5, processes: 2 },
                AppUsage { name: "Claude Code".into(), memory_mb: 500, cpu_percent: 1.0, processes: 1 },
            ]
        );
        // Under a megabyte in total: not worth a row.
        assert!(ProcessTable::parse(ps).top_apps(10).iter().all(|a| a.name != "tiny"));
    }

    #[test]
    fn live_ps_output_parses() {
        let table = ProcessTable::sample();
        assert!(table.rows.len() > 10, "ps returned {} rows", table.rows.len());
        assert!(!table.top_apps(5).is_empty());
    }
}
