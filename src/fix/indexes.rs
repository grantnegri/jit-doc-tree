//! The `DOC-INDEX.md` folder indexes of the automated batch mode (`FixOptions::folder_indexes`).

use super::target::drafted;
use super::*;

pub(super) fn summarize_index_scope(targets: &[&str], noun: &str) -> (String, String) {
    let mut scopes = BTreeSet::new();
    for path in targets {
        let scope = match path.split_once('/') {
            Some((top, _)) => top.to_string(),
            None => Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| (*path).to_string()),
        };
        if !scope.is_empty() {
            scopes.insert(scope);
        }
    }
    if scopes.is_empty() {
        return (
            format!("Additional guides ({} {noun})", targets.len()),
            "Additional guides index".to_string(),
        );
    }
    let preview: Vec<String> = scopes.iter().take(3).cloned().collect();
    let rest = scopes.len().saturating_sub(3);
    let summary = if rest > 0 {
        format!("{} (+{rest} more)", preview.join(", "))
    } else {
        preview.join(", ")
    };
    (
        format!("Guides under {summary} ({} {noun})", targets.len()),
        format!("Guides index ({summary})"),
    )
}

/// The folder-mirror drafts of the automated batch: orphans that no existing file owns get rows in the startup file,
/// grouped into a `DOC-INDEX.md` per folder where that saves the startup file tokens. Never beside an existing index.
pub(super) fn mirror_rows(
    repo_root: &Path,
    bundle: &AnalysisBundle,
    unowned: &[&str],
    has_index: &impl Fn(&str) -> bool,
    gate: &mut Gate,
) -> Vec<RouteInsertion> {
    let repo = &bundle.repo;
    let subsystem_router_dirs: BTreeSet<&str> = repo
        .config
        .subsystems
        .iter()
        .filter_map(|r| r.router.as_deref())
        .filter_map(|p| p.rsplit_once('/').map(|(dir, _)| dir))
        .collect();
    let may_index =
        |folder: &str| index_allowed(repo_root, &repo.config, folder) && !has_index(folder);
    let root_protected = is_protected(repo_root, &repo.config, &repo.root_doc);
    let recommended: BTreeMap<&str, &String> = bundle
        .reduced
        .orphan_plan
        .iter()
        .map(|o| (o.orphan.as_str(), &o.recommended_router))
        .collect();
    let mut by_router: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for orphan in unowned {
        let router = recommended
            .get(orphan)
            .map(|r| (*r).clone())
            .unwrap_or_else(|| repo.root_doc.clone());
        let router = if is_protected(repo_root, &repo.config, &router) {
            if root_protected {
                continue;
            }
            repo.root_doc.clone()
        } else {
            router
        };
        if router != *orphan {
            by_router.entry(router).or_default().push(orphan);
        }
    }
    let mut plan = Vec::new();
    for (router, mut docs) in by_router {
        docs.sort_unstable();
        docs.dedup();
        let router_dir = folder_of(&router);
        let initial_base = if !router_dir.is_empty()
            && docs
                .iter()
                .all(|doc| doc.starts_with(router_dir) && doc[router_dir.len()..].starts_with('/'))
        {
            router_dir
        } else {
            ""
        };
        let reason_for = |_: &str| "orphan".to_string();
        let mut rows = Vec::new();
        route_folder(
            repo_root,
            initial_base,
            &docs,
            &router,
            router_dir,
            &subsystem_router_dirs,
            &may_index,
            &reason_for,
            &mut rows,
        );
        // Every session loads the startup file, so it gets one row for all of them when that is cheaper.
        if router == repo.root_doc {
            let (question, label) = summarize_index_scope(&docs, "guides");
            let to_index = RouteInsertion {
                router: router.clone(),
                target: INDEX_NAME.to_string(),
                anchor: None,
                question,
                label,
                reason: "root index".to_string(),
                draft: true,
                summary: None,
                about: String::new(),
                placement: Placement::Entry,
                written: None,
            };
            let in_startup: Vec<&RouteInsertion> =
                rows.iter().filter(|row| row.router == router).collect();
            if may_index("")
                && row_tokens(&in_startup)
                    > row_tokens(&[&to_index]) + estimate_tokens(&new_index(INDEX_NAME))
            {
                rows.clear();
                rows.push(to_index);
                route_folder(
                    repo_root,
                    "",
                    &docs,
                    INDEX_NAME,
                    "",
                    &subsystem_router_dirs,
                    &may_index,
                    &reason_for,
                    &mut rows,
                );
            }
        }
        plan.extend(
            rows.into_iter()
                .filter(|row| gate.allows(&row.router, &row.target, &row.placement)),
        );
    }
    plan
}

pub(super) fn compact_startup_sections(
    repo_root: &Path,
    bundle: &AnalysisBundle,
    plan: &mut Vec<RouteInsertion>,
) {
    let root = &bundle.repo.root_doc;
    if root == INDEX_NAME {
        return;
    }
    let points_to_index = |row: &RouteInsertion| {
        row.router == *root && row.target == INDEX_NAME && row.anchor.is_none()
    };
    let index_planned = plan.iter().any(points_to_index);
    let index_visible = bundle.repo.edges.iter().any(|edge| {
        edge.from == *root
            && edge.to == INDEX_NAME
            && edge.read_mode == ReadMode::Full
            && matches!(
                edge.kind,
                EdgeKind::RouteTable | EdgeKind::RouteList | EdgeKind::CrossRef
            )
    });
    if !index_planned && !index_visible && repo_root.join(INDEX_NAME).exists() {
        return;
    }
    if !index_allowed(repo_root, &bundle.repo.config, "") {
        return;
    }
    let section_bypass = |row: &RouteInsertion| {
        row.router == *root && row.target != INDEX_NAME && row.reason.starts_with("fat hub ")
    };
    let startup_sections: Vec<_> = plan.iter().filter(|row| section_bypass(row)).collect();
    if startup_sections.is_empty() {
        return;
    }
    let targets: Vec<&str> = startup_sections
        .iter()
        .map(|row| row.target.as_str())
        .collect();
    let (question, label) = summarize_index_scope(&targets, "routes");
    let to_index = RouteInsertion {
        router: root.clone(),
        target: INDEX_NAME.to_string(),
        anchor: None,
        question,
        label,
        reason: "root index".to_string(),
        draft: true,
        summary: None,
        about: String::new(),
        placement: Placement::Entry,
        written: None,
    };
    if !index_planned
        && !index_visible
        && row_tokens(&startup_sections)
            <= row_tokens(&[&to_index]) + estimate_tokens(&new_index(INDEX_NAME))
    {
        return;
    }
    for row in plan.iter_mut().filter(|row| section_bypass(row)) {
        row.router = INDEX_NAME.to_string();
    }
    if !index_planned && !index_visible {
        plan.push(to_index);
    }
}

pub(super) fn new_index(path: &str) -> String {
    let folder = path.rsplit_once('/').map_or(".", |(folder, _)| folder);
    format!(
        "# Guides in `{folder}`\n\n<!-- jit-role: hub -->\n\nOpen the one guide that matches your task.\n\n| Question | Read first |\n| --- | --- |\n"
    )
}

/// The deepest folder that holds every one of `docs`.
pub(super) fn common_folder(docs: &[&str]) -> String {
    let folder = |doc: &str| -> Vec<String> {
        let mut parts: Vec<String> = doc.split('/').map(str::to_owned).collect();
        parts.pop();
        parts
    };
    let mut shared = folder(docs[0]);
    for doc in &docs[1..] {
        let same = shared
            .iter()
            .zip(folder(doc))
            .take_while(|(a, b)| **a == *b)
            .count();
        shared.truncate(same);
    }
    shared.join("/")
}

/// Route `docs`, all below `base`, from `router`. A folder gets its own index when that index costs the router fewer
/// tokens than the rows it replaces, counting the index's own heading, except for reserved scanned folders or
/// folders that already own `router` / a declared `[[subsystem]]` router / an existing index.
#[allow(clippy::too_many_arguments)]
pub(super) fn route_folder(
    repo_root: &Path,
    base: &str,
    docs: &[&str],
    router: &str,
    router_dir: &str,
    subsystem_router_dirs: &BTreeSet<&str>,
    may_index: &impl Fn(&str) -> bool,
    reason_for: &impl Fn(&str) -> String,
    plan: &mut Vec<RouteInsertion>,
) {
    let direct = |doc: &str| {
        RouteInsertion::entry(router, doc, None, reason_for(doc), drafted(repo_root, doc))
    };
    let mut folders: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for doc in docs {
        let below = if base.is_empty() {
            doc
        } else {
            &doc[base.len() + 1..]
        };
        match below.split_once('/') {
            Some((folder, _)) => folders.entry(folder).or_default().push(doc),
            None => plan.push(direct(doc)),
        }
    }
    for inside in folders.values() {
        let rows: Vec<RouteInsertion> = inside.iter().map(|doc| direct(doc)).collect();
        let folder = common_folder(inside);
        let index = format!("{folder}/{INDEX_NAME}");
        let to_index = RouteInsertion {
            router: router.to_string(),
            target: index.clone(),
            anchor: None,
            question: format!("{folder}: {} guides", inside.len()),
            label: folder.clone(),
            reason: "folder index".to_string(),
            draft: true,
            summary: None,
            about: String::new(),
            placement: Placement::Entry,
            written: None,
        };
        let listed = row_tokens(&rows.iter().collect::<Vec<_>>());
        let allow_index = !folder.is_empty()
            && folder != router_dir
            && index != router
            && !is_reserved_index_folder(&folder)
            && !subsystem_router_dirs.contains(folder.as_str());
        if !allow_index
            || listed <= row_tokens(&[&to_index]) + estimate_tokens(&new_index(&index))
            || !may_index(&folder)
        {
            plan.extend(rows);
        } else {
            plan.push(to_index);
            route_folder(
                repo_root,
                &folder,
                inside,
                &index,
                &folder,
                subsystem_router_dirs,
                may_index,
                reason_for,
                plan,
            );
        }
    }
}

/// Tokens of one drafted row per path, labelled by file name as a title-less document would be.
pub(super) fn rows_cost(paths: &[&str]) -> usize {
    paths
        .iter()
        .map(|path| {
            let label = Path::new(path).file_stem().map_or_else(String::new, |s| {
                s.to_string_lossy().replace(['-', '_'], " ")
            });
            estimate_tokens(&format!("| {DRAFT_MARKER}{label} | [{label}]({path}) |"))
        })
        .sum()
}

/// Tokens that a `DOC-INDEX.md` for `n` documents in `folder` costs the router above it: its own row and its heading.
pub(super) fn folder_index_cost(folder: &str, n: usize) -> usize {
    let index = if folder.is_empty() {
        INDEX_NAME.to_string()
    } else {
        format!("{folder}/{INDEX_NAME}")
    };
    let row = format!("| {DRAFT_MARKER}{folder}: {n} guides | [{folder}]({index}) |");
    estimate_tokens(&row) + estimate_tokens(&new_index(&index))
}

pub(super) fn row_tokens(rows: &[&RouteInsertion]) -> usize {
    rows.iter()
        .map(|row| {
            estimate_tokens(&format!(
                "| {DRAFT_MARKER}{} | [{}]({}) |",
                escape_cell(&row.question),
                escape_cell(&row.label),
                row.link_target()
            ))
        })
        .sum()
}
