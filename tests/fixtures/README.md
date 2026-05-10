# cargo-dry Test Fixtures

Synthetic Rust source files used to exercise the clone detector across the
four standard clone categories. Each file is a parseable Rust source file
(but is **not** part of the crate's compilation graph — it lives under
`tests/fixtures/` and is read as data by the integration tests).

Files are intentionally written to be parsed by `syn::parse_file` and yield
a predictable set of `collect::Candidate` items: top-level `fn` items and
methods declared in `impl` blocks.

## Files

| Fixture | Contents | Expected detector behavior |
|---|---|---|
| `type1_exact.rs` | Two textually identical functions (`sum_positive_a`, `sum_positive_b`) — different names, byte-identical bodies. | Reported as a clone pair with Jaccard = 1.0. |
| `type2_renamed.rs` | Two functions with identical structure but different identifiers, parameter names, and integer literals (`scale_vec`, `shift_arr`). Plus an `impl` method (`Counter::tally`) that is a Type-2 copy of `tally_free` at top level. | Reported as Type-2 clones after identifier/literal normalization. |
| `type3_gapped.rs` | Three variants of the same skeleton (a guarded accumulator loop) with one statement added (`with_log`), one statement reordered (`reordered`), and the original (`base`). Target pairwise Jaccard ~0.85–0.9. | All three should cluster at the default threshold (0.82). |
| `negatives.rs` | Four structurally unrelated functions: a recursive tree traversal, a string formatter, a constant accessor, and a small state machine. | No pair should exceed the default threshold. |
| `with_cfg_test.rs` | One production function plus an inline `#[cfg(test)] mod tests {}` block containing two would-be Type-1 clones. | Collector yields only the production function — the `#[cfg(test)]` module is skipped by default. |

## Counts

The integration test in `tests/fixtures_smoke.rs` pins the candidate count
per file so downstream tickets (normalization, fingerprinting, similarity)
can rely on a stable fixture surface area.

| Fixture | Expected `Candidate` count |
|---|---|
| `type1_exact.rs` | 2 |
| `type2_renamed.rs` | 4 |
| `type3_gapped.rs` | 3 |
| `negatives.rs` | 4 |
| `with_cfg_test.rs` | 1 (the inline `#[cfg(test)]` module's two fns are skipped) |

If a future fixture edit changes the candidate count, update both this
table and `tests/fixtures_smoke.rs`.
