# cargo-dry

Find structural duplicate code in Rust crates via AST fingerprinting and set-containment similarity.

`cargo-dry` parses your Rust source with `syn`, normalizes each top-level function and impl method into an identifier- and literal-free AST, hashes every subtree into a fingerprint set, and compares candidates pairwise. Connected clusters of similar functions are reported as candidates for abstraction, along with a corpus-level **duplication-debt ratio**.

The approach is borrowed from [dry4clj](https://github.com/unclebob/dry4clj) (Uncle Bob's Clojure equivalent). Unlike token-based detectors (jscpd) and exact-fingerprint detectors (cargo-dupes), the set-containment step catches **Type-3 clones** — structurally similar code with added, removed, or reordered statements.

## Install

```bash
cargo install --path .
```

`cargo install` places `cargo-dry` on your `PATH`. Cargo will pick it up as the `cargo dry` subcommand.

## Quick start

```bash
# Scan the current crate's src/
cargo dry

# Scan specific files or directories
cargo dry src tests

# Tighter threshold (fewer, higher-confidence reports)
cargo dry --threshold 0.85

# JSON for tooling
cargo dry --format json
```

## What it reports

Text output for the project's own `tests/fixtures/type3_gapped.rs`:

```
cargo-dry report
threshold=0.70 min_lines=4 min_nodes=20

cluster 1: k=3 avg_score=0.8111 avg_node_count=31.0 mass=50.3
  tests/fixtures/type3_gapped.rs:16-24 base
  tests/fixtures/type3_gapped.rs:26-36 with_log
  tests/fixtures/type3_gapped.rs:38-49 reordered

scanned 3 candidate(s), 1 cluster(s)
duplication-debt ratio: 0.5407 (mass=50.3 / denominator=93.0)
```

Per cluster:

- **k** — number of members in the clone class
- **avg_score** — mean intra-class containment (1.0 = textually equivalent after normalization)
- **avg_node_count** — mean normalized AST size of the members
- **mass** — `(k - 1) · avg_node_count · avg_score`, the "abstractable" size

Corpus footer:

- **duplication-debt ratio** — `Σ mass / Σ node_count`, over candidates that passed the size filters. `0.0` means nothing duplicated; `0.5` means roughly half the eligible AST mass lives inside clone classes.

## JSON schema

```json
{
  "config":  { "threshold": 0.7, "min_lines": 4, "min_nodes": 20 },
  "summary": {
    "total_candidates": 3,
    "total_clusters": 1,
    "ratio": 0.5407,
    "total_abstractable_mass": 50.28,
    "denominator": 93.0
  },
  "clusters": [
    {
      "k": 3,
      "avg_score": 0.8111,
      "avg_node_count": 31.0,
      "abstractable_mass": 50.28,
      "members": [
        { "file": "...", "name": "base",      "start_line": 16, "end_line": 24, "node_count": 24 },
        { "file": "...", "name": "with_log",  "start_line": 26, "end_line": 36, "node_count": 33 },
        { "file": "...", "name": "reordered", "start_line": 38, "end_line": 49, "node_count": 36 }
      ]
    }
  ]
}
```

Field order is stable across runs (via `serde`'s declaration-order serialization).

## Options

| Flag | Default | Description |
|---|---|---|
| `--threshold N` | `0.70` | Minimum containment score `\|A∩B\| / min(\|A\|,\|B\|)` for a pair to count as a clone edge. |
| `--min-lines N` | `4` | Skip candidate functions shorter than N source lines. |
| `--min-nodes N` | `20` | Skip candidates whose normalized AST has fewer than N nodes. |
| `--format F` | `text` | `text` or `json`. |

The default threshold was calibrated against the project's fixture corpus: every Type-3 clone pair scores ≥ 0.73, every unrelated negative pair scores ≤ 0.25, leaving a comfortable 0.48 gap. Tighten with `--threshold 0.85` for higher precision, or lower with `--threshold 0.60` for higher recall.

## What "clone" means here

Following the standard taxonomy:

| Type | Description | Detected? |
|---|---|---|
| **Type 1** | Textually identical (whitespace/comments aside) | yes — score 1.0 |
| **Type 2** | Renamed identifiers and literal values; same skeleton | yes — score 1.0 after normalization |
| **Type 3** | Near-miss: added, removed, or reordered statements | yes — score scales with the inserted-fraction |
| **Type 4** | Same behavior, different structure | no — out of scope; this is an AST detector |

## How it works

The pipeline is six small, independently testable passes:

1. **Collect** — walk the file with `syn`; emit one candidate per `fn` and per `impl` method.
2. **Normalize** — recursively walk each `syn::Block` into a `NormNode { kind, label, children }` tree. Identifier names collapse to `IDENT`; literals collapse to type-tagged leaves (`lit_int`, `lit_str`, …); control-flow kinds and operator kinds are preserved as `kind` tags; method-call head names are preserved as `label`s (so `.iter().sum()` and `.iter().product()` differ at the leaf).
3. **Fingerprint** — bottom-up Merkle hash over the normalized tree using a stable hand-rolled FNV-1a 64 with domain separators between kind, label, child digests, and a terminator. Each function becomes a `HashSet<u64>` of every subtree fingerprint plus a total node count.
4. **Similarity** — pairwise asymmetric containment `|A∩B| / min(|A|,|B|)`, filtered by `--threshold`, `--min-lines`, `--min-nodes`. Containment outperforms symmetric Jaccard on Type-3 clones because added statements don't penalize the smaller side.
5. **Cluster** — union-find over the similarity edge list. Transitive merging means `A∼B`, `B∼C` produces one cluster `{A, B, C}` even if `A` and `C` don't share an edge themselves. Singletons are dropped.
6. **Debt** — per-class `abstractable_mass = (k − 1) · avg_node_count · avg_score`; corpus ratio = total mass over total filter-passing node count.

The library exposes each pass independently under `cargo_dry::{collect, normalize, fingerprint, similarity, cluster, debt, report}` so you can compose your own pipeline if the defaults don't fit.

## Limitations

- **Free functions and impl methods only.** Trait method default bodies, closures, macro bodies, and `const fn` initializers aren't candidates yet.
- **No cross-crate analysis.** Each invocation is a single-corpus scan; you pass the paths.
- **O(n²) pairwise sweep.** Fine up to a few thousand candidates; large monorepos will want a MinHash/LSH front-end (`similarity` module documents the integration point).
- **No semantic clones.** Two functions that compute the same thing through different control flow won't cluster — that's Type-4 and it requires semantic analysis (symbolic execution, abstract interpretation) that this tool doesn't attempt.
- **No `--fix` and no diff output yet.** The report identifies candidates; abstraction is left to you.

## License

MIT OR Apache-2.0
