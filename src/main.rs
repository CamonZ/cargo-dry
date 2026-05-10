use anyhow::{Context, Result};
use cargo_dry::cluster::clusters;
use cargo_dry::collect::{self, Candidate};
use cargo_dry::debt::debt;
use cargo_dry::fingerprint::Fingerprints;
use cargo_dry::normalize::normalize_block;
use cargo_dry::report::{Report, build_report, render_json, render_text};
use cargo_dry::scan;
use cargo_dry::similarity::{SimilarityConfig, pairs};
use clap::Parser;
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
    #[arg(long, default_value_t = 0.82)]
    threshold: f64,

    /// Minimum source lines in a candidate item.
    #[arg(long, default_value_t = 4)]
    min_lines: usize,

    /// Minimum normalized AST nodes in a candidate item.
    #[arg(long, default_value_t = 20)]
    min_nodes: usize,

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

    let report = run_pipeline(&paths, &cfg)?;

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
fn run_pipeline(paths: &[PathBuf], cfg: &SimilarityConfig) -> Result<Report> {
    let files = scan::rust_files(paths).context("walking input paths")?;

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
    Ok(build_report(&items, &classes, &debt_report, cfg))
}
