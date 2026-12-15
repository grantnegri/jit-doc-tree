//! Automatic repair: wire orphans and bypass fat hubs by adding rows to route tables.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::graph::AGENTS_MD_MAX_BYTES;
use crate::guard::ReadMode;
use crate::parser::{EdgeKind, is_table_separator, route_task_column, table_cells};
use crate::tokens::strip_md_links_and_code;
use crate::{AnalysisBundle, analyze_repo_with_options};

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
        let rel = relative_path(&self.router, &self.target);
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

    for orphan in &bundle.reduced.orphan_plan {
        let key = (
            orphan.recommended_router.clone(),
            orphan.orphan.clone(),
            None::<String>,
        );
        if orphan.recommended_router == orphan.orphan
            || has_edge(&orphan.recommended_router, &orphan.orphan)
            || !seen.insert(key)
        {
            continue;
        }
        let title = title_of(repo_root, &orphan.orphan);
        plan.push(RouteInsertion {
            router: orphan.recommended_router.clone(),
            target: orphan.orphan.clone(),
            anchor: None,
            question: title.clone(),
            label: title,
            reason: "orphan".to_string(),
        });
    }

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

    plan.sort_by(|a, b| (&a.router, &a.target, &a.anchor).cmp(&(&b.router, &b.target, &b.anchor)));
    plan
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
) -> Result<Vec<(PathBuf, String)>, String> {
    let routers: BTreeSet<&str> = plan.iter().map(|p| p.router.as_str()).collect();
    let mut originals = Vec::new();
    for router in routers {
        let path = repo_root.join(router);
        let original = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read router `{}`: {e}", path.display()))?;
        let rows: Vec<&RouteInsertion> = plan.iter().filter(|p| p.router == router).collect();
        let updated = insert_rows(&original, &rows);
        if let Err(e) = fs::write(&path, &updated) {
            restore(&originals);
            return Err(format!("failed to write `{}`: {e}", path.display()));
        }
        originals.push((path, original));
    }
    Ok(originals)
}

pub fn restore(originals: &[(PathBuf, String)]) {
    for (path, text) in originals {
        let _ = fs::write(path, text);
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
        restore(&originals);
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
