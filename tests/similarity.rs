//! Integration tests for the pairwise similarity pass (T4).
//!
//! Locks in the contract the rest of the pipeline depends on:
//!
//! - Type-1 / Type-2 fixture pair containment is exactly 1.0
//!   (identical normalized subtree sets after id/literal erasure).
//! - Type-3 fixture pair containment scores are pinned to the actual
//!   measured values (±0.02) so future metric or normalization tweaks
//!   trip these tests deliberately rather than drifting silently.
//! - Every negative-fixture pair sits below the default threshold
//!   with a meaningful gap to the lowest Type-3 score.
//! - `--min-lines` and `--min-nodes` filters drop candidates *before*
//!   pairing, not after — a filtered candidate never appears in any
//!   returned `Pair`.
//! - `--threshold` is applied with `>=` semantics.
//! - Returned indices reference the original input slice (not the
//!   post-filter view) and are emitted in upper-triangular order.

use cargo_dry::collect::{self, Candidate};
use cargo_dry::fingerprint::Fingerprints;
use cargo_dry::normalize::normalize_block;
use cargo_dry::similarity::{Pair, SimilarityConfig, containment, pairs};
use std::path::PathBuf;

/// Tolerance for pinned fixture scores. The fingerprint set is fully
/// deterministic, so in practice we hit the listed values exactly;
/// the ±0.02 band exists to absorb small normalization tweaks (e.g. a
/// future addition of a new normalized node kind) without forcing a
/// test rewrite for every such change.
const SCORE_TOL: f64 = 0.02;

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

fn find_pair_by_names<'a>(
    items: &[(Candidate, Fingerprints)],
    out: &'a [Pair],
    name_a: &str,
    name_b: &str,
) -> &'a Pair {
    out.iter()
        .find(|p| {
            let na = &items[p.a].0.name;
            let nb = &items[p.b].0.name;
            (na == name_a && nb == name_b) || (na == name_b && nb == name_a)
        })
        .unwrap_or_else(|| panic!("expected pair ({name_a}, {name_b}) in {out:?}"))
}

fn assert_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= SCORE_TOL,
        "{label}: expected {expected} ± {SCORE_TOL}, got {actual}",
    );
}

// --- Math properties of the containment function ----------------------

#[test]
fn containment_of_identical_sets_is_one() {
    let items = load_with_fingerprints("type1_exact.rs");
    let (_, fa) = &items[0];
    let (_, fb) = &items[1];
    assert_eq!(containment(fa, fb), 1.0);
}

#[test]
fn containment_of_empty_pair_is_one_and_one_sided_empty_is_zero() {
    let empty = Fingerprints::default();
    let other = {
        let items = load_with_fingerprints("type1_exact.rs");
        items.into_iter().next().unwrap().1
    };
    assert_eq!(
        containment(&empty, &empty),
        1.0,
        "two empty sets are vacuously equal"
    );
    assert_eq!(
        containment(&empty, &other),
        0.0,
        "exactly one empty set means containment is 0 by convention",
    );
    assert_eq!(
        containment(&other, &empty),
        0.0,
        "containment must be symmetric on the one-sided-empty case",
    );
}

#[test]
fn containment_is_input_symmetric() {
    // containment(A, B) == containment(B, A) — min() and intersection
    // are both symmetric in their inputs.
    let items = load_with_fingerprints("type3_gapped.rs");
    let a = &items[0].1;
    let b = &items[1].1;
    let ab = containment(a, b);
    let ba = containment(b, a);
    assert_eq!(ab, ba, "containment(a,b) must equal containment(b,a)");
}

#[test]
fn containment_of_subset_against_superset_is_one() {
    // The signature property of containment vs Jaccard: a strict
    // subset scores 1.0 against its superset, even though Jaccard
    // would be |A| / |A ∪ B| = |A| / |B| < 1.
    //
    // Build a real superset by taking a Type-1 fingerprint and
    // injecting a synthetic extra element into a copy.
    let items = load_with_fingerprints("type1_exact.rs");
    let base = items[0].1.clone();
    let mut superset = base.clone();
    // Find a fingerprint value not in the base set, then add it.
    let mut extra: u64 = 0xDEAD_BEEF_DEAD_BEEF;
    while superset.set.contains(&extra) {
        extra = extra.wrapping_add(1);
    }
    superset.set.insert(extra);
    assert!(
        superset.set.len() == base.set.len() + 1,
        "superset must be strictly larger than base",
    );

    let cont = containment(&base, &superset);
    assert_eq!(
        cont, 1.0,
        "subset against superset must score 1.0 (this is the property symmetric Jaccard lacks)",
    );

    // And sanity: Jaccard of the same pair would be |base| / |superset| < 1.
    let jaccard_equivalent = base.set.len() as f64 / superset.set.len() as f64;
    assert!(
        jaccard_equivalent < 1.0,
        "by construction, symmetric Jaccard would be < 1.0 here ({jaccard_equivalent})",
    );
}

// --- Pinned fixture scores --------------------------------------------

#[test]
fn type1_pair_scores_exactly_one() {
    let items = load_with_fingerprints("type1_exact.rs");
    let cfg = SimilarityConfig::default();
    let out = pairs(&items, &cfg);
    assert_eq!(out.len(), 1, "exactly one pair expected, got {out:?}");
    let p = &out[0];
    assert_eq!(p.score, 1.0);
    // Verify indices reference the original slice and are upper-triangular.
    assert!(p.a < p.b);
    let names = (items[p.a].0.name.as_str(), items[p.b].0.name.as_str());
    assert!(
        matches!(
            names,
            ("sum_positive_a", "sum_positive_b") | ("sum_positive_b", "sum_positive_a")
        ),
        "unexpected pair names: {names:?}",
    );
}

#[test]
fn type2_renamed_pair_scores_exactly_one() {
    // `scale_vec` and `shift_arr` differ only in identifier names and
    // literal values — both erased by normalization. Their fingerprint
    // sets must be identical and so must their containment.
    let items = load_with_fingerprints("type2_renamed.rs");
    let cfg = SimilarityConfig::default();
    let out = pairs(&items, &cfg);
    let p = find_pair_by_names(&items, &out, "scale_vec", "shift_arr");
    assert_eq!(
        p.score, 1.0,
        "type-2 renamed pair must score exactly 1.0, got {}",
        p.score,
    );
}

#[test]
fn type3_pair_scores_are_pinned_to_measured_values() {
    // Measured containment under the current normalizer/fingerprinter:
    //
    //   (base, with_log)       0.9412     |∩|=16  min(|A|,|B|)=17
    //   (base, reordered)      0.7647     |∩|=13  min(|A|,|B|)=17
    //   (with_log, reordered)  0.7273     |∩|=16  min(|A|,|B|)=22
    //
    // Pin each within ±SCORE_TOL so silent metric drift trips the
    // test rather than the calibration table downstream.
    let items = load_with_fingerprints("type3_gapped.rs");
    let cfg = SimilarityConfig {
        threshold: 0.0,
        min_lines: 0,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(out.len(), 3, "three Type-3 pairs expected, got {out:?}");

    let p_base_log = find_pair_by_names(&items, &out, "base", "with_log");
    let p_base_reord = find_pair_by_names(&items, &out, "base", "reordered");
    let p_log_reord = find_pair_by_names(&items, &out, "with_log", "reordered");

    assert_close(p_base_log.score, 0.9412, "(base, with_log)");
    assert_close(p_base_reord.score, 0.7647, "(base, reordered)");
    assert_close(p_log_reord.score, 0.7273, "(with_log, reordered)");
}

#[test]
fn type3_pairs_all_clear_default_threshold() {
    // Calibration check: every Type-3 pair must clear the shipped
    // default threshold. If the metric or threshold drifts such that
    // any Type-3 pair gets filtered out, this is the test that fails
    // — and a follow-up calibration change is needed.
    let items = load_with_fingerprints("type3_gapped.rs");
    let cfg = SimilarityConfig::default();
    let out = pairs(&items, &cfg);
    assert_eq!(
        out.len(),
        3,
        "all three Type-3 pairs must clear default threshold ({}); got {out:?}",
        cfg.threshold,
    );
}

#[test]
fn negative_pair_scores_are_pinned_below_default_threshold() {
    // Measured containment on the negatives fixture (all six pairs):
    //
    //   (tree_sum, format_pair)     0.1667
    //   (tree_sum, config_root)     0.2500
    //   (tree_sum, advance)         0.1667
    //   (format_pair, config_root)  0.2500
    //   (format_pair, advance)      0.1667
    //   (config_root, advance)      0.1667
    //
    // The fixture has four candidates -> six upper-triangular pairs.
    // Pin both the max (0.25) and the count.
    let items = load_with_fingerprints("negatives.rs");
    let cfg = SimilarityConfig {
        threshold: 0.0,
        min_lines: 0,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(out.len(), 6, "six negative pairs expected, got {out:?}");

    let max_neg = out.iter().map(|p| p.score).fold(0.0_f64, f64::max);
    assert_close(max_neg, 0.25, "max negative containment");

    let default_threshold = SimilarityConfig::default().threshold;
    assert!(
        max_neg < default_threshold,
        "every negative pair must sit below the default threshold ({default_threshold}); max was {max_neg}",
    );
}

#[test]
fn negative_fixture_produces_no_pairs_at_default_threshold() {
    let items = load_with_fingerprints("negatives.rs");
    let cfg = SimilarityConfig::default();
    let out = pairs(&items, &cfg);
    assert!(
        out.is_empty(),
        "negative fixture must produce zero pairs at default threshold, got {out:?}",
    );
}

#[test]
fn type3_minimum_exceeds_negative_maximum_with_clear_gap() {
    // The whole point of the metric+threshold choice: there must be a
    // wide, unambiguous gap between the lowest true-positive score
    // (Type-3 min) and the highest false-positive risk (negatives
    // max). Locked in here so any future change to fingerprinting or
    // normalization that compresses this gap fails loudly.
    let t3 = load_with_fingerprints("type3_gapped.rs");
    let t3_pairs = pairs(
        &t3,
        &SimilarityConfig {
            threshold: 0.0,
            min_lines: 0,
            min_nodes: 0,
        },
    );
    let t3_min = t3_pairs
        .iter()
        .map(|p| p.score)
        .fold(f64::INFINITY, f64::min);

    let neg = load_with_fingerprints("negatives.rs");
    let neg_pairs = pairs(
        &neg,
        &SimilarityConfig {
            threshold: 0.0,
            min_lines: 0,
            min_nodes: 0,
        },
    );
    let neg_max = neg_pairs.iter().map(|p| p.score).fold(0.0_f64, f64::max);

    assert!(
        t3_min > neg_max,
        "Type-3 min {t3_min} must exceed negatives max {neg_max}",
    );
    // Measured gap is ~0.47. Lock in a floor well below that so a
    // small calibration drift won't trip this, but a major one will.
    let gap = t3_min - neg_max;
    assert!(
        gap >= 0.30,
        "expected separation >= 0.30 between Type-3 min ({t3_min}) and negatives max ({neg_max}); got gap {gap}",
    );
}

// --- Structural / filter / index tests --------------------------------

#[test]
fn min_lines_filter_drops_short_candidates_before_pairing() {
    // Type-1 fixture: both functions are ~7-line bodies. Setting
    // `min_lines` above their span must drop them entirely and produce
    // no pair, even though they would otherwise score 1.0.
    let items = load_with_fingerprints("type1_exact.rs");
    let max_span = items
        .iter()
        .map(|(c, _)| c.end_line - c.start_line + 1)
        .max()
        .unwrap();

    let cfg = SimilarityConfig {
        threshold: 0.5,
        min_lines: max_span + 1,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert!(
        out.is_empty(),
        "min_lines={} must filter out every candidate (max span={}), got {out:?}",
        max_span + 1,
        max_span,
    );

    // Sanity: lowering min_lines back to 1 brings the pair back.
    let cfg = SimilarityConfig {
        threshold: 0.5,
        min_lines: 1,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(
        out.len(),
        1,
        "pair must reappear once min_lines is permissive"
    );
}

#[test]
fn min_nodes_filter_drops_low_node_count_candidates() {
    let items = load_with_fingerprints("type1_exact.rs");
    let max_nodes = items.iter().map(|(_, fps)| fps.node_count).max().unwrap();

    let cfg = SimilarityConfig {
        threshold: 0.5,
        min_lines: 0,
        min_nodes: max_nodes + 1,
    };
    let out = pairs(&items, &cfg);
    assert!(
        out.is_empty(),
        "min_nodes={} must filter every candidate (max node_count={}), got {out:?}",
        max_nodes + 1,
        max_nodes,
    );

    let cfg = SimilarityConfig {
        threshold: 0.5,
        min_lines: 0,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(out.len(), 1);
}

#[test]
fn threshold_uses_greater_or_equal_semantics() {
    // Type-1 pair scores 1.0; threshold=1.0 must still admit it.
    let items = load_with_fingerprints("type1_exact.rs");
    let cfg = SimilarityConfig {
        threshold: 1.0,
        min_lines: 0,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(
        out.len(),
        1,
        "threshold=1.0 must admit a perfect-score pair (>=, not >), got {out:?}",
    );
}

#[test]
fn pair_indices_reference_original_input_slice() {
    // After filtering some candidates out, the returned `a`/`b`
    // indices must still address the *original* `items` slice — that's
    // what callers (the JSON formatter, the clustering pass) expect.
    //
    // Build a mixed input: a small filler candidate at index 0 that
    // will be filtered out by min_nodes, then the two Type-1 clones at
    // indices 1 and 2. Filtering must drop index 0; the returned pair
    // must reference indices 1 and 2, not 0 and 1.
    let t1 = load_with_fingerprints("type1_exact.rs");
    assert!(t1.len() >= 2);

    // Synthesize a trivial candidate by parsing a one-statement block.
    let tiny_src = "{ 1 }";
    let tiny_block: syn::Block = syn::parse_str(tiny_src).unwrap();
    let tiny_norm = normalize_block(&tiny_block);
    let tiny_fps = Fingerprints::from_tree(&tiny_norm);
    let tiny_cand = Candidate {
        file: PathBuf::from("synthetic.rs"),
        name: "trivial".to_string(),
        start_line: 1,
        end_line: 1,
        block: tiny_block,
    };

    let mut items: Vec<(Candidate, Fingerprints)> = Vec::new();
    items.push((tiny_cand, tiny_fps));
    items.extend(t1);

    // Set min_nodes high enough to drop the trivial candidate (its
    // node count is < 5) but low enough to keep the T1 pair.
    let cfg = SimilarityConfig {
        threshold: 0.5,
        min_lines: 0,
        min_nodes: 10,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(
        out.len(),
        1,
        "expected exactly one surviving pair, got {out:?}"
    );
    let p = &out[0];
    assert_eq!(
        (p.a, p.b),
        (1, 2),
        "indices must reference the original slice positions (1 and 2), \
         not the post-filter positions (0 and 1); got ({}, {})",
        p.a,
        p.b,
    );
    assert!(p.a < p.b, "indices must be upper-triangular");
    assert_eq!(p.score, 1.0);
}

#[test]
fn pairs_emitted_in_upper_triangular_order() {
    // With three or more candidates we should see pairs in
    // lexicographic (a, b) order: (0,1), (0,2), (1,2), ...
    let items = load_with_fingerprints("type3_gapped.rs");
    let cfg = SimilarityConfig {
        threshold: 0.0,
        min_lines: 0,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert_eq!(
        out.len(),
        3,
        "three candidates -> three upper-triangular pairs"
    );
    let observed: Vec<(usize, usize)> = out.iter().map(|p| (p.a, p.b)).collect();
    assert_eq!(observed, vec![(0, 1), (0, 2), (1, 2)]);
}

#[test]
fn empty_input_produces_no_pairs() {
    let items: Vec<(Candidate, Fingerprints)> = Vec::new();
    let cfg = SimilarityConfig::default();
    let out = pairs(&items, &cfg);
    assert!(out.is_empty());
}

#[test]
fn single_candidate_produces_no_pairs() {
    let mut items = load_with_fingerprints("type1_exact.rs");
    items.truncate(1);
    let cfg = SimilarityConfig {
        threshold: 0.0,
        min_lines: 0,
        min_nodes: 0,
    };
    let out = pairs(&items, &cfg);
    assert!(out.is_empty(), "no pairs possible with one candidate");
}
