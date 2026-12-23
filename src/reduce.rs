//! Reduces the document-level graph and identifies opportunities to simplify routing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::dominator::{immediate_dominators, tarjan_sccs};
use crate::graph::{CompiledGraph, CompiledPath, exposes_edge, target_read_cost, transit_cost};
use crate::guard::{DocRole, ReadMode};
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
    /// Documents marked as intentionally unrouted that no route reaches; `total_docs` includes them.
    pub unrouted_docs: usize,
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

    let mut node_list: Vec<&str> = Vec::with_capacity(nodes.len() + 1);
    let mut node_set: BTreeSet<&str> = BTreeSet::new();
    if node_set.insert(repo.root_doc.as_str()) {
        node_list.push(repo.root_doc.as_str());
    }
    for doc in &nodes {
        if node_set.insert(doc.as_str()) {
            node_list.push(doc.as_str());
        }
    }
    for edge in &repo.edges {
        if node_set.insert(edge.from.as_str()) {
            node_list.push(edge.from.as_str());
        }
        if node_set.insert(edge.to.as_str()) {
            node_list.push(edge.to.as_str());
        }
    }
    let n = node_list.len();
    let words = n.div_ceil(64).max(1);
    let node_idx: HashMap<&str, usize> = node_list
        .iter()
        .enumerate()
        .map(|(idx, name)| (*name, idx))
        .collect();
    let root_idx = node_idx[repo.root_doc.as_str()];

    let mut reach: Vec<Vec<u64>> = vec![vec![0u64; words]; n];
    for (i, row) in reach.iter_mut().enumerate() {
        row[i >> 6] |= 1u64 << (i & 63);
    }

    let mut dag_out_edge_idx: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    let mut dag_rev_idx: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut dag_edge_pairs: Vec<(usize, usize)> = Vec::with_capacity(ordered_pairs.len());

    let spanning = projection_spanning_edges(&ordered_pairs, &repo.root_doc);
    let mut non_spanning_edges = Vec::new();
    for edge in ordered_pairs {
        if spanning.contains(&edge.id) {
            let u = node_idx[edge.from.as_str()];
            let v = node_idx[edge.to.as_str()];
            let edge_pos = dag_edges.len();
            dag_out_edge_idx[u].push((v, edge_pos));
            dag_rev_idx[v].push(u);
            dag_edge_pairs.push((u, v));
            dag_edges.push(edge);
        } else {
            non_spanning_edges.push(edge);
        }
    }

    // Bottom-up transitive closure on the spanning tree before scanning non-spanning edges.
    {
        let mut in_deg = vec![0usize; n];
        for &(_, v) in &dag_edge_pairs {
            in_deg[v] += 1;
        }
        let mut topo = Vec::with_capacity(n);
        let mut q = VecDeque::new();
        for (i, &deg) in in_deg.iter().enumerate() {
            if deg == 0 {
                q.push_back(i);
            }
        }
        while let Some(u) = q.pop_front() {
            topo.push(u);
            for &(v, _) in &dag_out_edge_idx[u] {
                in_deg[v] -= 1;
                if in_deg[v] == 0 {
                    q.push_back(v);
                }
            }
        }
        for &u in topo.iter().rev() {
            for &(v, _) in &dag_out_edge_idx[u] {
                if u != v {
                    or_bitset_rows(&mut reach, u, v);
                }
            }
        }
    }

    let mut seen_stamp = vec![0u32; n];
    let mut stamp = 0u32;
    let mut prop_queue = VecDeque::new();
    let mut scratch = vec![0u64; words];

    for edge in non_spanning_edges {
        let u = node_idx[edge.from.as_str()];
        let v = node_idx[edge.to.as_str()];
        let creates_cycle = ((reach[v][u >> 6] >> (u & 63)) & 1) != 0;
        if creates_cycle {
            back_edges_removed += 1;
        } else {
            let edge_pos = dag_edges.len();
            dag_out_edge_idx[u].push((v, edge_pos));
            dag_rev_idx[v].push(u);
            dag_edge_pairs.push((u, v));
            let already_reaches = ((reach[u][v >> 6] >> (v & 63)) & 1) != 0;
            if !already_reaches {
                scratch.copy_from_slice(&reach[v]);
                stamp += 1;
                seen_stamp[u] = stamp;
                prop_queue.push_back(u);
                while let Some(cur) = prop_queue.pop_front() {
                    let mut changed = false;
                    for (dst, &src) in reach[cur].iter_mut().zip(scratch.iter()) {
                        let new_val = *dst | src;
                        if new_val != *dst {
                            *dst = new_val;
                            changed = true;
                        }
                    }
                    if changed {
                        for &pred in &dag_rev_idx[cur] {
                            if seen_stamp[pred] != stamp {
                                seen_stamp[pred] = stamp;
                                prop_queue.push_back(pred);
                            }
                        }
                    }
                }
            }
            dag_edges.push(edge);
        }
    }

    // Stage 2: Aho-Garey-Ullman topological transitive reduction on the DAG.
    // Every edge (u -> v) without an alternate directed path u -> w ->* v in the DAG
    // belongs to the unique transitive reduction; check in reverse topological order.
    let mut dag_in_deg = vec![0usize; n];
    for &(_, v) in &dag_edge_pairs {
        dag_in_deg[v] += 1;
    }
    let mut dag_topo = Vec::with_capacity(n);
    {
        let mut q = VecDeque::new();
        for (i, &deg) in dag_in_deg.iter().enumerate() {
            if deg == 0 {
                q.push_back(i);
            }
        }
        while let Some(u) = q.pop_front() {
            dag_topo.push(u);
            for &(v, _) in &dag_out_edge_idx[u] {
                dag_in_deg[v] -= 1;
                if dag_in_deg[v] == 0 {
                    q.push_back(v);
                }
            }
        }
    }
    for (i, row) in reach.iter_mut().enumerate() {
        row.fill(0);
        row[i >> 6] |= 1u64 << (i & 63);
    }
    for &u in dag_topo.iter().rev() {
        for &(v, _) in &dag_out_edge_idx[u] {
            if u != v {
                or_bitset_rows(&mut reach, u, v);
            }
        }
    }

    let mut kept = vec![true; dag_edges.len()];
    for outs in &dag_out_edge_idx {
        if outs.len() <= 1 {
            continue;
        }
        if outs.len() <= 64 {
            for (i, &(v, edge_pos)) in outs.iter().enumerate() {
                if outs
                    .iter()
                    .enumerate()
                    .any(|(j, &(w, _))| j != i && ((reach[w][v >> 6] >> (v & 63)) & 1) != 0)
                {
                    kept[edge_pos] = false;
                }
            }
        } else {
            let mut suffix_or = vec![vec![0u64; words]; outs.len()];
            for k in (0..outs.len() - 1).rev() {
                let w = outs[k + 1].0;
                let (head, tail) = suffix_or.split_at_mut(k + 1);
                for ((dst, &prev), &src) in
                    head[k].iter_mut().zip(tail[0].iter()).zip(reach[w].iter())
                {
                    *dst = prev | src;
                }
            }
            let mut prefix = vec![0u64; words];
            for (i, &(v, edge_pos)) in outs.iter().enumerate() {
                let w_idx = v >> 6;
                let mask = 1u64 << (v & 63);
                if ((prefix[w_idx] | suffix_or[i][w_idx]) & mask) != 0 {
                    kept[edge_pos] = false;
                }
                for (dst, &src) in prefix.iter_mut().zip(reach[v].iter()) {
                    *dst |= src;
                }
            }
        }
    }

    let mut transitive_reduced_edges = Vec::with_capacity(dag_edges.len());
    let mut tr_adj_idx: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut transitive_edges_removed = 0usize;
    for (idx, edge) in dag_edges.iter().enumerate() {
        if kept[idx] {
            let (u, v) = dag_edge_pairs[idx];
            tr_adj_idx[u].push(v);
            transitive_reduced_edges.push(edge.clone());
        } else {
            transitive_edges_removed += 1;
        }
    }

    // Assert reachability invariant between raw_adj and tr_adj from root_doc.
    let mut raw_adj_idx: Vec<Vec<usize>> = vec![Vec::new(); n];
    for edge in &repo.edges {
        raw_adj_idx[node_idx[edge.from.as_str()]].push(node_idx[edge.to.as_str()]);
    }
    let raw_vis = bfs_visited(&raw_adj_idx, root_idx, n);
    let tr_vis = bfs_visited(&tr_adj_idx, root_idx, n);
    if raw_vis != tr_vis {
        let raw_count = raw_vis.iter().filter(|&&b| b).count();
        let tr_count = tr_vis.iter().filter(|&&b| b).count();
        return Err(format!(
            "Transitive reduction broke reachability invariant: raw={raw_count} vs reduced={tr_count}"
        ));
    }

    // Stage 3: Representative final hops. A document's preferred arrival scope can
    // differ from the scope used to reach a downstream target through that document.
    let edges_by_id: HashMap<usize, &DocEdge> = repo.edges.iter().map(|e| (e.id, e)).collect();
    let mut arborescence_edges = Vec::new();
    for path in compiled.paths.values() {
        if let Some(last_hop) = path.hops.last()
            && let Some(&edge) = edges_by_id.get(&last_hop.edge_id)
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

fn or_bitset_rows(reach: &mut [Vec<u64>], dst_row: usize, src_row: usize) {
    let (dst, src) = if dst_row < src_row {
        let (a, b) = reach.split_at_mut(src_row);
        (&mut a[dst_row], &b[0])
    } else {
        let (a, b) = reach.split_at_mut(dst_row);
        (&mut b[0], &a[src_row])
    };
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d |= s;
    }
}

fn bfs_visited(adj: &[Vec<usize>], root: usize, n: usize) -> Vec<bool> {
    let mut visited = vec![false; n];
    if root >= n {
        return visited;
    }
    let mut queue = VecDeque::new();
    visited[root] = true;
    queue.push_back(root);
    while let Some(u) = queue.pop_front() {
        for &v in &adj[u] {
            if !visited[v] {
                visited[v] = true;
                queue.push_back(v);
            }
        }
    }
    visited
}

pub fn recommended_router_for(path: &str, repo: &ParsedRepo) -> String {
    repo.config
        .recommended_router_candidates(path, &repo.root_doc)
        .into_iter()
        .find(|candidate| {
            candidate != path
                && repo
                    .docs
                    .get(candidate)
                    .is_some_and(|doc| !doc.intentionally_unrouted)
        })
        .unwrap_or_else(|| repo.root_doc.clone())
}

/// The recommended router when a reader can get to it, else the root: a row in an orphan routes nobody.
fn reachable_router_for(path: &str, repo: &ParsedRepo, compiled: &CompiledGraph) -> String {
    let router = recommended_router_for(path, repo);
    let usable = compiled.paths.get(&router).is_some_and(|p| p.reachable)
        || (repo.config.is_declared_subsystem_router(&router)
            && declared_router_chain_reaches_root(&router, repo, compiled));
    if usable {
        router
    } else {
        repo.root_doc.clone()
    }
}

fn compute_fat_hub_bypasses(repo: &ParsedRepo, compiled: &CompiledGraph) -> Vec<FatHubBypass> {
    let is_fat = |doc: &str, cost: usize| {
        let node = &repo.docs[doc];
        !node.read_in_full
            && !matches!(node.role, DocRole::Root | DocRole::Hub)
            && cost > compiled.fat_hub_threshold
    };
    // Documents a reader gets to, and reads whole, without passing a fat hub, with the scope they are read in.
    static WHOLE: ReadMode = ReadMode::Full;
    let cheap: HashMap<&str, &ReadMode> = compiled
        .paths
        .values()
        .filter(|p| p.reachable && !is_fat(&p.target, transit_cost(&repo.docs[&p.target])))
        .filter(|p| {
            p.hops.iter().all(|hop| {
                !is_fat(
                    &hop.to,
                    target_read_cost(&repo.docs[&hop.to], &hop.read_mode),
                )
            })
        })
        .map(|p| {
            (
                p.target.as_str(),
                p.hops.last().map_or(&WHOLE, |hop| &hop.read_mode),
            )
        })
        .collect();
    // A link counts only where the scope that reaches its document shows it.
    let has_cheap_route: HashSet<&str> = repo
        .edges
        .iter()
        .filter(|e| repo.docs[&e.from].role != DocRole::Evidence)
        .filter(|e| {
            cheap
                .get(e.from.as_str())
                .is_some_and(|mode| exposes_edge(&repo.docs[&e.from], mode, e))
        })
        .map(|e| e.to.as_str())
        .collect();
    let mut children_by_hub: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for p in compiled.paths.values() {
        if !p.reachable
            || repo.docs[&p.target].intentionally_unrouted
            || has_cheap_route.contains(p.target.as_str())
        {
            continue;
        }
        // Check every intermediate hop strictly between root and target, weighted by read scope.
        for hop in p.hops.iter().take(p.hops.len().saturating_sub(1)) {
            let hub_node = &repo.docs[&hop.to];
            let hop_cost = target_read_cost(hub_node, &hop.read_mode);
            if is_fat(&hop.to, hop_cost) {
                let child_map = children_by_hub.entry(hop.to.clone()).or_default();
                let entry = child_map.entry(p.target.clone()).or_insert(0);
                *entry = (*entry).max(hop_cost);
            }
        }
    }

    let mut out = Vec::new();
    for (hub, child_costs) in children_by_hub {
        let hub_node = &repo.docs[&hub];
        let children: Vec<&str> = child_costs.keys().map(String::as_str).collect();
        let router = crate::fix::bypass_router(repo, compiled, &hub, &children)
            .unwrap_or_else(|| reachable_router_for(&hub, repo, compiled));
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
    let mut intermediate_edge_ids: HashSet<usize> = HashSet::new();
    for path in compiled.paths.values() {
        for hop in path.hops.iter().rev().skip(1) {
            intermediate_edge_ids.insert(hop.edge_id);
        }
    }
    let mut anchored_by_pair: HashMap<(&str, &str), Vec<&DocEdge>> = HashMap::new();
    for alternate in &repo.edges {
        if alternate.anchor.is_some() {
            anchored_by_pair
                .entry((alternate.from.as_str(), alternate.to.as_str()))
                .or_default()
                .push(alternate);
        }
    }

    let mut out = Vec::new();
    for edge in arborescence_edges {
        if edge.anchor.is_some() || intermediate_edge_ids.contains(&edge.id) {
            continue;
        }
        let target_node = &repo.docs[&edge.to];
        if target_node.metrics.full_tokens > compiled.fat_hub_threshold {
            // Only an authored section link for the same context provides evidence
            // that a smaller read can serve this route.
            let best = anchored_by_pair
                .get(&(edge.from.as_str(), edge.to.as_str()))
                .into_iter()
                .flatten()
                .filter(|alternate| alternate.guard == edge.guard)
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
    let orphans: Vec<&CompiledPath> = compiled
        .paths
        .values()
        .filter(|p| !p.reachable && !repo.docs[&p.target].intentionally_unrouted)
        .collect();
    let names: Vec<&str> = orphans.iter().map(|p| p.target.as_str()).collect();
    let owners = crate::fix::owners_for(repo, compiled, &names);
    orphans
        .into_iter()
        .map(|p| {
            let node = &repo.docs[&p.target];
            OrphanWirePlan {
                orphan: p.target.clone(),
                recommended_router: owners[&p.target].file().map_or_else(
                    || reachable_router_for(&p.target, repo, compiled),
                    str::to_string,
                ),
                subsystem: node.subsystem.clone(),
                full_tokens: node.metrics.full_tokens,
            }
        })
        .collect()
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
    let unreached = || compiled.paths.values().filter(|p| !p.reachable);
    let orphan_docs = unreached()
        .filter(|p| !repo.docs[&p.target].intentionally_unrouted)
        .count();
    let unrouted_docs = unreached().count() - orphan_docs;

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
        unrouted_docs,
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
            aliases: Vec::new(),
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
            notes: Vec::new(),
            code_mentions: BTreeMap::new(),
            unresolved_code_mentions: Vec::new(),
            folder_mentions: BTreeMap::new(),
            folder_links: BTreeMap::new(),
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
                notes: Vec::new(),
                code_mentions: BTreeMap::new(),
                unresolved_code_mentions: Vec::new(),
                folder_mentions: BTreeMap::new(),
                folder_links: BTreeMap::new(),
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

    #[test]
    fn reduce_time_grows_with_the_graph_and_not_with_its_square() {
        // For 4 times the documents, linear work takes 4 times as long and quadratic work 16 times. The limit is the
        // geometric middle. Other work on the machine can spoil a try, but quadratic work fails every one.
        let linear = (0..5)
            .any(|_| reduce_time(9_780).as_secs_f64() / reduce_time(2_280).as_secs_f64() < 8.0);
        assert!(
            linear,
            "10,000 documents took over 8 times as long as 2,500, five times running"
        );
    }

    /// Check the reduction of a graph with 220 routers and `leaves` guides, and return how long it took.
    fn reduce_time(leaves: usize) -> std::time::Duration {
        use crate::guard::GuardExpr;
        use crate::parser::EdgeKind;
        use std::time::Instant;

        let hubs = 20usize;
        let sub_hubs = 200usize;
        let mut docs = BTreeMap::new();
        let mut edges = Vec::with_capacity(hubs + sub_hubs * 2 + leaves + 20);
        let mut edge_id = 1usize;

        docs.insert(
            "AGENTS.md".into(),
            mk_doc("AGENTS.md", DocRole::Root, "# Root\n"),
        );
        for h in 0..hubs {
            let hub = format!("docs/hub_{h:02}.md");
            docs.insert(hub.clone(), mk_doc(&hub, DocRole::Hub, "# Hub\n"));
            edges.push(DocEdge {
                id: edge_id,
                from: "AGENTS.md".into(),
                to: hub,
                kind: EdgeKind::RouteTable,
                guard: GuardExpr::task(&format!("hub_{h}"), &format!("hub_{h}")),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: h + 1,
                context: format!("hub_{h}"),
                source_file: None,
            });
            edge_id += 1;
        }
        for s in 0..sub_hubs {
            let sub = format!("docs/sub_{s:03}.md");
            let parent_hub = format!("docs/hub_{:02}.md", s / 10);
            docs.insert(sub.clone(), mk_doc(&sub, DocRole::Guide, "# Sub\n"));
            edges.push(DocEdge {
                id: edge_id,
                from: parent_hub.clone(),
                to: sub.clone(),
                kind: EdgeKind::RouteTable,
                guard: GuardExpr::task(&format!("sub_{s}"), &format!("sub_{s}")),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: s + 1,
                context: format!("sub_{s}"),
                source_file: None,
            });
            edge_id += 1;
            // Transitive shortcut directly from AGENTS.md -> sub_hub.
            edges.push(DocEdge {
                id: edge_id,
                from: "AGENTS.md".into(),
                to: sub.clone(),
                kind: EdgeKind::CrossRef,
                guard: GuardExpr::cross_ref(&format!("short_{s}"), &format!("short_{s}")),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: s + 100,
                context: format!("short_{s}"),
                source_file: None,
            });
            edge_id += 1;
            if s < hubs {
                edges.push(DocEdge {
                    id: edge_id,
                    from: sub,
                    to: parent_hub,
                    kind: EdgeKind::CrossRef,
                    guard: GuardExpr::cross_ref(&format!("back_{s}"), &format!("back_{s}")),
                    read_mode: crate::guard::ReadMode::Full,
                    anchor: None,
                    line: 999,
                    context: format!("back_{s}"),
                    source_file: None,
                });
                edge_id += 1;
            }
        }
        for l in 0..leaves {
            let leaf = format!("docs/leaf_{l:04}.md");
            let sub = format!("docs/sub_{:03}.md", l % sub_hubs);
            docs.insert(leaf.clone(), mk_doc(&leaf, DocRole::Guide, "# Leaf\n"));
            edges.push(DocEdge {
                id: edge_id,
                from: sub,
                to: leaf,
                kind: EdgeKind::CrossRef,
                guard: GuardExpr::cross_ref(&format!("leaf_{l}"), &format!("leaf_{l}")),
                read_mode: crate::guard::ReadMode::Full,
                anchor: None,
                line: l + 1,
                context: format!("leaf_{l}"),
                source_file: None,
            });
            edge_id += 1;
        }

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
            notes: Vec::new(),
            code_mentions: BTreeMap::new(),
            unresolved_code_mentions: Vec::new(),
            folder_mentions: BTreeMap::new(),
            folder_links: BTreeMap::new(),
        };

        let start = Instant::now();
        let raw_adj = build_adjacency(&repo.edges, false);
        let idom = immediate_dominators("AGENTS.md", &raw_adj);
        let compiled = crate::graph::compile_paths(&repo, &idom, Some(50));
        let reduced = reduce_and_plan(&repo, &compiled).expect("large DAG reduce succeeds");
        let elapsed = start.elapsed();

        assert_eq!(reduced.metrics.back_edges_removed, hubs);
        assert_eq!(reduced.metrics.transitive_edges_removed, sub_hubs);
        assert_eq!(
            reduced.transitive_reduced_edges.len(),
            hubs + sub_hubs + leaves
        );
        elapsed
    }

    #[test]
    fn recommended_router_for_skips_intentionally_unrouted_candidates() {
        let mut docs = BTreeMap::new();
        docs.insert(
            "AGENTS.md".into(),
            mk_doc("AGENTS.md", DocRole::Root, "# Root\n"),
        );
        let mut unrouted = mk_doc("docs/README.md", DocRole::Hub, "# Index\n");
        unrouted.intentionally_unrouted = true;
        docs.insert("docs/README.md".into(), unrouted);
        docs.insert(
            "docs/orphan.md".into(),
            mk_doc("docs/orphan.md", DocRole::Guide, "# Orphan\n"),
        );
        let repo = ParsedRepo {
            repo_root: PathBuf::from("."),
            root_doc: "AGENTS.md".into(),
            config: crate::config::RepoConfig::default(),
            docs,
            skills: Vec::new(),
            edges: Vec::new(),
            dead_links: Vec::new(),
            dead_anchors: Vec::new(),
            directive_errors: Vec::new(),
            notes: Vec::new(),
            code_mentions: BTreeMap::new(),
            unresolved_code_mentions: Vec::new(),
            folder_mentions: BTreeMap::new(),
            folder_links: BTreeMap::new(),
        };
        assert_eq!(recommended_router_for("docs/orphan.md", &repo), "AGENTS.md");
    }
}
