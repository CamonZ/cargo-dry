use anyhow::{Context, Result};
use cargo_dry::cluster::clusters;
use cargo_dry::collect::{self, Candidate};
use cargo_dry::debt::debt;
use cargo_dry::fingerprint::Fingerprints;
use cargo_dry::normalize::normalize_block;
use cargo_dry::report::{Report, build_report_with_excludes, render_json, render_text};
use cargo_dry::scan;
use cargo_dry::similarity::{SimilarityConfig, pairs};
use clap::Parser;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "cargo-dry",
    bin_name = "cargo dry",
    about = "Find structural duplicate code in Rust via AST fingerprinting.",
    version
)]
struct Cli {
    /// Files or directories to scan. Defaults to the current crate's src/.
    paths: Vec<PathBuf>,

    /// Minimum structural similarity score to report.
    #[arg(long, default_value_t = 0.70)]
    threshold: f64,

    /// Minimum source lines in a candidate item.
    #[arg(long, default_value_t = 4)]
    min_lines: usize,

    /// Minimum normalized AST nodes in a candidate item.
    #[arg(long, default_value_t = 20)]
    min_nodes: usize,

    /// Glob pattern of file paths to exclude from scanning. Repeatable.
    /// Matched against paths as `walkdir` yields them (relative if the
    /// input root was relative, absolute if it was absolute). Example:
    /// `--exclude '**/tests/**' --exclude 'vendor/*.rs'`.
    #[arg(long = "exclude", value_name = "PATTERN")]
    exclude: Vec<String>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
}

#[derive(clap::ValueEnum, Clone, Debug)]
enum Format {
    Text,
    Json,
}

fn main() -> Result<()> {
    // Cargo invokes us as `cargo-dry dry [args...]`. Strip the leading "dry".
    let mut argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("dry") {
        argv.remove(1);
    }
    let cli = Cli::parse_from(argv);

    let paths = if cli.paths.is_empty() {
        vec![PathBuf::from("src")]
    } else {
        cli.paths.clone()
    };

    let cfg = SimilarityConfig {
        threshold: cli.threshold,
        min_lines: cli.min_lines,
        min_nodes: cli.min_nodes,
    };

    let report = run_pipeline(&paths, &cfg, &cli.exclude)?;

    let stdout = io::stdout();
    let mut out = stdout.lock();
    match cli.format {
        Format::Text => render_text(&report, &mut out).context("rendering text report")?,
        Format::Json => render_json(&report, &mut out).context("rendering json report")?,
    }
    out.flush().context("flushing stdout")?;
    Ok(())
}

/// Run the full cargo-dry pipeline against `paths` with `cfg` and
/// return the rendered [`Report`]. Lives in `main.rs` rather than the
/// library so the binary stays the single owner of the pipeline-wiring
/// policy; library consumers compose the underlying passes directly.
///
/// `exclude_patterns` are raw user-supplied glob strings, compiled
/// once into a [`GlobSet`] and threaded into the scanner. The raw
/// strings are also preserved into the rendered report so a JSON
/// consumer can see which filters produced these numbers.
fn run_pipeline(
    paths: &[PathBuf],
    cfg: &SimilarityConfig,
    exclude_patterns: &[String],
) -> Result<Report> {
    let exclude_set = compile_excludes(exclude_patterns).context("compiling --exclude patterns")?;
    let files = scan::rust_files(paths, exclude_set.as_ref()).context("walking input paths")?;

    let mut items: Vec<(Candidate, Fingerprints)> = Vec::new();
    for file in &files {
        let cands = collect::candidates_from_file(file)
            .with_context(|| format!("parsing {}", file.display()))?;
        for cand in cands {
            let fps = Fingerprints::from_tree(&normalize_block(&cand.block));
            items.push((cand, fps));
        }
    }

    let similar_pairs = pairs(&items, cfg);
    let classes = clusters(&items, &similar_pairs);
    let debt_report = debt(&items, &classes, cfg);
    Ok(build_report_with_excludes(
        &items,
        &classes,
        &debt_report,
        cfg,
        exclude_patterns,
    ))
}

/// Compile `patterns` into a [`GlobSet`]. Returns `Ok(None)` when there
/// are no patterns so callers can avoid allocating an empty matcher per
/// call and the scanner can take the fast path.
fn compile_excludes(patterns: &[String]) -> Result<Option<GlobSet>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        let g = Glob::new(p).with_context(|| format!("invalid glob pattern: {p}"))?;
        b.add(g);
    }
    Ok(Some(b.build().context("building exclude globset")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_excludes_empty_returns_none() {
        assert!(compile_excludes(&[]).unwrap().is_none());
    }

    #[test]
    fn compile_excludes_builds_matcher_that_matches_known_paths() {
        let set = compile_excludes(&["**/fixtures/**".to_string(), "vendor/*.rs".to_string()])
            .unwrap()
            .expect("non-empty");
        assert!(set.is_match("crates/cli/tests/fixtures/a.rs"));
        assert!(set.is_match("vendor/lib.rs"));
        assert!(!set.is_match("src/main.rs"));
    }

    #[test]
    fn compile_excludes_invalid_pattern_returns_error() {
        // An unmatched `[` is a globset syntax error.
        let err = compile_excludes(&["[broken".to_string()]).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("invalid glob pattern"),
            "expected context message, got: {msg}",
        );
    }
}
