//! Integration tests for the clone-class clustering pass (T5).
//!
//! Drives the full pipeline end-to-end against the same fixtures the
//! similarity tests use:
//!
//!   collect -> normalize -> Fingerprints::from_tree -> similarity::pairs -> cluster::clusters
//!
//! Locks in the contract downstream (T6 report, T7 metric) depends on:
//!
//! - Type-1: one class of 2 (the two exact-clone bodies).
//! - Type-2 renamed pair (`scale_vec`, `shift_arr`): one class of 2.
//!   The `tally_free` / `Counter::tally` pair stays uncluttered because
//!   it doesn't clear the default threshold (it's an intentional
//!   negative on this fixture; see comment in the fixture file).
//! - Type-3: one class of 3 via transitivity — even though the
//!   `(with_log, reordered)` pair scores below 0.73, both endpoints
//!   share an edge with `base` and the union-find correctly merges them.
//! - Negatives: no classes at the default threshold.
//! - Singleton vertices never appear in the output.
//! - Aggregates (`avg_score`, `avg_node_count`) match the
//!   measurements pinned in the similarity tests.

use cargo_dry::cluster::{CloneClass, clusters};
use cargo_dry::collect::{self, Candidate};
use cargo_dry::fingerprint::Fingerprints;
use cargo_dry::normalize::normalize_block;
use cargo_dry::similarity::{Pair, SimilarityConfig, pairs};
use std::path::PathBuf;

/// Tolerance for floating-point aggregate comparisons. The fingerprints
/// are fully deterministic so the underlying pair scores hit their
/// pinned values exactly; this band absorbs small future calibration
/// changes the same way `SCORE_TOL` does in `tests/similarity.rs`.
const AGG_TOL: f64 = 0.02;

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

/// Resolve a class member list of candidate indices back to the
/// `Candidate::name` strings, sorted. Lets the assertions read in terms
/// of source names rather than fragile index numbers.
fn member_names(items: &[(Candidate, Fingerprints)], class: &CloneClass) -> Vec<String> {
    let mut names: Vec<String> = class
        .members
        .iter()
        .map(|&i| items[i].0.name.clone())
        .collect();
    names.sort();
    names
}

fn assert_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= AGG_TOL,
        "{label}: expected {expected} ± {AGG_TOL}, got {actual}",
    );
}

// --- Type-1: exact clones ---------------------------------------------

#[test]
fn type1_fixture_produces_one_class_of_size_two() {
    let items = load_with_fingerprints("type1_exact.rs");
    let cfg = SimilarityConfig::default();
    let pairs_out = pairs(&items, &cfg);
    let classes = clusters(&items, &pairs_out);

    assert_eq!(classes.len(), 1, "expected one class, got {classes:?}");
    let c = &classes[0];
    assert_eq!(c.members.len(), 2);

    let names = member_names(&items, c);
    assert_eq!(
        names,
        vec!["sum_positive_a".to_string(), "sum_positive_b".to_string()],
    );

    // Exact-clone pair scored 1.0 in T4; the lone intra-class pair
    // average must therefore be exactly 1.0.
    assert_eq!(c.avg_score, 1.0);

    // avg_node_count is the mean of the two candidates' node counts.
    // Both bodies have identical normalized shape so they share node
    // counts; the mean must equal either value.
    let nc_a = items[c.members[0]].1.node_count;
    let nc_b = items[c.members[1]].1.node_count;
    assert!(nc_a > 0 && nc_b > 0);
    assert_eq!(c.avg_node_count, (nc_a + nc_b) as f64 / 2.0);
}

// --- Type-2: renamed clones -------------------------------------------

#[test]
fn type2_fixture_clusters_renamed_pair_only() {
    // The fixture has four functions but only the (scale_vec, shift_arr)
    // pair clears the default threshold under containment. The
    // (tally_free, Counter::tally) pair is below threshold by design
    // (see the fixture comment) so it must NOT form a cluster — they
    // remain singletons and are dropped from the output.
    let items = load_with_fingerprints("type2_renamed.rs");
    let cfg = SimilarityConfig::default();
    let pairs_out = pairs(&items, &cfg);
    let classes = clusters(&items, &pairs_out);

    assert_eq!(
        classes.len(),
        1,
        "exactly one cluster expected (the renamed pair), got {classes:?}",
    );
    let c = &classes[0];
    assert_eq!(c.members.len(), 2);
    assert_eq!(
        member_names(&items, c),
        vec!["scale_vec".to_string(), "shift_arr".to_string()],
    );
    // Type-2 renamed pair pinned at 1.0 in the similarity tests.
    assert_eq!(c.avg_score, 1.0);

    // Sanity: tally_free / Counter::tally must not be in any class.
    let names: Vec<&str> = items.iter().map(|(c, _)| c.name.as_str()).collect();
    let tally_free_idx = names.iter().position(|n| *n == "tally_free").unwrap();
    let tally_method_idx = names.iter().position(|n| *n == "Counter::tally").unwrap();
    for cls in &classes {
        assert!(
            !cls.members.contains(&tally_free_idx),
            "tally_free must not appear in any cluster",
        );
        assert!(
            !cls.members.contains(&tally_method_idx),
            "Counter::tally must not appear in any cluster",
        );
    }
}

// --- Type-3: gapped clones, transitive merge --------------------------

#[test]
fn type3_fixture_forms_one_class_of_three_via_transitivity() {
    let items = load_with_fingerprints("type3_gapped.rs");
    let cfg = SimilarityConfig::default();
    let pairs_out = pairs(&items, &cfg);
    // Sanity: T4 calibration check — all three Type-3 pairs cleared
    // the default threshold, so the union-find sees three edges over
    // three vertices and must collapse them into one component.
    assert_eq!(pairs_out.len(), 3, "calibration: three pairs expected");

    let classes = clusters(&items, &pairs_out);
    assert_eq!(
        classes.len(),
        1,
        "all three Type-3 variants must collapse into one class, got {classes:?}",
    );
    let c = &classes[0];
    assert_eq!(c.members.len(), 3);
    assert_eq!(
        member_names(&items, c),
        vec![
            "base".to_string(),
            "reordered".to_string(),
            "with_log".to_string(),
        ],
    );

    // Intra-class average across all three edges. Pinned T4 scores:
    //   (base, with_log)       0.9412
    //   (base, reordered)      0.7647
    //   (with_log, reordered)  0.7273
    let expected_mean = (0.9412 + 0.7647 + 0.7273) / 3.0;
    assert_close(c.avg_score, expected_mean, "type-3 intra-class mean");

    // avg_node_count must equal the arithmetic mean of the three
    // candidates' node_counts. Compute it from the items so the
    // assertion stays robust to small normalization changes.
    let total_nodes: usize = c.members.iter().map(|&i| items[i].1.node_count).sum();
    let expected_avg = total_nodes as f64 / 3.0;
    assert_eq!(c.avg_node_count, expected_avg);
}

#[test]
fn type3_transitive_closure_works_even_with_lower_edge_removed() {
    // Stronger version of the transitivity check: drop the weakest
    // edge (`with_log, reordered`) explicitly. The remaining edges
    // (base-with_log, base-reordered) still share `base`, so the
    // union-find must still collapse all three.
    let items = load_with_fingerprints("type3_gapped.rs");
    let cfg = SimilarityConfig::default();
    let all_pairs = pairs(&items, &cfg);

    // Identify the (with_log, reordered) pair by name and remove it.
    let drop_pair = |p: &Pair| -> bool {
        let na = items[p.a].0.name.as_str();
        let nb = items[p.b].0.name.as_str();
        let pair_names = if na <= nb { (na, nb) } else { (nb, na) };
        pair_names == ("reordered", "with_log")
    };
    let reduced: Vec<Pair> = all_pairs
        .iter()
        .copied()
        .filter(|p| !drop_pair(p))
        .collect();
    assert_eq!(
        reduced.len(),
        all_pairs.len() - 1,
        "exactly one pair must be dropped"
    );

    let classes = clusters(&items, &reduced);
    assert_eq!(
        classes.len(),
        1,
        "removing the weakest edge must not split the class",
    );
    assert_eq!(classes[0].members.len(), 3);
}

// --- Negatives: no clusters at default threshold ---------------------

#[test]
fn negatives_fixture_produces_no_clusters_at_default_threshold() {
    let items = load_with_fingerprints("negatives.rs");
    let cfg = SimilarityConfig::default();
    let pairs_out = pairs(&items, &cfg);
    assert!(
        pairs_out.is_empty(),
        "calibration: no pair should clear default threshold on negatives",
    );

    let classes = clusters(&items, &pairs_out);
    assert!(
        classes.is_empty(),
        "no edges -> no non-singleton classes, got {classes:?}",
    );
}

// --- Mixed structure: singletons dropped, classes ordered ------------

#[test]
fn singletons_are_dropped_from_fixture_runs() {
    // The Type-2 fixture is the natural mixed case: two candidates
    // cluster, two stay singletons under the default threshold. The
    // four-element output must reduce to one cluster of 2, never
    // include the singleton candidates, and never emit a class of size
    // < 2.
    let items = load_with_fingerprints("type2_renamed.rs");
    let cfg = SimilarityConfig::default();
    let pairs_out = pairs(&items, &cfg);
    let classes = clusters(&items, &pairs_out);

    assert!(classes.iter().all(|c| c.members.len() >= 2));

    let clustered: usize = classes.iter().map(|c| c.members.len()).sum();
    assert!(
        clustered < items.len(),
        "expected some candidates to remain as singletons (and thus be \
         dropped), but every candidate ended up in a class",
    );
}

// --- Determinism ------------------------------------------------------

#[test]
fn cluster_output_is_deterministic_across_runs() {
    // Same input must produce the same output across repeated runs.
    // Guards against any latent HashMap-iteration-order bug.
    let items = load_with_fingerprints("type3_gapped.rs");
    let cfg = SimilarityConfig::default();
    let pairs_out = pairs(&items, &cfg);
    let a = clusters(&items, &pairs_out);
    let b = clusters(&items, &pairs_out);
    assert_eq!(a, b);
}
