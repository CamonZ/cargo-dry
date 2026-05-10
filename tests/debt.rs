//! Integration tests for the duplication-debt metric (T6) against the
//! Type-1/2/3 fixtures.
//!
//! Drives the full pipeline end-to-end:
//!
//!   collect -> normalize -> Fingerprints::from_tree
//!     -> similarity::pairs -> cluster::clusters -> debt::debt
//!
//! Locks in:
//!
//! - **Bounds**: ratio is always in `[0, 1]` for every fixture.
//! - **Headline calibration**:
//!   - Type-1 (two exact clones, nothing else): ratio == 0.5 — the
//!     "identical twin" baseline.
//!   - Type-2 renamed pair (4 candidates, only one pair clusters):
//!     ratio < 0.5 strictly (singletons dilute the denominator).
//!   - Type-3 gapped (3 candidates, all cluster transitively):
//!     ratio matches the closed-form `(k-1)*avg_score/k` with the
//!     measured intra-class scores.
//!   - Negatives (no clusters): ratio == 0.
//! - **Per-class breakdown**: `abstractable_mass = (k-1) * s * score`
//!   for every class, and `total_abstractable_mass` sums them.
//! - **Denominator**: matches the sum of `node_count` over candidates
//!   that pass the same `min_lines`/`min_nodes` filter the similarity
//!   pass applies. A pinned `negatives` value catches denominator
//!   drift that would silently rescale every future ratio.

use cargo_dry::cluster::clusters;
use cargo_dry::collect::{self, Candidate};
use cargo_dry::debt::{ClassDebt, DebtReport, debt};
use cargo_dry::fingerprint::Fingerprints;
use cargo_dry::normalize::normalize_block;
use cargo_dry::similarity::{SimilarityConfig, pairs};
use std::path::PathBuf;

/// Tolerance band for ratio assertions. The fingerprint set is fully
/// deterministic so the underlying pair scores hit pinned values
/// exactly; this band absorbs the same small calibration drift that
/// `SCORE_TOL`/`AGG_TOL` absorb in the upstream tests.
const RATIO_TOL: f64 = 0.01;

fn fixture_path(name: &str) -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("tests");
    p.push("fixtures");
    p.push(name);
    p
}

fn load_with_fingerprints(name: &str) -> Vec<(Candidate, Fingerprints)> {
    let path = fixture_path(name);
    let cands = collect::candidates_from_file(&path)
        .unwrap_or_else(|e| panic!("failed to parse fixture {}: {e}", path.display()));
    cands
        .into_iter()
        .map(|c| {
            let fps = Fingerprints::from_tree(&normalize_block(&c.block));
            (c, fps)
        })
        .collect()
}

/// Drive the full pipeline against `name` with `cfg`, returning the
/// debt report and the loaded items (for cross-checking node counts).
fn run_fixture(name: &str, cfg: &SimilarityConfig) -> (DebtReport, Vec<(Candidate, Fingerprints)>) {
    let items = load_with_fingerprints(name);
    let pairs_out = pairs(&items, cfg);
    let classes = clusters(&items, &pairs_out);
    let report = debt(&items, &classes, cfg);
    (report, items)
}

fn assert_ratio_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= RATIO_TOL,
        "{label}: expected {expected} ± {RATIO_TOL}, got {actual}",
    );
}

fn class_for_members<'a>(report: &'a DebtReport, members: &[usize]) -> &'a ClassDebt {
    report
        .per_class
        .iter()
        .find(|c| c.members == members)
        .unwrap_or_else(|| panic!("no class with members {members:?} found in report {report:?}"))
}

// --- Universal bounds ------------------------------------------------

#[test]
fn ratio_is_within_unit_interval_on_every_fixture() {
    let cfg = SimilarityConfig::default();
    for name in [
        "type1_exact.rs",
        "type2_renamed.rs",
        "type3_gapped.rs",
        "negatives.rs",
    ] {
        let (report, _) = run_fixture(name, &cfg);
        assert!(
            (0.0..=1.0).contains(&report.ratio),
            "fixture {name} produced out-of-range ratio {}",
            report.ratio,
        );
        assert!(
            report.ratio.is_finite(),
            "fixture {name} produced non-finite ratio {}",
            report.ratio,
        );
    }
}

// --- Type-1: identical twin ----------------------------------------

#[test]
fn type1_fixture_produces_identical_twin_baseline_ratio() {
    // The exact-clone fixture is the cleanest "identical twin"
    // case: two candidates, one perfect-score class of two, no other
    // candidates to dilute the denominator. By the closed-form,
    // ratio = (2-1) * s / (2 * s) = 0.5 — this is the calibration
    // point the ticket calls out for "identical-twin inputs near 0.5".
    let cfg = SimilarityConfig::default();
    let (report, items) = run_fixture("type1_exact.rs", &cfg);

    assert_eq!(report.per_class.len(), 1, "expected exactly one class");
    let c = &report.per_class[0];
    assert_eq!(c.k, 2);
    assert_eq!(c.avg_score, 1.0, "type-1 pair scores 1.0 in similarity");

    // Closed-form: abstractable_mass == s. Both members have equal
    // node counts (exact clones), so s equals either one.
    let s = items[0].1.node_count as f64;
    assert_eq!(s, items[1].1.node_count as f64, "type-1 sanity");
    assert_eq!(c.abstractable_mass, s);
    assert_eq!(report.total_abstractable_mass, s);
    assert_eq!(report.denominator, 2.0 * s);
    assert_eq!(report.ratio, 0.5);
}

// --- Type-2: renamed pair + singletons ------------------------------

#[test]
fn type2_fixture_ratio_sits_below_identical_twin_baseline() {
    // Four candidates, only the (scale_vec, shift_arr) pair
    // clusters. The two non-clustered candidates (tally_free and
    // Counter::tally) inflate the denominator without contributing
    // to the numerator — so the ratio must sit strictly below 0.5.
    let cfg = SimilarityConfig::default();
    let (report, items) = run_fixture("type2_renamed.rs", &cfg);

    assert_eq!(
        report.per_class.len(),
        1,
        "expected exactly one cluster (the renamed pair)",
    );
    let c = &report.per_class[0];
    assert_eq!(c.k, 2);
    assert_eq!(c.avg_score, 1.0, "type-2 renamed pair scores 1.0");

    // Numerator: (k-1) * s * score == s == avg_node_count of the pair.
    let s_pair = c.avg_node_count;
    assert_eq!(c.abstractable_mass, s_pair);
    assert_eq!(report.total_abstractable_mass, s_pair);

    // Denominator: sum of node_count over candidates clearing the
    // default filter. Re-derived from items so the assertion stays
    // robust to any candidate that happens to fall just under the
    // node-count floor.
    let cfg_for_check = SimilarityConfig::default();
    let expected_denom: f64 = items
        .iter()
        .filter(|(c, f)| {
            let span = c.end_line.saturating_sub(c.start_line).saturating_add(1);
            span >= cfg_for_check.min_lines && f.node_count >= cfg_for_check.min_nodes
        })
        .map(|(_, f)| f.node_count as f64)
        .sum();
    assert_eq!(report.denominator, expected_denom);

    // The two unrelated singletons drag the ratio below the
    // identical-twin baseline.
    assert!(
        report.ratio < 0.5,
        "type-2 ratio must sit below the identical-twin baseline of 0.5, got {}",
        report.ratio,
    );
    assert!(
        report.ratio > 0.0,
        "type-2 ratio must be strictly positive (one real cluster), got {}",
        report.ratio,
    );
    // And it shouldn't be vanishingly small either — the clustered
    // pair is a non-trivial chunk of the corpus.
    assert!(
        report.ratio >= 0.15,
        "type-2 ratio looks suspiciously small ({}), did denominator filtering drift?",
        report.ratio,
    );
}

// --- Type-3: gapped clones, transitive ------------------------------

#[test]
fn type3_fixture_ratio_matches_closed_form() {
    // Three candidates that all cluster transitively. By the
    // closed-form with k=3, score=avg, and avg_node_count equal to
    // the mean of the three node counts (which equals the corpus
    // mean since the corpus is exactly these three):
    //
    //   denominator = 3 * mean_nc
    //   numerator   = 2 * mean_nc * avg_score
    //   ratio       = 2 * avg_score / 3
    //
    // With the T4 pinned scores (0.9412, 0.7647, 0.7273) the
    // expected ratio is 2 * 0.8111 / 3 ≈ 0.5407 — above the
    // identical-twin baseline because every candidate participates,
    // pulled below 2/3 by the imperfect intra-class scores.
    let cfg = SimilarityConfig::default();
    let (report, items) = run_fixture("type3_gapped.rs", &cfg);

    assert_eq!(report.per_class.len(), 1, "expected one transitive class");
    let c = &report.per_class[0];
    assert_eq!(c.k, 3);

    let mean_score = (0.9412 + 0.7647 + 0.7273) / 3.0;
    assert_ratio_close(c.avg_score, mean_score, "type-3 intra-class score");

    // Closed-form check: denominator equals 3 * avg_node_count when
    // every candidate participates in the one class. Re-derived from
    // the filtered candidate set so the assertion stays correct even
    // if one candidate happens to fall just under min_nodes.
    let cfg_for_check = SimilarityConfig::default();
    let total_nc: f64 = items
        .iter()
        .filter(|(c, f)| {
            let span = c.end_line.saturating_sub(c.start_line).saturating_add(1);
            span >= cfg_for_check.min_lines && f.node_count >= cfg_for_check.min_nodes
        })
        .map(|(_, f)| f.node_count as f64)
        .sum();
    assert_eq!(report.denominator, total_nc);
    assert!(
        (total_nc - 3.0 * c.avg_node_count).abs() < 1e-9,
        "denominator must equal k * avg_node_count when every candidate participates",
    );

    let expected_ratio = 2.0 * mean_score / 3.0;
    assert_ratio_close(report.ratio, expected_ratio, "type-3 debt ratio");

    // Sanity: bounded in [0, 1] and clearly above the identical-twin
    // baseline (every candidate is part of the duplication).
    assert!(report.ratio > 0.5);
    assert!(report.ratio < 1.0);
}

// --- Negatives: no clusters -----------------------------------------

#[test]
fn negatives_fixture_produces_zero_ratio() {
    // No pair clears the threshold -> no classes -> ratio == 0.
    // Denominator still reflects the candidates that passed the
    // filter, which we pin to catch denominator drift.
    let cfg = SimilarityConfig::default();
    let (report, items) = run_fixture("negatives.rs", &cfg);

    assert!(
        report.per_class.is_empty(),
        "negatives must produce no classes"
    );
    assert_eq!(report.total_abstractable_mass, 0.0);
    assert_eq!(report.ratio, 0.0);

    // Denominator must equal the sum of node_count over candidates
    // that clear the default filter — re-derived here from the
    // loaded items so the test stays robust to small normalization
    // changes. Pin its absolute value to catch denominator drift.
    let cfg_for_check = SimilarityConfig::default();
    let expected_denom: f64 = items
        .iter()
        .filter(|(c, f)| {
            let span = c.end_line.saturating_sub(c.start_line).saturating_add(1);
            span >= cfg_for_check.min_lines && f.node_count >= cfg_for_check.min_nodes
        })
        .map(|(_, f)| f.node_count as f64)
        .sum();
    assert_eq!(report.denominator, expected_denom);
    assert!(
        expected_denom > 0.0,
        "negatives fixture must contribute a non-zero denominator",
    );
    // Pin the actual measured value: small enough that a silent
    // change to normalization or the filter knobs will trip this
    // before it propagates to every downstream ratio.
    assert_eq!(
        report.denominator, 46.0,
        "pinned denominator drifted — node-count or filter calibration changed?",
    );
}

// --- Per-class shape ------------------------------------------------

#[test]
fn per_class_breakdown_matches_formula_on_type3() {
    // For the one class produced by the Type-3 fixture, the
    // per-class mass must equal `(k-1) * avg_node_count * avg_score`
    // computed from the same fields. This is a structural check on
    // the projection, not on the absolute numbers.
    let cfg = SimilarityConfig::default();
    let (report, _) = run_fixture("type3_gapped.rs", &cfg);
    assert_eq!(report.per_class.len(), 1);
    let c = &report.per_class[0];
    let expected = (c.k as f64 - 1.0) * c.avg_node_count * c.avg_score;
    assert!(
        (c.abstractable_mass - expected).abs() < 1e-12,
        "per-class mass must equal (k-1) * avg_node_count * avg_score \
         (k={}, s={}, score={}, mass={}, expected={})",
        c.k,
        c.avg_node_count,
        c.avg_score,
        c.abstractable_mass,
        expected,
    );
}

#[test]
fn total_abstractable_mass_equals_sum_of_per_class() {
    // Drives every fixture and checks the invariant holds without
    // depending on any specific fixture's numbers.
    let cfg = SimilarityConfig::default();
    for name in [
        "type1_exact.rs",
        "type2_renamed.rs",
        "type3_gapped.rs",
        "negatives.rs",
    ] {
        let (report, _) = run_fixture(name, &cfg);
        let sum: f64 = report.per_class.iter().map(|c| c.abstractable_mass).sum();
        assert!(
            (report.total_abstractable_mass - sum).abs() < 1e-12,
            "{name}: total_abstractable_mass must equal sum of per_class masses \
             (total={}, sum={})",
            report.total_abstractable_mass,
            sum,
        );
    }
}

#[test]
fn per_class_member_indices_match_clusters_output() {
    // The per-class member list must mirror the cluster pass output
    // verbatim — same indices, same ordering. Drives Type-2 because
    // it's the only fixture where the class members aren't `0..k`.
    let cfg = SimilarityConfig::default();
    let items = load_with_fingerprints("type2_renamed.rs");
    let pairs_out = pairs(&items, &cfg);
    let classes = clusters(&items, &pairs_out);
    let report = debt(&items, &classes, &cfg);

    assert_eq!(report.per_class.len(), classes.len());
    for (cd, cls) in report.per_class.iter().zip(classes.iter()) {
        assert_eq!(cd.members, cls.members);
        assert_eq!(cd.k, cls.members.len());
        assert_eq!(cd.avg_node_count, cls.avg_node_count);
        assert_eq!(cd.avg_score, cls.avg_score);
    }
}

// --- Determinism -----------------------------------------------------

#[test]
fn debt_output_is_deterministic_across_runs() {
    let cfg = SimilarityConfig::default();
    let items = load_with_fingerprints("type3_gapped.rs");
    let pairs_out = pairs(&items, &cfg);
    let classes = clusters(&items, &pairs_out);
    let a = debt(&items, &classes, &cfg);
    let b = debt(&items, &classes, &cfg);
    assert_eq!(a, b);
}

// --- Resolving member indices to a useful drill-down ---------------

#[test]
fn per_class_drill_down_resolves_to_source_names() {
    // Verify the per-class breakdown is genuinely useful for
    // surfacing "where the debt concentrates" by mapping the member
    // indices back to candidate names — exactly what the T6
    // formatter will do.
    let cfg = SimilarityConfig::default();
    let (report, items) = run_fixture("type3_gapped.rs", &cfg);

    assert_eq!(report.per_class.len(), 1);
    let c = class_for_members(&report, &report.per_class[0].members);
    let mut names: Vec<String> = c.members.iter().map(|&i| items[i].0.name.clone()).collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "base".to_string(),
            "reordered".to_string(),
            "with_log".to_string(),
        ],
    );
}
