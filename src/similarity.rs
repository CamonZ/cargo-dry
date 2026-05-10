//! Pairwise similarity between candidate items.
//!
//! Given a slice of `(Candidate, Fingerprints)` pairs produced by
//! [`crate::collect`] + [`crate::normalize`] + [`crate::fingerprint`],
//! this pass:
//!
//! 1. Drops any candidate whose line span is shorter than
//!    `cfg.min_lines` or whose `Fingerprints::node_count` is smaller
//!    than `cfg.min_nodes`. These are the same `--min-lines` and
//!    `--min-nodes` knobs surfaced on the CLI; their job is to keep
//!    one-liner functions and trivial helpers out of the clone graph
//!    before we spend O(n²) comparing them to everything else.
//! 2. Computes asymmetric **containment** similarity between every
//!    remaining pair of fingerprint sets: `|A ∩ B| / min(|A|, |B|)`.
//! 3. Keeps only the pairs whose score is `>= cfg.threshold`.
//!
//! The returned indices are positions into the *original* input slice,
//! not into the post-filter view — downstream consumers (the JSON/text
//! formatter in T6, the clustering pass in T5) work in terms of the
//! original candidate list, so preserving those indices avoids a join
//! step at every callsite.
//!
//! ## Metric choice: containment over symmetric Jaccard
//!
//! cargo-dry's job is to detect Type-3 clones — pairs of functions
//! that share a core skeleton but where one side has extra statements
//! (logging, accumulators, reordered helper bindings). Symmetric
//! Jaccard `|A ∩ B| / |A ∪ B|` punishes one-sided additions
//! quadratically: the added statements inflate the union *and* leave
//! the intersection unchanged. On the Type-3 fixtures Jaccard lands
//! around 0.50–0.67 — well below any threshold that doesn't also let
//! noise in.
//!
//! Containment — `|A ∩ B| / min(|A|, |B|)` — asks instead "is the
//! smaller side nearly a subset of the larger?", which is exactly the
//! Type-3 clone-with-additions shape. On the same fixtures the three
//! Type-3 pairs land at 0.94, 0.76, and 0.73, while the unrelated
//! negatives top out at 0.25. That ~0.47 gap is what we want from a
//! v0 metric.
//!
//! Both-empty inputs return 1.0 (vacuously equal); one-side-empty
//! returns 0.0 (the empty side contributes nothing, so containment is
//! 0 by convention rather than `0/0`).
//!
//! ## Scaling note
//!
//! The pairwise sweep here is O(n²) over the filtered candidate set,
//! which is fine for v0 and the corpora cargo-dry is aimed at
//! (single-crate scans, typically <10k candidate items post-filter).
//! For larger corpora the right substitution is MinHash signatures
//! plus LSH banding at the `pairs` callsite: compute one MinHash per
//! candidate up front, band them to find the candidate-pairs whose
//! signatures collide in any band, and only compute the exact metric
//! for those. The exact inner loop ([`containment`]) stays — what
//! changes is the candidate-pair enumeration above it. Note that
//! containment is not directly MinHash-able (MinHash estimates
//! Jaccard); a containment-LSH scheme would need a different sketch
//! (e.g. b-bit MinHash with asymmetric estimation, or a separate
//! HyperLogLog over the smaller side).

use crate::collect::Candidate;
use crate::fingerprint::Fingerprints;

/// Filter and threshold knobs for the pairwise sweep.
///
/// `threshold`, `min_lines`, and `min_nodes` are surfaced on the CLI
/// as `--threshold`, `--min-lines`, and `--min-nodes`. Defaults here
/// match `src/main.rs` so library callers that don't want to thread a
/// CLI in get sensible behavior out of the box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimilarityConfig {
    /// Minimum containment similarity to retain a pair.
    pub threshold: f64,
    /// Minimum source-line span (`end_line - start_line + 1`) for a
    /// candidate to participate in pairing.
    pub min_lines: usize,
    /// Minimum normalized-AST node count (`Fingerprints::node_count`)
    /// for a candidate to participate in pairing.
    pub min_nodes: usize,
}

impl Default for SimilarityConfig {
    fn default() -> Self {
        Self {
            // 0.70 cleanly separates the Type-3 fixtures (min 0.73)
            // from the negatives fixture (max 0.25). See module docs.
            threshold: 0.70,
            min_lines: 4,
            min_nodes: 20,
        }
    }
}

/// A surviving similar pair: indices into the original input slice and
/// the containment score that landed them in the output.
///
/// `a` is always strictly less than `b` (we only ever emit the upper
/// triangle), so downstream consumers can treat `(a, b)` as a canonical
/// undirected edge without re-sorting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    pub a: usize,
    pub b: usize,
    pub score: f64,
}

/// Asymmetric containment similarity between two fingerprint sets:
/// `|A ∩ B| / min(|A|, |B|)`.
///
/// Returns `1.0` when both sets are empty (vacuously equal), and `0.0`
/// when exactly one of the two is empty — these are the only branches
/// where `min(|A|, |B|)` could be zero, and treating them explicitly
/// keeps the caller from ever seeing a `NaN`.
///
/// Containment is *symmetric in its inputs* — `containment(a, b) ==
/// containment(b, a)` — because `min(|A|, |B|)` is symmetric and so is
/// the intersection. What's "asymmetric" about it relative to Jaccard
/// is that `containment(A, A ∪ X) == 1.0` for any `X`: a strict subset
/// scores a perfect match against its superset. That's the property we
/// want for detecting Type-3 clones where one side has extra
/// statements.
pub fn containment(a: &Fingerprints, b: &Fingerprints) -> f64 {
    let an = a.set.len();
    let bn = b.set.len();
    if an == 0 && bn == 0 {
        return 1.0;
    }
    if an == 0 || bn == 0 {
        return 0.0;
    }
    // Iterate over the smaller set for the intersection count — same
    // result, fewer hash lookups when sizes differ.
    let (small, large, small_len) = if an <= bn {
        (&a.set, &b.set, an)
    } else {
        (&b.set, &a.set, bn)
    };
    let inter = small.iter().filter(|fp| large.contains(fp)).count();
    inter as f64 / small_len as f64
}

/// Compute pairwise containment over the input candidates, applying
/// `min_lines` and `min_nodes` filters first and the `threshold`
/// filter to the resulting scores.
///
/// The returned pairs are sorted by `(a, b)` ascending — pair indices
/// are in upper-triangular form (`a < b`) and emission order follows
/// the natural double-loop, which is already sorted.
///
/// Naive O(n²) over the post-filter set. See the module docs for where
/// MinHash + LSH would slot in.
pub fn pairs(items: &[(Candidate, Fingerprints)], cfg: &SimilarityConfig) -> Vec<Pair> {
    // Pre-filter: walk once, keep only the original indices that pass
    // both min-lines and min-nodes. We compare in the filtered space
    // for the inner loop but emit *original* indices so callers don't
    // have to round-trip through a remap.
    let kept: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, (cand, fps))| passes_filters(cand, fps, cfg))
        .map(|(i, _)| i)
        .collect();

    let mut out = Vec::new();
    for ki in 0..kept.len() {
        for kj in (ki + 1)..kept.len() {
            let i = kept[ki];
            let j = kept[kj];
            let score = containment(&items[i].1, &items[j].1);
            if score >= cfg.threshold {
                out.push(Pair { a: i, b: j, score });
            }
        }
    }
    out
}

fn passes_filters(cand: &Candidate, fps: &Fingerprints, cfg: &SimilarityConfig) -> bool {
    // `end_line - start_line + 1` is the inclusive line span; `syn`
    // gives 1-based line numbers and `end_line >= start_line` always
    // holds for a parsed block, so this can't underflow.
    let span = cand
        .end_line
        .saturating_sub(cand.start_line)
        .saturating_add(1);
    span >= cfg.min_lines && fps.node_count >= cfg.min_nodes
}
