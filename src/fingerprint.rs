//! Subtree fingerprint extraction.
//!
//! Given a normalized [`NormNode`] tree (see [`crate::normalize`]), this
//! pass produces the *set* of subtree fingerprints — one 64-bit hash
//! per subtree, collected across every node in the tree. Pairwise
//! Jaccard over those sets is how T4 measures Type-3 clone similarity.
//!
//! Hash definition (stable, position-sensitive, label-sensitive):
//!
//! - Leaf: `H(kind, label)`.
//! - Interior: `H(kind, label, fp(child_0), fp(child_1), ...)` with
//!   children combined in source order. Positional order matters —
//!   `a - b` and `b - a` are genuinely different programs and must
//!   produce different fingerprints.
//!
//! The hash function is **FNV-1a 64** with a fixed seed and explicit
//! domain separators between fields. We pin a hand-rolled hasher
//! rather than `DefaultHasher` because the standard-library hasher is
//! explicitly documented as not stable across releases, and a
//! fingerprint that drifts between toolchain versions would silently
//! invalidate every Jaccard score downstream.
//!
//! The companion `node_count` is the total number of `NormNode`s
//! (including all subtrees) — used by the `--min-nodes` filter and
//! by the duplication-debt metric in later tickets.

use crate::normalize::NormNode;
use std::collections::HashSet;

/// A 64-bit subtree fingerprint.
pub type Fingerprint = u64;

/// Fingerprint set + node count for a single normalized tree.
///
/// `set` is the deduplicated set of every subtree fingerprint in the
/// tree (including the root). `node_count` is the *total* number of
/// `NormNode`s walked — duplicates count once each, so it's always
/// `>= set.len()` and is what gates `--min-nodes`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fingerprints {
    pub set: HashSet<Fingerprint>,
    pub node_count: usize,
}

impl Fingerprints {
    /// Extract the fingerprint set and node count from a normalized
    /// tree.
    pub fn from_tree(root: &NormNode) -> Self {
        let mut set = HashSet::new();
        let mut node_count = 0usize;
        walk(root, &mut set, &mut node_count);
        Fingerprints { set, node_count }
    }

    /// Number of distinct subtree shapes in this tree.
    pub fn len(&self) -> usize {
        self.set.len()
    }

    /// True when the underlying set is empty (vacuous tree).
    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }
}

/// Stable 64-bit hash of `node`, recursive over children. Exposed so
/// callers that only need the root fingerprint (e.g. an exact-match
/// fast-path) can skip building the full set.
pub fn fingerprint_node(node: &NormNode) -> Fingerprint {
    let mut h = FNV_OFFSET;
    h = mix_str(h, node.kind);
    h = mix_byte(h, SEP_LABEL);
    if let Some(label) = &node.label {
        h = mix_str(h, label);
    }
    h = mix_byte(h, SEP_CHILDREN);
    for child in &node.children {
        let cfp = fingerprint_node(child);
        h = mix_u64(h, cfp);
    }
    h = mix_byte(h, SEP_END);
    h
}

fn walk(node: &NormNode, set: &mut HashSet<Fingerprint>, count: &mut usize) {
    *count += 1;
    set.insert(fingerprint_node(node));
    for child in &node.children {
        walk(child, set, count);
    }
}

// --- FNV-1a 64 ---------------------------------------------------------
//
// We use the canonical FNV-1a 64 constants. Domain separators are
// arbitrary single bytes that can never appear inside a UTF-8 NormNode
// kind/label (which are ASCII identifiers from `normalize.rs`); their
// only purpose is to make `kind="ab", label="c"` distinguishable from
// `kind="a", label="bc"`.

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

const SEP_LABEL: u8 = 0x01;
const SEP_CHILDREN: u8 = 0x02;
const SEP_END: u8 = 0x03;

#[inline]
fn mix_byte(mut h: u64, b: u8) -> u64 {
    h ^= b as u64;
    h = h.wrapping_mul(FNV_PRIME);
    h
}

#[inline]
fn mix_str(mut h: u64, s: &str) -> u64 {
    for b in s.as_bytes() {
        h = mix_byte(h, *b);
    }
    h
}

#[inline]
fn mix_u64(mut h: u64, v: u64) -> u64 {
    for i in 0..8 {
        h = mix_byte(h, ((v >> (i * 8)) & 0xff) as u8);
    }
    h
}
