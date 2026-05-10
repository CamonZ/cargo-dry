//! Output formatting for the cargo-dry duplication report.
//!
//! The upstream pipeline (`collect` -> `normalize` -> `fingerprint` ->
//! `similarity` -> `cluster` -> `debt`) leaves us with two halves of an
//! answer: the per-class breakdown the user wants to *read*, and the
//! global ratio they want to *track*. This module is the join: it
//! pulls those halves into one serializable [`Report`] and renders it
//! to either a human-readable text stream or a machine-readable JSON
//! object.
//!
//! ## Why a single [`Report`] struct?
//!
//! Both formatters need the same fields in the same order; if they
//! computed their own projections we'd risk one renderer drifting from
//! the other (e.g. JSON exposing a field text forgets to print). One
//! typed struct with `Serialize` derived for free JSON guarantees both
//! views describe the same artifact.
//!
//! ## Field ordering and JSON stability
//!
//! `serde`'s derive macro emits fields in struct-declaration order, and
//! `serde_json` preserves that order on the wire. Consumers can pin
//! exact byte output across releases; we just have to be careful not to
//! reorder field declarations.

use crate::cluster::CloneClass;
use crate::collect::Candidate;
use crate::debt::{ClassDebt, DebtReport};
use crate::fingerprint::Fingerprints;
use crate::similarity::SimilarityConfig;
use serde::Serialize;
use std::io::{self, Write};

/// Snapshot of the CLI / library knobs that produced this report.
/// Surfaced verbatim so a JSON consumer can tell at a glance whether a
/// two reports were generated under the same configuration.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportConfig {
    pub threshold: f64,
    pub min_lines: usize,
    pub min_nodes: usize,
    /// Raw `--exclude` glob patterns as supplied by the user, in input
    /// order. Stored as strings (not the compiled `GlobSet`) so JSON
    /// consumers see what the user typed and can reproduce the run.
    pub excludes: Vec<String>,
}

impl From<&SimilarityConfig> for ReportConfig {
    fn from(cfg: &SimilarityConfig) -> Self {
        Self {
            threshold: cfg.threshold,
            min_lines: cfg.min_lines,
            min_nodes: cfg.min_nodes,
            excludes: Vec::new(),
        }
    }
}

/// One candidate's worth of human-meaningful identity. Indexes back
/// into the original candidate slice are deliberately *not* surfaced —
/// once we render we want a self-contained record that doesn't require
/// the caller to keep the input slice around.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportMember {
    pub file: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub node_count: usize,
}

/// A clone class, post-debt-projection. Mirrors [`ClassDebt`] but with
/// the member indices already resolved to [`ReportMember`]s so the
/// formatter is purely a render — no joins, no fallbacks.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportCluster {
    pub members: Vec<ReportMember>,
    pub k: usize,
    pub avg_score: f64,
    pub avg_node_count: f64,
    pub abstractable_mass: f64,
}

/// Corpus-level totals. Mirrors [`DebtReport`] minus the per-class
/// vector (which is split off into [`Report::clusters`] for the text
/// formatter's natural top-down read order).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportSummary {
    pub total_candidates: usize,
    pub total_clusters: usize,
    pub ratio: f64,
    pub total_abstractable_mass: f64,
    pub denominator: f64,
}

/// The complete cargo-dry report. Serializable to JSON with the
/// declared field order; renderable to text via [`render_text`].
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Report {
    pub config: ReportConfig,
    pub summary: ReportSummary,
    pub clusters: Vec<ReportCluster>,
}

/// Build a [`Report`] from the raw outputs of the upstream passes.
///
/// `items` is the same `(Candidate, Fingerprints)` slice that fed both
/// `clusters` and `debt`; member indices in `classes`/`debt_report` are
/// resolved into this slice to produce [`ReportMember`]s. The two are
/// passed separately rather than inferred from each other so a caller
/// holding only a [`DebtReport`] can't accidentally re-derive cluster
/// state — the canonical class order lives in [`CloneClass`], and we
/// trust the upstream pass's ordering.
pub fn build_report(
    items: &[(Candidate, Fingerprints)],
    classes: &[CloneClass],
    debt_report: &DebtReport,
    cfg: &SimilarityConfig,
) -> Report {
    build_report_with_excludes(items, classes, debt_report, cfg, &[])
}

/// Same as [`build_report`] but carries the raw `--exclude` patterns
/// through into [`ReportConfig::excludes`]. Kept as a separate entry
/// point so existing callers (and tests) don't need updating; the
/// pipeline in `main.rs` calls this one.
pub fn build_report_with_excludes(
    items: &[(Candidate, Fingerprints)],
    classes: &[CloneClass],
    debt_report: &DebtReport,
    cfg: &SimilarityConfig,
    excludes: &[String],
) -> Report {
    debug_assert_eq!(
        classes.len(),
        debt_report.per_class.len(),
        "cluster count must match per-class debt entries",
    );

    let clusters = classes
        .iter()
        .zip(debt_report.per_class.iter())
        .map(|(class, class_debt)| build_cluster(items, class, class_debt))
        .collect::<Vec<_>>();

    let summary = ReportSummary {
        total_candidates: items.len(),
        total_clusters: clusters.len(),
        ratio: debt_report.ratio,
        total_abstractable_mass: debt_report.total_abstractable_mass,
        denominator: debt_report.denominator,
    };

    let mut config = ReportConfig::from(cfg);
    config.excludes = excludes.to_vec();

    Report {
        config,
        summary,
        clusters,
    }
}

fn build_cluster(
    items: &[(Candidate, Fingerprints)],
    class: &CloneClass,
    class_debt: &ClassDebt,
) -> ReportCluster {
    // Trust the cluster pass's ordering — `class.members` is already
    // sorted ascending by `clusters()`, and the formatter must read in
    // that exact order so test snapshots stay stable.
    let members = class
        .members
        .iter()
        .map(|&idx| {
            let (cand, fps) = &items[idx];
            ReportMember {
                file: cand.file.display().to_string(),
                name: cand.name.clone(),
                start_line: cand.start_line,
                end_line: cand.end_line,
                node_count: fps.node_count,
            }
        })
        .collect();

    ReportCluster {
        members,
        k: class_debt.k,
        avg_score: class_debt.avg_score,
        avg_node_count: class_debt.avg_node_count,
        abstractable_mass: class_debt.abstractable_mass,
    }
}

/// Render `report` as a human-readable text report.
///
/// Layout:
///
/// ```text
/// cargo-dry report
/// threshold=0.70 min_lines=4 min_nodes=20
///
/// cluster 1: k=2 avg_score=1.0000 avg_node_count=25.0 mass=25.0
///   path/to/file.rs:10-22 some::function
///   path/to/file.rs:30-42 some::other
///
/// ...
///
/// scanned 4 candidate(s), 1 cluster(s)
/// duplication-debt ratio: 0.5000 (mass=25.0 / denominator=50.0)
/// ```
///
/// The "no clones found" line replaces the per-cluster section when
/// `clusters` is empty so the empty case still produces a complete,
/// readable report.
pub fn render_text<W: Write>(report: &Report, w: &mut W) -> io::Result<()> {
    writeln!(w, "cargo-dry report")?;
    writeln!(
        w,
        "threshold={:.2} min_lines={} min_nodes={}",
        report.config.threshold, report.config.min_lines, report.config.min_nodes,
    )?;
    writeln!(w)?;

    if report.clusters.is_empty() {
        writeln!(w, "no clones found")?;
    } else {
        for (i, cluster) in report.clusters.iter().enumerate() {
            writeln!(
                w,
                "cluster {n}: k={k} avg_score={s:.4} avg_node_count={nc:.1} mass={m:.1}",
                n = i + 1,
                k = cluster.k,
                s = canon(cluster.avg_score),
                nc = canon(cluster.avg_node_count),
                m = canon(cluster.abstractable_mass),
            )?;
            for member in &cluster.members {
                writeln!(
                    w,
                    "  {file}:{start}-{end} {name}",
                    file = member.file,
                    start = member.start_line,
                    end = member.end_line,
                    name = member.name,
                )?;
            }
            writeln!(w)?;
        }
    }

    writeln!(
        w,
        "scanned {n} candidate(s), {c} cluster(s)",
        n = report.summary.total_candidates,
        c = report.summary.total_clusters,
    )?;
    writeln!(
        w,
        "duplication-debt ratio: {ratio:.4} (mass={mass:.1} / denominator={denom:.1})",
        ratio = canon(report.summary.ratio),
        mass = canon(report.summary.total_abstractable_mass),
        denom = canon(report.summary.denominator),
    )?;
    Ok(())
}

/// Normalize `-0.0` to `+0.0` so the text formatter never prints the
/// confusing `-0.0000`. `f64`'s formatter respects the sign bit of
/// negative zero, and arithmetic upstream (e.g. `0.0 - 0.0` in a fold)
/// can produce one; the JSON formatter doesn't need this because
/// `serde_json` emits the value `0.0` for both signed zeros.
fn canon(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x }
}

/// Render `report` as pretty-printed JSON. Pretty rather than compact
/// because the primary consumer is a human-reading-a-file or a diff
/// tool; machine consumers are happy either way, and the size delta
/// for v0 corpora is negligible.
pub fn render_json<W: Write>(report: &Report, w: &mut W) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *w, report).map_err(io::Error::other)?;
    writeln!(w)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Unit tests for the projection from upstream types into [`Report`]
    //! and the two renderers. Fixture-driven coverage lives in
    //! `tests/report.rs`; what's here is the algebraic shape — empty
    //! inputs, member resolution, and structural invariants — without
    //! involving `syn` or the real pipeline.
    use super::*;
    use crate::cluster::CloneClass;
    use crate::collect::Candidate;
    use crate::debt::{ClassDebt, DebtReport};
    use crate::fingerprint::Fingerprints;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn synth_items(specs: &[(&str, usize)]) -> Vec<(Candidate, Fingerprints)> {
        specs
            .iter()
            .enumerate()
            .map(|(i, (name, nc))| {
                let block: syn::Block = syn::parse_str("{}").unwrap();
                let cand = Candidate {
                    file: PathBuf::from("synthetic.rs"),
                    name: (*name).to_string(),
                    start_line: 10 * (i + 1),
                    end_line: 10 * (i + 1) + 5,
                    block,
                };
                let fps = Fingerprints {
                    set: HashSet::new(),
                    node_count: *nc,
                };
                (cand, fps)
            })
            .collect()
    }

    #[test]
    fn build_report_resolves_member_indices_to_candidate_metadata() {
        let items = synth_items(&[("alpha", 20), ("beta", 20), ("gamma", 10)]);
        let classes = vec![CloneClass {
            members: vec![0, 1],
            avg_score: 0.9,
            avg_node_count: 20.0,
        }];
        let debt_report = DebtReport {
            ratio: 0.5,
            total_abstractable_mass: 18.0,
            denominator: 36.0,
            per_class: vec![ClassDebt {
                members: vec![0, 1],
                k: 2,
                avg_node_count: 20.0,
                avg_score: 0.9,
                abstractable_mass: 18.0,
            }],
        };
        let cfg = SimilarityConfig::default();
        let report = build_report(&items, &classes, &debt_report, &cfg);

        assert_eq!(report.clusters.len(), 1);
        let cluster = &report.clusters[0];
        assert_eq!(cluster.k, 2);
        assert_eq!(cluster.abstractable_mass, 18.0);
        assert_eq!(cluster.avg_score, 0.9);
        assert_eq!(cluster.avg_node_count, 20.0);

        assert_eq!(cluster.members.len(), 2);
        assert_eq!(cluster.members[0].name, "alpha");
        assert_eq!(cluster.members[0].file, "synthetic.rs");
        assert_eq!(cluster.members[0].start_line, 10);
        assert_eq!(cluster.members[0].end_line, 15);
        assert_eq!(cluster.members[0].node_count, 20);
        assert_eq!(cluster.members[1].name, "beta");
        assert_eq!(cluster.members[1].start_line, 20);
        assert_eq!(cluster.members[1].node_count, 20);

        assert_eq!(report.summary.total_candidates, 3);
        assert_eq!(report.summary.total_clusters, 1);
        assert_eq!(report.summary.ratio, 0.5);
        assert_eq!(report.summary.total_abstractable_mass, 18.0);
        assert_eq!(report.summary.denominator, 36.0);

        assert_eq!(report.config.threshold, cfg.threshold);
        assert_eq!(report.config.min_lines, cfg.min_lines);
        assert_eq!(report.config.min_nodes, cfg.min_nodes);
    }

    #[test]
    fn build_report_with_excludes_records_raw_patterns_in_config() {
        let items = synth_items(&[("a", 5)]);
        let debt_report = DebtReport {
            ratio: 0.0,
            total_abstractable_mass: 0.0,
            denominator: 0.0,
            per_class: vec![],
        };
        let excludes = vec!["**/fixtures/**".to_string(), "vendor/*.rs".to_string()];
        let report = build_report_with_excludes(
            &items,
            &[],
            &debt_report,
            &SimilarityConfig::default(),
            &excludes,
        );
        assert_eq!(report.config.excludes, excludes);
    }

    #[test]
    fn build_report_default_entry_point_yields_empty_excludes() {
        let items = synth_items(&[("a", 5)]);
        let debt_report = DebtReport {
            ratio: 0.0,
            total_abstractable_mass: 0.0,
            denominator: 0.0,
            per_class: vec![],
        };
        let report = build_report(&items, &[], &debt_report, &SimilarityConfig::default());
        assert!(report.config.excludes.is_empty());
    }

    #[test]
    fn build_report_empty_classes_yields_empty_clusters() {
        let items = synth_items(&[("a", 5), ("b", 5)]);
        let debt_report = DebtReport {
            ratio: 0.0,
            total_abstractable_mass: 0.0,
            denominator: 0.0,
            per_class: vec![],
        };
        let report = build_report(&items, &[], &debt_report, &SimilarityConfig::default());
        assert!(report.clusters.is_empty());
        assert_eq!(report.summary.total_candidates, 2);
        assert_eq!(report.summary.total_clusters, 0);
        assert_eq!(report.summary.ratio, 0.0);
    }

    #[test]
    fn render_text_empty_report_contains_no_clones_marker() {
        let report = Report {
            config: ReportConfig {
                threshold: 0.7,
                min_lines: 4,
                min_nodes: 20,
                excludes: Vec::new(),
            },
            summary: ReportSummary {
                total_candidates: 3,
                total_clusters: 0,
                ratio: 0.0,
                total_abstractable_mass: 0.0,
                denominator: 60.0,
            },
            clusters: vec![],
        };
        let mut buf = Vec::new();
        render_text(&report, &mut buf).expect("render_text");
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("cargo-dry report"));
        assert!(s.contains("threshold=0.70"));
        assert!(s.contains("min_lines=4"));
        assert!(s.contains("min_nodes=20"));
        assert!(s.contains("no clones found"));
        assert!(s.contains("scanned 3 candidate(s), 0 cluster(s)"));
        assert!(s.contains("duplication-debt ratio: 0.0000"));
    }

    #[test]
    fn render_text_emits_cluster_header_and_member_lines() {
        let report = Report {
            config: ReportConfig {
                threshold: 0.7,
                min_lines: 4,
                min_nodes: 20,
                excludes: Vec::new(),
            },
            summary: ReportSummary {
                total_candidates: 2,
                total_clusters: 1,
                ratio: 0.5,
                total_abstractable_mass: 25.0,
                denominator: 50.0,
            },
            clusters: vec![ReportCluster {
                members: vec![
                    ReportMember {
                        file: "src/lib.rs".to_string(),
                        name: "foo".to_string(),
                        start_line: 10,
                        end_line: 22,
                        node_count: 25,
                    },
                    ReportMember {
                        file: "src/lib.rs".to_string(),
                        name: "bar".to_string(),
                        start_line: 30,
                        end_line: 42,
                        node_count: 25,
                    },
                ],
                k: 2,
                avg_score: 1.0,
                avg_node_count: 25.0,
                abstractable_mass: 25.0,
            }],
        };
        let mut buf = Vec::new();
        render_text(&report, &mut buf).expect("render_text");
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("cluster 1: k=2 avg_score=1.0000 avg_node_count=25.0 mass=25.0"));
        assert!(s.contains("  src/lib.rs:10-22 foo"));
        assert!(s.contains("  src/lib.rs:30-42 bar"));
        assert!(s.contains("scanned 2 candidate(s), 1 cluster(s)"));
        assert!(s.contains("duplication-debt ratio: 0.5000 (mass=25.0 / denominator=50.0)"));
    }

    #[test]
    fn render_json_round_trips_through_serde_json_value() {
        let report = Report {
            config: ReportConfig {
                threshold: 0.7,
                min_lines: 4,
                min_nodes: 20,
                excludes: Vec::new(),
            },
            summary: ReportSummary {
                total_candidates: 2,
                total_clusters: 1,
                ratio: 0.5,
                total_abstractable_mass: 25.0,
                denominator: 50.0,
            },
            clusters: vec![ReportCluster {
                members: vec![ReportMember {
                    file: "src/lib.rs".to_string(),
                    name: "foo".to_string(),
                    start_line: 10,
                    end_line: 22,
                    node_count: 25,
                }],
                k: 1,
                avg_score: 1.0,
                avg_node_count: 25.0,
                abstractable_mass: 0.0,
            }],
        };
        let mut buf = Vec::new();
        render_json(&report, &mut buf).expect("render_json");
        let value: serde_json::Value = serde_json::from_slice(&buf).expect("valid json");

        // Structure assertions — not byte-for-byte, but pinned to the
        // exact shape downstream tooling will consume.
        assert_eq!(value["config"]["threshold"], 0.7);
        assert_eq!(value["config"]["min_lines"], 4);
        assert_eq!(value["config"]["min_nodes"], 20);
        assert_eq!(value["summary"]["total_candidates"], 2);
        assert_eq!(value["summary"]["total_clusters"], 1);
        assert_eq!(value["summary"]["ratio"], 0.5);
        assert_eq!(value["summary"]["total_abstractable_mass"], 25.0);
        assert_eq!(value["summary"]["denominator"], 50.0);
        let clusters = value["clusters"].as_array().expect("clusters array");
        assert_eq!(clusters.len(), 1);
        let c = &clusters[0];
        assert_eq!(c["k"], 1);
        assert_eq!(c["avg_score"], 1.0);
        assert_eq!(c["avg_node_count"], 25.0);
        assert_eq!(c["abstractable_mass"], 0.0);
        let members = c["members"].as_array().expect("members array");
        assert_eq!(members.len(), 1);
        assert_eq!(members[0]["file"], "src/lib.rs");
        assert_eq!(members[0]["name"], "foo");
        assert_eq!(members[0]["start_line"], 10);
        assert_eq!(members[0]["end_line"], 22);
        assert_eq!(members[0]["node_count"], 25);
    }
}
