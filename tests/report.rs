//! Integration tests for the text and JSON report formatters against
//! the Type-1/2/3 and negatives fixtures.
//!
//! Drives the full pipeline end-to-end:
//!
//!   collect -> normalize -> Fingerprints::from_tree
//!     -> similarity::pairs -> cluster::clusters -> debt::debt
//!     -> report::build_report -> render_{text,json}
//!
//! What this pins:
//!
//! - **Text** output for every fixture contains the right structural
//!   markers (header line, threshold/min_* knobs, per-cluster lines,
//!   ratio footer). Substring assertions rather than byte-for-byte so
//!   small formatting tweaks don't require regenerating snapshots.
//! - **JSON** output parses back into `serde_json::Value` and exposes
//!   the expected schema (`config`, `summary`, `clusters` with
//!   `members` carrying `file`/`name`/`start_line`/`end_line`/`node_count`).
//! - **Empty / negatives** case emits the "no clones found" marker in
//!   text and an empty `clusters` array with `ratio: 0` in JSON.

use cargo_dry::cluster::clusters;
use cargo_dry::collect::{self, Candidate};
use cargo_dry::debt::debt;
use cargo_dry::fingerprint::Fingerprints;
use cargo_dry::normalize::normalize_block;
use cargo_dry::report::{Report, build_report, render_json, render_text};
use cargo_dry::similarity::{SimilarityConfig, pairs};
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("tests");
    p.push("fixtures");
    p.push(name);
    p
}

fn run_fixture(name: &str, cfg: &SimilarityConfig) -> Report {
    let path = fixture_path(name);
    let cands = collect::candidates_from_file(&path)
        .unwrap_or_else(|e| panic!("failed to parse fixture {}: {e}", path.display()));
    let items: Vec<(Candidate, Fingerprints)> = cands
        .into_iter()
        .map(|c| {
            let fps = Fingerprints::from_tree(&normalize_block(&c.block));
            (c, fps)
        })
        .collect();
    let pairs_out = pairs(&items, cfg);
    let classes = clusters(&items, &pairs_out);
    let debt_report = debt(&items, &classes, cfg);
    build_report(&items, &classes, &debt_report, cfg)
}

fn render_text_to_string(report: &Report) -> String {
    let mut buf = Vec::new();
    render_text(report, &mut buf).expect("render_text must not fail on Vec sink");
    String::from_utf8(buf).expect("render_text emits valid utf-8")
}

fn render_json_to_value(report: &Report) -> serde_json::Value {
    let mut buf = Vec::new();
    render_json(report, &mut buf).expect("render_json must not fail on Vec sink");
    serde_json::from_slice(&buf).expect("render_json emits valid json")
}

// --- Text formatter -------------------------------------------------

#[test]
fn text_type1_lists_the_two_exact_clones_with_full_metadata() {
    // Type-1: two exact clones land in one cluster of two with perfect
    // score. The text report must surface both members on their own
    // lines with file:start-end and the qualified name, plus the
    // ratio-0.5 calibration footer.
    let cfg = SimilarityConfig::default();
    let report = run_fixture("type1_exact.rs", &cfg);
    let text = render_text_to_string(&report);

    assert!(text.contains("cargo-dry report"), "text:\n{text}");
    assert!(text.contains("threshold=0.70 min_lines=4 min_nodes=20"));
    assert!(text.contains("cluster 1: k=2"));
    assert!(text.contains("avg_score=1.0000"));
    assert!(text.contains("sum_positive_a"));
    assert!(text.contains("sum_positive_b"));
    assert!(text.contains("type1_exact.rs:"));
    assert!(text.contains("scanned 2 candidate(s), 1 cluster(s)"));
    assert!(text.contains("duplication-debt ratio: 0.5000"));
}

#[test]
fn text_type2_shows_only_the_renamed_pair_and_keeps_singletons_out() {
    // Type-2: only the (scale_vec, shift_arr) pair clusters. The
    // singletons (`tally_free`, `Counter::tally`) must NOT appear under
    // any cluster header.
    let cfg = SimilarityConfig::default();
    let report = run_fixture("type2_renamed.rs", &cfg);
    let text = render_text_to_string(&report);

    assert!(text.contains("cluster 1: k=2"), "text:\n{text}");
    assert!(text.contains("scale_vec"));
    assert!(text.contains("shift_arr"));
    assert!(text.contains("scanned 4 candidate(s), 1 cluster(s)"));

    // Singleton names must not appear under any cluster — they should
    // only ever show up if a future formatter adds a "singletons"
    // section, which this v0 deliberately omits.
    for name in ["tally_free", "Counter::tally"] {
        assert!(
            !text.contains(name),
            "singleton {name} must not appear in text report:\n{text}",
        );
    }
}

#[test]
fn text_type3_shows_three_transitive_members_in_one_cluster() {
    let cfg = SimilarityConfig::default();
    let report = run_fixture("type3_gapped.rs", &cfg);
    let text = render_text_to_string(&report);

    assert!(text.contains("cluster 1: k=3"), "text:\n{text}");
    for name in ["base", "with_log", "reordered"] {
        assert!(text.contains(name), "missing {name} in:\n{text}");
    }
    assert!(text.contains("scanned 3 candidate(s), 1 cluster(s)"));

    // Ratio for Type-3 is ~0.54 by the closed-form pinned in the debt
    // test; assert the leading "0.5" survived formatting at 4-digit
    // precision rather than the exact value (which floats by ~0.01).
    assert!(
        text.contains("duplication-debt ratio: 0.5"),
        "expected ratio starting with 0.5 in:\n{text}",
    );
}

#[test]
fn text_negatives_emits_no_clones_found_and_zero_ratio() {
    let cfg = SimilarityConfig::default();
    let report = run_fixture("negatives.rs", &cfg);
    let text = render_text_to_string(&report);

    assert!(text.contains("no clones found"), "text:\n{text}");
    assert!(!text.contains("cluster 1:"));
    assert!(text.contains("scanned 4 candidate(s), 0 cluster(s)"));
    assert!(text.contains("duplication-debt ratio: 0.0000"));
}

// --- JSON formatter -------------------------------------------------

#[test]
fn json_schema_matches_expected_shape_on_type1() {
    let cfg = SimilarityConfig::default();
    let report = run_fixture("type1_exact.rs", &cfg);
    let v = render_json_to_value(&report);

    let cfg_obj = v.get("config").expect("config object");
    assert_eq!(cfg_obj["threshold"], 0.70);
    assert_eq!(cfg_obj["min_lines"], 4);
    assert_eq!(cfg_obj["min_nodes"], 20);

    let summary = v.get("summary").expect("summary object");
    assert_eq!(summary["total_candidates"], 2);
    assert_eq!(summary["total_clusters"], 1);
    assert_eq!(summary["ratio"], 0.5);

    let clusters = v["clusters"].as_array().expect("clusters array");
    assert_eq!(clusters.len(), 1);
    let c = &clusters[0];
    assert_eq!(c["k"], 2);
    assert_eq!(c["avg_score"], 1.0);
    let members = c["members"].as_array().expect("members array");
    assert_eq!(members.len(), 2);
    let names: Vec<&str> = members
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"sum_positive_a"));
    assert!(names.contains(&"sum_positive_b"));
    for m in members {
        assert!(m["file"].as_str().unwrap().ends_with("type1_exact.rs"));
        assert!(m["start_line"].as_u64().unwrap() > 0);
        assert!(m["end_line"].as_u64().unwrap() >= m["start_line"].as_u64().unwrap());
        assert!(m["node_count"].as_u64().unwrap() > 0);
    }
}

#[test]
fn json_type2_surfaces_only_the_renamed_pair() {
    let cfg = SimilarityConfig::default();
    let report = run_fixture("type2_renamed.rs", &cfg);
    let v = render_json_to_value(&report);

    let clusters = v["clusters"].as_array().expect("clusters array");
    assert_eq!(clusters.len(), 1);
    let members = clusters[0]["members"].as_array().unwrap();
    let names: Vec<&str> = members
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"scale_vec"));
    assert!(names.contains(&"shift_arr"));
    // Singletons must not appear anywhere in the clusters payload.
    for name in ["tally_free", "Counter::tally"] {
        assert!(
            !names.contains(&name),
            "singleton {name} leaked into JSON clusters: {names:?}",
        );
    }
    assert_eq!(v["summary"]["total_candidates"], 4);
    assert_eq!(v["summary"]["total_clusters"], 1);
}

#[test]
fn json_type3_clusters_all_three_members_transitively() {
    let cfg = SimilarityConfig::default();
    let report = run_fixture("type3_gapped.rs", &cfg);
    let v = render_json_to_value(&report);

    let clusters = v["clusters"].as_array().expect("clusters array");
    assert_eq!(clusters.len(), 1);
    let c = &clusters[0];
    assert_eq!(c["k"], 3);
    let members = c["members"].as_array().unwrap();
    let mut names: Vec<&str> = members
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, vec!["base", "reordered", "with_log"]);
    let ratio = v["summary"]["ratio"].as_f64().unwrap();
    assert!(
        (0.5..0.6).contains(&ratio),
        "Type-3 ratio expected in [0.5, 0.6), got {ratio}",
    );
}

#[test]
fn json_negatives_emits_empty_clusters_array_and_zero_ratio() {
    let cfg = SimilarityConfig::default();
    let report = run_fixture("negatives.rs", &cfg);
    let v = render_json_to_value(&report);

    assert!(v["clusters"].is_array());
    assert_eq!(v["clusters"].as_array().unwrap().len(), 0);
    assert_eq!(v["summary"]["ratio"], 0.0);
    assert_eq!(v["summary"]["total_clusters"], 0);
    assert_eq!(v["summary"]["total_candidates"], 4);
    assert_eq!(v["summary"]["total_abstractable_mass"], 0.0);
}

// --- End-to-end CLI smoke test -------------------------------------

#[test]
fn cli_binary_emits_a_text_report_for_type3_fixture() {
    // Drives the compiled `cargo-dry` binary against a single fixture
    // file. The CLI default (0.70) matches the calibrated
    // `SimilarityConfig::default()` and clears the 0.7273 floor of the
    // type-3 intra-class scores, so all three type-3 clones cluster
    // without an explicit --threshold override.
    //
    // Using `assert_cmd` would be nicer ergonomically but adding a
    // dev-dependency just for one invocation is overkill — std's
    // `Command` + `env!("CARGO_BIN_EXE_cargo-dry")` is the same shape
    // with no extra dep weight.
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_cargo-dry");
    let fixture = fixture_path("type3_gapped.rs");
    let out = Command::new(bin)
        .args([
            "--format",
            "text",
            "--threshold",
            "0.70",
            fixture.to_str().unwrap(),
        ])
        .output()
        .expect("spawn cargo-dry binary");
    assert!(
        out.status.success(),
        "cargo-dry exited with {:?}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
    );
    let stdout = String::from_utf8(out.stdout).expect("utf-8 stdout");
    assert!(stdout.contains("cargo-dry report"), "stdout:\n{stdout}");
    assert!(stdout.contains("cluster 1: k=3"), "stdout:\n{stdout}");
    for name in ["base", "with_log", "reordered"] {
        assert!(stdout.contains(name), "missing {name} in stdout:\n{stdout}");
    }
    assert!(stdout.contains("scanned 3 candidate(s), 1 cluster(s)"));
}

#[test]
fn cli_binary_emits_json_that_parses_into_value_shape() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_cargo-dry");
    let fixture = fixture_path("type3_gapped.rs");
    let out = Command::new(bin)
        .args([
            "--format",
            "json",
            "--threshold",
            "0.70",
            fixture.to_str().unwrap(),
        ])
        .output()
        .expect("spawn cargo-dry binary");
    assert!(
        out.status.success(),
        "cargo-dry exited with {:?}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid json: {e}\nstdout:\n{}",
            String::from_utf8_lossy(&out.stdout)
        )
    });
    assert_eq!(v["summary"]["total_candidates"], 3);
    assert_eq!(v["summary"]["total_clusters"], 1);
    let clusters = v["clusters"].as_array().unwrap();
    assert_eq!(clusters.len(), 1);
    assert_eq!(clusters[0]["k"], 3);
}
