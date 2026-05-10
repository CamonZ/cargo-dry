use anyhow::Result;
use globset::GlobSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Walk `roots` and return every `.rs` file found, sorted and
/// deduplicated.
///
/// If `excludes` is `Some`, any path whose full string representation
/// matches the [`GlobSet`] is skipped. Patterns are matched against the
/// path exactly as `walkdir` yields it: relative if the corresponding
/// root was relative, absolute if it was absolute. This is the
/// least-surprising contract — users get to write globs against the
/// paths they actually see in the report — at the cost of `--exclude`
/// being sensitive to how the user invokes the binary. Documented in
/// the README rather than papered over here.
pub fn rust_files(roots: &[PathBuf], excludes: Option<&GlobSet>) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for root in roots {
        if root.is_file() {
            if is_rust(root) && !is_excluded(root, excludes) {
                out.push(root.clone());
            }
            continue;
        }
        for entry in WalkDir::new(root).follow_links(false) {
            let entry = entry?;
            if entry.file_type().is_file()
                && is_rust(entry.path())
                && !is_excluded(entry.path(), excludes)
            {
                out.push(entry.into_path());
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn is_rust(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "rs")
}

fn is_excluded(p: &Path, excludes: Option<&GlobSet>) -> bool {
    match excludes {
        Some(set) if !set.is_empty() => set.is_match(p),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use globset::{Glob, GlobSetBuilder};
    use std::fs;
    use std::path::PathBuf;

    fn glob_set(patterns: &[&str]) -> GlobSet {
        let mut b = GlobSetBuilder::new();
        for p in patterns {
            b.add(Glob::new(p).expect("valid glob"));
        }
        b.build().expect("build globset")
    }

    fn write(p: &Path, s: &str) {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir -p");
        }
        fs::write(p, s).expect("write");
    }

    #[test]
    fn rust_files_without_excludes_collects_all_rs_files() {
        let tmp = tempdir();
        let root: PathBuf = tmp.path().to_path_buf();
        write(&root.join("src/lib.rs"), "// lib\n");
        write(&root.join("src/main.rs"), "// main\n");
        write(&root.join("tests/it.rs"), "// it\n");
        write(&root.join("README.md"), "# readme\n");

        let files = rust_files(std::slice::from_ref(&root), None).expect("scan");
        let rels: Vec<String> = files
            .iter()
            .map(|p| {
                p.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(rels, vec!["src/lib.rs", "src/main.rs", "tests/it.rs"]);
    }

    #[test]
    fn rust_files_with_exclude_globset_skips_matching_paths() {
        let tmp = tempdir();
        let root: PathBuf = tmp.path().to_path_buf();
        write(&root.join("src/lib.rs"), "// lib\n");
        write(&root.join("src/main.rs"), "// main\n");
        write(&root.join("tests/it.rs"), "// it\n");
        write(&root.join("tests/fixtures/a.rs"), "// fixture a\n");
        write(&root.join("tests/fixtures/b.rs"), "// fixture b\n");

        let excludes = glob_set(&["**/fixtures/**", "**/main.rs"]);
        let files = rust_files(std::slice::from_ref(&root), Some(&excludes)).expect("scan");
        let rels: Vec<String> = files
            .iter()
            .map(|p| {
                p.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            rels,
            vec!["src/lib.rs", "tests/it.rs"],
            "fixtures dir and main.rs must be filtered out",
        );
    }

    #[test]
    fn rust_files_empty_globset_keeps_everything() {
        let tmp = tempdir();
        let root: PathBuf = tmp.path().to_path_buf();
        write(&root.join("src/lib.rs"), "// lib\n");
        let empty = GlobSetBuilder::new().build().unwrap();
        let files = rust_files(std::slice::from_ref(&root), Some(&empty)).expect("scan");
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn rust_files_excludes_apply_to_single_file_root() {
        let tmp = tempdir();
        let root: PathBuf = tmp.path().to_path_buf();
        let file = root.join("skip_me.rs");
        write(&file, "// skip\n");
        let excludes = glob_set(&["**/skip_me.rs"]);
        let files = rust_files(&[file], Some(&excludes)).expect("scan");
        assert!(
            files.is_empty(),
            "single-file root must also honor excludes, got {files:?}",
        );
    }

    /// Minimal tempdir helper. Avoids pulling in the `tempfile` crate
    /// just for these tests — the directory is created under
    /// `std::env::temp_dir()` with a unique suffix and removed on drop.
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
    fn tempdir() -> TempDir {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nonce = SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let p = std::env::temp_dir().join(format!("cargo-dry-scan-{pid}-{nonce}"));
        fs::create_dir_all(&p).expect("mkdir tempdir");
        TempDir(p)
    }
}
