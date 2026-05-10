//! Duplication-debt metric: a scale-invariant ratio quantifying how
//! much of the scanned corpus could plausibly be abstracted away.
//!
//! Given the clone classes emitted by [`crate::cluster::clusters`] and
//! the original `(Candidate, Fingerprints)` slice the rest of the
//! pipeline ran on, this pass produces:
//!
//! 1. A per-class **abstractable mass**:
//!
//!    ```text
//!    m_c = (k_c - 1) * avg_node_count_c * avg_score_c
//!    ```
//!
//!    where `k_c` is the number of members in class `c`,
//!    `avg_node_count_c` is the mean normalized-AST node count across
//!    those members, and `avg_score_c` is the mean intra-class pairwise
//!    containment. The `(k - 1)` factor is the deliberate "you'd still
//!    need to keep one copy after refactoring" discount — a class of
//!    two clones is one redundancy, not two.
//!
//! 2. A global **duplication-debt ratio**:
//!
//!    ```text
//!    ratio = (sum over classes of m_c)
//!          / (sum over participating candidates of node_count_i)
//!    ```
//!
//!    The denominator is the total normalized node count across every
//!    candidate that **could have participated in clustering** — i.e.
//!    the same `min_lines` / `min_nodes` filter used by
//!    [`crate::similarity::pairs`]. Candidates that the filter drops
//!    are dropped here too: they can never appear in a class, so
//!    including them in the denominator would dilute the ratio purely
//!    as a function of how many tiny one-liner helpers happen to live
//!    in the file. The filter is configurable so the same
//!    [`crate::similarity::SimilarityConfig`] threads through every
//!    pass.
//!
//! ## Properties
//!
//! - **Scale-invariant.** A codebase with twice as many functions but
//!   the same duplication shape produces the same ratio. This makes
//!   the metric comparable across crates and over time.
//! - **Bounded in `[0, 1]`.** Each class contributes at most its
//!   members' total nodes to the numerator (because `avg_score ≤ 1`
//!   and `(k-1)/k ≤ 1`), and class members are disjoint (clustering
//!   produces a partition of the touched vertices), so the numerator
//!   never exceeds the denominator. See `debt_ratio_is_bounded_by_one`.
//! - **Zero when there are no clones.** No classes means an empty
//!   numerator regardless of the denominator. Returns `0.0` (not
//!   `NaN`) even when the denominator itself is zero — see the
//!   `denominator` field's documentation.
//!
//! ## Calibration on the headline cases
//!
//! - All-unique functions (no class clears the similarity threshold):
//!   ratio = 0.
//! - Identical twins (two candidates, same shape, no other input):
//!   numerator = `1 * s * 1.0 = s`, denominator = `2s`, ratio = 0.5.
//! - Half-cloned (four candidates of equal size, one identical pair,
//!   two singletons): numerator = `s`, denominator = `4s`, ratio = 0.25.
//!
//! These three points anchor the ratio's interpretation: 0 means no
//! detected duplication, ~0.5 means "every byte you scanned has a
//! twin", and intermediate values quantify "how much of the corpus
//! could be abstracted away if every detected clone class were
//! collapsed to one member."
//!
//! ## Drill-down
//!
//! [`DebtReport::per_class`] preserves the abstractable mass of every
//! class in the same order the cluster pass emitted them (smallest
//! member index first). The T6 text/JSON formatter consumes this to
//! show "where the debt concentrates" — typically a handful of large
//! clusters dominate the global mass, and listing per-class mass lets
//! users prioritize.

use crate::cluster::CloneClass;
use crate::collect::Candidate;
use crate::fingerprint::Fingerprints;
use crate::similarity::SimilarityConfig;

/// Per-class duplication contribution. Mirrors the fields of
/// [`CloneClass`] needed to explain the mass, plus the derived mass
/// itself.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassDebt {
    /// Candidate indices in this class, sorted ascending — copied from
    /// the source [`CloneClass`] so callers don't need to keep both
    /// slices around when rendering.
    pub members: Vec<usize>,
    /// Number of members (`k_c`). Always `>= 2` for classes that come
    /// out of [`crate::cluster::clusters`]; the formula still produces
    /// zero for a hand-built singleton, but we never emit those.
    pub k: usize,
    /// Mean normalized-AST node count across the class members
    /// (copied from [`CloneClass::avg_node_count`]).
    pub avg_node_count: f64,
    /// Mean intra-class pairwise containment
    /// (copied from [`CloneClass::avg_score`]).
    pub avg_score: f64,
    /// `(k - 1) * avg_node_count * avg_score`. The class's contribution
    /// to the global numerator.
    pub abstractable_mass: f64,
}

/// Whole-corpus duplication-debt report.
#[derive(Debug, Clone, PartialEq)]
pub struct DebtReport {
    /// Global ratio in `[0, 1]`. `0.0` when there are no clone classes
    /// or when the denominator is zero (no candidate cleared the
    /// `min_lines` / `min_nodes` filter).
    pub ratio: f64,
    /// Sum of [`ClassDebt::abstractable_mass`] across every class —
    /// the numerator of `ratio`.
    pub total_abstractable_mass: f64,
    /// Sum of `Fingerprints::node_count` across every candidate that
    /// passed the `min_lines` / `min_nodes` filter — the denominator
    /// of `ratio`. Exposed so callers can sanity-check the ratio
    /// against the corpus size, and so the JSON formatter in T6 can
    /// surface both halves of the fraction.
    pub denominator: f64,
    /// Per-class breakdown, in the same order [`crate::cluster::clusters`]
    /// emitted the classes (smallest-member-index ascending).
    pub per_class: Vec<ClassDebt>,
}

/// Compute the duplication-debt report.
///
/// `items` is the same `(Candidate, Fingerprints)` slice that was fed
/// to [`crate::cluster::clusters`]; `classes` is its output. `cfg`
/// provides the `min_lines` / `min_nodes` filter applied to the
/// denominator — pass the same [`SimilarityConfig`] the similarity
/// pass used, otherwise the ratio's interpretation drifts (the
/// numerator counts only candidates that could have participated in
/// clustering, so the denominator must count the same set).
///
/// Filtering invariant: every member of a [`CloneClass`] must already
/// pass `cfg`'s filter, because the similarity pass that built the
/// edges applied the filter before pairing. We don't re-validate that
/// here — it's a structural invariant of the pipeline, not user input.
pub fn debt(
    items: &[(Candidate, Fingerprints)],
    classes: &[CloneClass],
    cfg: &SimilarityConfig,
) -> DebtReport {
    let per_class: Vec<ClassDebt> = classes.iter().map(class_debt).collect();
    let total_abstractable_mass: f64 = per_class.iter().map(|c| c.abstractable_mass).sum();

    let denominator: f64 = items
        .iter()
        .filter(|(cand, fps)| passes_filters(cand, fps, cfg))
        .map(|(_, fps)| fps.node_count as f64)
        .sum();

    let ratio = if denominator > 0.0 {
        total_abstractable_mass / denominator
    } else {
        0.0
    };

    DebtReport {
        ratio,
        total_abstractable_mass,
        denominator,
        per_class,
    }
}

/// Build a [`ClassDebt`] from a [`CloneClass`]. Pure projection — no
/// access to the original candidate slice required.
fn class_debt(c: &CloneClass) -> ClassDebt {
    let k = c.members.len();
    // `(k - 1)` cast through f64 to keep the multiplication in one
    // domain. `k == 0` can't come out of `clusters()` (singletons are
    // dropped, empty classes aren't built), but the saturating form
    // keeps the function total for any caller that hand-builds a
    // CloneClass.
    let factor = (k.saturating_sub(1)) as f64;
    let abstractable_mass = factor * c.avg_node_count * c.avg_score;
    ClassDebt {
        members: c.members.clone(),
        k,
        avg_node_count: c.avg_node_count,
        avg_score: c.avg_score,
        abstractable_mass,
    }
}

/// Same filter the similarity pass applies. Duplicated rather than
/// re-exported to keep `similarity.rs`'s public surface narrow — the
/// filter is an implementation detail there, and we'd rather pay a
/// few lines than widen the API of an upstream module just so a
/// downstream one can reuse it.
fn passes_filters(cand: &Candidate, fps: &Fingerprints, cfg: &SimilarityConfig) -> bool {
    let span = cand
        .end_line
        .saturating_sub(cand.start_line)
        .saturating_add(1);
    span >= cfg.min_lines && fps.node_count >= cfg.min_nodes
}

#[cfg(test)]
mod tests {
    //! Unit tests for the metric formula against synthetic inputs.
    //! Fixture-driven end-to-end coverage (and the headline ratio
    //! values for Type-1/2/3) lives in `tests/debt.rs`; what's here is
    //! the algebraic contract — formula correctness, singleton
    //! contribution, bounds, empty inputs — without involving `syn` or
    //! the rest of the pipeline.
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    /// Build a synthetic `(Candidate, Fingerprints)` slice where item
    /// `i` has `node_count = node_counts[i]` and a line span large
    /// enough to clear the default filter. Only `node_count` and the
    /// line span matter for the metric; the rest is filler.
    fn synth_items(node_counts: &[usize]) -> Vec<(Candidate, Fingerprints)> {
        node_counts
            .iter()
            .enumerate()
            .map(|(i, &nc)| {
                let block: syn::Block = syn::parse_str("{}").unwrap();
                let cand = Candidate {
                    file: PathBuf::from("synthetic.rs"),
                    name: format!("item_{i}"),
                    start_line: 1,
                    // Wide line span so default min_lines (4) never
                    // drops the synthetic candidates.
                    end_line: 100,
                    block,
                };
                let fps = Fingerprints {
                    set: HashSet::new(),
                    node_count: nc,
                };
                (cand, fps)
            })
            .collect()
    }

    fn synth_class(members: Vec<usize>, avg_node_count: f64, avg_score: f64) -> CloneClass {
        CloneClass {
            members,
            avg_score,
            avg_node_count,
        }
    }

    // --- Formula correctness -----------------------------------------

    #[test]
    fn formula_is_k_minus_one_times_size_times_score() {
        // Hand-checked: k=3, s=20, score=0.8 -> 2 * 20 * 0.8 = 32.0
        let c = synth_class(vec![0, 1, 2], 20.0, 0.8);
        let cd = class_debt(&c);
        assert_eq!(cd.k, 3);
        assert_eq!(cd.avg_node_count, 20.0);
        assert_eq!(cd.avg_score, 0.8);
        assert_eq!(
            cd.abstractable_mass, 32.0,
            "abstractable_mass must equal (k-1) * avg_node_count * avg_score",
        );
    }

    #[test]
    fn formula_for_identical_pair_equals_size() {
        // k=2, score=1.0, s=s -> mass = s. The "identical twin"
        // baseline that anchors the ratio's interpretation.
        let c = synth_class(vec![0, 1], 17.0, 1.0);
        assert_eq!(class_debt(&c).abstractable_mass, 17.0);
    }

    #[test]
    fn singleton_class_contributes_zero_mass_defensively() {
        // `clusters()` never emits a singleton, but if a caller
        // hand-builds one we must still return zero rather than
        // panicking or producing negative mass via `(0_usize - 1)`.
        let c = synth_class(vec![5], 100.0, 1.0);
        let cd = class_debt(&c);
        assert_eq!(cd.k, 1);
        assert_eq!(
            cd.abstractable_mass, 0.0,
            "singleton classes must contribute zero abstractable mass",
        );
    }

    #[test]
    fn empty_class_contributes_zero_mass_defensively() {
        let c = synth_class(vec![], 50.0, 1.0);
        let cd = class_debt(&c);
        assert_eq!(cd.k, 0);
        assert_eq!(cd.abstractable_mass, 0.0);
    }

    // --- Ratio + denominator ----------------------------------------

    #[test]
    fn empty_inputs_produce_zero_ratio_not_nan() {
        let report = debt(&[], &[], &SimilarityConfig::default());
        assert_eq!(report.ratio, 0.0);
        assert_eq!(report.total_abstractable_mass, 0.0);
        assert_eq!(report.denominator, 0.0);
        assert!(report.per_class.is_empty());
    }

    #[test]
    fn no_classes_means_zero_ratio_even_with_items() {
        // Node counts well above the default min_nodes=20 so every
        // candidate clears the filter and the denominator includes
        // them all.
        let items = synth_items(&[100, 100, 100]);
        let report = debt(&items, &[], &SimilarityConfig::default());
        assert_eq!(report.ratio, 0.0);
        assert_eq!(report.total_abstractable_mass, 0.0);
        // Denominator still reflects the (unfilterable) corpus.
        assert_eq!(report.denominator, 300.0);
    }

    #[test]
    fn identical_twin_inputs_produce_ratio_one_half() {
        // The headline calibration point: two candidates of the same
        // size, perfect-score class — ratio must be exactly 0.5.
        let items = synth_items(&[20, 20]);
        let classes = vec![synth_class(vec![0, 1], 20.0, 1.0)];
        let report = debt(&items, &classes, &SimilarityConfig::default());
        assert_eq!(report.total_abstractable_mass, 20.0);
        assert_eq!(report.denominator, 40.0);
        assert_eq!(report.ratio, 0.5);
    }

    #[test]
    fn half_cloned_inputs_produce_a_meaningful_intermediate_ratio() {
        // Four equal-sized candidates, one identical pair + two
        // singletons (which clustering wouldn't emit). Expected:
        //   numerator   = 1 * 20 * 1.0 = 20
        //   denominator = 4 * 20       = 80
        //   ratio       = 0.25
        let items = synth_items(&[20, 20, 20, 20]);
        let classes = vec![synth_class(vec![0, 1], 20.0, 1.0)];
        let report = debt(&items, &classes, &SimilarityConfig::default());
        assert_eq!(report.total_abstractable_mass, 20.0);
        assert_eq!(report.denominator, 80.0);
        assert_eq!(report.ratio, 0.25);
        assert!(
            report.ratio > 0.0 && report.ratio < 0.5,
            "half-cloned ratio must sit strictly between zero and the identical-twin baseline",
        );
    }

    #[test]
    fn all_unique_inputs_produce_ratio_zero() {
        // No clone classes at all (the all-unique case). Sizes are
        // all >= the default min_nodes=20 so every candidate
        // contributes to the denominator.
        let items = synth_items(&[20, 30, 40, 50, 60]);
        let report = debt(&items, &[], &SimilarityConfig::default());
        assert_eq!(report.ratio, 0.0);
        assert_eq!(report.total_abstractable_mass, 0.0);
        assert_eq!(report.denominator, (20 + 30 + 40 + 50 + 60) as f64);
    }

    #[test]
    fn denominator_excludes_filtered_candidates() {
        // Two candidates: one with node_count 30 (passes default
        // min_nodes=20), one with node_count 5 (fails). Only the
        // passing one contributes to the denominator. We provide an
        // empty class list so the numerator stays zero — the test is
        // purely about denominator filtering.
        let items = synth_items(&[30, 5]);
        let report = debt(&items, &[], &SimilarityConfig::default());
        assert_eq!(
            report.denominator, 30.0,
            "candidates that fail the min_nodes filter must be excluded from the denominator",
        );
        assert_eq!(report.ratio, 0.0);
    }

    #[test]
    fn denominator_excludes_short_line_spans() {
        // One 3-line candidate (fails default min_lines=4), one
        // 100-line candidate. Same filtering contract as similarity.
        let mut items = synth_items(&[40, 40]);
        items[0].0.start_line = 10;
        items[0].0.end_line = 12; // 3-line span, fails
        let report = debt(&items, &[], &SimilarityConfig::default());
        assert_eq!(report.denominator, 40.0);
    }

    #[test]
    fn per_class_preserves_input_order() {
        // Two classes; output preserves the order `clusters()`
        // produced (smallest-member-index ascending). Sizes 25 each
        // (above default min_nodes=20).
        let items = synth_items(&[25, 25, 25, 25]);
        let classes = vec![
            synth_class(vec![0, 1], 25.0, 1.0),
            synth_class(vec![2, 3], 25.0, 0.8),
        ];
        let report = debt(&items, &classes, &SimilarityConfig::default());
        assert_eq!(report.per_class.len(), 2);
        assert_eq!(report.per_class[0].members, vec![0, 1]);
        assert_eq!(report.per_class[1].members, vec![2, 3]);
        assert_eq!(report.per_class[0].abstractable_mass, 25.0);
        // (2-1) * 25 * 0.8 = 20.0
        assert_eq!(report.per_class[1].abstractable_mass, 20.0);
        assert_eq!(report.total_abstractable_mass, 45.0);
        // Denominator = 4 * 25 = 100, ratio = 45 / 100 = 0.45.
        assert_eq!(report.denominator, 100.0);
        assert!((report.ratio - 0.45).abs() < 1e-12);
    }

    // --- Bounds ------------------------------------------------------

    #[test]
    fn debt_ratio_is_bounded_by_one() {
        // Worst case: every candidate participates in one perfect-
        // score class. Ratio = (k-1)/k, strictly less than 1. Sizes
        // 25 each (above default min_nodes=20).
        let items = synth_items(&[25, 25, 25, 25, 25]);
        let classes = vec![synth_class(vec![0, 1, 2, 3, 4], 25.0, 1.0)];
        let report = debt(&items, &classes, &SimilarityConfig::default());
        // (5-1) * 25 * 1.0 = 100; 5 * 25 = 125; 100/125 = 0.8.
        assert!(
            report.ratio <= 1.0,
            "ratio must never exceed 1.0, got {}",
            report.ratio,
        );
        assert!((report.ratio - 0.8).abs() < 1e-12);
    }

    #[test]
    fn debt_ratio_stays_below_one_for_two_perfect_classes() {
        // Two disjoint perfect-score classes covering every
        // candidate. Should approach but not exceed 1.0.
        let items = synth_items(&[25, 25, 25, 25]);
        let classes = vec![
            synth_class(vec![0, 1], 25.0, 1.0),
            synth_class(vec![2, 3], 25.0, 1.0),
        ];
        let report = debt(&items, &classes, &SimilarityConfig::default());
        // numerator = 1*25 + 1*25 = 50; denominator = 100; ratio = 0.5.
        assert_eq!(report.ratio, 0.5);
        assert!(report.ratio <= 1.0);
    }

    #[test]
    fn zero_denominator_yields_zero_ratio_not_nan() {
        // All candidates filtered out. Numerator from a class still
        // gets reported (so the per-class breakdown is useful), but
        // the ratio is defined as 0.0 to avoid NaN.
        let items = synth_items(&[5, 5]); // both fail min_nodes=20
        let classes = vec![synth_class(vec![0, 1], 5.0, 1.0)];
        let report = debt(&items, &classes, &SimilarityConfig::default());
        assert_eq!(report.denominator, 0.0);
        assert_eq!(report.total_abstractable_mass, 5.0);
        assert_eq!(
            report.ratio, 0.0,
            "zero denominator must produce 0.0 (not NaN/inf)",
        );
        assert!(report.ratio.is_finite());
    }
}
