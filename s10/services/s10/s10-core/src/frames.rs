//! Which source file an error came from.
//!
//! An error arrives either with structured frames or with a stack printed as
//! text. Both become the same list here, crash site first. Then
//! [`repo_path`] turns a frame's location into a path in the repository, or
//! into nothing.
//!
//! Nothing is the honest answer more often than you would think. A minified
//! browser stack names a bundle such as `/_next/static/chunks/123.js`, and no
//! file with that name is in the repository. We say "unmapped" and never guess.

use s10_schema::envelope::StackFrame;

/// The most frames we read from one error.
const MAX_FRAMES: usize = 50;
/// A longer line than this is a minified file, not source.
const MINIFIED_COLUMN: u32 = 1000;

/// Path segments that mark library code, generated code or a build output.
const NOT_OURS: &[&str] = &[
    "node_modules",
    "site-packages",
    "dist-packages",
    ".cargo",
    "rustc",
    "target",
    "_next",
    ".next",
    "dist",
];

/// Folders that builds commonly check the repository out into.
const CHECKOUTS: &[&str] = &[
    "/app/",
    "/workspace/",
    "/usr/src/app/",
    "/github/workspace/",
];

/// How a release says where its files sat when it was built.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// The absolute folder the build ran in, removed from the front of a path.
    pub build_root: Option<String>,
    /// The service's folder in the repository, added to the front of a path.
    pub path_prefix: Option<String>,
}

/// Read a stack that arrived as text. Crash site first, like the text.
///
/// Understands V8 (`at fn (file:1:2)`), Safari and Firefox (`fn@file:1:2`,
/// which is also how we print Sentry frames), Rust backtraces and Rust panic
/// lines. A line with no location is skipped.
pub fn parse_stack(stack: &str) -> Vec<StackFrame> {
    let mut frames = Vec::new();
    // A Rust backtrace puts the function on the line before the location.
    let mut rust_fn: Option<String> = None;
    for line in stack.lines().map(str::trim) {
        if frames.len() == MAX_FRAMES {
            break;
        }
        if let Some(rest) = line.strip_prefix("at ") {
            let rest = rest.strip_prefix("async ").unwrap_or(rest);
            let (function, place) = match rest.strip_suffix(')').and_then(|r| r.rsplit_once(" (")) {
                Some((function, place)) => (Some(function.to_string()), place),
                None => (rust_fn.take(), rest),
            };
            frames.extend(frame(function, place));
        } else if let Some((function, place)) = line.split_once('@') {
            let function = (!function.is_empty() && function != "?").then(|| function.to_string());
            frames.extend(frame(function, place));
        } else if let Some((_, place)) = line.split_once("panicked at ") {
            frames.extend(frame(None, place.trim_end_matches(':')));
        } else if let Some((number, function)) = line.split_once(": ") {
            rust_fn = number
                .parse::<u32>()
                .is_ok()
                .then(|| function.trim().to_string());
        }
    }
    frames
}

/// `file:line` or `file:line:column`. Anything else is not a location.
fn frame(function: Option<String>, place: &str) -> Option<StackFrame> {
    let (rest, last) = place.rsplit_once(':')?;
    let last: u32 = last.parse().ok()?;
    let (path, line, column) = match rest.rsplit_once(':').map(|(p, l)| (p, l.parse::<u32>())) {
        Some((path, Ok(line))) => (path, line, Some(last)),
        _ => (rest, last, None),
    };
    (!path.is_empty()).then(|| StackFrame {
        path: Some(path.to_string()),
        function,
        line: Some(line).filter(|l| *l > 0),
        column: column.filter(|c| *c > 0),
        in_app: None,
    })
}

/// The files in the repository that one error passed through, crash site
/// first, each with its rank among the frames of the app's own code. Rank 0 is
/// where it broke. A frame of ours that we cannot place still takes a rank, so
/// a file is never called the crash site when it was one step away.
pub fn files_in(frames: &[StackFrame], layout: &Layout) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut rank = 0;
    for frame in frames.iter().take(MAX_FRAMES) {
        let raw = frame.path.as_deref().unwrap_or("");
        if !frame.in_app.unwrap_or_else(|| looks_ours(raw)) {
            continue;
        }
        let minified = frame.column.is_some_and(|c| c >= MINIFIED_COLUMN);
        if let Some(path) = (!minified).then(|| repo_path(raw, layout)).flatten() {
            if !out.iter().any(|(seen, _)| *seen == path) {
                out.push((path, rank));
            }
        }
        rank += 1;
    }
    out
}

/// Whether a location is the app's own code, when the client did not say.
/// A bundle counts as ours: the code is ours, even if the file is not.
fn looks_ours(raw: &str) -> bool {
    let library = [
        "node_modules",
        "site-packages",
        "dist-packages",
        ".cargo",
        "rustc",
    ];
    !raw.is_empty()
        && !raw.starts_with("node:")
        && !raw.starts_with('<')
        && !raw.starts_with("/usr/lib")
        && !raw.split(['/', '\\']).any(|s| library.contains(&s))
}

/// A frame's location as a path in the repository, with forward slashes, or
/// `None` when it cannot be known.
pub fn repo_path(raw: &str, layout: &Layout) -> Option<String> {
    let raw = raw.split(['?', '#']).next()?.replace('\\', "/");
    let path = local_part(&raw, layout)?;
    let path = path.strip_prefix("./").unwrap_or(path);

    let segments: Vec<&str> = path.split('/').collect();
    let clean = segments
        .iter()
        .all(|s| !s.is_empty() && *s != "." && *s != ".." && !NOT_OURS.contains(s));
    let name = segments.last()?;
    // Java names a class file with no folder, which is not a path.
    let jvm = segments.len() == 1 && [".java", ".kt", ".scala"].iter().any(|e| name.ends_with(e));
    if !clean || !name.contains('.') || name.contains(".min.") || jvm || path.contains(':') {
        return None;
    }

    let prefix = layout
        .path_prefix
        .as_deref()
        .unwrap_or("")
        .trim_matches('/');
    if prefix.is_empty() || path.starts_with(&format!("{prefix}/")) {
        Some(path.to_string())
    } else {
        Some(format!("{prefix}/{path}"))
    }
}

/// Removes the scheme a bundler adds, or the folder a build ran in.
fn local_part<'a>(raw: &'a str, layout: &Layout) -> Option<&'a str> {
    for scheme in ["webpack-internal://", "webpack://", "turbopack://"] {
        if let Some(rest) = raw.strip_prefix(scheme) {
            // `webpack://name/./src/a.ts`: the name is the bundle's, not a folder.
            let mut rest = rest.split_once('/')?.1;
            // Next.js adds a layer such as `(rsc)/`, Turbopack `[project]/`.
            while let Some((first, tail)) = rest.split_once('/') {
                let layer =
                    first.starts_with('(') && first.ends_with(')') && tail.starts_with("./");
                if !(layer || first == "[project]") {
                    break;
                }
                rest = tail;
            }
            return Some(rest);
        }
    }
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    // A web address, or a scheme we do not know, names what was served.
    if raw.contains("://") {
        return None;
    }
    if !raw.starts_with('/') {
        return Some(raw);
    }
    if let Some(root) = layout
        .build_root
        .as_deref()
        .map(|r| r.trim_end_matches('/'))
    {
        if let Some(rest) = raw.strip_prefix(root).and_then(|r| r.strip_prefix('/')) {
            return Some(rest);
        }
    }
    // GitHub's runners check out into `/home/runner/work/<name>/<name>/`.
    if let Some(rest) = raw.strip_prefix("/home/runner/work/") {
        return rest.splitn(3, '/').nth(2);
    }
    CHECKOUTS.iter().find_map(|root| raw.strip_prefix(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(raw: &str) -> Option<String> {
        repo_path(raw, &Layout::default())
    }

    #[test]
    fn places_source_from_each_runtime() {
        for (raw, want) in [
            ("src/pay/retry.rs", "src/pay/retry.rs"),
            ("./src/main.rs", "src/main.rs"),
            ("/app/src/server.js", "src/server.js"),
            ("file:///usr/src/app/src/server.js", "src/server.js"),
            (
                "/home/runner/work/shop/shop/crates/a/src/lib.rs",
                "crates/a/src/lib.rs",
            ),
            ("webpack://shop/./src/cart.tsx?a1b2", "src/cart.tsx"),
            (
                "webpack-internal:///(rsc)/./app/(shop)/page.tsx",
                "app/(shop)/page.tsx",
            ),
            (
                "turbopack:///[project]/app/[id]/page.tsx",
                "app/[id]/page.tsx",
            ),
            ("src\\win\\a.ts", "src/win/a.ts"),
        ] {
            assert_eq!(path(raw).as_deref(), Some(want), "{raw}");
        }
    }

    #[test]
    fn says_nothing_when_the_file_cannot_be_known() {
        for raw in [
            "https://shop.example/_next/static/chunks/4bd1b696.js",
            "https://shop.example/src/cart.ts",
            "app:///main.jsbundle",
            "/_next/static/chunks/app.js",
            "/app/.next/server/app/page.js",
            "/app/dist/server.js",
            "/app/node_modules/next/dist/server.js",
            "/rustc/90b35a6/library/core/src/panicking.rs",
            "/home/ada/shop/src/a.ts",
            "webpack://shop/../shared/a.ts",
            "../../etc/passwd.txt",
            "static/app.min.js",
            "Checkout.java",
            "<anonymous>",
            "[eval]",
            "",
        ] {
            assert_eq!(path(raw), None, "{raw}");
        }
    }

    #[test]
    fn a_release_can_say_where_its_files_sat() {
        let layout = Layout {
            build_root: Some("/build/checkout/".into()),
            path_prefix: Some("services/shop".into()),
        };
        let at = |raw| repo_path(raw, &layout);
        assert_eq!(
            at("/build/checkout/src/a.ts").as_deref(),
            Some("services/shop/src/a.ts")
        );
        assert_eq!(
            at("services/shop/src/a.ts").as_deref(),
            Some("services/shop/src/a.ts")
        );
        // A folder that only starts with the same letters is another folder.
        assert_eq!(at("/build/checkout-old/src/a.ts"), None);
    }

    #[test]
    fn reads_the_stacks_people_send() {
        let v8 = "TypeError: x is undefined\n    at pay (/app/src/pay.js:10:5)\n    at async /app/src/index.js:3:1\n    at node:internal/process:9:1";
        assert_eq!(
            files_in(&parse_stack(v8), &Layout::default()),
            [
                ("src/pay.js".to_string(), 0),
                ("src/index.js".to_string(), 1)
            ]
        );

        let rust = "thread 'main' panicked at src/pay.rs:42:9:\nno key\nstack backtrace:\n   0: rust_begin_unwind\n             at /rustc/90b3/library/std/src/panicking.rs:597:5\n   1: shop::pay::retry\n             at ./src/pay.rs:42:9\n   2: shop::main\n             at ./src/main.rs:7:3";
        let frames = parse_stack(rust);
        assert_eq!(frames[2].function.as_deref(), Some("shop::pay::retry"));
        assert_eq!(
            files_in(&frames, &Layout::default()),
            [
                ("src/pay.rs".to_string(), 0),
                ("src/main.rs".to_string(), 2)
            ]
        );

        let printed = "Error: no\nretry@payments/retry.py:12:0\n?@app.py:3:0";
        let frames = parse_stack(printed);
        assert_eq!((frames[0].line, frames[0].column), (Some(12), None));
        assert_eq!(frames[1].function, None);
    }

    #[test]
    fn a_frame_we_cannot_place_still_takes_its_rank() {
        let stack = "Error\n  at a (https://x.example/_next/static/chunks/1.js:1:9)\n  at b (webpack://x/./src/b.ts:2:1)";
        assert_eq!(
            files_in(&parse_stack(stack), &Layout::default()),
            [("src/b.ts".to_string(), 1)]
        );
    }

    #[test]
    fn a_minified_file_and_a_library_do_not_count() {
        let mut long = parse_stack("Error\n  at a (src/bundle.js:1:48213)");
        assert!(files_in(&long, &Layout::default()).is_empty());
        long[0].column = Some(4);
        assert_eq!(files_in(&long, &Layout::default()).len(), 1);
        long[0].in_app = Some(false);
        assert!(
            files_in(&long, &Layout::default()).is_empty(),
            "the client said so"
        );
    }

    #[test]
    fn hostile_text_does_not_panic() {
        for text in [
            "at ",
            "at (",
            "at )",
            "@",
            "@:1",
            "a@:1:2",
            "at x (:::)",
            ": ",
            "at é (ü:1:1)",
            "panicked at ",
        ] {
            files_in(&parse_stack(text), &Layout::default());
        }
        assert!(parse_stack(&"at a (b.js:1:1)\n".repeat(500)).len() <= MAX_FRAMES);
    }
}
