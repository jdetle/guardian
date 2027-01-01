use std::{fs, path::PathBuf, process::Command};

struct Home(PathBuf);
impl Home {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "guardian-scratch-test-{label}-{}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, body: &str, code: i32) -> PathBuf {
        let output = Command::new(env!("CARGO_BIN_EXE_guardian"))
            .env("HOME", &self.0)
            .args([
                "disk",
                "scratch",
                "--",
                "/bin/sh",
                "-ec",
                &format!("echo \"$GUARDIAN_SCRATCH\"; {body}"),
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let path = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
        assert!(path.starts_with(self.0.canonicalize().unwrap().join(".guardian/scratch")));
        path
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn success_only_cleans_its_own_run() {
    let h = Home::new("success");
    let failed = h.run(r#"echo details > "$GUARDIAN_SCRATCH/error.log"; exit 7"#, 7);
    let ok = h.run(
        r#"cd "$GUARDIAN_SCRATCH"; mkdir result; echo x >result/test.log; echo saved >"$HOME/final""#,
        0,
    );
    assert!(!ok.exists());
    assert!(h.0.join("final").exists());
    assert!(failed.join("error.log").exists());
}
#[test]
fn protected_files_links_and_replacement_survive() {
    let h = Home::new("protected");
    for body in [
        r#"mkdir "$GUARDIAN_SCRATCH/.git""#,
        r#"touch "$GUARDIAN_SCRATCH/.keep""#,
        r#"touch "$GUARDIAN_SCRATCH/changes.patch""#,
        r#"touch "$HOME/work"; ln "$HOME/work" "$GUARDIAN_SCRATCH/log""#,
        r#"touch "$GUARDIAN_SCRATCH/local.sqlite""#,
        r#"mkdir "$GUARDIAN_SCRATCH/node_modules""#,
        r#"ln -s "$HOME" "$GUARDIAN_SCRATCH/link""#,
        r#"mv "$GUARDIAN_SCRATCH" "$HOME/moved"; mkdir -m 700 "$GUARDIAN_SCRATCH""#,
    ] {
        assert!(h.run(body, 0).exists(), "{body}");
    }
}
#[test]
fn background_consumer_keeps_scratch() {
    let h = Home::new("busy");
    let p = h.run(
        r#"cd "$GUARDIAN_SCRATCH"; echo x > input; sleep 2 >/dev/null 2>&1 &"#,
        0,
    );
    assert!(p.join("input").exists());
}
