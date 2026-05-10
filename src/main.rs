use anyhow::{Context, Result};
use cargo_dry::{collect, scan};
use clap::Parser;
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

    let files = scan::rust_files(&paths).context("walking input paths")?;
    let mut total_items = 0usize;
    for file in &files {
        let items = collect::candidates_from_file(file)
            .with_context(|| format!("parsing {}", file.display()))?;
        total_items += items.len();
    }

    println!(
        "scanned {} file(s), found {} candidate item(s) (threshold={}, min_lines={}, min_nodes={})",
        files.len(),
        total_items,
        cli.threshold,
        cli.min_lines,
        cli.min_nodes,
    );
    let _ = cli.format;
    Ok(())
}
