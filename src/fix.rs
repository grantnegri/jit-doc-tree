//! Automatic repair: wire orphans and bypass fat hubs by adding rows to route tables. Orphans that share a folder get
//! an index page there, so the router gains one row for the folder instead of one for every document.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::graph::AGENTS_MD_MAX_BYTES;
use crate::guard::ReadMode;
use crate::parser::{EdgeKind, is_table_separator, route_task_column, table_cells};
use crate::tokens::{estimate_tokens, strip_md_links_and_code};
use crate::{AnalysisBundle, analyze_repo_with_options};

/// Not `index.md` or `README.md`: documentation sites and package registries publish those names.
const INDEX_NAME: &str = "DOC-INDEX.md";

const DESTINATION_HEADERS: [&str; 6] = [
    "read",
    "read first",
    "guide",
    "documentation",
    "destination",
    "staff entry",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInsertion {
    pub router: String,
    pub target: String,
    pub anchor: Option<String>,
    pub question: String,
    pub label: String,
    pub reason: String,
}

impl RouteInsertion {
    fn link_target(&self) -> String {
        let rel = encode_path(&relative_path(&self.router, &self.target));
        match &self.anchor {
            Some(anchor) => format!("{rel}#{anchor}"),
            None => rel,
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "{}: | {} | [{}]({}) |  ({})",
            self.router,
            self.question,
            self.label,
            self.link_target(),
            self.reason
        )
    }
}

#[derive(Debug, Clone)]
pub struct FixOutcome {
    pub plan: Vec<RouteInsertion>,
    pub applied: bool,
    pub files_changed: usize,
    pub rollback_reason: Option<String>,
}

fn title_of(repo_root: &Path, rel: &str) -> String {
    let fallback = || {
        Path::new(rel)
            .file_stem()
            .map(|s| s.to_string_lossy().replace(['-', '_'], " "))
            .unwrap_or_else(|| rel.to_string())
    };
    let Ok(text) = fs::read_to_string(repo_root.join(rel)) else {
        return fallback();
    };
    let mut fenced = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if !fenced && let Some(title) = line.strip_prefix("# ") {
            let clean = strip_md_links_and_code(title);
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    fallback()
}

pub fn plan_fixes(repo_root: &Path, bundle: &AnalysisBundle) -> Vec<RouteInsertion> {
    let repo = &bundle.repo;
    let mut plan = Vec::new();
    let mut seen = BTreeSet::new();
    let has_edge = |router: &str, target: &str| {
        repo.edges
            .iter()
            .any(|e| e.from == router && e.to == target)
    };

    let mut orphans: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for orphan in &bundle.reduced.orphan_plan {
        if orphan.recommended_router != orphan.orphan {
            orphans
                .entry(&orphan.recommended_router)
                .or_default()
                .push(&orphan.orphan);
        }
    }
    // A document behind an oversized file is routed like an orphan when the startup file would carry its row.
    for bypass in &bundle.reduced.fat_hub_bypasses {
        if bypass.recommended_router != repo.root_doc {
            continue;
        }
        for child in &bypass.sample_children {
            let whole = bundle
                .compiled
                .paths
                .get(child)
                .and_then(|path| path.hops.last())
                .is_some_and(|hop| !matches!(hop.read_mode, ReadMode::Section(_)));
            if whole && *child != repo.root_doc {
                orphans.entry(&repo.root_doc).or_default().push(child);
            }
        }
    }
    for (router, mut docs) in orphans {
        docs.sort_unstable();
        docs.dedup();
        docs.retain(|doc| !has_edge(router, doc));
        let mut rows = Vec::new();
        route_folder(repo_root, "", &docs, router, &mut rows);
        // Every session loads the startup file, so it gets one row for all of them when that is cheaper.
        if router == repo.root_doc {
            let to_index = RouteInsertion {
                router: router.to_string(),
                target: INDEX_NAME.to_string(),
                anchor: None,
                question: "Anything not listed here".to_string(),
                label: "All other guides".to_string(),
                reason: "root index".to_string(),
            };
            let in_startup: Vec<&RouteInsertion> =
                rows.iter().filter(|row| row.router == router).collect();
            if row_tokens(&in_startup)
                > row_tokens(&[&to_index]) + estimate_tokens(&new_index(INDEX_NAME))
            {
                rows.clear();
                rows.push(to_index);
                route_folder(repo_root, "", &docs, INDEX_NAME, &mut rows);
            }
        }
        plan.append(&mut rows);
    }
    plan.retain(|row| {
        !has_edge(&row.router, &row.target)
            && seen.insert((row.router.clone(), row.target.clone(), None::<String>))
    });

    for bypass in &bundle.reduced.fat_hub_bypasses {
        for child in &bypass.sample_children {
            let Some(path) = bundle.compiled.paths.get(child) else {
                continue;
            };
            let Some(hop) = path.hops.last() else {
                continue;
            };
            let anchor = match &hop.read_mode {
                ReadMode::Section(a) => Some(a.clone()),
                _ => None,
            };
            // Already routed above, through the index or directly.
            if plan.iter().any(|row| row.target == *child) {
                continue;
            }
            let key = (
                bypass.recommended_router.clone(),
                child.clone(),
                anchor.clone(),
            );
            if bypass.recommended_router == *child
                || has_edge(&bypass.recommended_router, child)
                || !seen.insert(key)
            {
                continue;
            }
            let title = title_of(repo_root, child);
            let question = repo
                .edges
                .iter()
                .find(|e| e.id == hop.edge_id && e.kind == EdgeKind::RouteTable)
                .map(|e| e.context.trim().to_string())
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| title.clone());
            plan.push(RouteInsertion {
                router: bypass.recommended_router.clone(),
                target: child.clone(),
                anchor,
                question,
                label: title,
                reason: format!("fat hub {}", bypass.hub),
            });
        }
    }

    compact_startup_sections(repo_root, bundle, &mut plan);
    plan.sort_by(|a, b| (&a.router, &a.target, &a.anchor).cmp(&(&b.router, &b.target, &b.anchor)));
    plan
}

fn compact_startup_sections(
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
    let section_bypass = |row: &RouteInsertion| {
        row.router == *root && row.target != INDEX_NAME && row.anchor.is_some()
    };
    let startup_sections: Vec<_> = plan.iter().filter(|row| section_bypass(row)).collect();
    let to_index = RouteInsertion {
        router: root.clone(),
        target: INDEX_NAME.to_string(),
        anchor: None,
        question: "Anything not listed here".to_string(),
        label: "All other guides".to_string(),
        reason: "root index".to_string(),
    };
    if startup_sections.is_empty()
        || (!index_planned
            && !index_visible
            && row_tokens(&startup_sections)
                <= row_tokens(&[&to_index]) + estimate_tokens(&new_index(INDEX_NAME)))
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

fn relative_path(from_file: &str, to_file: &str) -> String {
    let from_dir: Vec<&str> = Path::new(from_file)
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let to: Vec<&str> = to_file.split('/').collect();
    let common = from_dir
        .iter()
        .zip(to.iter().take(to.len().saturating_sub(1)))
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_dir.len() {
        parts.push("..".to_string());
    }
    parts.extend(to[common..].iter().map(|s| s.to_string()));
    parts.join("/")
}

/// Characters that would end or split a Markdown link target.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if matches!(
            c,
            ' ' | '(' | ')' | '<' | '>' | '#' | '?' | '%' | '|' | '"' | '\\'
        ) {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

fn new_index(path: &str) -> String {
    let folder = path.rsplit_once('/').map_or(".", |(folder, _)| folder);
    format!(
        "# Guides in `{folder}`\n\n<!-- jit-role: hub -->\n\nOpen the one guide that matches your task.\n\n| Question | Read first |\n| --- | --- |\n"
    )
}

/// The deepest folder that holds every one of `docs`.
fn common_folder(docs: &[&str]) -> String {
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
/// tokens than the rows it replaces, counting the index's own heading.
fn route_folder(
    repo_root: &Path,
    base: &str,
    docs: &[&str],
    router: &str,
    plan: &mut Vec<RouteInsertion>,
) {
    let direct = |doc: &str| {
        let title = title_of(repo_root, doc);
        RouteInsertion {
            router: router.to_string(),
            target: doc.to_string(),
            anchor: None,
            question: title.clone(),
            label: title,
            reason: "orphan".to_string(),
        }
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
        };
        let listed = row_tokens(&rows.iter().collect::<Vec<_>>());
        if index == router
            || listed <= row_tokens(&[&to_index]) + estimate_tokens(&new_index(&index))
        {
            plan.extend(rows);
        } else {
            plan.push(to_index);
            route_folder(repo_root, &folder, inside, &index, plan);
        }
    }
}

fn row_tokens(rows: &[&RouteInsertion]) -> usize {
    rows.iter()
        .map(|row| estimate_tokens(&build_row("| Question | Read first |", row)))
        .sum()
}

fn escape_cell(text: &str) -> String {
    text.replace('|', "\\|")
}

fn build_row(header: &str, insertion: &RouteInsertion) -> String {
    let cells: Vec<String> = table_cells(header)
        .map(|c| strip_md_links_and_code(c).to_ascii_lowercase())
        .collect();
    let task_col = route_task_column(header).unwrap_or(0);
    let dest_col = cells
        .iter()
        .position(|c| DESTINATION_HEADERS.contains(&c.as_str()))
        .unwrap_or(cells.len().saturating_sub(1));
    let link = format!(
        "[{}]({})",
        escape_cell(&insertion.label),
        insertion.link_target()
    );
    let mut row = String::from("|");
    for index in 0..cells.len() {
        row.push(' ');
        if index == task_col {
            row.push_str(&escape_cell(&insertion.question));
        } else if index == dest_col {
            row.push_str(&link);
        }
        row.push_str(" |");
    }
    row
}

fn insert_rows(original: &str, rows_for: &[&RouteInsertion]) -> String {
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let lines: Vec<&str> = original.lines().collect();
    let mut table: Option<(usize, usize)> = None;
    let mut fenced = false;
    for index in 0..lines.len().saturating_sub(1) {
        let trimmed = lines[index].trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        if route_task_column(lines[index]).is_some()
            && is_table_separator(lines[index + 1].trim_start())
        {
            let mut end = index + 1;
            while end + 1 < lines.len() && lines[end + 1].contains('|') {
                end += 1;
            }
            table = Some((index, end));
            break;
        }
    }

    let mut out: Vec<String> = Vec::new();
    match table {
        Some((header, end)) => {
            for (index, line) in lines.iter().enumerate() {
                out.push((*line).to_string());
                if index == end {
                    for insertion in rows_for {
                        out.push(build_row(lines[header], insertion));
                    }
                }
            }
        }
        None => {
            out.extend(lines.iter().map(|l| (*l).to_string()));
            out.push(String::new());
            out.push("## More routes".to_string());
            out.push(String::new());
            out.push("| Question | Read first |".to_string());
            out.push("| --- | --- |".to_string());
            for insertion in rows_for {
                out.push(build_row("| Question | Read first |", insertion));
            }
        }
    }
    let mut text = out.join(newline);
    text.push_str(newline);
    text
}

pub fn apply_fixes(
    repo_root: &Path,
    plan: &[RouteInsertion],
) -> Result<Vec<(PathBuf, Option<String>)>, String> {
    let routers: BTreeSet<&str> = plan.iter().map(|p| p.router.as_str()).collect();
    let mut originals: Vec<(PathBuf, Option<String>)> = Vec::new();
    for router in routers {
        let path = repo_root.join(router);
        let original = match fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(_) if !path.exists() && router.ends_with(INDEX_NAME) => None,
            Err(e) => {
                restore(repo_root, &originals);
                return Err(format!("failed to read router `{}`: {e}", path.display()));
            }
        };
        let rows: Vec<&RouteInsertion> = plan.iter().filter(|p| p.router == router).collect();
        let updated = insert_rows(
            &original.clone().unwrap_or_else(|| new_index(router)),
            &rows,
        );
        let created = original.is_none();
        originals.push((path.clone(), original));
        if let Err(e) = fs::write(&path, &updated) {
            restore(repo_root, &originals);
            return Err(format!("failed to write `{}`: {e}", path.display()));
        }
        // The inventory lists tracked files. --force: a repository may ignore new files in its documentation folder.
        if created
            && !git(
                repo_root,
                &["add", "--intent-to-add", "--force", "--", router],
            )
            && repo_root.join(".git").exists()
        {
            restore(repo_root, &originals);
            return Err(format!("git could not add `{router}`"));
        }
    }
    Ok(originals)
}

fn git(repo_root: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Put edited files back, and remove the index pages this run created.
pub fn restore(repo_root: &Path, originals: &[(PathBuf, Option<String>)]) {
    for (path, text) in originals {
        match text {
            Some(text) => {
                let _ = fs::write(path, text);
            }
            None => {
                if let Some(path) = path.to_str() {
                    git(
                        repo_root,
                        &["rm", "--cached", "--quiet", "--force", "--", path],
                    );
                }
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn weight(bundle: &AnalysisBundle) -> usize {
    bundle
        .reduced
        .fat_hub_bypasses
        .iter()
        .map(|f| f.total_tokens_saved)
        .sum()
}

fn regression(before: &AnalysisBundle, after: &AnalysisBundle) -> Option<String> {
    let b = &before.reduced.metrics;
    let a = &after.reduced.metrics;
    let checks = [
        ("orphans", b.orphan_docs, a.orphan_docs),
        (
            "active dead links",
            b.active_dead_links,
            a.active_dead_links,
        ),
        (
            "active dead anchors",
            b.active_dead_anchors,
            a.active_dead_anchors,
        ),
        (
            "strict routing cycles",
            b.strict_jit_sccs,
            a.strict_jit_sccs,
        ),
        (
            "unsatisfiable paths",
            b.unsatisfiable_paths,
            a.unsatisfiable_paths,
        ),
        (
            "directive errors",
            before.repo.directive_errors.len(),
            after.repo.directive_errors.len(),
        ),
    ];
    for (name, was, now) in checks {
        if now > was {
            return Some(format!("{name} rose from {was} to {now}"));
        }
    }
    if b.startup_bytes <= AGENTS_MD_MAX_BYTES && a.startup_bytes > AGENTS_MD_MAX_BYTES {
        return Some("the startup file now exceeds its byte cap".to_string());
    }
    if a.orphan_docs >= b.orphan_docs && weight(after) >= weight(before) {
        return Some("neither orphans nor fat-hub savings improved".to_string());
    }
    None
}

pub fn run_fix(
    repo_root: &Path,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
    apply: bool,
) -> Result<FixOutcome, String> {
    let before = analyze_repo_with_options(
        repo_root,
        root_doc,
        fat_hub_override,
        skill_dirs,
        config_path,
    )?;
    let plan = plan_fixes(repo_root, &before);
    if !apply || plan.is_empty() {
        return Ok(FixOutcome {
            plan,
            applied: false,
            files_changed: 0,
            rollback_reason: None,
        });
    }
    let originals = apply_fixes(repo_root, &plan)?;
    let after = analyze_repo_with_options(
        repo_root,
        root_doc,
        fat_hub_override,
        skill_dirs,
        config_path,
    );
    let verdict = match &after {
        Ok(after) => regression(&before, after),
        Err(e) => Some(format!("re-analysis failed: {e}")),
    };
    if let Some(reason) = verdict {
        restore(repo_root, &originals);
        return Ok(FixOutcome {
            plan,
            applied: false,
            files_changed: 0,
            rollback_reason: Some(reason),
        });
    }
    Ok(FixOutcome {
        files_changed: originals.len(),
        plan,
        applied: true,
        rollback_reason: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture(files: &[(&str, &str)]) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-fix-{nanos}-{}", files.len()));
        fs::create_dir_all(&dir).unwrap();
        for (path, content) in files {
            let full = dir.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, content).unwrap();
        }
        for args in [
            &["init", "--quiet"][..],
            &["add", "--intent-to-add", "."][..],
        ] {
            let out = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        dir
    }

    const ROOT: &str = "# Root\n\n| Task | Read |\n|---|---|\n| Docs | [Index](docs/index.md) |\n";

    #[test]
    fn many_orphans_become_a_tree_and_not_a_list_in_the_startup_file() {
        let mut files = vec![("AGENTS.md".to_string(), "# Root\n".to_string())];
        for folder in ["packages/alpha one", "packages/beta", "tools"] {
            for n in 0..12 {
                files.push((
                    format!("{folder}/guide ({n}).md"),
                    format!("# How does part {n} of {folder} work?\n"),
                ));
            }
        }
        for n in 0..9 {
            files.push((
                format!("notes{n}/single.md"),
                format!("# Note number {n}\n"),
            ));
        }
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let dir = fixture(&borrowed);
        let outcome = run_fix(&dir, "AGENTS.md", None, &[], None, true).unwrap();
        assert!(outcome.applied, "{:?}", outcome.rollback_reason);
        let read = |path: &str| fs::read_to_string(dir.join(path)).unwrap();
        assert_eq!(
            read("AGENTS.md").matches("](").count(),
            1,
            "{}",
            read("AGENTS.md")
        );
        let root = read(INDEX_NAME);
        assert!(
            root.contains("](packages/DOC-INDEX.md)") && root.contains("](notes3/single.md)"),
            "{root}"
        );
        let index = read("packages/alpha one/DOC-INDEX.md");
        assert!(index.contains("](guide%20%283%29.md)"), "{index}");
        let after = analyze_repo_with_options(&dir, "AGENTS.md", None, &[], None).unwrap();
        let metrics = &after.reduced.metrics;
        assert_eq!((metrics.orphan_docs, metrics.active_dead_links), (0, 0));
        let again = run_fix(&dir, "AGENTS.md", None, &[], None, true).unwrap();
        assert!(again.plan.is_empty(), "{:?}", again.plan);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bypasses_a_fat_hub_idempotently() {
        let filler = "Long explanation of the deployment process.\n".repeat(40);
        let dir = fixture(&[
            ("AGENTS.md", ROOT),
            (
                "docs/index.md",
                "# Index\n\n| Question | Read first |\n| --- | --- |\n| How do I ship? | [Big](big.md) |\n",
            ),
            (
                "docs/big.md",
                &format!("# Big Guide\n\n{filler}\nSee [Child](child.md).\n"),
            ),
            ("docs/child.md", "# Child Guide\n\nDetails.\n"),
        ]);
        let before = analyze_repo_with_options(&dir, "AGENTS.md", Some(50), &[], None).unwrap();
        assert_eq!(before.reduced.fat_hub_bypasses.len(), 1);
        let outcome = run_fix(&dir, "AGENTS.md", Some(50), &[], None, true).unwrap();
        assert!(outcome.applied, "{:?}", outcome.rollback_reason);
        assert_eq!(outcome.plan.len(), 1);
        let index = fs::read_to_string(dir.join("docs/index.md")).unwrap();
        assert!(index.contains("[Child Guide](child.md)"), "{index}");
        let after = analyze_repo_with_options(&dir, "AGENTS.md", Some(50), &[], None).unwrap();
        assert!(after.reduced.fat_hub_bypasses.is_empty());
        assert!(plan_fixes(&dir, &after).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn moves_many_startup_section_bypasses_into_a_visible_index() {
        let mut guide = "# Large guide\n\n".to_string();
        guide.push_str(&"Long background before the numbered repair procedures.\n".repeat(40));
        let mut files = vec![(
            "AGENTS.md".to_string(),
            "# Start\n\n[Guide](large.md)\n".to_string(),
        )];
        for part in 0..12 {
            guide.push_str(&format!("\n[Procedure {part}](task-{part}.md#restore)\n"));
            files.push((
                format!("task-{part}.md"),
                "# Task\n\n## Restore\n\nRun the repair.\n".to_string(),
            ));
        }
        files.push(("large.md".to_string(), guide));
        let borrowed: Vec<_> = files
            .iter()
            .map(|(name, body)| (name.as_str(), body.as_str()))
            .collect();
        let dir = fixture(&borrowed);
        let outcome = run_fix(&dir, "AGENTS.md", Some(50), &[], None, true).unwrap();
        assert!(outcome.applied, "{:?}", outcome.rollback_reason);
        let startup = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
        assert!(
            startup.contains("](DOC-INDEX.md)") && !startup.contains("#restore"),
            "{startup}"
        );
        let index = fs::read_to_string(dir.join(INDEX_NAME)).unwrap();
        assert_eq!(index.matches("#restore)").count(), 12, "{index}");
        let again = run_fix(&dir, "AGENTS.md", Some(50), &[], None, true).unwrap();
        assert!(!again.applied, "{:?}", again.plan);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wires_an_orphan_into_its_router() {
        let dir = fixture(&[
            ("AGENTS.md", ROOT),
            (
                "docs/index.md",
                "# Index\n\n| Question | Read first |\n| --- | --- |\n| Start | [Start](start.md) |\n",
            ),
            ("docs/start.md", "# Start\n"),
            ("docs/lost.md", "# Lost Guide\n"),
        ]);
        let outcome = run_fix(&dir, "AGENTS.md", None, &[], None, true).unwrap();
        assert!(outcome.applied, "{:?}", outcome.rollback_reason);
        let index = fs::read_to_string(dir.join("docs/index.md")).unwrap();
        assert!(
            index.contains("| Lost Guide | [Lost Guide](lost.md) |"),
            "{index}"
        );
        let after = analyze_repo_with_options(&dir, "AGENTS.md", None, &[], None).unwrap();
        assert_eq!(after.reduced.metrics.orphan_docs, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn appends_a_table_when_the_router_has_none() {
        let text = insert_rows(
            "# Router\n\nProse only.\n",
            &[&RouteInsertion {
                router: "docs/index.md".into(),
                target: "docs/sub/a.md".into(),
                anchor: Some("part".into()),
                question: "What is A?".into(),
                label: "A".into(),
                reason: "orphan".into(),
            }],
        );
        assert!(text.contains("## More routes"));
        assert!(
            text.contains("| What is A? | [A](sub/a.md#part) |"),
            "{text}"
        );
    }

    #[test]
    fn relative_paths_climb_out_of_nested_routers() {
        assert_eq!(relative_path("docs/index.md", "docs/a.md"), "a.md");
        assert_eq!(relative_path("docs/index.md", "src/b.md"), "../src/b.md");
        assert_eq!(relative_path("AGENTS.md", "docs/c.md"), "docs/c.md");
        assert_eq!(relative_path("a/b/index.md", "a/c/d.md"), "../c/d.md");
    }
}
