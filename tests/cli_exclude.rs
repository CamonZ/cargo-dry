//! End-to-end CLI smoke tests for the `--exclude` flag.
//!
//! Drives the compiled `cargo-dry` binary via `CARGO_BIN_EXE_cargo-dry`,
//! pointing it at a synthetic dir tree we build in a tempdir. We don't
//! pin the full report bytes — `tests/report.rs` already covers
//! rendering — we only assert the candidate accounting: when every
//! source file is excluded, the report must show zero candidates and
//! zero clusters. That's the contract the user actually relies on when
//! reaching for `--exclude '**/fixtures/**'`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn cargo_dry_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cargo-dry"))
}

fn write(p: &Path, s: &str) {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).expect("mkdir -p");
    }
    fs::write(p, s).expect("write");
}

struct TempDir(PathBuf);
impl TempDir {
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tempdir(tag: &str) -> TempDir {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nonce = SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let p = std::env::temp_dir().join(format!("cargo-dry-cli-{tag}-{pid}-{nonce}"));
    fs::create_dir_all(&p).expect("mkdir tempdir");
    TempDir(p)
}

const TWIN_FIXTURE_A: &str = r#"
pub fn twin_one(values: &[i64]) -> i64 {
    let mut total: i64 = 0;
    for v in values {
        if *v > 0 {
            total += *v;
        }
    }
    total
}
"#;

const TWIN_FIXTURE_B: &str = r#"
pub fn twin_two(values: &[i64]) -> i64 {
    let mut total: i64 = 0;
    for v in values {
        if *v > 0 {
            total += *v;
        }
    }
    total
}
"#;

#[test]
fn exclude_glob_drops_all_files_and_yields_zero_candidates() {
    let tmp = tempdir("exclude-zero");
    let root = tmp.path();
    write(&root.join("fixtures/a.rs"), TWIN_FIXTURE_A);
    write(&root.join("fixtures/b.rs"), TWIN_FIXTURE_B);

    let output = Command::new(cargo_dry_bin())
        .arg(root)
        .args(["--exclude", "**/fixtures/**"])
        .args(["--min-lines", "4"])
        .args(["--min-nodes", "5"])
        .output()
        .expect("run cargo-dry");

    assert!(
        output.status.success(),
        "cargo-dry exit {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    assert!(
        stdout.contains("scanned 0 candidate(s), 0 cluster(s)"),
        "expected zero-candidate footer with exclude, got:\n{stdout}",
    );
    assert!(
        stdout.contains("no clones found"),
        "expected no-clones marker, got:\n{stdout}",
    );
}

#[test]
fn exclude_glob_keeps_unmatched_files_visible_to_the_pipeline() {
    let tmp = tempdir("exclude-partial");
    let root = tmp.path();
    write(&root.join("fixtures/a.rs"), TWIN_FIXTURE_A);
    write(&root.join("fixtures/b.rs"), TWIN_FIXTURE_B);
    // A "real" production file that should survive the exclude.
    write(&root.join("src/keeper.rs"), TWIN_FIXTURE_A);

    let output = Command::new(cargo_dry_bin())
        .arg(root)
        .args(["--exclude", "**/fixtures/**"])
        .args(["--min-lines", "4"])
        .args(["--min-nodes", "5"])
        .output()
        .expect("run cargo-dry");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    // Exactly the one candidate from src/keeper.rs survives; the two
    // identical fixtures get filtered out so there's no cluster.
    assert!(
        stdout.contains("scanned 1 candidate(s), 0 cluster(s)"),
        "expected one surviving candidate (no clusters), got:\n{stdout}",
    );
}

#[test]
fn exclude_patterns_are_recorded_verbatim_in_json_output() {
    let tmp = tempdir("exclude-json");
    let root = tmp.path();
    write(&root.join("src/lib.rs"), TWIN_FIXTURE_A);

    let output = Command::new(cargo_dry_bin())
        .arg(root)
        .args(["--exclude", "**/fixtures/**"])
        .args(["--exclude", "vendor/*.rs"])
        .args(["--format", "json"])
        .output()
        .expect("run cargo-dry");

    assert!(
        output.status.success(),
        "cargo-dry exit {:?}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("valid json");
    let excludes = value["config"]["excludes"]
        .as_array()
        .expect("excludes array");
    let got: Vec<&str> = excludes.iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(got, vec!["**/fixtures/**", "vendor/*.rs"]);
}
