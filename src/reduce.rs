//! Reduces the document-level graph and identifies opportunities to simplify routing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::dominator::{immediate_dominators, tarjan_sccs};
use crate::graph::{CompiledGraph, CompiledPath, target_read_cost, transit_cost};
use crate::guard::DocRole;
use crate::parser::{DocEdge, ParsedRepo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatHubBypass {
    pub hub: String,
    pub hub_full_tokens: usize,
    pub mediated_children: usize,
    pub recommended_router: String,
    pub router_surface_tokens: usize,
    pub total_tokens_saved: usize,
    pub sample_children: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionPinOpportunity {
    pub from: String,
    pub to: String,
    pub target_full_tokens: usize,
    pub best_section: Option<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanWirePlan {
    pub orphan: String,
    pub recommended_router: String,
    pub subsystem: String,
    pub full_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryMetrics {
    pub total_docs: usize,
    pub reachable_docs: usize,
    pub strict_jit_reachable_docs: usize,
    pub orphan_docs: usize,
    pub raw_edges: usize,
    pub dag_edges: usize,
    pub transitive_reduced_edges: usize,
    pub arborescence_edges: usize,
    pub back_edges_removed: usize,
    pub transitive_edges_removed: usize,
    pub alternate_edges_collapsed: usize,
    pub full_graph_sccs: usize,
    pub strict_jit_sccs: usize,
    pub active_dead_links: usize,
    pub active_dead_anchors: usize,
    pub sealed_dead_links: usize,
    pub sealed_dead_anchors: usize,
    pub unsatisfiable_paths: usize,
    pub startup_bytes: usize,
    pub startup_tokens: usize,
    pub median_doc_tokens: usize,
    pub fat_hub_threshold: usize,
    pub mean_path_tokens: usize,
    pub median_path_tokens: usize,
    pub p95_path_tokens: usize,
    pub max_path_tokens: usize,
    pub total_path_tokens: usize,
}

#[derive(Debug, Clone)]
pub struct ReductionResult {
    pub raw_adj: BTreeMap<String, BTreeSet<String>>,
    pub strict_adj: BTreeMap<String, BTreeSet<String>>,
    pub full_sccs: Vec<Vec<String>>,
    pub strict_sccs: Vec<Vec<String>>,
    pub dominators: BTreeMap<String, String>,
    pub dag_edges: Vec<DocEdge>,
    pub transitive_reduced_edges: Vec<DocEdge>,
    pub arborescence_edges: Vec<DocEdge>,
    pub fat_hub_bypasses: Vec<FatHubBypass>,
    pub section_pins: Vec<SectionPinOpportunity>,
    pub orphan_plan: Vec<OrphanWirePlan>,
    pub metrics: SummaryMetrics,
}

pub fn build_adjacency(edges: &[DocEdge], strict_only: bool) -> BTreeMap<String, BTreeSet<String>> {
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for e in edges {
        if strict_only && !e.kind.is_strict_jit() {
            continue;
        }
        adj.entry(e.from.clone()).or_default().insert(e.to.clone());
    }
    adj
}

pub fn reduce_and_plan(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
) -> Result<ReductionResult, String> {
    let nodes: BTreeSet<String> = repo.docs.keys().cloned().collect();
    let raw_adj = build_adjacency(&repo.edges, false);
    let strict_adj = build_adjacency(&repo.edges, true);
    let full_sccs = tarjan_sccs(&nodes, &raw_adj);
    let strict_sccs = tarjan_sccs(&nodes, &strict_adj);
    let dominators = immediate_dominators(&repo.root_doc, &raw_adj);

    // Stage 1: Project links onto documents, preferring edges used in scoped paths.
    // A separate cycle check keeps the projection acyclic. Its reachability is topological.
    let best_pair_edges = deduplicate_parallel_edges(&repo.edges);
    fn node_rank<'a>(compiled: &CompiledGraph, path: &'a str) -> (bool, usize, &'a str) {
        match compiled.paths.get(path) {
            Some(p) if p.reachable => (false, p.depth, path),
            _ => (true, usize::MAX, path),
        }
    }

    // Prefer compiled-route edges after establishing a spanning projection.
    // A scoped route can reopen a document, so its document pairs need not form a tree.
    let mut required_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for p in compiled.paths.values() {
        for h in &p.hops {
            required_pairs.insert((h.from.clone(), h.to.clone()));
        }
    }

    let mut dag_edges = Vec::new();
    let mut dag_adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut back_edges_removed = 0usize;

    let mut ordered_pairs = best_pair_edges;
    ordered_pairs.sort_by(|a, b| {
        let ra = required_pairs.contains(&(a.from.clone(), a.to.clone()));
        let rb = required_pairs.contains(&(b.from.clone(), b.to.clone()));
        rb.cmp(&ra)
            .then_with(|| node_rank(compiled, &a.to).cmp(&node_rank(compiled, &b.to)))
            .then_with(|| a.kind.rank().cmp(&b.kind.rank()))
            .then_with(|| a.from.cmp(&b.from))
            .then_with(|| a.to.cmp(&b.to))
    });

    let spanning = projection_spanning_edges(&ordered_pairs, &repo.root_doc);
    for edge in ordered_pairs
        .iter()
        .filter(|edge| spanning.contains(&edge.id))
    {
        dag_adj
            .entry(edge.from.clone())
            .or_default()
            .insert(edge.to.clone());
        dag_edges.push(edge.clone());
    }
    for edge in ordered_pairs
        .into_iter()
        .filter(|edge| !spanning.contains(&edge.id))
    {
        let creates_cycle = reaches(&dag_adj, &edge.to, &edge.from);
        if creates_cycle {
            back_edges_removed += 1;
        } else {
            dag_adj
                .entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
            dag_edges.push(edge);
        }
    }

    // Stage 2: Aho-Garey-Ullman topological transitive reduction on the DAG.
    // Remove (u -> v) when an alternate directed path u ~> v remains in the DAG, pruning weakest
    // edge kinds first and asserting full reachability equivalence with the raw graph.
    let mut transitive_reduced_edges = Vec::new();
    let mut tr_adj = dag_adj.clone();
    let mut transitive_edges_removed = 0usize;

    // Try pruning weakest / highest-rank edges first.
    let mut candidate_order = dag_edges.clone();
    candidate_order.sort_by(|a, b| {
        b.kind
            .rank()
            .cmp(&a.kind.rank())
            .then_with(|| b.from.cmp(&a.from))
            .then_with(|| b.to.cmp(&a.to))
    });

    for edge in &candidate_order {
        if let Some(set) = tr_adj.get_mut(&edge.from) {
            set.remove(&edge.to);
        }
        if reaches(&tr_adj, &edge.from, &edge.to) {
            transitive_edges_removed += 1;
        } else {
            tr_adj
                .entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
        }
    }

    for edge in &dag_edges {
        if tr_adj
            .get(&edge.from)
            .is_some_and(|set| set.contains(&edge.to))
        {
            transitive_reduced_edges.push(edge.clone());
        }
    }

    // Assert reachability invariant between raw_adj and tr_adj from root_doc.
    let raw_reach = reachable_set(&raw_adj, &repo.root_doc);
    let tr_reach = reachable_set(&tr_adj, &repo.root_doc);
    if raw_reach != tr_reach {
        return Err(format!(
            "Transitive reduction broke reachability invariant: raw={} vs reduced={}",
            raw_reach.len(),
            tr_reach.len()
        ));
    }

    // Stage 3: Representative final hops. A document's preferred arrival scope can
    // differ from the scope used to reach a downstream target through that document.
    let mut arborescence_edges = Vec::new();
    for path in compiled.paths.values() {
        if let Some(last_hop) = path.hops.last()
            && let Some(edge) = repo.edges.iter().find(|e| e.id == last_hop.edge_id)
        {
            arborescence_edges.push(edge.clone());
        }
    }
    arborescence_edges.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
    let alternate_edges_collapsed = transitive_reduced_edges
        .len()
        .saturating_sub(arborescence_edges.len());

    // Stage 4: Fat-hub bypasses, section-pin opportunities, and orphan wiring plan.
    let fat_hub_bypasses = compute_fat_hub_bypasses(repo, compiled);
    let section_pins = compute_section_pins(repo, compiled, &arborescence_edges);
    let orphan_plan = compute_orphan_plan(repo, compiled);

    // Stage 5: Summary statistics.
    let metrics = compute_summary(
        repo,
        compiled,
        &full_sccs,
        &strict_sccs,
        dag_edges.len(),
        transitive_reduced_edges.len(),
        arborescence_edges.len(),
        back_edges_removed,
        transitive_edges_removed,
        alternate_edges_collapsed,
    );

    Ok(ReductionResult {
        raw_adj,
        strict_adj,
        full_sccs,
        strict_sccs,
        dominators,
        dag_edges,
        transitive_reduced_edges,
        arborescence_edges,
        fat_hub_bypasses,
        section_pins,
        orphan_plan,
        metrics,
    })
}

fn projection_spanning_edges(edges: &[DocEdge], root: &str) -> BTreeSet<usize> {
    let mut outgoing: BTreeMap<&str, Vec<&DocEdge>> = BTreeMap::new();
    for edge in edges {
        outgoing.entry(&edge.from).or_default().push(edge);
    }
    let mut visited = BTreeSet::from([root]);
    let mut queue = VecDeque::from([root]);
    let mut spanning = BTreeSet::new();
    while let Some(from) = queue.pop_front() {
        for &edge in outgoing.get(from).into_iter().flatten() {
            if visited.insert(&edge.to) {
                spanning.insert(edge.id);
                queue.push_back(&edge.to);
            }
        }
    }
    spanning
}

fn deduplicate_parallel_edges(edges: &[DocEdge]) -> Vec<DocEdge> {
    let mut map: BTreeMap<(String, String), DocEdge> = BTreeMap::new();
    for e in edges {
        let key = (e.from.clone(), e.to.clone());
        match map.get(&key) {
            Some(prev) if prev.kind.rank() <= e.kind.rank() => {}
            _ => {
                map.insert(key, e.clone());
            }
        }
    }
    map.into_values().collect()
}

fn reaches(adj: &BTreeMap<String, BTreeSet<String>>, start: &str, target: &str) -> bool {
    if start == target {
        return true;
    }
    let mut visited = BTreeSet::new();
    let mut stack = vec![start.to_string()];
    while let Some(u) = stack.pop() {
        if !visited.insert(u.clone()) {
            continue;
        }
        if let Some(nexts) = adj.get(&u) {
            for v in nexts {
                if v == target {
                    return true;
                }
                if !visited.contains(v) {
                    stack.push(v.clone());
                }
            }
        }
    }
    false
}

fn reachable_set(adj: &BTreeMap<String, BTreeSet<String>>, root: &str) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(u) = stack.pop() {
        if !visited.insert(u.clone()) {
            continue;
        }
        if let Some(nexts) = adj.get(&u) {
            for v in nexts {
                if !visited.contains(v) {
                    stack.push(v.clone());
                }
            }
        }
    }
    visited
}

pub fn recommended_router_for(path: &str, repo: &ParsedRepo) -> String {
    repo.config
        .recommended_router_candidates(path, &repo.root_doc)
        .into_iter()
        .find(|candidate| candidate != path && repo.docs.contains_key(candidate))
        .unwrap_or_else(|| repo.root_doc.clone())
}

fn compute_fat_hub_bypasses(repo: &ParsedRepo, compiled: &CompiledGraph) -> Vec<FatHubBypass> {
    let mut children_by_hub: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for p in compiled.paths.values() {
        if !p.reachable {
            continue;
        }
        // Check every intermediate hop strictly between root and target, weighted by read scope.
        for hop in p.hops.iter().take(p.hops.len().saturating_sub(1)) {
            let hub_node = &repo.docs[&hop.to];
            let hop_cost = target_read_cost(hub_node, &hop.read_mode);
            if !hub_node.read_in_full
                && !matches!(hub_node.role, DocRole::Root | DocRole::Hub)
                && hop_cost > compiled.fat_hub_threshold
            {
                let child_map = children_by_hub.entry(hop.to.clone()).or_default();
                let entry = child_map.entry(p.target.clone()).or_insert(0);
                *entry = (*entry).max(hop_cost);
            }
        }
    }

    let mut out = Vec::new();
    for (hub, child_costs) in children_by_hub {
        let hub_node = &repo.docs[&hub];
        let router = recommended_router_for(&hub, repo);
        let router_tokens = repo
            .docs
            .get(&router)
            .map(|d| d.metrics.routing_surface_tokens)
            .unwrap_or(0);
        let hub_tokens = transit_cost(hub_node);
        let total_saved: usize = child_costs
            .values()
            .map(|&cost| cost.saturating_sub(router_tokens))
            .sum();
        if total_saved > 0 {
            out.push(FatHubBypass {
                hub,
                hub_full_tokens: hub_tokens,
                mediated_children: child_costs.len(),
                recommended_router: router,
                router_surface_tokens: router_tokens,
                total_tokens_saved: total_saved,
                sample_children: child_costs.into_keys().collect(),
            });
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.total_tokens_saved));
    out
}

fn compute_section_pins(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    arborescence_edges: &[DocEdge],
) -> Vec<SectionPinOpportunity> {
    let mut out = Vec::new();
    for edge in arborescence_edges {
        if edge.anchor.is_some()
            || compiled.paths.values().any(|path| {
                path.hops
                    .iter()
                    .rev()
                    .skip(1)
                    .any(|hop| hop.edge_id == edge.id)
            })
        {
            continue;
        }
        let target_node = &repo.docs[&edge.to];
        if target_node.metrics.full_tokens > compiled.fat_hub_threshold {
            // Only an authored section link for the same context provides evidence
            // that a smaller read can serve this route.
            let best = repo
                .edges
                .iter()
                .filter(|alternate| {
                    alternate.from == edge.from
                        && alternate.to == edge.to
                        && alternate.guard == edge.guard
                })
                .filter_map(|alternate| alternate.anchor.as_ref())
                .filter_map(|anchor| {
                    target_node
                        .metrics
                        .section_tokens
                        .get(anchor)
                        .map(|&tokens| (anchor.clone(), tokens))
                })
                .min_by_key(|(_, tokens)| *tokens);
            if best.is_none() {
                continue;
            }
            out.push(SectionPinOpportunity {
                from: edge.from.clone(),
                to: edge.to.clone(),
                target_full_tokens: target_node.metrics.full_tokens,
                best_section: best,
            });
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.target_full_tokens));
    out
}

fn declared_router_chain_reaches_root(
    start: &str,
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
) -> bool {
    let mut cur = start.to_string();
    let max_steps = repo.config.subsystems.len() + 2;
    let mut visited = BTreeSet::from([cur.clone()]);
    for _ in 0..max_steps {
        if cur == repo.root_doc || compiled.paths.get(&cur).is_some_and(|path| path.reachable) {
            return true;
        }
        if !repo.config.is_declared_subsystem_router(&cur) {
            return false;
        }
        let next = recommended_router_for(&cur, repo);
        if !visited.insert(next.clone()) {
            return false;
        }
        cur = next;
    }
    false
}

fn compute_orphan_plan(repo: &ParsedRepo, compiled: &CompiledGraph) -> Vec<OrphanWirePlan> {
    let mut out = Vec::new();
    for p in compiled.paths.values() {
        if !p.reachable {
            let node = &repo.docs[&p.target];
            if node.intentionally_unrouted {
                continue;
            }
            let router = recommended_router_for(&p.target, repo);
            let use_router = compiled
                .paths
                .get(&router)
                .is_some_and(|path| path.reachable)
                || (repo.config.is_declared_subsystem_router(&router)
                    && declared_router_chain_reaches_root(&router, repo, compiled));
            out.push(OrphanWirePlan {
                orphan: p.target.clone(),
                recommended_router: if use_router {
                    router
                } else {
                    repo.root_doc.clone()
                },
                subsystem: node.subsystem.clone(),
                full_tokens: node.metrics.full_tokens,
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn compute_summary(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    full_sccs: &[Vec<String>],
    strict_sccs: &[Vec<String>],
    dag_edges: usize,
    transitive_reduced_edges: usize,
    arborescence_edges: usize,
    back_edges_removed: usize,
    transitive_edges_removed: usize,
    alternate_edges_collapsed: usize,
) -> SummaryMetrics {
    let total_docs = repo.docs.len();
    let reachable_paths: Vec<&CompiledPath> =
        compiled.paths.values().filter(|p| p.reachable).collect();
    let reachable_docs = reachable_paths.len();
    let orphan_docs = compiled
        .paths
        .values()
        .filter(|p| !p.reachable && !repo.docs[&p.target].intentionally_unrouted)
        .count();

    let mut path_totals: Vec<usize> = reachable_paths.iter().map(|p| p.tokens.total).collect();
    path_totals.sort_unstable();
    let total_path_tokens: usize = path_totals.iter().sum();
    let mean_path_tokens = if path_totals.is_empty() {
        0
    } else {
        total_path_tokens / path_totals.len()
    };
    let median_path_tokens = if path_totals.is_empty() {
        0
    } else {
        path_totals[path_totals.len() / 2]
    };
    let p95_path_tokens = if path_totals.is_empty() {
        0
    } else {
        let idx = ((path_totals.len() - 1) * 95) / 100;
        path_totals[idx]
    };
    let max_path_tokens = path_totals.last().copied().unwrap_or(0);

    let active_dead_links = repo.dead_links.iter().filter(|d| !d.sealed_source).count();
    let sealed_dead_links = repo.dead_links.len() - active_dead_links;
    let active_dead_anchors = repo
        .dead_anchors
        .iter()
        .filter(|d| !d.sealed_source)
        .count();
    let sealed_dead_anchors = repo.dead_anchors.len() - active_dead_anchors;
    let unsatisfiable_paths = compiled
        .paths
        .values()
        .filter(|p| p.reachable && !p.constraint.satisfiable)
        .count();

    SummaryMetrics {
        total_docs,
        reachable_docs,
        strict_jit_reachable_docs: compiled.strict_jit_reachable.len(),
        orphan_docs,
        raw_edges: repo.edges.len(),
        dag_edges,
        transitive_reduced_edges,
        arborescence_edges,
        back_edges_removed,
        transitive_edges_removed,
        alternate_edges_collapsed,
        full_graph_sccs: full_sccs.len(),
        strict_jit_sccs: strict_sccs.len(),
        active_dead_links,
        active_dead_anchors,
        sealed_dead_links,
        sealed_dead_anchors,
        unsatisfiable_paths,
        startup_bytes: compiled.startup_bytes,
        startup_tokens: compiled.startup_tokens,
        median_doc_tokens: compiled.median_doc_tokens,
        fat_hub_threshold: compiled.fat_hub_threshold,
        mean_path_tokens,
        median_path_tokens,
        p95_path_tokens,
        max_path_tokens,
        total_path_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::GuardExpr;
    use crate::parser::{DocNode, EdgeKind};
    use crate::tokens::parse_doc_metrics;
    use std::path::PathBuf;

    fn mk_doc(path: &str, role: DocRole, tokens_text: &str) -> DocNode {
        DocNode {
            path: path.to_string(),
            role,
            explicit_role: Some(role),
            sealed_evidence: false,
            intentionally_unrouted: false,
            read_in_full: false,
            metrics: parse_doc_metrics(tokens_text),
            subsystem: "Workspace".to_string(),
        }
    }

    #[test]
    fn test_reduction_preserves_reachability_and_cuts_transitive_and_back_edges() {
        let mut docs = BTreeMap::new();
        docs.insert(
            "AGENTS.md".into(),
            mk_doc("AGENTS.md", DocRole::Root, "root"),
        );
        docs.insert(
            "docs/index.md".into(),
            mk_doc("docs/index.md", DocRole::Hub, "- [A](a.md)\n- [B](b.md)"),
        );
        docs.insert(
            "docs/a.md".into(),
            mk_doc("docs/a.md", DocRole::Guide, "small guide a"),
        );
        docs.insert(
            "docs/b.md".into(),
            mk_doc("docs/b.md", DocRole::Guide, "small guide b"),
        );

        let edges = vec![
            DocEdge {
                id: 1,
                from: "AGENTS.md".into(),
                to: "docs/index.md".into(),
                kind: EdgeKind::RouteTable,
                guard: GuardExpr::task("idx", "Index"),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: 1,
                context: "Index".into(),
                source_file: None,
            },
            DocEdge {
                id: 2,
                from: "docs/index.md".into(),
                to: "docs/a.md".into(),
                kind: EdgeKind::RouteTable,
                guard: GuardExpr::task("a", "A"),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: 1,
                context: "A".into(),
                source_file: None,
            },
            DocEdge {
                id: 3,
                from: "docs/index.md".into(),
                to: "docs/b.md".into(),
                kind: EdgeKind::RouteTable,
                guard: GuardExpr::task("b", "B"),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: 2,
                context: "B".into(),
                source_file: None,
            },
            // Redundant cycle back-edge B -> index
            DocEdge {
                id: 4,
                from: "docs/b.md".into(),
                to: "docs/index.md".into(),
                kind: EdgeKind::CrossRef,
                guard: GuardExpr::cross_ref("b", "Back"),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: 1,
                context: "Back".into(),
                source_file: None,
            },
            // Transitive cross-ref index -> a -> b
            DocEdge {
                id: 5,
                from: "docs/a.md".into(),
                to: "docs/b.md".into(),
                kind: EdgeKind::CrossRef,
                guard: GuardExpr::cross_ref("a", "Cross to B"),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: 1,
                context: "Cross to B".into(),
                source_file: None,
            },
        ];

        let repo = ParsedRepo {
            repo_root: PathBuf::from("."),
            root_doc: "AGENTS.md".into(),
            config: crate::config::RepoConfig::default(),
            docs,
            skills: Vec::new(),
            edges,
            dead_links: Vec::new(),
            dead_anchors: Vec::new(),
            directive_errors: Vec::new(),
        };
        let raw_adj = build_adjacency(&repo.edges, false);
        let idom = immediate_dominators("AGENTS.md", &raw_adj);
        let compiled = crate::graph::compile_paths(&repo, &idom, None);
        let reduced = reduce_and_plan(&repo, &compiled).expect("reduce ok");
        assert_eq!(reduced.metrics.reachable_docs, 4);
        assert_eq!(reduced.metrics.orphan_docs, 0);
        assert_eq!(reduced.metrics.back_edges_removed, 1);
        assert_eq!(reduced.metrics.transitive_edges_removed, 1);
        assert_eq!(reduced.transitive_reduced_edges.len(), 3);
        assert_eq!(reduced.arborescence_edges.len(), 3);
    }

    #[test]
    fn section_scoped_transit_through_large_doc_is_not_flagged_as_fat_hub() {
        let mut big_body = String::from("# Huge Guide\n\n## Intro\n\n");
        big_body.push_str(&"Background prose explaining lots of history.\n".repeat(120));
        big_body.push_str("\n## Links\n\nSee [Child](child.md).\n");

        let mut docs = BTreeMap::new();
        docs.insert(
            "AGENTS.md".into(),
            mk_doc(
                "AGENTS.md",
                DocRole::Root,
                "| Task | Read |\n|---|---|\n| Child link | [Big links](big.md#links) |\n",
            ),
        );
        docs.insert("big.md".into(), mk_doc("big.md", DocRole::Guide, &big_body));
        docs.insert(
            "child.md".into(),
            mk_doc("child.md", DocRole::Guide, "# Child\n\nDetails.\n"),
        );

        let build = |read_mode: crate::guard::ReadMode, anchor: Option<String>| {
            let edges = vec![
                DocEdge {
                    id: 1,
                    from: "AGENTS.md".into(),
                    to: "big.md".into(),
                    kind: EdgeKind::RouteTable,
                    guard: GuardExpr::task("child_link", "Child link"),
                    read_mode,
                    anchor,
                    line: 3,
                    context: "Child link".into(),
                    source_file: None,
                },
                DocEdge {
                    id: 2,
                    from: "big.md".into(),
                    to: "child.md".into(),
                    kind: EdgeKind::CrossRef,
                    guard: GuardExpr::cross_ref("child", "Child"),
                    read_mode: crate::guard::ReadMode::Full,
                    anchor: None,
                    line: 126,
                    context: "Child".into(),
                    source_file: None,
                },
            ];
            let repo = ParsedRepo {
                repo_root: PathBuf::from("."),
                root_doc: "AGENTS.md".into(),
                config: crate::config::RepoConfig::default(),
                docs: docs.clone(),
                skills: Vec::new(),
                edges,
                dead_links: Vec::new(),
                dead_anchors: Vec::new(),
                directive_errors: Vec::new(),
            };
            let raw_adj = build_adjacency(&repo.edges, false);
            let idom = immediate_dominators("AGENTS.md", &raw_adj);
            let compiled = crate::graph::compile_paths(&repo, &idom, Some(50));
            reduce_and_plan(&repo, &compiled).expect("reduce ok")
        };

        let scoped = build(
            crate::guard::ReadMode::Section("links".into()),
            Some("links".into()),
        );
        assert!(
            scoped.fat_hub_bypasses.is_empty(),
            "section-scoped hop should not trigger fat-hub bypass: {:?}",
            scoped.fat_hub_bypasses
        );

        let unscoped = build(crate::guard::ReadMode::Full, None);
        assert_eq!(unscoped.fat_hub_bypasses.len(), 1);
    }
}
