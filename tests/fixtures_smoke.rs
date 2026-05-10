//! Smoke tests for the clone-detection fixtures under `tests/fixtures/`.
//!
//! These tests don't exercise the (not-yet-implemented) similarity
//! pipeline. They pin the fixture surface area so downstream tickets
//! (normalization, fingerprinting, similarity) can rely on the
//! following invariants:
//!
//! 1. Every fixture file is parseable by `syn` via
//!    `collect::candidates_from_file`.
//! 2. Each fixture yields a known number of `Candidate` items.
//! 3. The candidate names match the function names declared in the
//!    fixture (free fns and impl methods alike).
//! 4. Each candidate body spans at least the minimum line count the
//!    detector enforces (4 lines per the README default).
//!
//! If a fixture is intentionally edited, update the constants below
//! AND the table in `tests/fixtures/README.md`.

use cargo_dry::collect::{self, Candidate};
use std::path::{Path, PathBuf};

/// Render a `syn::Block` to source-equivalent token text. Used as a
/// proxy for "are these two bodies textually equivalent". Cheaper and
/// more robust than the `Debug` impl, which embeds byte-span offsets
/// and so differs between two byte-identical functions sitting at
/// different file offsets.
fn block_tokens(block: &syn::Block) -> String {
    use quote::ToTokens;
    block.to_token_stream().to_string()
}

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

fn names(items: &[Candidate]) -> Vec<&str> {
    items.iter().map(|c| c.name.as_str()).collect()
}

fn assert_min_body_lines(items: &[Candidate], min: usize, fixture: &Path) {
    for c in items {
        let span = c.end_line.saturating_sub(c.start_line) + 1;
        assert!(
            span >= min,
            "candidate {} in {} spans only {} line(s) (< min {})",
            c.name,
            fixture.display(),
            span,
            min,
        );
    }
}

#[test]
fn type1_exact_yields_two_identical_candidates() {
    let items = load("type1_exact.rs");
    assert_eq!(
        items.len(),
        2,
        "expected 2 candidates, got {:?}",
        names(&items)
    );
    assert_eq!(names(&items), vec!["sum_positive_a", "sum_positive_b"]);
    assert_min_body_lines(&items, 4, &fixture_path("type1_exact.rs"));

    // Type-1 invariant: the two function bodies tokenize identically.
    // `Debug` would include byte-span offsets and so falsely report
    // a difference for byte-identical bodies at different file
    // offsets — token streams ignore spans.
    assert_eq!(
        block_tokens(&items[0].block),
        block_tokens(&items[1].block),
        "type-1 fixture bodies must be textually identical",
    );
}

#[test]
fn type2_renamed_yields_four_candidates_including_impl_method() {
    let items = load("type2_renamed.rs");
    assert_eq!(
        items.len(),
        4,
        "expected 4 candidates, got {:?}",
        names(&items)
    );
    assert_eq!(
        names(&items),
        vec!["scale_vec", "shift_arr", "tally_free", "Counter::tally"],
        "type-2 fixture must expose both free fns and the impl method",
    );
    assert_min_body_lines(&items, 4, &fixture_path("type2_renamed.rs"));

    // Type-2 invariant: the two "scale" bodies are NOT textually
    // identical (different identifiers and literals), so their token
    // streams must differ. If they ever match, the fixture has lost
    // its point.
    assert_ne!(
        block_tokens(&items[0].block),
        block_tokens(&items[1].block),
        "type-2 fixture must not be byte-identical pre-normalization",
    );

    // The free fn `tally_free` and the impl method `Counter::tally`
    // must likewise differ pre-normalization.
    assert_ne!(
        block_tokens(&items[2].block),
        block_tokens(&items[3].block),
        "tally_free vs Counter::tally must differ before normalization",
    );
}

#[test]
fn type3_gapped_yields_three_skeleton_variants() {
    let items = load("type3_gapped.rs");
    assert_eq!(
        items.len(),
        3,
        "expected 3 candidates, got {:?}",
        names(&items)
    );
    assert_eq!(names(&items), vec!["base", "with_log", "reordered"]);
    assert_min_body_lines(&items, 4, &fixture_path("type3_gapped.rs"));

    // Type-3 invariant: each variant must have a different statement
    // count than `base`, otherwise the fixture has degenerated into a
    // Type-2 case.
    let base_stmts = items[0].block.stmts.len();
    let with_log_stmts = items[1].block.stmts.len();
    let reordered_stmts = items[2].block.stmts.len();
    assert!(
        with_log_stmts > base_stmts,
        "with_log should add statements to the base skeleton (base={base_stmts}, with_log={with_log_stmts})",
    );
    assert!(
        reordered_stmts > base_stmts,
        "reordered should add statements to the base skeleton (base={base_stmts}, reordered={reordered_stmts})",
    );
}

#[test]
fn negatives_yields_four_unrelated_candidates() {
    let items = load("negatives.rs");
    assert_eq!(
        items.len(),
        4,
        "expected 4 candidates, got {:?}",
        names(&items)
    );
    assert_eq!(
        names(&items),
        vec!["tree_sum", "format_pair", "config_root", "advance"],
    );
    assert_min_body_lines(&items, 4, &fixture_path("negatives.rs"));

    // Negative invariant: no two candidate bodies tokenize the same.
    // A weak proxy for "these functions don't look alike"; the real
    // check is the detector pipeline, not yet built. But if any two
    // negatives ever tokenize identically the fixture has degenerated
    // into a Type-1 case and the negative set is no longer negative.
    for i in 0..items.len() {
        for j in (i + 1)..items.len() {
            let a = block_tokens(&items[i].block);
            let b = block_tokens(&items[j].block);
            assert_ne!(
                a, b,
                "negative fixture has identical token streams: {} vs {}",
                items[i].name, items[j].name,
            );
        }
    }
}

#[test]
fn every_fixture_parses_and_has_a_candidate() {
    for name in [
        "type1_exact.rs",
        "type2_renamed.rs",
        "type3_gapped.rs",
        "negatives.rs",
        "with_cfg_test.rs",
    ] {
        let items = load(name);
        assert!(!items.is_empty(), "fixture {name} produced zero candidates");
    }
}

#[test]
fn cfg_test_module_bodies_are_skipped_by_default() {
    // The `with_cfg_test.rs` fixture defines one production function
    // and two functions inside `#[cfg(test)] mod tests { ... }` that
    // would otherwise tokenize as a Type-1 clone pair. The collector
    // must yield only the production function.
    let items = load("with_cfg_test.rs");
    assert_eq!(
        names(&items),
        vec!["production_only"],
        "candidates from with_cfg_test.rs must exclude the inline cfg(test) module's fns",
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "production_only");
}
