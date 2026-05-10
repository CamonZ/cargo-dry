# cargo-dry

Find structural duplicate code in Rust codebases via AST fingerprinting and Jaccard similarity.

`cargo-dry` parses Rust source with `syn`, normalizes each top-level function and impl method by stripping incidental identifiers and literals, collects a set of structural fingerprints from every subtree, and compares candidates pairwise via Jaccard similarity. Clusters of similar functions are reported as candidates for abstraction.

The approach is borrowed from [dry4clj](https://github.com/unclebob/dry4clj) (Uncle Bob's Clojure equivalent). Unlike token-based detectors (jscpd) and exact-fingerprint detectors (cargo-dupes), the set-Jaccard step catches Type-3 clones — structurally similar code with added, removed, or reordered statements.

## Usage

```bash
cargo install --path .
cargo dry src
cargo dry --threshold 0.9 src/foo.rs src/bar.rs
cargo dry --format json src
```

Options:

```text
--threshold N   Minimum structural similarity score (default 0.82)
--min-lines N   Minimum source lines in a candidate item (default 4)
--min-nodes N   Minimum normalized AST nodes (default 20)
--format F      text or json (default text)
```

## Status

Early scaffolding. See `vtb list` for the current ticket queue.

## License

MIT OR Apache-2.0
