//! Errors joined to the files they passed through: the `file-evidence/1` answer.
//!
//! Jacquard reads this to show, beside a changed file, how that file failed
//! before. It says which files an error passed through. It does not say who
//! wrote them, and it does not say that a file caused the error.
//!
//! One error can pass through several files, so `occurrences` must never be
//! added up across files.

use std::collections::{BTreeMap, HashMap};

use s10_schema::envelope::StackFrame;
use serde::Serialize;

use crate::frames::{files_in, parse_stack, Layout};

/// Errors that share a fingerprint, a release and a stack.
#[derive(Debug, Clone, Default)]
pub struct ErrorGroup {
    pub fingerprint: String,
    pub title: String,
    /// Empty when the error named none.
    pub release: String,
    pub frames: Vec<StackFrame>,
    pub stack: String,
    pub count: i64,
    pub first_ms: i64,
    pub last_ms: i64,
}

/// What is known about one issue, across every file.
#[derive(Debug, Clone, Default)]
pub struct IssueFacts {
    pub users: i64,
    /// `open`, `resolved` or `ignored`.
    pub status: String,
    pub status_updated_ms: i64,
    /// The first time this issue was ever seen, which can be before the window.
    pub first_ms: i64,
    pub first_release: String,
}

/// What a deploy said about one version of a service.
#[derive(Debug, Clone, Default)]
pub struct Release {
    pub service: String,
    pub version: String,
    pub repo: Option<String>,
    pub commit_sha: String,
    pub build_root: Option<String>,
    pub path_prefix: Option<String>,
}

/// Everything the store read for one answer.
#[derive(Debug, Default)]
pub struct EvidenceRows {
    /// Every error in the window, counted apart from the groups below.
    pub errors_total: i64,
    /// May be cut short. An error left out counts as unmapped.
    pub groups: Vec<ErrorGroup>,
    pub issues: HashMap<String, IssueFacts>,
    pub releases: HashMap<String, Release>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct FileEvidence {
    pub contract: &'static str,
    pub service: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub coverage: Coverage,
    pub files: Vec<FileRecord>,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Coverage {
    pub errors_total: i64,
    /// Errors that reached at least one file in the repository.
    pub errors_mapped: i64,
    /// Examined errors whose release could not be resolved to a commit.
    pub errors_without_commit: i64,
    /// Errors outside the group limit. Their commit and file are unknown.
    pub errors_not_examined: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct FileRecord {
    pub path: String,
    pub issues: Vec<IssueRecord>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct IssueRecord {
    pub fingerprint: String,
    pub title: String,
    pub status: String,
    /// How many times it passed through this file, in the window.
    pub occurrences: i64,
    /// How many people met the issue in the window, through any file.
    pub users_affected: i64,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    pub first_release: Option<String>,
    pub first_commit: Option<String>,
    /// 0 is where it broke. The lowest rank any of its errors gave this file.
    pub frame_rank: u32,
}

/// The version inside a release name. Sentry clients write `name@1.2.3`, and a
/// deploy often records only `1.2.3`.
pub fn version_of<'a>(service: &str, release: &'a str) -> &'a str {
    release
        .strip_prefix(service)
        .and_then(|rest| rest.strip_prefix('@'))
        .unwrap_or(release)
}

fn recorded<'a>(service: &str, release: &str, rows: &'a EvidenceRows) -> Option<&'a Release> {
    rows.releases
        .get(release)
        .or_else(|| rows.releases.get(version_of(service, release)))
}

/// The commit a release was built from: what the deploy recorded, or a full
/// SHA in the release name itself. A short SHA is not enough to be sure.
fn commit_of(service: &str, release: &str, rows: &EvidenceRows) -> Option<String> {
    if let Some(release) = recorded(service, release, rows) {
        return Some(release.commit_sha.clone());
    }
    let tail = release.rsplit(['@', '+', '-']).next()?;
    is_full_sha(tail).then(|| tail.to_ascii_lowercase())
}

/// A whole git commit id, SHA-1 or SHA-256.
pub fn is_full_sha(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Build the answer.
pub fn build(service: &str, from_ms: i64, to_ms: i64, rows: &EvidenceRows) -> FileEvidence {
    let mut files: BTreeMap<String, BTreeMap<String, IssueRecord>> = BTreeMap::new();
    let mut coverage = Coverage {
        errors_total: rows.errors_total,
        ..Coverage::default()
    };
    let mut examined = 0;

    for group in &rows.groups {
        examined += group.count;
        if commit_of(service, &group.release, rows).is_none() {
            coverage.errors_without_commit += group.count;
        }
        let layout = recorded(service, &group.release, rows)
            .map(|r| Layout {
                build_root: r.build_root.clone(),
                path_prefix: r.path_prefix.clone(),
            })
            .unwrap_or_default();
        let parsed;
        let frames = if group.frames.is_empty() {
            parsed = parse_stack(&group.stack);
            &parsed
        } else {
            &group.frames
        };
        let touched = files_in(frames, &layout);
        if !touched.is_empty() {
            coverage.errors_mapped += group.count;
        }
        for (path, rank) in touched {
            let issue = files
                .entry(path)
                .or_default()
                .entry(group.fingerprint.clone())
                .or_insert_with(|| start(service, group, rows, rank));
            issue.occurrences += group.count;
            issue.last_seen_ms = issue.last_seen_ms.max(group.last_ms);
            issue.frame_rank = issue.frame_rank.min(rank);
        }
    }
    coverage.errors_not_examined = (rows.errors_total - examined).max(0);

    let files = files
        .into_iter()
        .map(|(path, issues)| {
            let mut issues: Vec<_> = issues.into_values().collect();
            issues.sort_by(|a, b| {
                (b.last_seen_ms, &a.fingerprint).cmp(&(a.last_seen_ms, &b.fingerprint))
            });
            FileRecord { path, issues }
        })
        .collect();
    FileEvidence {
        contract: "file-evidence/1",
        service: service.to_string(),
        from_ms,
        to_ms,
        coverage,
        files,
    }
}

/// One issue in one file, before any error is counted.
fn start(service: &str, group: &ErrorGroup, rows: &EvidenceRows, rank: u32) -> IssueRecord {
    let facts = rows
        .issues
        .get(&group.fingerprint)
        .cloned()
        .unwrap_or(IssueFacts {
            first_ms: group.first_ms,
            first_release: group.release.clone(),
            ..IssueFacts::default()
        });
    // The last time in the window, through any file: a fix that did not hold
    // is open again everywhere.
    let last = rows
        .groups
        .iter()
        .filter(|g| g.fingerprint == group.fingerprint)
        .map(|g| g.last_ms)
        .max()
        .unwrap_or(group.last_ms);
    let came_back = facts.status == "resolved" && last > facts.status_updated_ms;
    let status = if facts.status.is_empty() || came_back {
        "open"
    } else {
        &facts.status
    };
    IssueRecord {
        fingerprint: group.fingerprint.clone(),
        title: group.title.clone(),
        status: status.to_string(),
        occurrences: 0,
        users_affected: facts.users,
        first_seen_ms: facts.first_ms,
        last_seen_ms: group.last_ms,
        first_commit: commit_of(service, &facts.first_release, rows),
        first_release: Some(facts.first_release).filter(|r| !r.is_empty()),
        frame_rank: rank,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(fingerprint: &str, stack: &str, count: i64) -> ErrorGroup {
        ErrorGroup {
            fingerprint: fingerprint.into(),
            title: format!("{fingerprint} failed"),
            release: "1.0.0".into(),
            stack: stack.into(),
            count,
            first_ms: 10,
            last_ms: 20,
            ..Default::default()
        }
    }

    #[test]
    fn coverage_counts_what_it_could_not_place() {
        let mut rows = EvidenceRows {
            errors_total: 20,
            groups: vec![
                group("a", "Error\n at f (src/a.ts:1:1)\n at g (src/b.ts:1:1)", 5),
                group(
                    "b",
                    "Error\n at x (https://x.example/_next/static/chunks/1.js:1:2)",
                    7,
                ),
            ],
            ..Default::default()
        };
        let sha = "ab".repeat(20);
        rows.groups[1].release = format!("web@{sha}");

        let answer = build("web", 0, 100, &rows);
        assert_eq!(
            answer.coverage,
            Coverage {
                errors_total: 20,
                errors_mapped: 5,
                errors_without_commit: 5,
                errors_not_examined: 8,
            }
        );
        let paths: Vec<_> = answer.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["src/a.ts", "src/b.ts"]);
        assert_eq!(answer.files[1].issues[0].frame_rank, 1);
        assert_eq!(answer.files[1].issues[0].first_commit, None);
    }

    #[test]
    fn a_release_gives_the_commit_and_the_folder() {
        let sha = "cd".repeat(20);
        let rows = EvidenceRows {
            errors_total: 1,
            groups: vec![group("a", "Error\n at f (src/a.ts:1:1)", 1)],
            releases: HashMap::from([(
                "1.0.0".into(),
                Release {
                    commit_sha: sha.clone(),
                    path_prefix: Some("web".into()),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };
        let answer = build("web", 0, 100, &rows);
        assert_eq!(answer.files[0].path, "web/src/a.ts");
        assert_eq!(
            answer.files[0].issues[0].first_commit.as_deref(),
            Some(sha.as_str())
        );
        assert_eq!(answer.coverage.errors_without_commit, 0);

        // A Sentry client puts the name in front of the version.
        assert_eq!(commit_of("web", "web@1.0.0", &rows), Some(sha));
        assert_eq!(commit_of("web", "other@1.0.0", &rows), None);
    }

    #[test]
    fn a_fix_that_did_not_hold_is_open() {
        let facts = |updated| IssueFacts {
            status: "resolved".into(),
            status_updated_ms: updated,
            ..Default::default()
        };
        let mut rows = EvidenceRows {
            errors_total: 1,
            groups: vec![group("a", "Error\n at f (src/a.ts:1:1)", 1)],
            issues: HashMap::from([("a".into(), facts(30))]),
            ..Default::default()
        };
        let status = |rows: &EvidenceRows| build("w", 0, 9, rows).files[0].issues[0].status.clone();
        assert_eq!(status(&rows), "resolved");
        rows.issues.insert("a".into(), facts(15));
        assert_eq!(status(&rows), "open");
    }

    #[test]
    fn a_short_sha_is_not_a_commit() {
        let none = EvidenceRows::default();
        assert_eq!(commit_of("web", "web@abc1234", &none), None);
        assert_eq!(commit_of("web", "", &none), None);
        assert!(commit_of("web", &"AB".repeat(20), &none).is_some());
    }
}
