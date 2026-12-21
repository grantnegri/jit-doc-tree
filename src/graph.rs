//! Representative, scope-checked documentation routes.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use crate::guard::{CompiledConstraint, DocRole, GuardExpr, ReadMode, conjoin};
use crate::parser::{
    DocEdge, DocNode, EdgeKind, ParsedRepo, implicit_client_load, is_client_instruction_file,
};

/// Per-file cap on `AGENTS.md` and `.agents/rules/*.md` for clients with a 24 KB rule limit.
pub const AGENTS_MD_MAX_BYTES: usize = 24_000;
/// Codex root-down `AGENTS.md` chain cap (`project_doc_max_bytes`).
pub const CODEX_CHAIN_MAX_BYTES: usize = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeTreeRole {
    Root,
    Branch,
    Terminal,
    Orphan,
}

impl NodeTreeRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Branch => "branch",
            Self::Terminal => "terminal",
            Self::Orphan => "orphan",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenBreakdown {
    pub startup: usize,
    pub transit: usize,
    pub target: usize,
    pub target_full: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathHop {
    pub from: String,
    pub to: String,
    pub edge_id: usize,
    pub kind: EdgeKind,
    pub read_mode: ReadMode,
    pub guard_formula: String,
    pub guard_label: String,
    pub transit_cost: usize,
    pub source_line: usize,
    pub source_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledPath {
    pub target: String,
    pub reachable: bool,
    pub strict_jit_reachable: bool,
    pub role: DocRole,
    pub tree_role: NodeTreeRole,
    pub subsystem: String,
    pub sealed_evidence: bool,
    pub parent: Option<String>,
    pub dominator: Option<String>,
    pub hops: Vec<PathHop>,
    pub alt_paths: Vec<Vec<PathHop>>,
    pub constraint: CompiledConstraint,
    pub tokens: TokenBreakdown,
    pub depth: usize,
}

#[derive(Debug, Clone)]
pub struct CompiledGraph {
    pub root_doc: String,
    pub startup_bytes: usize,
    pub startup_tokens: usize,
    pub median_doc_tokens: usize,
    pub fat_hub_threshold: usize,
    pub paths: BTreeMap<String, CompiledPath>,
    pub strict_jit_reachable: BTreeSet<String>,
}

pub(crate) fn exposes_edge(node: &DocNode, mode: &ReadMode, edge: &DocEdge) -> bool {
    match mode {
        ReadMode::Full => true,
        // Manifest routes come from structured files, not Markdown source lines.
        _ if edge.kind == EdgeKind::Manifest => false,
        ReadMode::Head9 => (1..=crate::tokens::OVERVIEW_LINE_BUDGET).contains(&edge.line),
        ReadMode::Section(anchor) => node
            .metrics
            .section_lines
            .get(anchor)
            .is_some_and(|lines| lines.contains(&edge.line)),
    }
}

fn route_hops(chain: &[&DocEdge], repo: &ParsedRepo) -> Vec<PathHop> {
    chain
        .iter()
        .scan(0, |transit_cost, edge| {
            let hop = PathHop {
                from: edge.from.clone(),
                to: edge.to.clone(),
                edge_id: edge.id,
                kind: edge.kind,
                read_mode: edge.read_mode.clone(),
                guard_formula: edge.guard.format_expr(),
                guard_label: edge.context.clone(),
                transit_cost: *transit_cost,
                source_line: edge.line,
                source_file: edge.source_file.clone(),
            };
            *transit_cost = target_read_cost(&repo.docs[&edge.to], &edge.read_mode);
            Some(hop)
        })
        .collect()
}

fn route_constraint(chain: &[&DocEdge]) -> CompiledConstraint {
    conjoin(
        &chain
            .iter()
            .map(|edge| edge.guard.clone())
            .collect::<Vec<_>>(),
    )
}

fn guard_keys<'a>(guard: &'a GuardExpr, keys: &mut BTreeSet<&'a str>) {
    match guard {
        GuardExpr::Atom(atom) => {
            keys.insert(&atom.key);
        }
        GuardExpr::Not(inner) => guard_keys(inner, keys),
        GuardExpr::And(items) | GuardExpr::Or(items) => {
            for item in items {
                guard_keys(item, keys);
            }
        }
        GuardExpr::True | GuardExpr::False => {}
    }
}

type GuardTerms<'a> = BTreeSet<&'a GuardExpr>;
type ReadScope<'a> = (&'a str, &'a ReadMode);
type RouteState<'a> = (ReadScope<'a>, GuardTerms<'a>);

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Ord, PartialOrd)]
struct RouteScore {
    cost_priority: usize,
    cross_refs: usize,
    manifest_hops: usize,
    list_hops: usize,
    tokens: usize,
    depth: usize,
}

impl RouteScore {
    fn follow(self, edge: &DocEdge, read_tokens: usize, cost_first: bool) -> Self {
        Self {
            cost_priority: self.cost_priority + if cost_first { read_tokens } else { 0 },
            cross_refs: self.cross_refs + usize::from(edge.kind == EdgeKind::CrossRef),
            manifest_hops: self.manifest_hops + usize::from(edge.kind == EdgeKind::Manifest),
            list_hops: self.list_hops + usize::from(edge.kind == EdgeKind::RouteList),
            tokens: self.tokens + read_tokens,
            depth: self.depth + 1,
        }
    }
}

pub fn transit_cost(node: &DocNode) -> usize {
    match node.role {
        DocRole::Root => 0,
        DocRole::Hub => node.metrics.routing_surface_tokens,
        _ => node.metrics.full_tokens,
    }
}

pub fn target_read_cost(node: &DocNode, mode: &ReadMode) -> usize {
    match mode {
        ReadMode::Full => node.metrics.full_tokens,
        ReadMode::Head9 => node.metrics.overview_tokens,
        ReadMode::Section(anchor) => node
            .metrics
            .section_tokens
            .get(anchor)
            .copied()
            .unwrap_or(node.metrics.full_tokens)
            .min(node.metrics.full_tokens),
    }
}

pub fn compute_median(values: &[usize]) -> usize {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2
    }
}

type Arrival<'a> = (RouteScore, RouteState<'a>, &'a DocEdge);

struct RouteSearch<'a> {
    root: RouteState<'a>,
    parents: BTreeMap<RouteState<'a>, (RouteState<'a>, &'a DocEdge)>,
    arrivals: BTreeMap<&'a str, Vec<Arrival<'a>>>,
}

impl<'a> RouteSearch<'a> {
    fn chain(
        &self,
        target: &str,
        source: &RouteState<'a>,
        edge: &'a DocEdge,
    ) -> Option<Vec<&'a DocEdge>> {
        let mut chain = vec![edge];
        let mut state = source;
        while state != &self.root && state.0.0 != target {
            let (parent, edge) = &self.parents[state];
            chain.push(*edge);
            state = parent;
        }
        if state != &self.root {
            return None;
        }
        chain.reverse();
        Some(chain)
    }
}

#[derive(Clone, Copy)]
enum ClientLoads {
    All,
    RepositoryStartup,
    None,
}

pub(crate) struct RouteIndex<'a> {
    repo: &'a ParsedRepo,
    outgoing: BTreeMap<&'a str, Vec<&'a DocEdge>>,
    directive_keys: BTreeSet<&'a str>,
}

impl<'a> RouteIndex<'a> {
    pub(crate) fn new(repo: &'a ParsedRepo) -> Self {
        let mut index = Self {
            repo,
            outgoing: BTreeMap::new(),
            directive_keys: BTreeSet::new(),
        };
        for edge in &repo.edges {
            index.outgoing.entry(&edge.from).or_default().push(edge);
            if edge.kind == EdgeKind::JitDirective {
                guard_keys(&edge.guard, &mut index.directive_keys);
            }
        }
        index
    }

    pub(crate) fn startup(&self) -> BTreeMap<String, EntryRoute> {
        self.entry_routes(&self.repo.root_doc, ClientLoads::RepositoryStartup)
    }

    pub(crate) fn alternate(&self, root: &str) -> BTreeMap<String, EntryRoute> {
        self.entry_routes(root, ClientLoads::None)
    }

    /// The documents `alternate` would route from `root`, without building the routes: a large repository has
    /// hundreds of entries that each reach thousands of documents, and their routes do not fit in memory together.
    pub(crate) fn reached(&self, root: &str) -> BTreeSet<String> {
        let search = search_routes(self, root, false, ClientLoads::None);
        let mut result = BTreeSet::from([root.to_string()]);
        for (target, candidates) in &search.arrivals {
            let open = candidates.iter().any(|(_, source, edge)| {
                search.chain(target, source, edge).is_some_and(|chain| {
                    chain.iter().all(|edge| edge.guard == GuardExpr::True)
                        || route_constraint(&chain).satisfiable
                })
            });
            if open {
                result.insert((*target).to_string());
            }
        }
        result
    }

    fn entry_routes(&self, root: &str, loads: ClientLoads) -> BTreeMap<String, EntryRoute> {
        let startup = self.repo.docs[root].metrics.full_tokens;
        let mut search = search_routes(self, root, false, loads);
        let mut result = BTreeMap::from([(
            root.to_string(),
            EntryRoute {
                hops: Vec::new(),
                read_tokens: startup,
                strict_jit: true,
                constraint: conjoin(&[]),
            },
        )]);
        for (target, mut candidates) in std::mem::take(&mut search.arrivals) {
            candidates.sort_by_key(|(score, _, edge)| (*score, edge.kind.rank(), edge.id));
            if let Some(route) = candidates.into_iter().find_map(|(score, source, edge)| {
                let chain = search.chain(target, &source, edge)?;
                let constraint = route_constraint(&chain);
                constraint.satisfiable.then(|| EntryRoute {
                    hops: route_hops(&chain, self.repo),
                    read_tokens: startup + score.tokens,
                    strict_jit: score.cross_refs == 0,
                    constraint,
                })
            }) {
                result.insert(target.to_string(), route);
            }
        }
        result
    }
}

#[derive(Debug, Clone)]
pub struct EntryRoute {
    pub hops: Vec<PathHop>,
    pub read_tokens: usize,
    pub strict_jit: bool,
    pub constraint: CompiledConstraint,
}

pub(crate) fn repo_wide_instructions(repo: &ParsedRepo, doc: &DocNode) -> bool {
    std::iter::once(&doc.path).chain(&doc.aliases).any(|path| {
        repo.config.is_explicit_startup(path)
            || (!path.contains('/')
                && is_client_instruction_file(path, &repo.root_doc, &repo.config))
    })
}

fn search_routes<'a>(
    index: &RouteIndex<'a>,
    root: &'a str,
    cost_first: bool,
    client_loads: ClientLoads,
) -> RouteSearch<'a> {
    let repo = index.repo;
    // Distinct read scopes expose different links. Distinct predicates must also
    // survive a merge so a later guard can select the compatible prefix.
    let root = ((root, &ReadMode::Full), GuardTerms::new());
    let start = RouteScore::default();
    let mut best = BTreeMap::from([(root.0, BTreeMap::from([(root.1.clone(), start)]))]);
    let mut parents: BTreeMap<RouteState<'_>, (RouteState<'_>, &DocEdge)> = BTreeMap::new();
    let mut arrivals: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    let mut heap = BinaryHeap::from([std::cmp::Reverse((start, root.clone()))]);
    while let Some(std::cmp::Reverse((score, state))) = heap.pop() {
        if best[&state.0][&state.1] != score {
            continue;
        }
        let (path, mode) = state.0;
        for &edge in index.outgoing.get(path).into_iter().flatten() {
            let use_edge = !implicit_client_load(edge)
                || match client_loads {
                    ClientLoads::All => true,
                    ClientLoads::RepositoryStartup => {
                        repo_wide_instructions(repo, &repo.docs[&edge.to])
                    }
                    ClientLoads::None => false,
                };
            if edge.to == root.0.0 || !use_edge || !exposes_edge(&repo.docs[path], mode, edge) {
                continue;
            }
            let next_scope = (edge.to.as_str(), &edge.read_mode);
            let next_score = score.follow(
                edge,
                target_read_cost(&repo.docs[&edge.to], &edge.read_mode),
                cost_first,
            );
            arrivals
                .entry(&edge.to)
                .or_default()
                .push((next_score, state.clone(), edge));

            let mut next_terms = state.1.clone();
            // Generated task/topic/reference flags are labels unless a directive
            // actually tests one. Manifest identity predicates always constrain routes.
            let constrained = matches!(edge.kind, EdgeKind::JitDirective | EdgeKind::Manifest)
                || matches!(&edge.guard, GuardExpr::Atom(atom) if index.directive_keys.contains(atom.key.as_str()));
            if constrained && !next_terms.contains(&GuardExpr::False) {
                next_terms.insert(&edge.guard);
                if !conjoin(
                    &next_terms
                        .iter()
                        .map(|guard| (*guard).clone())
                        .collect::<Vec<_>>(),
                )
                .satisfiable
                {
                    next_terms = BTreeSet::from([&GuardExpr::False]);
                }
            }
            let prefixes = best.entry(next_scope).or_default();
            // At identical read scope, a no-costlier weaker predicate can serve
            // every continuation of the new prefix. Keep incomparable predicates.
            if !prefixes
                .iter()
                .any(|(existing, &prior)| prior <= next_score && existing.is_subset(&next_terms))
            {
                prefixes.insert(next_terms.clone(), next_score);
                let next = (next_scope, next_terms);
                parents.insert(next.clone(), (state.clone(), edge));
                heap.push(std::cmp::Reverse((next_score, next)));
            }
        }
    }
    RouteSearch {
        root,
        parents,
        arrivals,
    }
}

/// Minimum estimated read cost over scoped, satisfiable routes. The representative
/// route separately prioritizes authored navigation.
pub fn minimum_read_tokens(repo: &ParsedRepo) -> BTreeMap<&str, usize> {
    let startup = repo.docs[&repo.root_doc].metrics.full_tokens;
    let mut costs = BTreeMap::from([(repo.root_doc.as_str(), startup)]);
    let mut search = search_routes(
        &RouteIndex::new(repo),
        &repo.root_doc,
        true,
        ClientLoads::All,
    );
    let arrivals = std::mem::take(&mut search.arrivals);
    for (target, mut candidates) in arrivals {
        candidates.sort_by_key(|(score, _, _)| *score);
        for (score, source, edge) in candidates {
            if search
                .chain(target, &source, edge)
                .is_some_and(|chain| route_constraint(&chain).satisfiable)
            {
                costs.insert(target, startup + score.tokens);
                break;
            }
        }
    }
    costs
}

pub fn compile_paths(
    repo: &ParsedRepo,
    dominators: &BTreeMap<String, String>,
    fat_hub_override: Option<usize>,
) -> CompiledGraph {
    let root_node = &repo.docs[&repo.root_doc];
    let startup_bytes = root_node.metrics.full_bytes;
    let startup_tokens = root_node.metrics.full_tokens;
    let doc_tokens: Vec<usize> = repo.docs.values().map(|d| d.metrics.full_tokens).collect();
    let median_doc_tokens = compute_median(&doc_tokens);
    // Derived corpus threshold: 4x median document token size unless overridden by caller.
    let fat_hub_threshold =
        fat_hub_override.unwrap_or_else(|| median_doc_tokens.saturating_mul(4).max(1));
    let mut search = search_routes(
        &RouteIndex::new(repo),
        &repo.root_doc,
        false,
        ClientLoads::All,
    );
    let arrivals = std::mem::take(&mut search.arrivals);
    let mut strict_jit_reachable = BTreeSet::from([repo.root_doc.clone()]);
    let mut routes = BTreeMap::new();
    let mut tree_parents = BTreeSet::new();
    for (target, mut candidates) in arrivals {
        candidates.sort_by_key(|(score, _, edge)| (*score, edge.kind.rank(), edge.id));
        let mut routes_to_target = Vec::new();
        for (score, source, edge) in candidates {
            if let Some(chain) = search.chain(target, &source, edge) {
                let constraint = route_constraint(&chain);
                if score.cross_refs == 0 && constraint.satisfiable {
                    strict_jit_reachable.insert(target.to_string());
                }
                routes_to_target.push((chain, constraint));
            }
        }
        routes_to_target.sort_by_key(|(_, constraint)| !constraint.satisfiable);
        if let Some((first, _)) = routes_to_target.first() {
            tree_parents.extend(first.iter().map(|edge| edge.from.as_str()));
            routes.insert(target, routes_to_target);
        }
    }

    let mut paths = BTreeMap::new();
    for (doc_path, doc_node) in &repo.docs {
        if doc_path == &repo.root_doc {
            paths.insert(
                doc_path.clone(),
                CompiledPath {
                    target: doc_path.clone(),
                    reachable: true,
                    strict_jit_reachable: true,
                    role: doc_node.role,
                    tree_role: NodeTreeRole::Root,
                    subsystem: doc_node.subsystem.clone(),
                    sealed_evidence: doc_node.sealed_evidence,
                    parent: None,
                    dominator: None,
                    hops: Vec::new(),
                    alt_paths: Vec::new(),
                    constraint: conjoin(&[]),
                    tokens: TokenBreakdown {
                        startup: startup_tokens,
                        transit: 0,
                        target: 0,
                        target_full: doc_node.metrics.full_tokens,
                        total: startup_tokens,
                    },
                    depth: 0,
                },
            );
            continue;
        }

        if let Some(((chain, constraint), alternatives)) = routes
            .get(doc_path.as_str())
            .and_then(|routes| routes.split_first())
        {
            let direct_edge = chain.last().expect("non-root route");
            let hops = route_hops(chain, repo);
            let transit_sum = hops.iter().map(|hop| hop.transit_cost).sum::<usize>();
            let target_tokens = target_read_cost(doc_node, &direct_edge.read_mode);
            let total = startup_tokens + transit_sum + target_tokens;
            let tree_role = if tree_parents.contains(doc_path.as_str()) {
                NodeTreeRole::Branch
            } else {
                NodeTreeRole::Terminal
            };
            let alt_paths = alternatives
                .iter()
                .filter(|(_, constraint)| constraint.satisfiable)
                .map(|(chain, _)| route_hops(chain, repo))
                .collect();

            paths.insert(
                doc_path.clone(),
                CompiledPath {
                    target: doc_path.clone(),
                    reachable: true,
                    strict_jit_reachable: strict_jit_reachable.contains(doc_path),
                    role: doc_node.role,
                    tree_role,
                    subsystem: doc_node.subsystem.clone(),
                    sealed_evidence: doc_node.sealed_evidence,
                    parent: Some(direct_edge.from.clone()),
                    dominator: dominators.get(doc_path).cloned(),
                    hops,
                    alt_paths,
                    constraint: constraint.clone(),
                    tokens: TokenBreakdown {
                        startup: startup_tokens,
                        transit: transit_sum,
                        target: target_tokens,
                        target_full: doc_node.metrics.full_tokens,
                        total,
                    },
                    depth: chain.len(),
                },
            );
        } else {
            paths.insert(
                doc_path.clone(),
                CompiledPath {
                    target: doc_path.clone(),
                    reachable: false,
                    strict_jit_reachable: false,
                    role: doc_node.role,
                    tree_role: NodeTreeRole::Orphan,
                    subsystem: doc_node.subsystem.clone(),
                    sealed_evidence: doc_node.sealed_evidence,
                    parent: None,
                    dominator: None,
                    hops: Vec::new(),
                    alt_paths: Vec::new(),
                    constraint: CompiledConstraint {
                        formula: "unreachable".to_string(),
                        clauses: vec![format!("No JIT path from {}", repo.root_doc)],
                        satisfiable: false,
                        contradiction_reason: Some("Orphan document".to_string()),
                    },
                    tokens: TokenBreakdown {
                        startup: startup_tokens,
                        transit: 0,
                        target: doc_node.metrics.full_tokens,
                        target_full: doc_node.metrics.full_tokens,
                        total: startup_tokens + doc_node.metrics.full_tokens,
                    },
                    depth: 0,
                },
            );
        }
    }

    CompiledGraph {
        root_doc: repo.root_doc.clone(),
        startup_bytes,
        startup_tokens,
        median_doc_tokens,
        fat_hub_threshold,
        paths,
        strict_jit_reachable,
    }
}
