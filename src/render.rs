//! Deterministic JSON, Mermaid, Graphviz DOT, and Markdown renderers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::config::CoveragePolicy;
use crate::entries::{Coverage, DocumentCoverage, coverage};
use crate::graph::{
    CompiledGraph, EntryRoute, NodeTreeRole, PathHop, RouteIndex, minimum_read_tokens,
};
use crate::guard::{CompiledConstraint, ReadMode};
use crate::json_min::json_escape;
use crate::parser::{DocNode, ParsedRepo};
use crate::reduce::ReductionResult;

fn section_line_span(
    docs: &BTreeMap<String, DocNode>,
    path: &str,
    anchor: &str,
) -> Option<(usize, usize)> {
    let range = docs.get(path)?.metrics.section_lines.get(anchor)?;
    Some((range.start, range.end.saturating_sub(1).max(range.start)))
}

fn render_hops(hops: &[PathHop], docs: &BTreeMap<String, DocNode>) -> String {
    hops.iter().map(|hop| {
        let source_line = if hop.kind == crate::parser::EdgeKind::Manifest {
            "null".to_string()
        } else {
            hop.source_line.to_string()
        };
        let source_file = hop
            .source_file
            .as_deref()
            .map(|sf| format!(", \"source_file\": {}", json_escape(sf)))
            .unwrap_or_default();
        let section_lines = match &hop.read_mode {
            ReadMode::Section(anchor) => section_line_span(docs, &hop.to, anchor)
                .map(|(start, end)| format!(", \"section_lines\": [{start}, {end}]"))
                .unwrap_or_default(),
            _ => String::new(),
        };
        format!(
            "{{\"from\": {}, \"to\": {}, \"kind\": {}, \"mode\": {}, \"guard\": {}, \"label\": {}, \"source_line\": {}{source_file}{section_lines}, \"transit_cost\": {}}}",
            json_escape(&hop.from),
            json_escape(&hop.to),
            json_escape(hop.kind.as_str()),
            json_escape(&hop.read_mode.as_str()),
            json_escape(&hop.guard_formula),
            json_escape(&hop.guard_label),
            source_line,
            hop.transit_cost
        )
    }).collect::<Vec<_>>().join(", ")
}

fn json_strings<'a>(values: impl IntoIterator<Item = &'a String>) -> String {
    values
        .into_iter()
        .map(|value| json_escape(value))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_constraint(constraint: &CompiledConstraint) -> String {
    format!(
        "{{\"formula\": {}, \"satisfiable\": {}, \"clauses\": [{}]}}",
        json_escape(&constraint.formula),
        constraint.satisfiable,
        json_strings(&constraint.clauses)
    )
}

fn render_entry_documents(paths: &BTreeMap<String, EntryRoute>, repo: &ParsedRepo) -> String {
    paths.iter().map(|(path, route)| {
        format!(
            "{{\"path\": {}, \"hops\": [{}], \"read_tokens\": {}, \"strict_jit\": {}, \"constraint\": {}}}",
            json_escape(path),
            render_hops(&route.hops, &repo.docs),
            route.read_tokens,
            route.strict_jit,
            render_constraint(&route.constraint)
        )
    }).collect::<Vec<_>>().join(",\n      ")
}

fn render_entry_points(
    s: &mut String,
    repo: &ParsedRepo,
    reduced: &ReductionResult,
    result: &Coverage,
) {
    let _ = writeln!(
        s,
        "  \"entry_points\": {{\n    \"coverage\": {{\"startup\": {}, \"other_entry\": {}, \"no_known_route\": {}, \"intentionally_local\": {}}},",
        result.startup.len(),
        result.other_entry,
        result.uncovered.len(),
        result.intentionally_local
    );
    let _ = writeln!(
        s,
        "    \"startup_documents\": [\n      {}\n    ],",
        render_entry_documents(&result.startup, repo)
    );
    let index = RouteIndex::new(repo);
    s.push_str("    \"entries\": [\n");
    for (idx, entry) in result.entries.iter().enumerate() {
        let comma = if idx + 1 == result.entries.len() {
            ""
        } else {
            ","
        };
        let _ = writeln!(
            s,
            "      {{\"path\": {}, \"kind\": {}, \"scope\": {}, \"entry_tokens\": {}, \"documents\": [\n      {}\n      ]}}{comma}",
            json_escape(&entry.path),
            json_escape(entry.kind.as_str()),
            json_escape(&entry.scope),
            repo.docs[&entry.path].metrics.full_tokens,
            render_entry_documents(&index.alternate(&entry.path), repo)
        );
    }
    s.push_str("    ],\n    \"documents\": [\n");
    for (idx, (path, state)) in result.documents.iter().enumerate() {
        let comma = if idx + 1 == result.documents.len() {
            ""
        } else {
            ","
        };
        let entries = result
            .memberships
            .get(path)
            .map_or_else(String::new, json_strings);
        let _ = writeln!(
            s,
            "      {{\"path\": {}, \"coverage\": {}, \"entries\": [{entries}]}}{comma}",
            json_escape(path),
            json_escape(state.as_str())
        );
    }
    let mut candidates = repo
        .code_mentions
        .iter()
        .flat_map(|(target, mentions)| {
            mentions.iter().map(move |(source, line, _)| {
                format!(
                    "{{\"source\": {}, \"line\": {line}, \"target\": {}}}",
                    json_escape(source),
                    json_escape(target)
                )
            })
        })
        .collect::<Vec<_>>();
    candidates.extend(repo.unresolved_code_mentions.iter().map(|mention| {
        format!(
            "{{\"source\": {}, \"line\": {}, \"target\": null, \"reference\": {}, \"candidates\": [{}]}}",
            json_escape(&mention.source), mention.line, json_escape(&mention.reference),
            json_strings(&mention.candidates)
        )
    }));
    let cycles = reduced
        .full_sccs
        .iter()
        .map(|group| format!("[{}]", json_strings(group)))
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(
        s,
        "    ],\n    \"path_candidates\": [\n      {}\n    ],\n    \"reference_cycles\": [{cycles}],\n    \"missing_entries\": [{}]\n  }},",
        candidates.join(",\n      "),
        json_strings(&result.missing_entries)
    );
}

pub fn render_json(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
) -> String {
    render_json_with_entries(repo, compiled, reduced, &coverage(repo))
}

fn render_json_with_entries(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
    entries: &Coverage,
) -> String {
    let mut s = String::with_capacity(64 * 1024);
    let m = &reduced.metrics;
    let minimums = minimum_read_tokens(repo);

    s.push_str("{\n");
    let _ = writeln!(s, "  \"root_doc\": {},", json_escape(&repo.root_doc));
    let _ = writeln!(
        s,
        "  \"route_policy\": {},",
        json_escape(
            "Representative routes by destination. Prefer authored navigation, then lower read cost. Use the hop chains for scoped reads and guards. Document-level graph edges are a projection."
        )
    );
    s.push_str("  \"summary\": {\n");
    let _ = writeln!(s, "    \"total_docs\": {},", m.total_docs);
    let _ = writeln!(s, "    \"reachable_docs\": {},", m.reachable_docs);
    let _ = writeln!(
        s,
        "    \"strict_jit_reachable_docs\": {},",
        m.strict_jit_reachable_docs
    );
    let _ = writeln!(s, "    \"orphan_docs\": {},", m.orphan_docs);
    let _ = writeln!(s, "    \"unrouted_docs\": {},", m.unrouted_docs);
    let _ = writeln!(s, "    \"raw_edges\": {},", m.raw_edges);
    let _ = writeln!(s, "    \"dag_edges\": {},", m.dag_edges);
    let _ = writeln!(
        s,
        "    \"transitive_reduced_edges\": {},",
        m.transitive_reduced_edges
    );
    let _ = writeln!(s, "    \"arborescence_edges\": {},", m.arborescence_edges);
    let _ = writeln!(s, "    \"back_edges_removed\": {},", m.back_edges_removed);
    let _ = writeln!(
        s,
        "    \"transitive_edges_removed\": {},",
        m.transitive_edges_removed
    );
    let _ = writeln!(
        s,
        "    \"alternate_edges_collapsed\": {},",
        m.alternate_edges_collapsed
    );
    let _ = writeln!(s, "    \"full_graph_sccs\": {},", m.full_graph_sccs);
    let _ = writeln!(s, "    \"strict_jit_sccs\": {},", m.strict_jit_sccs);
    let _ = writeln!(s, "    \"active_dead_links\": {},", m.active_dead_links);
    let _ = writeln!(s, "    \"active_dead_anchors\": {},", m.active_dead_anchors);
    let _ = writeln!(s, "    \"sealed_dead_links\": {},", m.sealed_dead_links);
    let _ = writeln!(s, "    \"sealed_dead_anchors\": {},", m.sealed_dead_anchors);
    let _ = writeln!(s, "    \"unsatisfiable_paths\": {},", m.unsatisfiable_paths);
    let _ = writeln!(s, "    \"startup_bytes\": {},", m.startup_bytes);
    let _ = writeln!(s, "    \"startup_tokens\": {},", m.startup_tokens);
    let _ = writeln!(s, "    \"median_doc_tokens\": {},", m.median_doc_tokens);
    let _ = writeln!(s, "    \"fat_hub_threshold\": {},", m.fat_hub_threshold);
    let _ = writeln!(s, "    \"mean_path_tokens\": {},", m.mean_path_tokens);
    let _ = writeln!(s, "    \"median_path_tokens\": {},", m.median_path_tokens);
    let _ = writeln!(s, "    \"p95_path_tokens\": {},", m.p95_path_tokens);
    let _ = writeln!(s, "    \"max_path_tokens\": {},", m.max_path_tokens);
    let skill_count = repo.skills.len();
    let script_backed_skills = repo.skills.iter().filter(|sk| sk.has_scripts).count();
    let prose_only_skills = skill_count - script_backed_skills;
    let skill_frontmatter_tokens: usize = repo.skills.iter().map(|sk| sk.frontmatter_tokens).sum();
    let _ = writeln!(s, "    \"total_path_tokens\": {},", m.total_path_tokens);
    let _ = writeln!(s, "    \"skill_count\": {},", skill_count);
    let _ = writeln!(s, "    \"script_backed_skills\": {},", script_backed_skills);
    let _ = writeln!(s, "    \"prose_only_skills\": {},", prose_only_skills);
    let _ = writeln!(
        s,
        "    \"skill_frontmatter_tokens\": {}",
        skill_frontmatter_tokens
    );
    s.push_str("  },\n");
    render_entry_points(&mut s, repo, reduced, entries);

    // Nodes
    s.push_str("  \"nodes\": [\n");
    for (idx, (path, p)) in compiled.paths.iter().enumerate() {
        let doc = &repo.docs[path];
        let comma = if idx + 1 < compiled.paths.len() {
            ","
        } else {
            ""
        };
        s.push_str("    {\n");
        let _ = writeln!(s, "      \"path\": {},", json_escape(path));
        let _ = writeln!(s, "      \"role\": {},", json_escape(p.role.as_str()));
        let _ = writeln!(
            s,
            "      \"tree_role\": {},",
            json_escape(p.tree_role.as_str())
        );
        let _ = writeln!(s, "      \"subsystem\": {},", json_escape(&p.subsystem));
        let _ = writeln!(s, "      \"sealed_evidence\": {},", p.sealed_evidence);
        let _ = writeln!(s, "      \"reachable\": {},", p.reachable);
        let _ = writeln!(
            s,
            "      \"strict_jit_reachable\": {},",
            p.strict_jit_reachable
        );
        let _ = writeln!(s, "      \"full_bytes\": {},", doc.metrics.full_bytes);
        let _ = writeln!(s, "      \"full_tokens\": {},", doc.metrics.full_tokens);
        let _ = writeln!(
            s,
            "      \"overview_tokens\": {},",
            doc.metrics.overview_tokens
        );
        let _ = writeln!(
            s,
            "      \"routing_surface_tokens\": {},",
            doc.metrics.routing_surface_tokens
        );
        let _ = writeln!(
            s,
            "      \"parent\": {},",
            p.parent
                .as_deref()
                .map(json_escape)
                .unwrap_or_else(|| "null".into())
        );
        let _ = writeln!(
            s,
            "      \"dominator\": {},",
            p.dominator
                .as_deref()
                .map(json_escape)
                .unwrap_or_else(|| "null".into())
        );
        let _ = writeln!(s, "      \"depth\": {},", p.depth);
        let _ = writeln!(
            s,
            "      \"tokens\": {{\"startup\": {}, \"transit\": {}, \"target\": {}, \"target_full\": {}, \"total\": {}}},",
            p.tokens.startup,
            p.tokens.transit,
            p.tokens.target,
            p.tokens.target_full,
            p.tokens.total
        );
        let minimum = minimums
            .get(path.as_str())
            .map_or_else(|| "null".to_string(), usize::to_string);
        let _ = writeln!(s, "      \"minimum_read_tokens\": {minimum},");
        let _ = writeln!(
            s,
            "      \"constraint\": {},",
            render_constraint(&p.constraint)
        );
        let alt_paths = p
            .alt_paths
            .iter()
            .map(|hops| format!("[{}]", render_hops(hops, &repo.docs)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(s, "      \"hops\": [{}],", render_hops(&p.hops, &repo.docs));
        let _ = writeln!(s, "      \"alt_paths\": [{alt_paths}]");
        let _ = writeln!(s, "    }}{comma}");
    }
    s.push_str("  ],\n");

    // Reduced arborescence edges
    s.push_str("  \"arborescence_edges\": [\n");
    for (idx, e) in reduced.arborescence_edges.iter().enumerate() {
        let comma = if idx + 1 < reduced.arborescence_edges.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            s,
            "    {{\"from\": {}, \"to\": {}, \"kind\": {}, \"mode\": {}, \"label\": {}}}{}",
            json_escape(&e.from),
            json_escape(&e.to),
            json_escape(e.kind.as_str()),
            json_escape(&e.read_mode.as_str()),
            json_escape(&e.context),
            comma
        );
    }
    s.push_str("  ],\n");

    // Transitive-reduced DAG edges
    s.push_str("  \"transitive_reduced_edges\": [\n");
    for (idx, e) in reduced.transitive_reduced_edges.iter().enumerate() {
        let comma = if idx + 1 < reduced.transitive_reduced_edges.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            s,
            "    {{\"from\": {}, \"to\": {}, \"kind\": {}, \"mode\": {}, \"label\": {}}}{}",
            json_escape(&e.from),
            json_escape(&e.to),
            json_escape(e.kind.as_str()),
            json_escape(&e.read_mode.as_str()),
            json_escape(&e.context),
            comma
        );
    }
    s.push_str("  ],\n");

    // Fat-hub bypasses
    s.push_str("  \"fat_hub_bypasses\": [\n");
    for (idx, f) in reduced.fat_hub_bypasses.iter().enumerate() {
        let comma = if idx + 1 < reduced.fat_hub_bypasses.len() {
            ","
        } else {
            ""
        };
        let samples = f
            .sample_children
            .iter()
            .map(|c| json_escape(c))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            s,
            "    {{\"hub\": {}, \"hub_full_tokens\": {}, \"mediated_children\": {}, \"recommended_router\": {}, \"router_surface_tokens\": {}, \"total_tokens_saved\": {}, \"sample_children\": [{samples}]}}{}",
            json_escape(&f.hub),
            f.hub_full_tokens,
            f.mediated_children,
            json_escape(&f.recommended_router),
            f.router_surface_tokens,
            f.total_tokens_saved,
            comma
        );
    }
    s.push_str("  ],\n");

    // Section pins
    s.push_str("  \"section_pins\": [\n");
    for (idx, sp) in reduced.section_pins.iter().enumerate() {
        let total_items = reduced.section_pins.len();
        let comma = if idx + 1 < total_items { "," } else { "" };
        let best = sp
            .best_section
            .as_ref()
            .map(|(k, v)| {
                let lines = section_line_span(&repo.docs, &sp.to, k)
                    .map(|(start, end)| format!(", \"section_lines\": [{start}, {end}]"))
                    .unwrap_or_default();
                format!("{{\"anchor\": {}, \"tokens\": {v}{lines}}}", json_escape(k))
            })
            .unwrap_or_else(|| "null".into());
        let _ = writeln!(
            s,
            "    {{\"from\": {}, \"to\": {}, \"target_full_tokens\": {}, \"best_section\": {best}}}{}",
            json_escape(&sp.from),
            json_escape(&sp.to),
            sp.target_full_tokens,
            comma
        );
    }
    s.push_str("  ],\n");

    // Orphans
    s.push_str("  \"orphan_plan\": [\n");
    for (idx, o) in reduced.orphan_plan.iter().enumerate() {
        let comma = if idx + 1 < reduced.orphan_plan.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            s,
            "    {{\"orphan\": {}, \"recommended_router\": {}, \"subsystem\": {}, \"full_tokens\": {}}}{}",
            json_escape(&o.orphan),
            json_escape(&o.recommended_router),
            json_escape(&o.subsystem),
            o.full_tokens,
            comma
        );
    }
    s.push_str("  ],\n");

    // Dead links & anchors
    s.push_str("  \"dead_links\": [\n");
    for (idx, d) in repo.dead_links.iter().enumerate() {
        let comma = if idx + 1 < repo.dead_links.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            s,
            "    {{\"from\": {}, \"line\": {}, \"raw\": {}, \"resolved\": {}, \"sealed\": {}}}{}",
            json_escape(&d.from),
            d.line,
            json_escape(&d.raw_target),
            json_escape(&d.resolved),
            d.sealed_source,
            comma
        );
    }
    s.push_str("  ],\n");

    s.push_str("  \"dead_anchors\": [\n");
    for (idx, d) in repo.dead_anchors.iter().enumerate() {
        let comma = if idx + 1 < repo.dead_anchors.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            s,
            "    {{\"from\": {}, \"line\": {}, \"raw\": {}, \"resolved\": {}, \"sealed\": {}}}{}",
            json_escape(&d.from),
            d.line,
            json_escape(&d.raw_target),
            json_escape(&d.resolved),
            d.sealed_source,
            comma
        );
    }
    s.push_str("  ],\n");

    // SCCs
    s.push_str("  \"strict_jit_sccs\": [\n");
    for (idx, comp) in reduced.strict_sccs.iter().enumerate() {
        let comma = if idx + 1 < reduced.strict_sccs.len() {
            ","
        } else {
            ""
        };
        let items = comp
            .iter()
            .map(|c| json_escape(c))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(s, "    [{items}]{comma}");
    }
    if repo.skills.is_empty() {
        s.push_str("  ]\n");
    } else {
        s.push_str("  ],\n");
        s.push_str("  \"skills\": [\n");
        for (idx, sk) in repo.skills.iter().enumerate() {
            let comma = if idx + 1 < repo.skills.len() { "," } else { "" };
            let _ = writeln!(
                s,
                "    {{\"name\": {}, \"path\": {}, \"source_kind\": {}, \"frontmatter_tokens\": {}, \"body_tokens\": {}, \"has_scripts\": {}}}{}",
                json_escape(&sk.name),
                json_escape(&sk.path),
                json_escape(&sk.source_kind),
                sk.frontmatter_tokens,
                sk.body_tokens,
                sk.has_scripts,
                comma
            );
        }
        s.push_str("  ]\n");
    }
    s.push_str("}\n");
    s
}

pub fn render_mermaid(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
    collapse_leaves: bool,
) -> String {
    let mut out = String::new();
    out.push_str("flowchart LR\n");
    out.push_str("  %% Document projection. Consult JSON hop chains for which links each read scope exposes.\n");
    out.push_str("  classDef root fill:#1f3a5f,stroke:#60a5fa,color:#ffffff,stroke-width:2px;\n");
    out.push_str("  classDef branch fill:#1b4332,stroke:#34d399,color:#ffffff;\n");
    out.push_str("  classDef fathub fill:#7c2d12,stroke:#fb923c,color:#ffffff,stroke-width:2px;\n");
    out.push_str("  classDef terminal fill:#1e293b,stroke:#94a3b8,color:#e2e8f0;\n");
    out.push_str(
        "  classDef orphan fill:#4c1d95,stroke:#c084fc,color:#ffffff,stroke-dasharray: 4 3;\n",
    );

    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    for (idx, path) in compiled.paths.keys().enumerate() {
        id_map.insert(path.clone(), format!("N{idx}"));
    }

    // Group collapsed leaves by (parent, subsystem) when requested.
    let mut collapsed_clusters: BTreeMap<(String, String), Vec<&str>> = BTreeMap::new();
    let mut shown_nodes: BTreeSet<String> = BTreeSet::new();

    for (path, p) in &compiled.paths {
        if !p.reachable {
            if !collapse_leaves {
                shown_nodes.insert(path.clone());
            }
            continue;
        }
        if collapse_leaves && p.tree_role == NodeTreeRole::Terminal {
            if let Some(parent) = &p.parent {
                collapsed_clusters
                    .entry((parent.clone(), p.subsystem.clone()))
                    .or_default()
                    .push(path.as_str());
            }
        } else {
            shown_nodes.insert(path.clone());
        }
    }

    for path in &shown_nodes {
        let p = &compiled.paths[path];
        let nid = &id_map[path];
        let short = repo.config.short_doc_name(path);
        let label = format!("{short} ({} tok)", p.tokens.total);
        let _ = writeln!(out, "  {nid}[\"{}\"]", escape_mermaid(&label));
        let cls = if p.tree_role == NodeTreeRole::Root {
            "root"
        } else if !p.reachable {
            "orphan"
        } else if p.tree_role == NodeTreeRole::Branch
            && repo.docs[path].metrics.full_tokens > compiled.fat_hub_threshold
            && !matches!(
                p.role,
                crate::guard::DocRole::Root | crate::guard::DocRole::Hub
            )
        {
            "fathub"
        } else if p.tree_role == NodeTreeRole::Branch {
            "branch"
        } else {
            "terminal"
        };
        let _ = writeln!(out, "  class {nid} {cls};");
    }

    for e in &reduced.arborescence_edges {
        if shown_nodes.contains(&e.from) && shown_nodes.contains(&e.to) {
            let from_id = &id_map[&e.from];
            let to_id = &id_map[&e.to];
            let edge_label = escape_mermaid(&short_edge_label(&e.context));
            let _ = writeln!(out, "  {from_id} -->|\"{edge_label}\"| {to_id}");
        }
    }

    if collapse_leaves {
        for (cidx, ((parent, sub), leaves)) in collapsed_clusters.iter().enumerate() {
            if !shown_nodes.contains(parent) {
                continue;
            }
            let pid = &id_map[parent];
            if leaves.len() == 1 {
                let leaf = leaves[0];
                let lid = &id_map[leaf];
                let p = &compiled.paths[leaf];
                let label = format!(
                    "{} ({} tok)",
                    repo.config.short_doc_name(leaf),
                    p.tokens.total
                );
                let _ = writeln!(out, "  {lid}[\"{}\"]", escape_mermaid(&label));
                let _ = writeln!(out, "  class {lid} terminal;");
                let _ = writeln!(out, "  {pid} --> {lid}");
            } else {
                let cid = format!("C{cidx}");
                let avg: usize = leaves
                    .iter()
                    .map(|l| compiled.paths[*l].tokens.total)
                    .sum::<usize>()
                    / leaves.len();
                let _ = writeln!(
                    out,
                    "  {cid}[\"{sub} terminals: {} docs (avg {avg} tok)\"]",
                    leaves.len()
                );
                let _ = writeln!(out, "  class {cid} terminal;");
                let _ = writeln!(out, "  {pid} --> {cid}");
            }
        }
        let orphan_count = compiled.paths.values().filter(|p| !p.reachable).count();
        if orphan_count > 0 {
            let _ = writeln!(
                out,
                "  ORPHANS[\"Unreachable Orphans: {orphan_count} docs\"]"
            );
            let _ = writeln!(out, "  class ORPHANS orphan;");
        }
    }

    out
}

pub fn render_dot(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
) -> String {
    let mut out = String::from(
        "digraph jit_doc_tree {\n  rankdir=LR;\n  node [shape=box, fontname=\"sans-serif\"];\n",
    );
    for (path, p) in &compiled.paths {
        let color = match p.tree_role {
            NodeTreeRole::Root => "#1f3a5f",
            NodeTreeRole::Branch => "#1b4332",
            NodeTreeRole::Terminal => "#334155",
            NodeTreeRole::Orphan => "#581c87",
        };
        let _ = writeln!(
            out,
            "  \"{}\" [label=\"{}\\n{} tok\", style=filled, fillcolor=\"{color}\", fontcolor=white];",
            path,
            repo.config.short_doc_name(path),
            p.tokens.total
        );
    }
    for e in &reduced.arborescence_edges {
        let _ = writeln!(
            out,
            "  \"{}\" -> \"{}\" [label=\"{}\"];",
            e.from,
            e.to,
            e.kind.as_str()
        );
    }
    out.push_str("}\n");
    out
}

pub fn render_markdown(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
) -> String {
    render_markdown_with_entries(repo, compiled, reduced, &coverage(repo))
}

pub fn render_report(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
    include_json: bool,
) -> (String, Option<String>) {
    let entries = coverage(repo);
    let markdown = render_markdown_with_entries(repo, compiled, reduced, &entries);
    let json = include_json.then(|| render_json_with_entries(repo, compiled, reduced, &entries));
    (markdown, json)
}

fn render_markdown_with_entries(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    reduced: &ReductionResult,
    result: &Coverage,
) -> String {
    let m = &reduced.metrics;
    let mut out = String::new();
    let _ = writeln!(out, "# JIT Doc Tree Report");
    let _ = writeln!(
        out,
        "\n- **Root:** `{}` ({} B / {} tok)\n- **Startup validation:** {}/{} docs ({} strict-JIT, {} startup gaps, {} intentionally unrouted)\n- **Edges:** {} raw -> {} DAG -> {} transitive-reduced; {} representative final hops\n- **Path Tokens:** mean {} | median {} | p95 {} | max {} | total {}",
        repo.root_doc,
        m.startup_bytes,
        m.startup_tokens,
        m.reachable_docs,
        m.total_docs - m.unrouted_docs,
        m.strict_jit_reachable_docs,
        m.orphan_docs,
        m.unrouted_docs,
        m.raw_edges,
        m.dag_edges,
        m.transitive_reduced_edges,
        m.arborescence_edges,
        m.mean_path_tokens,
        m.median_path_tokens,
        m.p95_path_tokens,
        m.max_path_tokens,
        m.total_path_tokens
    );
    out.push_str("\nThe compiler ranks routes to a named document by authored navigation and estimated read cost. JSON hop chains report the selected read scopes and guards for that destination.\n");
    let _ = writeln!(
        out,
        "- **Integrity:** {} active dead links, {} active dead anchors ({} / {} in sealed evidence), {} strict-JIT SCCs, {} unsatisfiable paths",
        m.active_dead_links,
        m.active_dead_anchors,
        m.sealed_dead_links,
        m.sealed_dead_anchors,
        m.strict_jit_sccs,
        m.unsatisfiable_paths
    );
    let _ = writeln!(
        out,
        "\n## Entry points\n\n**{} from startup**, **{} from another entry**, **{} intentionally local**, **{} with no known route**. These counts partition the {} inventoried documents.",
        result.startup.len(),
        result.other_entry,
        result.intentionally_local,
        result.uncovered.len(),
        result.documents.len()
    );
    let loaded = result.loaded_by_client(compiled);
    if loaded > 0 && repo.config.coverage == CoveragePolicy::Startup {
        let _ = writeln!(
            out,
            "\n{loaded} of those from another entry also count in startup validation: the client loads a nested instruction file or skill that reaches them."
        );
    }
    if !result.entries.is_empty() {
        out.push_str("\nPaths in a branch start with a full read of its entry. Overlapping documents are counted once in the totals above.\n\n| Entry | How to find it | Documents | Beyond startup | Shared with other entries |\n| --- | --- | ---: | ---: | ---: |\n");
        for entry in &result.entries {
            let source = match entry.kind {
                crate::entries::EntryKind::RepositoryReadme => "Repository README",
                crate::entries::EntryKind::DirectoryIndex => "Directory index",
                crate::entries::EntryKind::LocalInstructions => "Local client instructions",
                crate::entries::EntryKind::Skill => "Skill invocation",
                crate::entries::EntryKind::Declared => "Declared entry",
            };
            let beyond_startup = entry
                .documents
                .iter()
                .filter(|path| result.documents[*path] == DocumentCoverage::OtherEntry)
                .count();
            let shared = entry
                .documents
                .iter()
                .filter(|path| result.memberships[*path].len() > 1)
                .count();
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {beyond_startup} | {shared} |",
                entry.path,
                source,
                entry.documents.len()
            );
        }
    }
    for missing in &result.missing_entries {
        let _ = writeln!(
            out,
            "\nDeclared entry `{missing}` is outside the inventory."
        );
    }
    if !result.uncovered.is_empty() {
        out.push_str("\n### No known route\n\n");
        for path in &result.uncovered {
            let _ = writeln!(out, "- `{path}`");
        }
    }
    if !repo.unresolved_code_mentions.is_empty() {
        out.push_str("\n### Unresolved path mentions\n\n");
        for mention in &repo.unresolved_code_mentions {
            let _ = writeln!(
                out,
                "- `{}:{}` names `{}`",
                mention.source, mention.line, mention.reference
            );
        }
    }
    if !reduced.full_sccs.is_empty() {
        out.push_str("\n### Reference cycles\n\nThese groups show cycles in the document-level projection. Each entry's routes still use the read scope and guards at each hop.\n\n");
        for cluster in &reduced.full_sccs {
            let paths = cluster
                .iter()
                .map(|path| format!("`{path}`"))
                .collect::<Vec<_>>();
            let _ = writeln!(out, "- {}", paths.join(", "));
        }
    }
    if !reduced.fat_hub_bypasses.is_empty() {
        let _ = writeln!(
            out,
            "\n## Top Fat-Hub Token Bottlenecks (threshold > {} tok)\n",
            compiled.fat_hub_threshold
        );
        let _ = writeln!(
            out,
            "| Fat Hub | Hub Tokens | Children | Bypass Router | Tokens Saved |"
        );
        let _ = writeln!(out, "| --- | ---: | ---: | --- | ---: |");
        for f in &reduced.fat_hub_bypasses {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | `{}` | {} |",
                f.hub,
                f.hub_full_tokens,
                f.mediated_children,
                f.recommended_router,
                f.total_tokens_saved
            );
        }
    }
    if !reduced.orphan_plan.is_empty() {
        let _ = writeln!(
            out,
            "\n## Startup route suggestions ({})\n",
            reduced.orphan_plan.len()
        );
        let _ = writeln!(out, "| Orphan | Subsystem | Tokens | Recommended Router |");
        let _ = writeln!(out, "| --- | --- | ---: | --- |");
        for o in &reduced.orphan_plan {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | `{}` |",
                o.orphan, o.subsystem, o.full_tokens, o.recommended_router
            );
        }
    }
    out
}

fn short_edge_label(label: &str) -> String {
    let trimmed = label.trim();
    if trimmed.chars().count() <= 36 {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(33).collect();
        s.push_str("...");
        s
    }
}

fn escape_mermaid(s: &str) -> String {
    s.replace('#', "#35;")
        .replace('"', "#quot;")
        .replace('|', "#124;")
        .replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::EdgeKind;

    #[test]
    fn render_hops_includes_section_lines_when_available() {
        let content = "# Guide\n\n## Deploy\nRun deploy.\n\n## Rollback\nRun rollback.\n";
        let metrics = crate::tokens::parse_doc_metrics(content);
        let mut docs = BTreeMap::new();
        docs.insert(
            "docs/OPS.md".to_string(),
            DocNode {
                path: "docs/OPS.md".to_string(),
                role: crate::guard::DocRole::Guide,
                explicit_role: None,
                sealed_evidence: false,
                intentionally_unrouted: false,
                read_in_full: false,
                metrics,
                subsystem: "docs".to_string(),
                aliases: Vec::new(),
            },
        );
        let hops = vec![PathHop {
            from: "AGENTS.md".to_string(),
            to: "docs/OPS.md".to_string(),
            edge_id: 1,
            kind: EdgeKind::RouteTable,
            guard_formula: "task.rollback".to_string(),
            guard_label: "rollback".to_string(),
            read_mode: ReadMode::Section("rollback".to_string()),
            source_line: 4,
            source_file: None,
            transit_cost: 5,
        }];
        let rendered = render_hops(&hops, &docs);
        assert!(rendered.contains("\"section_lines\": [6, 7]"), "{rendered}");
    }
}
