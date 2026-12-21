//! Which drafted rows a reader would see, and the order that opens other documents first.

use super::*;

/// Extend startup visibility only for repositories that chose alternate entries as their coverage contract.
pub(super) fn coverage_paths(repo: &ParsedRepo, mut compiled: CompiledGraph) -> CompiledGraph {
    if repo.config.coverage != CoveragePolicy::EntryPoints {
        return compiled;
    }
    let coverage = crate::entries::coverage(repo);
    for path in compiled.paths.values_mut() {
        path.reachable = false;
        path.hops.clear();
        path.alt_paths.clear();
    }
    let index = RouteIndex::new(repo);
    for routes in std::iter::once(coverage.startup).chain(
        coverage
            .entries
            .iter()
            .map(|entry| index.alternate(&entry.path)),
    ) {
        for (target, route) in routes {
            let path = compiled
                .paths
                .get_mut(&target)
                .expect("inventoried destination");
            if path.reachable && path.constraint.satisfiable {
                if path.hops != route.hops && !path.alt_paths.contains(&route.hops) {
                    path.alt_paths.push(route.hops);
                }
            } else {
                path.reachable = true;
                path.hops = route.hops;
                path.constraint = route.constraint;
            }
        }
    }
    compiled
}

pub(super) fn usable(compiled: &CompiledGraph, path: &str) -> bool {
    compiled
        .paths
        .get(path)
        .is_some_and(|route| route.reachable && route.constraint.satisfiable)
}

/// Preview a prospective route using the actual route compiler. The insertion goes at a new
/// line, which we conservatively expose to whole-file reads alone; a conversion keeps its line.
pub(super) fn preview_edge(row: &RouteInsertion, id: usize) -> DocEdge {
    let (line, kind) = match row.placement {
        Placement::Entry => (usize::MAX, EdgeKind::RouteTable),
        Placement::InPlace { line, .. } => (line, EdgeKind::CrossRef),
    };
    DocEdge {
        id,
        from: row.router.clone(),
        to: row.target.clone(),
        kind,
        guard: GuardExpr::True,
        read_mode: row
            .anchor
            .as_ref()
            .map_or(ReadMode::Full, |a| ReadMode::Section(a.clone())),
        anchor: row.anchor.clone(),
        line,
        context: row.question.clone(),
        source_file: None,
    }
}

pub(super) fn row_visible(search: &OwnerSearch<'_>, row: &RouteInsertion) -> bool {
    match row.placement {
        Placement::Entry => search.seen(&row.router, true),
        Placement::InPlace { line, .. } => search.shows_line(&row.router, line),
    }
}

/// Open the routes that expose other documents before drafting leaf routes. One scoped walk
/// after each selected branch accounts for overlaps, section reads and guard compatibility.
/// Leaf rows cannot expose another source, so they need no walk of their own.
pub(super) fn prioritize_branches(
    repo: &ParsedRepo,
    mut compiled: CompiledGraph,
    rows: &mut Vec<RouteInsertion>,
) -> (BTreeSet<String>, Vec<String>) {
    let mut staged = repo.clone();
    let mut next_id = repo
        .edges
        .iter()
        .map(|edge| edge.id)
        .max()
        .unwrap_or_default()
        + 1;
    let index = RouteIndex::new(repo);
    let sources: BTreeSet<&str> = rows
        .iter()
        .map(|row| row.router.as_str())
        .chain(repo.edges.iter().map(|edge| edge.from.as_str()))
        .collect();
    let mut branches: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            sources.contains(row.target.as_str()) && !row.reason.starts_with("fat hub ")
        })
        .map(|(id, row)| {
            (
                id,
                index.alternate(&row.target).into_keys().collect::<Vec<_>>(),
            )
        })
        .collect();
    let mut selected = BTreeSet::new();
    let mut notes = Vec::new();
    loop {
        let search = OwnerSearch::new(&staged, &compiled, &|_| true);
        let Some((pos, _)) = branches
            .iter()
            .enumerate()
            .filter(|(_, (id, _))| row_visible(&search, &rows[*id]))
            .max_by_key(|(_, (id, options))| {
                (
                    options
                        .iter()
                        .filter(|path| !usable(&compiled, path))
                        .count(),
                    std::cmp::Reverse(*id),
                )
            })
        else {
            break;
        };
        let (id, _) = branches.swap_remove(pos);
        let row = &rows[id];
        if row.reason == PARTIAL_READ && search.seen(&row.target, true) {
            continue;
        }
        staged.edges.push(preview_edge(row, next_id));
        next_id += 1;
        let after = coverage_paths(&staged, compile_paths(&staged, &BTreeMap::new(), None));
        let opened: Vec<_> = after
            .paths
            .keys()
            .filter(|path| !usable(&compiled, path) && usable(&after, path))
            .cloned()
            .collect();
        let after_search = OwnerSearch::new(&staged, &after, &|_| true);
        if opened.is_empty()
            && !(row.reason == PARTIAL_READ && after_search.seen(&row.target, true))
        {
            staged.edges.pop();
            continue;
        }
        let descendants: Vec<&str> = opened
            .iter()
            .map(String::as_str)
            .filter(|path| *path != row.target)
            .collect();
        if !descendants.is_empty() {
            notes.push(format!(
                "`{}` → `{}` also opens {}: {}",
                row.router,
                row.target,
                descendants.len(),
                descendants.join(", ")
            ));
        }
        selected.insert(id);
        compiled = after;
    }
    let search = OwnerSearch::new(&staged, &compiled, &|_| true);
    let mut waiting: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut retained = Vec::new();
    let covered: BTreeSet<String> = compiled
        .paths
        .keys()
        .filter(|doc| usable(&compiled, doc))
        .cloned()
        .collect();
    for (id, row) in rows.iter().enumerate() {
        if selected.contains(&id) {
            retained.push(row.clone());
        } else if row.reason.starts_with("fat hub ") || !covered.contains(&row.target) {
            if row_visible(&search, row) {
                retained.push(row.clone());
            } else {
                waiting
                    .entry(row.router.clone())
                    .or_default()
                    .push(row.target.clone());
            }
        }
    }
    notes.extend(unseen_notes(waiting));
    *rows = retained;
    (covered, notes)
}

/// Remove rows written where no reader would see them: in an index that stays unreachable because its own route was
/// withheld. Left in, they change nothing, and a run whose edits change nothing is rolled back whole. Returns a note
/// for each index that has to be linked first.
pub(super) fn drop_unseen(
    repo: &crate::parser::ParsedRepo,
    search: &OwnerSearch,
    rows: &mut Vec<RouteInsertion>,
) -> Vec<String> {
    let mut live: BTreeSet<String> = BTreeSet::new();
    let visible = |row: &RouteInsertion, live: &BTreeSet<String>| {
        live.contains(&row.router)
            || search.seen(&row.router, row.placement == Placement::Entry)
            || row.reason == PARTIAL_READ && search.seen(&row.router, false)
    };
    loop {
        let before = live.len();
        for row in rows.iter() {
            if visible(row, &live) {
                live.insert(row.target.clone());
            }
        }
        for edge in &repo.edges {
            if live.contains(&edge.from) {
                live.insert(edge.to.clone());
            }
        }
        if live.len() == before {
            break;
        }
    }
    let mut waiting: BTreeMap<String, Vec<String>> = BTreeMap::new();
    rows.retain(|row| {
        let keep = visible(row, &live);
        if !keep {
            waiting
                .entry(row.router.clone())
                .or_default()
                .push(row.target.clone());
        }
        keep
    });
    unseen_notes(waiting)
}

/// One note per index whose rows were withheld, naming what each would have routed.
pub(super) fn unseen_notes(waiting: BTreeMap<String, Vec<String>>) -> Vec<String> {
    waiting
        .into_iter()
        .map(|(router, targets)| {
            format!(
                "`{router}` is not reached in full, so {} route{} in it would go unseen: {}; link it first, then run fix again",
                targets.len(),
                if targets.len() == 1 { "" } else { "s" },
                targets.join(", ")
            )
        })
        .collect()
}
