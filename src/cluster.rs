//! Clone-class clustering: connected components over the similarity graph.
//!
//! Given the [`Pair`](crate::similarity::Pair) list produced by
//! [`crate::similarity::pairs`] — undirected edges between candidate
//! indices whose containment score cleared the threshold — this pass
//! groups the candidates into **clone classes**: maximal sets of
//! candidates that are transitively reachable from each other through
//! similarity edges.
//!
//! The pairwise sweep is *local* (each pair is judged on its own); real
//! duplication clusters are *global* (a single piece of logic copied
//! into N call sites produces N candidates that all belong in one
//! report row, not N(N-1)/2 separate pair rows). Clustering is what
//! turns the local view into the global one.
//!
//! ## Algorithm
//!
//! Standard union-find / disjoint-set with path compression and
//! union-by-rank. Vertices are candidate indices (in the *original*
//! input slice — same convention as [`crate::similarity::Pair`]), edges
//! are the input pairs. The two endpoints of every input pair get
//! unioned; whatever connected components fall out are the clone classes.
//!
//! Path compression keeps `find` amortized near-constant; union-by-rank
//! keeps the trees shallow. Together they give the standard
//! near-linear-in-pairs total cost — fine for the v0 corpus sizes
//! (single-crate scans), and the right primitive to keep when the
//! pairwise sweep gets swapped for MinHash+LSH later: the clustering
//! contract doesn't change, only its input edge list.
//!
//! ## Class shape and what we summarize
//!
//! Each emitted [`CloneClass`] carries:
//!
//! - `members` — the candidate indices in the class, sorted ascending
//!   for deterministic output (the report formatter in T6 prints these
//!   verbatim; tests pin exact orderings; downstream metric code in T7
//!   indexes back into the candidate array).
//! - `avg_score` — arithmetic mean of the **intra-class** pair scores
//!   (every pair `(i, j)` with `i, j ∈ members` that appears in the
//!   input edge list). The underlying score is asymmetric containment
//!   (see [`crate::similarity`]); the field is named generically so
//!   future metric swaps don't require an API rename.
//! - `avg_node_count` — arithmetic mean of `Fingerprints::node_count`
//!   across the class members. Feeds the `s` (size) factor of the T7
//!   metric `(k-1) * s * avg_score`.
//!
//! ## Singleton drop
//!
//! Classes of size 1 are filtered before emission. A lone vertex with
//! no edges is by definition not a clone class; carrying it forward
//! would inflate the report and corrupt every aggregate the T7 metric
//! computes. This matches the ticket's "classes-of-size-1 are dropped
//! from the report" requirement.
//!
//! ## Determinism
//!
//! Two passes establish full determinism without sorting the input:
//!
//! 1. **Within a class**: members are sorted by their original index
//!    after the components are extracted.
//! 2. **Across classes**: classes are sorted by their smallest member
//!    index ascending. (Size-desc-then-min-index was considered but
//!    the smallest-member rule is simpler, matches how the report will
//!    read top-to-bottom in source order, and a stable size-based view
//!    is one `.sort_by_key` away for any caller that wants it.)
//!
//! No HashMap iteration order ever leaks into the output.

use crate::collect::Candidate;
use crate::fingerprint::Fingerprints;
use crate::similarity::Pair;

/// One clone class: a connected component of the similarity graph.
///
/// `members` are indices into the *original* candidate slice (the same
/// slice that was passed to [`crate::similarity::pairs`]), sorted
/// ascending. `avg_score` and `avg_node_count` are intra-class
/// aggregates — see the module docs for exact definitions.
#[derive(Debug, Clone, PartialEq)]
pub struct CloneClass {
    /// Candidate indices in this class, sorted ascending.
    pub members: Vec<usize>,
    /// Arithmetic mean of the intra-class pair scores. The underlying
    /// score is asymmetric containment (see [`crate::similarity`]).
    pub avg_score: f64,
    /// Arithmetic mean of `Fingerprints::node_count` across `members`.
    pub avg_node_count: f64,
}

/// Group `pairs` into clone classes (connected components) and emit
/// classes of size >= 2, sorted deterministically.
///
/// `items` is the same `(Candidate, Fingerprints)` slice that produced
/// `pairs` — only the [`Fingerprints::node_count`] field is read, to
/// compute the `avg_node_count` per class. The `Candidate` payload is
/// accepted (rather than just a `&[Fingerprints]`) so callers can keep
/// using one shared slice across the whole pipeline without splitting
/// it apart for this pass.
///
/// `pairs` must reference indices in `items`; any `Pair` with an
/// out-of-range endpoint is silently skipped (defensive — the contract
/// is that [`crate::similarity::pairs`] never emits such a pair).
///
/// The returned vector is empty if no class has >= 2 members.
pub fn clusters(items: &[(Candidate, Fingerprints)], pairs: &[Pair]) -> Vec<CloneClass> {
    if items.is_empty() {
        return Vec::new();
    }

    let mut dsu = DisjointSet::new(items.len());
    for p in pairs {
        if p.a >= items.len() || p.b >= items.len() {
            continue;
        }
        dsu.union(p.a, p.b);
    }

    // Bucket vertices by root, but bucket only vertices that participated
    // in *some* edge. A vertex that never appears in `pairs` is by
    // definition a singleton component and will be dropped anyway, so
    // there's no reason to materialize it.
    let mut touched = vec![false; items.len()];
    for p in pairs {
        if p.a < items.len() {
            touched[p.a] = true;
        }
        if p.b < items.len() {
            touched[p.b] = true;
        }
    }

    // root -> members. Use a Vec keyed by root index rather than a
    // HashMap so the output ordering is fully deterministic without an
    // explicit sort of the keys.
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    for (i, t) in touched.iter().enumerate() {
        if *t {
            let r = dsu.find(i);
            buckets[r].push(i);
        }
    }

    let mut out: Vec<CloneClass> = Vec::new();
    for mut members in buckets.into_iter().filter(|m| m.len() >= 2) {
        members.sort_unstable();

        let avg_score = mean_intra_class_score(&members, pairs);
        let avg_node_count = mean_node_count(&members, items);

        out.push(CloneClass {
            members,
            avg_score,
            avg_node_count,
        });
    }

    // Determinism across classes: smallest member index ascending.
    // `members` is already sorted so `members[0]` is the class min.
    out.sort_by_key(|c| c.members[0]);
    out
}

/// Mean of the scores of every pair `(i, j)` in `pairs` with both
/// endpoints in `members`. Returns `0.0` if no such pair exists, which
/// can't happen for a well-formed class (size >= 2 implies at least
/// one connecting edge) but is the right defensive value for any
/// future caller that hands in a hand-built class.
fn mean_intra_class_score(members: &[usize], pairs: &[Pair]) -> f64 {
    // Membership test on a small `Vec<usize>` via binary search — the
    // caller sorts `members` ascending before calling. Avoids allocating
    // a HashSet per class.
    debug_assert!(
        members.windows(2).all(|w| w[0] < w[1]),
        "members must be sorted ascending and deduplicated",
    );
    let in_class = |idx: usize| members.binary_search(&idx).is_ok();

    let mut sum = 0.0;
    let mut n = 0usize;
    for p in pairs {
        if in_class(p.a) && in_class(p.b) {
            sum += p.score;
            n += 1;
        }
    }
    if n == 0 { 0.0 } else { sum / n as f64 }
}

fn mean_node_count(members: &[usize], items: &[(Candidate, Fingerprints)]) -> f64 {
    if members.is_empty() {
        return 0.0;
    }
    let total: usize = members.iter().map(|&i| items[i].1.node_count).sum();
    total as f64 / members.len() as f64
}

/// Disjoint-set / union-find with path compression and union-by-rank.
///
/// Kept private to this module — the `clusters` function is the only
/// public surface T5 needs. If a second consumer ever wants the
/// primitive, lift it to a sibling module then; for now keeping it
/// hidden avoids committing to a public algorithm shape.
struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u32>,
}

impl DisjointSet {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            rank: vec![0; n],
        }
    }

    /// Find the representative of `x`'s component, applying full path
    /// compression on the way up. Iterative — recursive find blows the
    /// stack on adversarial input shapes (a long chain built by repeated
    /// `union(i, i+1)`), and the iterative two-pass form is the
    /// standard fix.
    fn find(&mut self, x: usize) -> usize {
        // First pass: walk to the root.
        let mut root = x;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        // Second pass: point every node on the path directly at the root.
        let mut cur = x;
        while self.parent[cur] != root {
            let next = self.parent[cur];
            self.parent[cur] = root;
            cur = next;
        }
        root
    }

    /// Union the components of `a` and `b`. Higher-rank tree absorbs
    /// the lower-rank tree; equal-rank unions bump the surviving rank
    /// by one. No-op when the two are already in the same component.
    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        let (small, large) = if self.rank[ra] < self.rank[rb] {
            (ra, rb)
        } else if self.rank[ra] > self.rank[rb] {
            (rb, ra)
        } else {
            self.rank[ra] += 1;
            (rb, ra)
        };
        self.parent[small] = large;
    }
}

#[cfg(test)]
mod tests {
    //! Unit tests for the union-find primitive and the clustering driver
    //! against synthetic edge lists. Fixture-driven end-to-end coverage
    //! lives in `tests/cluster.rs`; what's here is the algorithmic
    //! contract — transitive closure, isolated vertices, idempotent
    //! unions, deterministic ordering — without involving `syn`,
    //! normalization, or fingerprinting.
    use super::*;
    use crate::collect::Candidate;
    use crate::fingerprint::Fingerprints;
    use std::collections::HashSet;
    use std::path::PathBuf;

    // --- DisjointSet primitive --------------------------------------

    #[test]
    fn disjoint_set_starts_with_each_element_in_its_own_set() {
        let mut d = DisjointSet::new(4);
        let roots: HashSet<usize> = (0..4).map(|i| d.find(i)).collect();
        assert_eq!(roots.len(), 4, "each element must be its own root");
    }

    #[test]
    fn disjoint_set_union_merges_components() {
        let mut d = DisjointSet::new(5);
        d.union(0, 1);
        d.union(2, 3);
        assert_eq!(d.find(0), d.find(1));
        assert_eq!(d.find(2), d.find(3));
        assert_ne!(d.find(0), d.find(2));
        assert_ne!(d.find(0), d.find(4), "4 is still isolated");
    }

    #[test]
    fn disjoint_set_transitive_closure_via_chained_unions() {
        // 0-1, 1-2, 2-3 must collapse to a single component {0,1,2,3}.
        let mut d = DisjointSet::new(5);
        d.union(0, 1);
        d.union(1, 2);
        d.union(2, 3);
        let root = d.find(0);
        for i in [1, 2, 3] {
            assert_eq!(d.find(i), root, "vertex {i} must share root with 0");
        }
        assert_ne!(d.find(4), root, "4 stays isolated");
    }

    #[test]
    fn disjoint_set_repeated_union_is_idempotent() {
        let mut d = DisjointSet::new(3);
        d.union(0, 1);
        let r1 = d.find(0);
        d.union(0, 1);
        d.union(1, 0);
        let r2 = d.find(0);
        assert_eq!(r1, r2, "redundant unions must not change membership");
        assert_eq!(d.find(0), d.find(1));
    }

    #[test]
    fn disjoint_set_handles_long_chain_without_stack_overflow() {
        // The iterative `find` is the only form that's safe against a
        // long chain built by `union(i, i+1)` for many i. 50_000 is
        // comfortably above any recursive default stack on the
        // platforms we ship to.
        const N: usize = 50_000;
        let mut d = DisjointSet::new(N);
        for i in 0..(N - 1) {
            d.union(i, i + 1);
        }
        let root = d.find(0);
        assert_eq!(d.find(N - 1), root, "chain must collapse to one root");
    }

    // --- clusters() driver: synthetic ------------------------------

    /// Build a synthetic `(Candidate, Fingerprints)` slice of `n` items
    /// where item `i` has `node_count = node_counts[i]`. Candidate
    /// fields besides `name` are filler — clustering ignores them.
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
                    end_line: 1,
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

    fn pair(a: usize, b: usize, score: f64) -> Pair {
        Pair { a, b, score }
    }

    #[test]
    fn empty_input_produces_no_classes() {
        let items: Vec<(Candidate, Fingerprints)> = Vec::new();
        let out = clusters(&items, &[]);
        assert!(out.is_empty());
    }

    #[test]
    fn no_pairs_means_no_classes_even_with_many_items() {
        let items = synth_items(&[10, 20, 30, 40]);
        let out = clusters(&items, &[]);
        assert!(
            out.is_empty(),
            "without edges every vertex is a singleton and must be dropped",
        );
    }

    #[test]
    fn singleton_components_are_filtered_from_output() {
        // 4 items, one edge between 0 and 1. Items 2 and 3 are
        // singletons and must not appear.
        let items = synth_items(&[10, 20, 30, 40]);
        let pairs = vec![pair(0, 1, 0.9)];
        let out = clusters(&items, &pairs);
        assert_eq!(out.len(), 1, "exactly one non-singleton class expected");
        assert_eq!(out[0].members, vec![0, 1]);
    }

    #[test]
    fn pair_of_two_forms_a_class_with_exact_aggregates() {
        let items = synth_items(&[10, 20]);
        let pairs = vec![pair(0, 1, 0.85)];
        let out = clusters(&items, &pairs);
        assert_eq!(out.len(), 1);
        let c = &out[0];
        assert_eq!(c.members, vec![0, 1]);
        assert_eq!(c.avg_score, 0.85, "single edge -> mean = that edge");
        assert_eq!(c.avg_node_count, 15.0, "mean of [10, 20] = 15.0");
    }

    #[test]
    fn transitive_closure_collapses_three_into_one_class() {
        // Edges 0-1 and 1-2 (no direct 0-2) must collapse into one
        // class {0, 1, 2}. This is the core "transitive grouping"
        // property the ticket title calls out.
        let items = synth_items(&[10, 20, 30]);
        let pairs = vec![pair(0, 1, 0.9), pair(1, 2, 0.8)];
        let out = clusters(&items, &pairs);
        assert_eq!(out.len(), 1, "must merge into one class via transitivity");
        let c = &out[0];
        assert_eq!(c.members, vec![0, 1, 2]);
        assert_eq!(c.avg_score, (0.9 + 0.8) / 2.0);
        assert_eq!(c.avg_node_count, (10.0 + 20.0 + 30.0) / 3.0);
    }

    #[test]
    fn fully_connected_triangle_averages_all_three_edges() {
        let items = synth_items(&[10, 10, 10]);
        let pairs = vec![pair(0, 1, 1.0), pair(0, 2, 0.8), pair(1, 2, 0.6)];
        let out = clusters(&items, &pairs);
        assert_eq!(out.len(), 1);
        let c = &out[0];
        assert_eq!(c.members, vec![0, 1, 2]);
        assert!(
            (c.avg_score - (1.0 + 0.8 + 0.6) / 3.0).abs() < 1e-12,
            "avg over all three intra-class edges, got {}",
            c.avg_score,
        );
    }

    #[test]
    fn multiple_disjoint_classes_are_kept_separate_and_ordered_by_min_index() {
        // Two clusters: {1, 3} and {0, 2, 4}. The second has the smaller
        // min member (0), so it must come first in the output.
        let items = synth_items(&[10, 10, 10, 10, 10]);
        let pairs = vec![pair(1, 3, 0.9), pair(0, 2, 0.8), pair(2, 4, 0.7)];
        let out = clusters(&items, &pairs);
        assert_eq!(out.len(), 2, "two disjoint classes expected");
        assert_eq!(
            out[0].members,
            vec![0, 2, 4],
            "class containing 0 must come first (smallest min-member)",
        );
        assert_eq!(out[1].members, vec![1, 3]);
    }

    #[test]
    fn members_within_a_class_are_sorted_ascending() {
        // Edges supplied in reverse order; output must still be sorted.
        let items = synth_items(&[10, 10, 10, 10]);
        let pairs = vec![pair(2, 3, 0.9), pair(1, 2, 0.8), pair(0, 1, 0.7)];
        let out = clusters(&items, &pairs);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].members, vec![0, 1, 2, 3]);
    }

    #[test]
    fn pair_with_out_of_range_index_is_skipped_defensively() {
        let items = synth_items(&[10, 20]);
        let pairs = vec![pair(0, 1, 0.9), pair(0, 99, 0.95)];
        let out = clusters(&items, &pairs);
        // Only the valid edge contributes; the out-of-range one is dropped.
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].members, vec![0, 1]);
        assert_eq!(c_avg(&out[0].avg_score), 0.9);
    }

    /// Tiny helper so the assertion above reads at the call site.
    fn c_avg(x: &f64) -> f64 {
        *x
    }
}
