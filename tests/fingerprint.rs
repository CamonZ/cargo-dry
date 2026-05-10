//! Integration tests for the fingerprint-set extraction pass (T3).
//!
//! These tests pin the contract T4 (pairwise Jaccard) depends on:
//!
//! - Identical normalized trees produce identical fingerprint sets.
//! - Type-1 fixtures produce equal sets across the clone pair.
//! - Type-2 fixtures (renamed idents + different literal values)
//!   produce equal sets, because normalization already erased the
//!   incidental difference and the fingerprint must not re-introduce
//!   it.
//! - Type-3 fixtures (added/reordered statements) produce
//!   *high-overlap-but-not-equal* sets — they share most subtrees and
//!   are clearly separated from unrelated functions by containment.
//! - Negative fixtures produce *low-overlap* sets pairwise, strictly
//!   below every Type-3 pair's containment.
//! - Fingerprinting is deterministic across calls and position- /
//!   label-sensitive so distinct programs hash to distinct values.

use cargo_dry::collect::{self, Candidate};
use cargo_dry::fingerprint::{Fingerprint, Fingerprints, fingerprint_node};
use cargo_dry::normalize::{NormNode, normalize_block};
use std::collections::HashSet;
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("tests");
    p.push("fixtures");
    p.push(name);
    p
}

fn load(name: &str) -> Vec<Candidate> {
    let path = fixture_path(name);
    collect::candidates_from_file(&path)
        .unwrap_or_else(|e| panic!("failed to parse fixture {}: {e}", path.display()))
}

fn fingerprints_named(items: &[Candidate], name: &str) -> Fingerprints {
    let c = items
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("candidate {name} not found"));
    Fingerprints::from_tree(&normalize_block(&c.block))
}

fn parse_block(src: &str) -> syn::Block {
    syn::parse_str::<syn::Block>(src)
        .unwrap_or_else(|e| panic!("failed to parse test block: {e}\nsrc={src}"))
}

fn jaccard(a: &HashSet<Fingerprint>, b: &HashSet<Fingerprint>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    inter / union
}

#[test]
fn fingerprint_of_identical_trees_is_identical() {
    let a = normalize_block(&parse_block("{ let x = 1; x + 2 }"));
    let b = normalize_block(&parse_block("{ let y = 999; y + 0 }"));
    // Different identifier names, different literal values, but
    // normalization collapses them — fingerprints of the *roots* and
    // of the *full sets* must agree.
    assert_eq!(fingerprint_node(&a), fingerprint_node(&b));
    let fa = Fingerprints::from_tree(&a);
    let fb = Fingerprints::from_tree(&b);
    assert_eq!(fa.set, fb.set);
    assert_eq!(fa.node_count, fb.node_count);
}

#[test]
fn fingerprint_is_deterministic_across_calls() {
    let tree = normalize_block(&parse_block(
        "{ let mut acc = 0; for v in xs { if *v > 0 { acc += *v; } } acc }",
    ));
    let fp1 = fingerprint_node(&tree);
    let fp2 = fingerprint_node(&tree);
    assert_eq!(fp1, fp2, "fingerprinting must be deterministic");
    let s1 = Fingerprints::from_tree(&tree);
    let s2 = Fingerprints::from_tree(&tree);
    assert_eq!(s1.set, s2.set);
    assert_eq!(s1.node_count, s2.node_count);
}

#[test]
fn fingerprint_set_size_matches_unique_subtree_shapes() {
    // A flat block of three trivially-distinct statements gives a
    // small, predictable count.
    let tree = normalize_block(&parse_block("{ let _ = 1; let _ = 2; let _ = 3; }"));
    let fps = Fingerprints::from_tree(&tree);
    // The three `let _ = <int>` statements collapse to identical
    // subtrees post-normalization, so node_count counts each but the
    // set dedupes them. node_count should comfortably exceed the
    // unique set size.
    assert!(
        fps.node_count > fps.len(),
        "expected duplicate subtrees to inflate node_count beyond set size, got count={} set={}",
        fps.node_count,
        fps.len(),
    );
    // The root `block` subtree, the `stmt_local` (deduped across
    // three identical statements), the `pat_wild` leaf, the
    // `local_init` wrapper, and the `lit_int` leaf — five unique
    // shapes total.
    assert_eq!(
        fps.len(),
        5,
        "expected exactly five unique subtree shapes in {{ let _ = 1; let _ = 2; let _ = 3; }}, got {}",
        fps.len(),
    );
}

#[test]
fn node_count_is_exact_for_a_known_tree() {
    // Lock in node_count semantics with a hand-counted tree:
    //   block
    //     stmt_expr_semi
    //       expr_binary:add
    //         expr_path:IDENT
    //         expr_path:IDENT
    // That's 5 nodes total.
    let tree = normalize_block(&parse_block("{ a + b; }"));
    let fps = Fingerprints::from_tree(&tree);
    assert_eq!(
        fps.node_count, 5,
        "block + stmt_expr_semi + expr_binary + 2*expr_path = 5 nodes, got {}",
        fps.node_count,
    );
}

#[test]
fn position_sensitive_for_noncommutative_ops() {
    let ab = normalize_block(&parse_block("{ a - b }"));
    let ba = normalize_block(&parse_block("{ b - a }"));
    // After normalization both receivers collapse to expr_path:IDENT
    // and the operator is the same — these *do* hash the same, and
    // that's correct: cargo-dry is a structural clone detector, not a
    // semantic equivalence checker. The contract we lock in here is
    // weaker but real: when the operand *shapes* differ positionally,
    // fingerprints differ.
    assert_eq!(fingerprint_node(&ab), fingerprint_node(&ba));

    // Now make the operand *shapes* asymmetric. `a - b.c` and
    // `b.c - a` differ in which side has the field-access subtree,
    // and that must produce different fingerprints.
    let l = normalize_block(&parse_block("{ a - b.c }"));
    let r = normalize_block(&parse_block("{ b.c - a }"));
    assert_ne!(
        fingerprint_node(&l),
        fingerprint_node(&r),
        "positional order of asymmetric operands must affect fingerprint",
    );
}

#[test]
fn label_sensitive_for_method_head_name() {
    // The ticket explicitly calls out `.iter().sum()` vs
    // `.iter().product()` as the case the normalizer preserves and
    // the fingerprint must therefore distinguish.
    let sum = normalize_block(&parse_block("{ xs.iter().sum() }"));
    let prod = normalize_block(&parse_block("{ xs.iter().product() }"));
    assert_ne!(
        fingerprint_node(&sum),
        fingerprint_node(&prod),
        "method-head label must contribute to the fingerprint",
    );
    let s = Fingerprints::from_tree(&sum);
    let p = Fingerprints::from_tree(&prod);
    assert_ne!(
        s.set, p.set,
        "method-head label must contribute to the subtree set",
    );
}

#[test]
fn label_sensitive_for_binop_kind() {
    let add = normalize_block(&parse_block("{ a + b }"));
    let sub = normalize_block(&parse_block("{ a - b }"));
    assert_ne!(
        fingerprint_node(&add),
        fingerprint_node(&sub),
        "binop label (`add` vs `sub`) must contribute to the fingerprint",
    );
}

#[test]
fn root_fingerprint_is_a_member_of_the_set() {
    let tree = normalize_block(&parse_block("{ let x = 1; x + 2 }"));
    let root_fp = fingerprint_node(&tree);
    let fps = Fingerprints::from_tree(&tree);
    assert!(
        fps.set.contains(&root_fp),
        "the root's fingerprint must appear in the subtree-fingerprint set",
    );
}

#[test]
fn type1_fixtures_produce_equal_fingerprint_sets() {
    let items = load("type1_exact.rs");
    let a = fingerprints_named(&items, "sum_positive_a");
    let b = fingerprints_named(&items, "sum_positive_b");
    assert_eq!(
        a.set, b.set,
        "type-1 clones must produce identical fingerprint sets",
    );
    assert_eq!(
        a.node_count, b.node_count,
        "type-1 clones must have identical node counts",
    );
    assert_eq!(jaccard(&a.set, &b.set), 1.0);
}

#[test]
fn type2_renamed_pair_produces_equal_fingerprint_sets() {
    // `scale_vec` and `shift_arr` are renamed-identifier +
    // different-literal-value clones. Normalization already collapses
    // those — the fingerprint pass must not re-introduce a difference.
    let items = load("type2_renamed.rs");
    let a = fingerprints_named(&items, "scale_vec");
    let b = fingerprints_named(&items, "shift_arr");
    assert_eq!(
        a.set, b.set,
        "type-2 renamed clones must produce identical fingerprint sets",
    );
    assert_eq!(jaccard(&a.set, &b.set), 1.0);
}

#[test]
fn type3_pairs_share_substantial_substructure() {
    // Ticket contract: "near-duplicates share most of the set". The
    // Type-3 fixtures all share a guarded-accumulator-loop skeleton,
    // and the inner subtrees of that skeleton (the if-guard, the
    // compound-assign, the dereference, the literal-zero accumulator
    // init) should all be present in every variant.
    //
    // We assert this in two complementary ways:
    //   1. **Common-core size**: the intersection of *all three*
    //      fingerprint sets is large in absolute terms — the inner
    //      skeleton survives every gap.
    //   2. **Separation from negatives**: every Type-3 pair has
    //      strictly higher containment than every pair of unrelated
    //      negative-fixture functions. This is the actual contract
    //      that downstream Jaccard filtering relies on.
    let items = load("type3_gapped.rs");
    let base = fingerprints_named(&items, "base");
    let with_log = fingerprints_named(&items, "with_log");
    let reordered = fingerprints_named(&items, "reordered");

    // None of the pairs should be equal — added/reordered statements
    // are real top-level differences and must remain visible.
    assert_ne!(base.set, with_log.set);
    assert_ne!(base.set, reordered.set);
    assert_ne!(with_log.set, reordered.set);

    // Sets are non-trivial.
    for (name, fps) in [
        ("base", &base),
        ("with_log", &with_log),
        ("reordered", &reordered),
    ] {
        assert!(
            fps.len() >= 10,
            "{name} must produce a non-trivial fingerprint set (>=10), got {}",
            fps.len(),
        );
    }

    // (1) Common core across all three variants is substantial. With
    // ~17 unique subtrees per variant the shared core should be at
    // least ~10 subtrees (the guarded-accumulator skeleton).
    let core: HashSet<_> = base
        .set
        .intersection(&with_log.set)
        .copied()
        .collect::<HashSet<_>>()
        .intersection(&reordered.set)
        .copied()
        .collect();
    assert!(
        core.len() >= 10,
        "expected the guarded-accumulator skeleton to contribute >=10 shared \
         subtree fingerprints across all three Type-3 variants, got {} (base={}, \
         with_log={}, reordered={})",
        core.len(),
        base.set.len(),
        with_log.set.len(),
        reordered.set.len(),
    );

    // (2) Containment-based separation: the *minimum* Type-3 pairwise
    // containment is strictly greater than the *maximum* containment
    // across unrelated-function pairs in the negatives fixture. This
    // is what makes the downstream similarity filter meaningful — if
    // a Type-3 pair didn't separate from random unrelated pairs we'd
    // have no signal to threshold on.
    let t3_containments = [
        containment(&base.set, &with_log.set),
        containment(&base.set, &reordered.set),
        containment(&with_log.set, &reordered.set),
    ];
    let t3_min = t3_containments
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min);

    let neg_items = load("negatives.rs");
    let neg_sets: Vec<Fingerprints> = neg_items
        .iter()
        .map(|c| Fingerprints::from_tree(&normalize_block(&c.block)))
        .collect();
    let mut neg_max: f64 = 0.0;
    for i in 0..neg_sets.len() {
        for j in (i + 1)..neg_sets.len() {
            let c = containment(&neg_sets[i].set, &neg_sets[j].set);
            if c > neg_max {
                neg_max = c;
            }
        }
    }

    assert!(
        t3_min > neg_max,
        "Type-3 pairs must separate from negatives: min Type-3 containment {t3_min} \
         must exceed max negatives containment {neg_max}",
    );
    // And the separation gap is meaningful, not razor-thin.
    assert!(
        t3_min - neg_max >= 0.25,
        "expected a clear (>=0.25) containment gap between Type-3 ({t3_min}) and \
         negatives ({neg_max})",
    );
}

fn containment(a: &HashSet<Fingerprint>, b: &HashSet<Fingerprint>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let smaller = a.len().min(b.len()) as f64;
    inter / smaller
}

#[test]
fn negative_fixtures_have_low_pairwise_overlap() {
    let items = load("negatives.rs");
    let sets: Vec<(String, Fingerprints)> = items
        .iter()
        .map(|c| {
            (
                c.name.clone(),
                Fingerprints::from_tree(&normalize_block(&c.block)),
            )
        })
        .collect();
    // Every pair must stay well below the 0.82 default threshold.
    // We pick a generous ceiling (0.5) — the negative fixtures are
    // deliberately structurally unrelated so this is loose enough to
    // be insensitive to small fingerprinting tweaks but tight enough
    // to catch a regression that started over-clustering.
    for i in 0..sets.len() {
        for j in (i + 1)..sets.len() {
            let s = jaccard(&sets[i].1.set, &sets[j].1.set);
            assert!(
                s < 0.5,
                "negative pair {} vs {} must have low overlap (<0.5), got Jaccard {s}",
                sets[i].0,
                sets[j].0,
            );
        }
    }
}

#[test]
fn empty_block_produces_a_singleton_set() {
    let tree = normalize_block(&parse_block("{ }"));
    let fps = Fingerprints::from_tree(&tree);
    assert_eq!(
        fps.node_count, 1,
        "empty block normalizes to a single `block` node, got {}",
        fps.node_count,
    );
    assert_eq!(
        fps.len(),
        1,
        "empty block must produce exactly one fingerprint (the root), got {}",
        fps.len(),
    );
}

#[test]
fn fingerprint_value_is_stable_across_versions() {
    // Pin one fingerprint to a concrete value so a silent change to
    // the hash function (e.g. someone swapping FNV-1a for
    // DefaultHasher) trips this test instead of silently
    // invalidating every downstream Jaccard score. The value below
    // was captured from this commit and must only change deliberately.
    let tree = NormNode {
        kind: "leaf",
        label: None,
        children: Vec::new(),
    };
    let fp = fingerprint_node(&tree);
    // FNV-1a 64 of "leaf" with the domain separators defined in
    // src/fingerprint.rs. Computed once and pinned.
    let expected = expected_leaf_fingerprint();
    assert_eq!(
        fp, expected,
        "fingerprint of a bare `leaf` node drifted — hash function changed?",
    );
}

/// Independently re-derives the expected fingerprint for a bare leaf
/// node with kind="leaf" and no label, using the same FNV-1a 64
/// constants as `src/fingerprint.rs`. If this function and the
/// production code drift apart, `fingerprint_value_is_stable_across_versions`
/// will fail and force a deliberate change.
fn expected_leaf_fingerprint() -> u64 {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut h = OFFSET;
    for b in b"leaf" {
        h ^= *b as u64;
        h = h.wrapping_mul(PRIME);
    }
    // SEP_LABEL
    h ^= 0x01;
    h = h.wrapping_mul(PRIME);
    // (no label bytes mixed)
    // SEP_CHILDREN
    h ^= 0x02;
    h = h.wrapping_mul(PRIME);
    // (no children mixed)
    // SEP_END
    h ^= 0x03;
    h = h.wrapping_mul(PRIME);
    h
}
