//! Integration tests for the AST normalization pass (T2).
//!
//! These tests pin the contract that the fingerprinting pass (T3) will
//! depend on:
//!
//! - Type-1 fixtures (textually identical bodies) normalize identically.
//! - Type-2 fixtures (renamed identifiers + different literal values)
//!   normalize identically pre-fingerprint — the whole point of
//!   normalization.
//! - Type-3 fixtures (added/reordered statements over a shared
//!   skeleton) do *not* collapse to identical trees — they share
//!   substructure but differ at the top, which is what the Jaccard
//!   step is designed to catch.
//! - Negative fixtures normalize to distinct trees pairwise.
//! - Targeted unit-style cases lock in the "method head name is
//!   preserved" and "operator kind is preserved" guarantees called out
//!   in the ticket description.

use cargo_dry::collect::{self, Candidate};
use cargo_dry::normalize::{NormNode, normalize_block};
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

fn normalize_named(items: &[Candidate], name: &str) -> NormNode {
    let c = items
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("candidate {name} not found"));
    normalize_block(&c.block)
}

fn parse_block(src: &str) -> syn::Block {
    syn::parse_str::<syn::Block>(src)
        .unwrap_or_else(|e| panic!("failed to parse test block: {e}\nsrc={src}"))
}

#[test]
fn type1_bodies_normalize_identically() {
    let items = load("type1_exact.rs");
    let a = normalize_named(&items, "sum_positive_a");
    let b = normalize_named(&items, "sum_positive_b");
    assert_eq!(
        a, b,
        "type-1 clones must produce identical normalized trees",
    );
    // Sanity: the tree is non-trivial. A degenerate empty tree would
    // also be "identical" and would silently break this contract.
    assert!(
        !a.children.is_empty(),
        "expected non-empty normalized tree for type-1 body, got {a:?}",
    );
    // And the structural shape we expect for a guarded accumulator
    // loop: stmt_local (the accumulator) + stmt_expr wrapping a for
    // loop (syn treats `for { ... }` as a statement-level expr with
    // no trailing semicolon) + stmt_expr (the trailing accumulator
    // return).
    let kinds: Vec<&str> = a.children.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        vec!["stmt_local", "stmt_expr", "stmt_expr"],
        "type-1 normalized statement kinds drifted",
    );
    // The middle statement must wrap a for-loop, not some other expr.
    assert_eq!(
        a.children[1].children[0].kind, "expr_for",
        "type-1 middle statement must be a for-loop",
    );
}

#[test]
fn type2_renamed_free_fns_normalize_identically() {
    let items = load("type2_renamed.rs");
    let a = normalize_named(&items, "scale_vec");
    let b = normalize_named(&items, "shift_arr");
    assert_eq!(
        a, b,
        "type-2 renamed-identifier+different-literal bodies must \
         normalize identically",
    );
    // The fixture pre-condition: bodies are NOT textually equal. We
    // rely on the existing smoke test for that; here we just confirm
    // the canonical strings *are* equal post-normalization, which is
    // the actual T2 acceptance bar.
    assert_eq!(a.to_canonical_string(), b.to_canonical_string());
}

#[test]
fn type2_free_fn_and_impl_method_share_top_level_shape() {
    // `tally_free` reads `cutoff` (a local path) while `Counter::tally`
    // reads `self.threshold` (a field access). Those are *genuinely*
    // different AST shapes — `expr_path` vs `expr_field` — so the
    // normalized trees should NOT be identical. But they should share
    // the same top-level statement kinds (let / for / trailing expr)
    // and both should contain a guarded `expr_for`.
    let items = load("type2_renamed.rs");
    let free = normalize_named(&items, "tally_free");
    let method = normalize_named(&items, "Counter::tally");

    assert_ne!(
        free, method,
        "field access vs path access is a real structural difference \
         and must survive normalization (this is the contract T3's \
         subtree-set Jaccard relies on for partial-similarity)",
    );

    let free_kinds: Vec<&str> = free.children.iter().map(|c| c.kind).collect();
    let method_kinds: Vec<&str> = method.children.iter().map(|c| c.kind).collect();
    assert_eq!(
        free_kinds, method_kinds,
        "free fn and impl method must agree on top-level statement \
         kinds (let / for / trailing-expr)",
    );

    for (name, tree) in [("tally_free", &free), ("Counter::tally", &method)] {
        let has_for = tree
            .children
            .iter()
            .any(|c| c.kind == "stmt_expr" && c.children.iter().any(|cc| cc.kind == "expr_for"));
        assert!(has_for, "{name} must keep its for-loop after normalization",);
    }
}

#[test]
fn type3_variants_do_not_collapse_to_identical_trees() {
    let items = load("type3_gapped.rs");
    let base = normalize_named(&items, "base");
    let with_log = normalize_named(&items, "with_log");
    let reordered = normalize_named(&items, "reordered");

    assert_ne!(
        base, with_log,
        "type-3 with_log adds statements over base; top-level \
         normalization must not erase that gap",
    );
    assert_ne!(
        base, reordered,
        "type-3 reordered adds a counter statement; top-level \
         normalization must not erase that gap",
    );
    assert_ne!(
        with_log, reordered,
        "type-3 with_log and reordered are different gap shapes",
    );

    // But they share a substructure — every variant should contain a
    // `stmt_expr_semi` wrapping an `expr_for` whose body contains an
    // `expr_if` with an `expr_assign` of kind add_assign. We just
    // assert the for-loop is there in each; the actual subtree-set
    // logic is T3.
    for (name, tree) in [
        ("base", &base),
        ("with_log", &with_log),
        ("reordered", &reordered),
    ] {
        let has_for = tree.children.iter().any(|c| {
            (c.kind == "stmt_expr" || c.kind == "stmt_expr_semi")
                && c.children.iter().any(|cc| cc.kind == "expr_for")
        });
        assert!(
            has_for,
            "{name} normalized tree lost its for-loop: {tree:?}",
        );
    }
}

#[test]
fn negative_fixtures_normalize_pairwise_distinct() {
    let items = load("negatives.rs");
    let trees: Vec<(String, NormNode)> = items
        .iter()
        .map(|c| (c.name.clone(), normalize_block(&c.block)))
        .collect();
    for i in 0..trees.len() {
        for j in (i + 1)..trees.len() {
            assert_ne!(
                trees[i].1, trees[j].1,
                "negatives must not normalize to identical trees: \
                 {} vs {}",
                trees[i].0, trees[j].0,
            );
        }
    }
}

#[test]
fn identifier_names_are_erased_but_method_head_is_kept() {
    // `.iter().sum()` and `.iter().product()` must differ at the leaf:
    // the receiver chain collapses to the same shape, but the trailing
    // method name is the discriminator. This is the literal example
    // called out in the ticket description, so we lock it in.
    let a = normalize_block(&parse_block("{ xs.iter().sum() }"));
    let b = normalize_block(&parse_block("{ ys.iter().product() }"));
    assert_ne!(
        a, b,
        ".iter().sum() vs .iter().product() must differ post-normalize",
    );

    // The *receivers* `xs` and `ys` should collapse to the same path
    // placeholder — strip the trailing method to expose the shared
    // suffix.
    let a_str = a.to_canonical_string();
    let b_str = b.to_canonical_string();
    assert!(
        a_str.contains("expr_method_call:sum"),
        "expected method-call label `sum` in canonical form, got {a_str}",
    );
    assert!(
        b_str.contains("expr_method_call:product"),
        "expected method-call label `product` in canonical form, got {b_str}",
    );
    // Receiver identifier collapsed to IDENT in both, so the prefix
    // up to the method-call label is byte-identical.
    let a_prefix = a_str.split("expr_method_call:").next().unwrap();
    let b_prefix = b_str.split("expr_method_call:").next().unwrap();
    assert_eq!(
        a_prefix, b_prefix,
        "receiver chains must collapse identically before the method-name leaf",
    );
}

#[test]
fn literals_collapse_by_type_not_value() {
    // Same shape, different numeric literal values -> identical tree.
    let a = normalize_block(&parse_block("{ let x = 1 + 2; x }"));
    let b = normalize_block(&parse_block("{ let y = 999 + 4242; y }"));
    assert_eq!(a, b, "int literals must collapse by type, not value");

    // Different literal *types* should NOT collapse. An int and a
    // string at the same position are genuinely different shapes.
    let int_lit = normalize_block(&parse_block("{ let _ = 1; }"));
    let str_lit = normalize_block(&parse_block("{ let _ = \"1\"; }"));
    assert_ne!(
        int_lit, str_lit,
        "int and string literals must produce different normalized leaves",
    );

    // And bool vs int likewise.
    let bool_lit = normalize_block(&parse_block("{ let _ = true; }"));
    assert_ne!(int_lit, bool_lit, "int vs bool literals must differ");
}

#[test]
fn binary_operator_kind_is_preserved() {
    let add = normalize_block(&parse_block("{ a + b }"));
    let sub = normalize_block(&parse_block("{ a - b }"));
    assert_ne!(
        add, sub,
        "binary operator kind must survive normalization (+ vs -)",
    );

    // But the same operator with renamed operands must collapse.
    let add_xy = normalize_block(&parse_block("{ x + y }"));
    assert_eq!(
        add, add_xy,
        "identifier names must not affect normalized binary expressions",
    );

    // The canonical form should carry the operator label.
    let s = add.to_canonical_string();
    assert!(
        s.contains("expr_binary:add"),
        "canonical form should label binary op as `add`, got {s}",
    );
}

#[test]
fn unary_operator_kind_is_preserved() {
    let neg = normalize_block(&parse_block("{ -x }"));
    let not = normalize_block(&parse_block("{ !x }"));
    let deref = normalize_block(&parse_block("{ *x }"));
    assert_ne!(neg, not, "unary -/! must differ post-normalize");
    assert_ne!(neg, deref, "unary -/* must differ post-normalize");
    assert_ne!(not, deref, "unary !/* must differ post-normalize");
}

#[test]
fn control_flow_kinds_are_preserved_and_distinct() {
    let if_e = normalize_block(&parse_block("{ if x { y } else { z } }"));
    let match_e = normalize_block(&parse_block("{ match x { _ => y } }"));
    let while_e = normalize_block(&parse_block("{ while x { y; } }"));
    let loop_e = normalize_block(&parse_block("{ loop { y; } }"));
    let for_e = normalize_block(&parse_block("{ for v in xs { y; } }"));

    let trees = [
        ("if", &if_e),
        ("match", &match_e),
        ("while", &while_e),
        ("loop", &loop_e),
        ("for", &for_e),
    ];
    for i in 0..trees.len() {
        for j in (i + 1)..trees.len() {
            assert_ne!(
                trees[i].1, trees[j].1,
                "control-flow kinds must remain distinct: {} vs {}",
                trees[i].0, trees[j].0,
            );
        }
    }
}

#[test]
fn let_binding_pattern_collapses_name_but_keeps_kind() {
    let a = normalize_block(&parse_block("{ let x = 1; }"));
    let b = normalize_block(&parse_block("{ let y = 1; }"));
    assert_eq!(
        a, b,
        "let-binding identifier name must not affect normalization"
    );

    let wild = normalize_block(&parse_block("{ let _ = 1; }"));
    assert_ne!(
        a, wild,
        "let-binding pattern kind must survive: ident vs wildcard differ",
    );

    let tup = normalize_block(&parse_block("{ let (x, y) = (1, 2); }"));
    assert_ne!(
        a, tup,
        "let-binding pattern kind must survive: ident vs tuple differ",
    );
}

#[test]
fn canonical_string_is_stable_and_deterministic() {
    // Two calls on the same tree must produce byte-identical output.
    let tree = normalize_block(&parse_block(
        "{ let mut acc = 0; for v in xs { if *v > 0 { acc += *v; } } acc }",
    ));
    let s1 = tree.to_canonical_string();
    let s2 = tree.to_canonical_string();
    assert_eq!(s1, s2, "canonical string rendering must be deterministic");

    // And the string is well-formed S-expression-ish: balanced parens.
    let opens = s1.bytes().filter(|b| *b == b'(').count();
    let closes = s1.bytes().filter(|b| *b == b')').count();
    assert_eq!(
        opens, closes,
        "canonical form must have balanced parens, got {opens} `(` vs {closes} `)`",
    );
}
