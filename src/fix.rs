//! Automatic repair: wire orphans and bypass fat hubs from the file that owns them.
//!
//! The owner is chosen by [`owner`]: a document that already names the orphan in a code span (the span becomes a link),
//! the declared `[[subsystem]]` router, or the nearest existing index. When no existing file owns an orphan, `fix`
//! writes nothing and lists the group as needing a domain route; `FixOptions::folder_indexes` restores the folder-mirror
//! `DOC-INDEX.md` tree for batch use. Every question `fix` writes itself carries [`DRAFT_MARKER`], and `validate` fails
//! while one remains.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::config::{CoveragePolicy, RepoConfig};
use crate::entries::lists_folder;
use crate::graph::{AGENTS_MD_MAX_BYTES, CompiledGraph, RouteIndex, compile_paths};
use crate::guard::{DocRole, GuardExpr, ReadMode};
use crate::parser::{
    DocEdge, EdgeKind, ParsedRepo, already_linked_span, code_span_targets, frontmatter_description,
    implicit_client_load, is_client_instruction_file, read_documents,
};
use crate::tokens::{
    estimate_tokens, inline_code_spans, markdown_lines, parse_atx_heading, strip_md_links_and_code,
};
use crate::{AnalysisBundle, analyze_repo_with_options};

mod format;
mod gate;
mod indexes;
mod needs;
mod owner;
mod publish;
mod reach;
mod readers;
mod report;
mod routeless;
mod target;

use format::{escape_cell, insert_rows, link_in_place, realign_tables};
use gate::Gate;
use indexes::{compact_startup_sections, mirror_rows, new_index};
use needs::needs_routes;
use owner::folder_of;
pub use owner::{Owner, OwnerSearch, bypass_router, owners_for};
use reach::{coverage_paths, drop_unseen, prioritize_branches, usable};
pub use report::{Rendered, drafted_lines, drafted_rows, render_outcome};
use routeless::routeless;
use target::{Drafted, drafted, frontmatter_lines};

/// Not `index.md` or `README.md`: documentation sites and package registries publish those names.
const INDEX_NAME: &str = "DOC-INDEX.md";

/// The reason of a row that gives an index a whole-file route: readers reach it only through one section of it.
const PARTIAL_READ: &str = "reached only in part";

/// The reason of a startup row for a hub that only sentences in other documents lead to.
const PROSE_ONLY: &str = "reached only through prose";

/// Starts every question (and every unknown column) that `fix` wrote from a title or a guess. `validate` fails while a
/// table cell or list entry carries it, so a drafted row is rewritten before it ships.
pub const DRAFT_MARKER: &str = "DRAFT(jit): ";
/// Inline review marker that keeps an existing sentence or a link-only list readable.
pub const DRAFT_LINK_COMMENT: &str = "<!-- DRAFT(jit): verify link -->";

#[derive(Debug, Clone)]
pub struct FixOptions {
    /// Build `DOC-INDEX.md` folder indexes for orphans that no existing file owns (the automated batch mode).
    pub folder_indexes: bool,
    /// Draft a row that bypasses each fat hub. Off by default: a bypass adds a second route to documents a reader can
    /// already reach, and the run reports each hub, its cost and its children instead.
    pub fat_hub_bypasses: bool,
    /// Per-file byte limit of instruction files; `fix` adds nothing to a file over it.
    pub max_startup_bytes: usize,
}

impl Default for FixOptions {
    fn default() -> Self {
        Self {
            folder_indexes: false,
            fat_hub_bypasses: false,
            max_startup_bytes: AGENTS_MD_MAX_BYTES,
        }
    }
}

/// True for a file whose opening comment says a program writes it.
fn is_generated(text: &str) -> bool {
    let body = match frontmatter_lines(text) {
        Some(front) => text[text.find(front).map_or(0, |at| at + front.len())..]
            .trim_start_matches(['-', '\r', '\n']),
        None => text,
    };
    let opening = body.lines().find(|line| !line.trim().is_empty());
    opening.is_some_and(|line| {
        let line = line.trim().to_ascii_lowercase();
        line.starts_with("<!--")
            && (line.contains("@generated")
                || (line.contains("generated") && line.contains("do not edit")))
    })
}

fn is_protected(repo_root: &Path, config: &RepoConfig, path: &str) -> bool {
    config.is_read_only(path)
        || fs::read_to_string(repo_root.join(path)).is_ok_and(|text| is_generated(&text))
}

/// Whether `fix` may create an index page in `folder`.
fn index_allowed(repo_root: &Path, config: &RepoConfig, folder: &str) -> bool {
    let index = if folder.is_empty() {
        INDEX_NAME.to_string()
    } else {
        format!("{folder}/{INDEX_NAME}")
    };
    !config.is_read_only(&index)
        && !publish::is_published_folder(repo_root, folder)
        && !git(
            repo_root,
            &["check-ignore", "--quiet", "--no-index", "--", &index],
        )
}

fn is_reserved_index_folder(folder: &str) -> bool {
    folder.split('/').any(|seg| {
        let lower = seg.to_ascii_lowercase();
        matches!(
            lower.as_str(),
            "agents"
                | ".agents"
                | ".claude"
                | ".codex"
                | ".gemini"
                | ".github"
                | ".cursor"
                | ".changeset"
                | ".changesets"
                | "skills"
                | "commands"
                | "prompts"
                | "rules"
                | "workflows"
                | "hooks"
                | "templates"
        )
    })
}

fn is_vitepress_home(text: &str) -> bool {
    let Some(fm) = frontmatter_lines(text) else {
        return false;
    };
    fm.lines().any(|line| {
        line.trim().strip_prefix("layout:").is_some_and(|val| {
            val.split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .eq_ignore_ascii_case("home")
        })
    })
}

/// Where an insertion goes within the file it edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// A new row or entry in a route table or list.
    Entry,
    /// The code span `named` on `line` becomes a link.
    InPlace { line: usize, named: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInsertion {
    /// The file edited: the router, index or document that names the target.
    pub router: String,
    pub target: String,
    pub anchor: Option<String>,
    pub question: String,
    pub label: String,
    pub reason: String,
    /// The question was written from a title or a guess and carries [`DRAFT_MARKER`] in the file.
    pub draft: bool,
    /// The target's first sentence, for a description column.
    pub summary: Option<String>,
    /// The target's opening and sections, shown with a row that has no question so the author can write it.
    pub about: String,
    pub placement: Placement,
    /// The row or list entry as `--apply` writes it.
    pub written: Option<String>,
}

impl RouteInsertion {
    fn entry(
        router: &str,
        target: &str,
        anchor: Option<String>,
        reason: String,
        d: Drafted,
    ) -> Self {
        Self {
            router: router.to_string(),
            target: target.to_string(),
            anchor,
            question: d.question,
            label: d.label,
            reason,
            draft: true,
            summary: d.summary,
            about: d.about,
            placement: Placement::Entry,
            written: None,
        }
    }

    fn in_place(router: &str, target: &str, line: usize, named: String, reason: String) -> Self {
        Self {
            router: router.to_string(),
            target: target.to_string(),
            anchor: None,
            question: String::new(),
            label: named.clone(),
            reason,
            draft: true,
            summary: None,
            about: String::new(),
            placement: Placement::InPlace { line, named },
            written: None,
        }
    }

    fn link_target(&self) -> String {
        let rel = encode_path(&relative_path(&self.router, &self.target));
        match &self.anchor {
            Some(anchor) => format!("{rel}#{anchor}"),
            None => rel,
        }
    }

    pub fn describe(&self) -> String {
        match &self.placement {
            Placement::Entry => {
                let row = self.written.clone().unwrap_or_else(|| {
                    format!(
                        "| {} | [{}]({}) |",
                        format::question_text(self),
                        self.label,
                        self.link_target()
                    )
                });
                let mut out = format!("{}: {row}  ({})", self.router, self.reason);
                if self.question.is_empty() {
                    for line in self.about.lines() {
                        out.push_str("\n    ");
                        out.push_str(line);
                    }
                }
                out
            }
            Placement::InPlace { line, named } => format!(
                "{}:{line}: {DRAFT_MARKER}link `{named}` to {} in place  ({})",
                self.router,
                self.link_target(),
                self.reason
            ),
        }
    }
}

/// Orphans in one folder that no existing file owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsRoute {
    pub folder: String,
    pub documents: Vec<String>,
    pub existing_indexes: Vec<String>,
    /// The folder's own README or `index.md`, among `documents`: one route to it opens the way to the rest.
    pub index: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FixPlan {
    pub rows: Vec<RouteInsertion>,
    /// Rows whose file has no table or list they fit, which the author places.
    pub unplaced: Vec<RouteInsertion>,
    pub needs_route: Vec<NeedsRoute>,
    /// What `fix` declined to write and why: oversized files, stubs, public READMEs, bypasses with no owner.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FixOutcome {
    /// The startup file of the run.
    pub root_doc: String,
    pub plan: Vec<RouteInsertion>,
    pub unplaced: Vec<RouteInsertion>,
    pub needs_route: Vec<NeedsRoute>,
    pub notes: Vec<String>,
    pub applied: bool,
    pub files_changed: usize,
    pub rollback_reason: Option<String>,
}

/// The text of the code span on `line` of `doc` that names `target`.
fn mention_on_line(
    repo_root: &Path,
    repo: &ParsedRepo,
    doc: &str,
    line: usize,
    target: &str,
) -> Option<String> {
    let text = fs::read_to_string(repo_root.join(doc)).ok()?;
    let raw = text.lines().nth(line.checked_sub(1)?)?;
    let visible = markdown_lines(&text).into_iter().nth(line - 1)?;
    if visible.text != raw || !format::editable_line(&text, line) {
        return None;
    }
    // A line can name the target twice, by its folder and by its path: the path says where to read, except a bare
    // file name in a row headed by its folder, where the row's own name is the folder.
    let row_named_by_folder = raw
        .trim_start()
        .strip_prefix('|')
        .and_then(|row| row.split('|').next())
        .is_some_and(|cell| cell.trim().ends_with("/`"));
    inline_code_spans(raw)
        .into_iter()
        .filter_map(|(start, end)| {
            let named = raw[start..end].trim_matches(['`', ' ']);
            (!already_linked_span(raw, start, end)
                && code_span_targets(repo_root, &repo.docs, doc, raw, start, named) == [target])
            .then(|| named.to_string())
        })
        .min_by_key(|named| {
            if !named.to_ascii_lowercase().ends_with(".md") {
                1
            } else if row_named_by_folder && !named.contains('/') {
                2
            } else {
                0
            }
        })
}

/// Whether `file` has a link to `target` of its own, not only a client that loads the target by itself.
fn links_to(repo: &ParsedRepo, file: &str, target: &str) -> bool {
    repo.edges
        .iter()
        .any(|e| e.from == file && e.to == target && !implicit_client_load(e))
}

fn has_edge(repo: &ParsedRepo, router: &str, target: &str) -> bool {
    repo.edges
        .iter()
        .any(|e| e.from == router && e.to == target)
}

/// A row that routes past each fat hub to what only it reaches, or, unless asked for, a note on what the hub costs.
fn bypass_rows(
    repo_root: &Path,
    bundle: &AnalysisBundle,
    opts: &FixOptions,
    writable: &dyn Fn(&str) -> bool,
    gate: &mut Gate,
    rows: &mut Vec<RouteInsertion>,
    notes: &mut Vec<String>,
) {
    let repo = &bundle.repo;
    let mut seen: BTreeSet<(String, String)> = rows
        .iter()
        .map(|row| (row.router.clone(), row.target.clone()))
        .collect();
    let mut ownerless_bypasses = 0usize;
    let startup_search = OwnerSearch::new(repo, &bundle.compiled, &writable);
    for bypass in &bundle.reduced.fat_hub_bypasses {
        if !opts.fat_hub_bypasses {
            notes.push(format!(
                "`{}` costs {} tokens to read and is the only way to reach {} document{} ({} tokens saved by routing them directly): {}; rerun with --fat-hub-bypasses to draft a row for each",
                bypass.hub,
                bypass.hub_full_tokens,
                bypass.sample_children.len(),
                if bypass.sample_children.len() == 1 { "" } else { "s" },
                bypass.total_tokens_saved,
                bypass.sample_children.join(", ")
            ));
            continue;
        }
        for child in &bypass.sample_children {
            let Some(hop) = bundle
                .compiled
                .paths
                .get(child)
                .and_then(|path| path.hops.last())
            else {
                continue;
            };
            if *child == repo.root_doc || rows.iter().any(|row| row.target == *child) {
                continue;
            }
            let edge = repo.edges.iter().find(|e| e.id == hop.edge_id);
            // A section named in prose is a citation: a reader who wants the guide needs all of it.
            let anchor = match (&hop.read_mode, edge) {
                (ReadMode::Section(anchor), Some(edge)) if edge.kind.is_strict_jit() => {
                    Some(anchor.clone())
                }
                _ => None,
            };
            let Owner::Router(router) =
                startup_search.choose(child, &BTreeSet::new(), false, Some(&bypass.hub))
            else {
                ownerless_bypasses += 1;
                continue;
            };
            if has_edge(repo, &router, child)
                || !seen.insert((router.clone(), child.clone()))
                || !gate.allows(&router, child, &Placement::Entry)
            {
                continue;
            }
            let mut row = RouteInsertion::entry(
                &router,
                child,
                anchor,
                format!("fat hub {}", bypass.hub),
                drafted(repo_root, child),
            );
            if let Some(question) = edge
                .filter(|e| e.kind == EdgeKind::RouteTable)
                .map(|e| e.context.trim())
                .filter(|c| !c.is_empty())
            {
                row.question = question.to_string();
                row.draft = false;
            }
            rows.push(row);
        }
    }
    if ownerless_bypasses > 0 {
        notes.push(format!(
            "{ownerless_bypasses} documents behind a fat hub have no index of their own to route them"
        ));
    }
}

pub fn plan_fixes(repo_root: &Path, bundle: &AnalysisBundle) -> Vec<RouteInsertion> {
    plan_fixes_with(repo_root, bundle, &FixOptions::default()).rows
}

pub fn plan_fixes_with(repo_root: &Path, bundle: &AnalysisBundle, opts: &FixOptions) -> FixPlan {
    let repo = &bundle.repo;
    let writable =
        owner::cached_writable(|path: &str| !is_protected(repo_root, &repo.config, path));
    let compiled = coverage_paths(repo, bundle.compiled.clone());
    let search = OwnerSearch::new(repo, &compiled, &writable);
    let orphans: Vec<&str> = repo
        .docs
        .values()
        .filter(|doc| !doc.intentionally_unrouted && !usable(&compiled, &doc.path))
        .map(|doc| doc.path.as_str())
        .collect();
    let owners = search.plan_owners(&orphans);
    let orphan_set: BTreeSet<&str> = orphans.iter().copied().collect();
    let owned: BTreeSet<String> = owners
        .iter()
        .filter(|(_, owner)| **owner != Owner::Unowned)
        .map(|(orphan, _)| orphan.clone())
        .collect();
    let mut gate = Gate::new(repo_root, bundle, opts);
    let mut rows: Vec<RouteInsertion> = Vec::new();
    let mut unowned: Vec<&str> = Vec::new();
    let (set_aside, routeless_notes) = if opts.folder_indexes {
        Default::default()
    } else {
        routeless(
            repo_root,
            &orphans,
            &repo.docs.keys().map(String::as_str).collect(),
        )
    };

    for (orphan, owner) in &owners {
        let owner = match owner {
            Owner::Mention { doc, line } => {
                match mention_on_line(repo_root, repo, doc, *line, orphan) {
                    Some(named) => {
                        let row = RouteInsertion::in_place(
                            doc,
                            orphan,
                            *line,
                            named,
                            format!("named in code at {doc}:{line}"),
                        );
                        if gate.allows(doc, orphan, &row.placement) {
                            rows.push(row);
                        }
                        continue;
                    }
                    None => search.choose(orphan, &owned, false, None),
                }
            }
            other => other.clone(),
        };
        // A document that already names one of these still gets its link: that adds no row.
        if set_aside.contains(orphan.as_str()) && !matches!(owner, Owner::Mention { .. }) {
            continue;
        }
        match owner {
            Owner::Router(router) => {
                let partial = !orphan_set.contains(orphan.as_str());
                if (!partial && has_edge(repo, &router, orphan))
                    || !gate.allows(&router, orphan, &Placement::Entry)
                {
                    continue;
                }
                rows.push(RouteInsertion::entry(
                    &router,
                    orphan,
                    None,
                    if partial { PARTIAL_READ } else { "orphan" }.to_string(),
                    drafted(repo_root, orphan),
                ));
            }
            Owner::Unowned | Owner::Mention { .. } if orphan_set.contains(orphan.as_str()) => {
                unowned.push(orphan)
            }
            Owner::Unowned | Owner::Mention { .. } => {}
        }
    }

    let mut notes = Vec::new();
    bypass_rows(
        repo_root, bundle, opts, &writable, &mut gate, &mut rows, &mut notes,
    );

    let mut needs_route: Vec<NeedsRoute> = Vec::new();
    rows.retain(|row| {
        row.placement != Placement::Entry
            || row.reason == PARTIAL_READ
            || !has_edge(repo, &row.router, &row.target)
    });
    if opts.folder_indexes {
        let has_index =
            |folder: &str| !folder.is_empty() && !search.existing_indexes(folder).is_empty();
        rows.extend(mirror_rows(
            repo_root, bundle, &unowned, &has_index, &mut gate,
        ));
        compact_startup_sections(repo_root, bundle, &mut rows);
        notes.extend(drop_unseen(repo, &search, &mut rows));
    } else {
        let (covered, route_notes) = prioritize_branches(repo, compiled.clone(), &mut rows);
        notes.extend(route_notes);
        let (needed, counted) = needs_routes(repo, &search, &unowned, &covered);
        needs_route = needed;
        notes.extend(counted);
    }
    notes.extend(routeless_notes);
    let siblings = column_siblings(repo_root, repo, &rows, &mut gate);
    rows.extend(siblings);
    // A folder that a line names by its path is read from its instructions on. They need no link to be reached, but the
    // reader of that line does, where the folder's README would otherwise have been linked.
    for orphan in &orphans {
        let (folder, name) = orphan.rsplit_once('/').unwrap_or_default();
        let guide = format!("{folder}/AGENTS.md");
        if !(name.eq_ignore_ascii_case("README.md") || name.eq_ignore_ascii_case("index.md"))
            || !repo.docs.contains_key(&guide)
            || rows.iter().any(|row| row.target == guide)
        {
            continue;
        }
        if let Owner::Mention { doc, line } = search.choose(&guide, &owned, true, None)
            && !links_to(repo, &doc, &guide)
            && let Some(named) = mention_on_line(repo_root, repo, &doc, line, &guide)
        {
            let reason = format!("named in code at {doc}:{line}");
            let row = RouteInsertion::in_place(&doc, &guide, line, named, reason);
            if gate.allows(&doc, &guide, &row.placement) {
                rows.push(row);
            }
        }
    }
    // An index that readers meet only in passing gets a startup row when its author declared it a hub, or when the
    // startup file already routes to documents in its folder and passes the folder's index by. Any other index may
    // well be a component's own page, which its neighbors are right to own.
    let root = &repo.root_doc;
    let (hubs, hidden): (Vec<&str>, Vec<&str>) = prose_only_indexes(repo, &bundle.compiled)
        .into_iter()
        .partition(|path| {
            repo.config.coverage == CoveragePolicy::Startup
                && writable(root)
                && (repo.docs[*path].role == DocRole::Hub || links_into_folder(repo, root, path))
        });
    for hub in hubs {
        if rows.iter().all(|row| row.target != hub) && gate.allows(root, hub, &Placement::Entry) {
            rows.push(RouteInsertion::entry(
                root,
                hub,
                None,
                PROSE_ONLY.to_string(),
                drafted(repo_root, hub),
            ));
        }
    }
    if !hidden.is_empty() {
        notes.push(format!(
            "no route names these folder indexes, which startup reaches only through prose links: {}; link from the startup file the ones a task should open first",
            hidden.join(", ")
        ));
    }
    distinguish_labels(&mut rows);
    rows.sort_by(|a, b| {
        (&a.router, &a.target, &a.anchor, &a.placement_line()).cmp(&(
            &b.router,
            &b.target,
            &b.anchor,
            &b.placement_line(),
        ))
    });
    // A section of its own is a layout the file's author did not choose. Only the unattended batch mode adds one.
    let mut unplaced = Vec::new();
    if !opts.folder_indexes {
        let mut texts: BTreeMap<String, String> = BTreeMap::new();
        (rows, unplaced) = rows.into_iter().partition(|row| {
            row.placement != Placement::Entry || {
                let text = texts.entry(row.router.clone()).or_insert_with(|| {
                    fs::read_to_string(repo_root.join(&row.router)).unwrap_or_default()
                });
                format::has_place(text, &row.router, row)
            }
        });
    }
    notes.extend(keep_read_text(repo_root, &mut rows));
    let mut rows = gate.fit(rows);
    show_written(repo_root, &mut rows);
    notes.extend(gate.notes(opts.max_startup_bytes));
    FixPlan {
        rows,
        unplaced,
        needs_route,
        notes,
    }
}

/// A table column or a list that gets one link gets them all: the other code spans in it that name a document, which would
/// otherwise stay plain because their documents are already reached some other way.
fn column_siblings(
    repo_root: &Path,
    repo: &ParsedRepo,
    rows: &[RouteInsertion],
    gate: &mut Gate,
) -> Vec<RouteInsertion> {
    // One link per span and per document on a line: `channel` and `channel/` in one row need one.
    let mut seen: BTreeSet<(String, usize, String)> = BTreeSet::new();
    let mut linked: BTreeSet<(String, usize, String)> = BTreeSet::new();
    let mut converted: Vec<(&str, usize, &str)> = Vec::new();
    for row in rows {
        if let Placement::InPlace { line, named } = &row.placement {
            linked.insert((row.router.clone(), *line, row.target.clone()));
            seen.insert((row.router.clone(), *line, named.clone()));
            converted.push((&row.router, *line, named));
        }
    }
    let mut out = Vec::new();
    for (file, line, named) in converted {
        let Ok(text) = fs::read_to_string(repo_root.join(file)) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        for (number, named) in format::column_spans(&lines, line, named) {
            if !format::editable_line(&text, number)
                || !seen.insert((file.to_string(), number, named.clone()))
            {
                continue;
            }
            let raw = lines[number - 1];
            let target = inline_code_spans(raw)
                .into_iter()
                .filter(|&(start, end)| {
                    raw[start..end].trim_matches(['`', ' ']) == named
                        && !already_linked_span(raw, start, end)
                })
                .find_map(|(start, _)| {
                    match code_span_targets(repo_root, &repo.docs, file, raw, start, &named)
                        .as_slice()
                    {
                        [target] if target != file => Some(target.clone()),
                        _ => None,
                    }
                });
            if let Some(target) = target
                && linked.insert((file.to_string(), number, target.clone()))
            {
                let row = RouteInsertion::in_place(
                    file,
                    &target,
                    number,
                    named,
                    format!("same column as {file}:{line}"),
                );
                if gate.allows(file, &target, &row.placement) {
                    out.push(row);
                }
            }
        }
    }
    out
}

/// Whether `from` itself links a document inside the folder of `index`.
fn links_into_folder(repo: &ParsedRepo, from: &str, index: &str) -> bool {
    let prefix = format!("{}/", folder_of(index));
    repo.edges.iter().any(|edge| {
        edge.from == from && !implicit_client_load(edge) && edge.to.starts_with(&prefix)
    })
}

/// Folder indexes that startup reaches only through sentences in other documents, so no route says when to open
/// them.
fn prose_only_indexes<'a>(repo: &'a ParsedRepo, compiled: &CompiledGraph) -> Vec<&'a str> {
    repo.docs
        .keys()
        .map(String::as_str)
        .filter(|path| {
            let name = path.rsplit('/').next().unwrap_or(path);
            path.contains('/')
                && (name.eq_ignore_ascii_case("README.md") || name.eq_ignore_ascii_case("index.md"))
                && lists_folder(repo, path)
                && compiled
                    .paths
                    .get(*path)
                    .is_some_and(|p| p.reachable && !p.strict_jit_reachable)
                && !repo
                    .edges
                    .iter()
                    .any(|e| e.from == repo.root_doc && e.to == *path)
        })
        .collect()
}

impl RouteInsertion {
    fn placement_line(&self) -> usize {
        match self.placement {
            Placement::Entry => 0,
            Placement::InPlace { line, .. } => line,
        }
    }
}

/// Rows that share a router and a label get the target's path in the label, so each destination reads differently.
fn distinguish_labels(rows: &mut [RouteInsertion]) {
    let mut count: BTreeMap<(String, String), usize> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.placement == Placement::Entry) {
        *count
            .entry((row.router.clone(), row.label.clone()))
            .or_default() += 1;
    }
    for row in rows
        .iter_mut()
        .filter(|row| row.placement == Placement::Entry)
    {
        if count[&(row.router.clone(), row.label.clone())] > 1 {
            let path = relative_path(&row.router, &row.target);
            row.label = format!("{} ({})", row.label, path.trim_end_matches(".md"));
        }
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

/// `original`, the text of `file`, with `rows` written into it.
fn edited(original: &str, file: &str, rows: &[&RouteInsertion]) -> String {
    let mut text = original.to_string();
    let mut entries: Vec<&RouteInsertion> = Vec::new();
    for row in rows {
        match &row.placement {
            Placement::InPlace { line, named } => {
                if let Some(linked) = link_in_place(&text, *line, named, &row.link_target()) {
                    text = linked;
                }
            }
            Placement::Entry => entries.push(row),
        }
    }
    text = realign_tables(original, &text);
    if !entries.is_empty() {
        text = insert_rows(&text, file, &entries);
    }
    text
}

/// Give each new row the line that writing the plan would add for it.
fn show_written(repo_root: &Path, rows: &mut [RouteInsertion]) {
    let mut by_file: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (at, row) in rows.iter().enumerate() {
        by_file.entry(row.router.clone()).or_default().push(at);
    }
    for (file, at) in by_file {
        let original =
            fs::read_to_string(repo_root.join(&file)).unwrap_or_else(|_| new_index(&file));
        let text = {
            let rows: Vec<&RouteInsertion> = at.iter().map(|&at| &rows[at]).collect();
            edited(&original, &file, &rows)
        };
        let marker = DRAFT_MARKER.trim_end();
        let mut added: Vec<&str> = text.lines().filter(|line| line.contains(marker)).collect();
        for at in at {
            if rows[at].placement != Placement::Entry {
                continue;
            }
            let link = format!("]({})", rows[at].link_target());
            // Rows are added below what the file holds, so the last line with the link is the new one.
            if let Some(found) = added.iter().rposition(|line| line.contains(&link)) {
                rows[at].written = Some(added.remove(found).to_string());
            }
        }
    }
}

/// Drop the links that would change the text of a document some code reads, with a note for each such document.
fn keep_read_text(repo_root: &Path, rows: &mut Vec<RouteInsertion>) -> Vec<String> {
    let converted = rows
        .iter()
        .filter(|row| row.placement != Placement::Entry)
        .map(|row| row.router.as_str())
        .collect();
    let read = readers::read_by_code(repo_root, &converted);
    let mut held: BTreeMap<String, Vec<String>> = BTreeMap::new();
    rows.retain(|row| match &row.placement {
        Placement::InPlace { line, named } if read.contains_key(&row.router) => {
            held.entry(row.router.clone())
                .or_default()
                .push(format!("`{named}` at line {line} ({})", row.target));
            false
        }
        _ => true,
    });
    held.into_iter()
        .map(|(doc, spans)| {
            let (file, line) = &read[&doc];
            format!(
                "`{doc}` is left as written, because code reads it ({file}:{line}); check what that code expects before linking: {}",
                spans.join(", ")
            )
        })
        .collect()
}

pub fn apply_fixes(
    repo_root: &Path,
    plan: &[RouteInsertion],
) -> Result<Vec<(PathBuf, Option<String>)>, String> {
    let files: BTreeSet<&str> = plan.iter().map(|p| p.router.as_str()).collect();
    let mut originals: Vec<(PathBuf, Option<String>)> = Vec::new();
    for file in files {
        let path = repo_root.join(file);
        let original = match fs::read_to_string(&path) {
            Ok(text) => {
                if is_vitepress_home(&text) {
                    restore(repo_root, &originals);
                    return Err(format!(
                        "refusing to modify VitePress home page router `{file}` (`layout: home`)"
                    ));
                }
                Some(text)
            }
            Err(_) if !path.exists() && file.ends_with(INDEX_NAME) => None,
            Err(e) => {
                restore(repo_root, &originals);
                return Err(format!("failed to read router `{}`: {e}", path.display()));
            }
        };
        let mut text = original.clone().unwrap_or_else(|| new_index(file));
        let rows: Vec<&RouteInsertion> = plan.iter().filter(|p| p.router == file).collect();
        text = edited(&text, file, &rows);
        let created = original.is_none();
        originals.push((path.clone(), original));
        if let Err(e) = fs::write(&path, &text) {
            restore(repo_root, &originals);
            return Err(format!("failed to write `{}`: {e}", path.display()));
        }
        // The inventory lists tracked files. Without --force, Git refuses an ignored path.
        if created
            && !git(repo_root, &["add", "--intent-to-add", "--", file])
            && repo_root.join(".git").exists()
        {
            restore(repo_root, &originals);
            return Err(format!("git could not add `{file}`"));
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

/// Why an edit did nothing, read from the tree after it was written.
fn explain_no_effect(after: &AnalysisBundle, row: &RouteInsertion) -> String {
    let (file, target) = (&row.router, &row.target);
    let linked = after
        .repo
        .edges
        .iter()
        .any(|e| e.from == *file && e.to == *target);
    let reachable = |doc: &str| {
        doc == after.repo.root_doc
            || after
                .compiled
                .paths
                .get(doc)
                .is_some_and(|path| path.reachable)
    };
    if !linked {
        format!(
            "the edit to `{file}` for `{target}` was not read as a link (an unrecognized table header, or a list the parser skips)"
        )
    } else if !reachable(file) {
        format!("`{file}` is itself unreachable, so its link to `{target}` routes nobody")
    } else {
        format!(
            "`{target}` is linked from `{file}` outside the lines a reader of `{file}` sees, or was already routed"
        )
    }
}

fn regression(
    before: &AnalysisBundle,
    after: &AnalysisBundle,
    plan: &[RouteInsertion],
    unplaced: &[RouteInsertion],
) -> Option<String> {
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
        return Some(format!(
            "the startup file grew from {} to {} bytes, over its {AGENTS_MD_MAX_BYTES}-byte limit",
            b.startup_bytes, a.startup_bytes
        ));
    }
    let coverage_gap = |bundle: &AnalysisBundle| {
        if bundle.repo.config.coverage == CoveragePolicy::EntryPoints {
            crate::entries::coverage(&bundle.repo).uncovered.len()
        } else {
            bundle.reduced.metrics.orphan_docs
        }
    };
    let (gap_before, gap_after) = (coverage_gap(before), coverage_gap(after));
    if gap_after > gap_before {
        return Some(format!(
            "coverage gaps rose from {gap_before} to {gap_after}"
        ));
    }
    // A link in a file that a listed row will route takes effect once the author adds that row.
    let mut opened: BTreeSet<&str> = unplaced.iter().map(|row| row.target.as_str()).collect();
    loop {
        let count = opened.len();
        for edge in &after.repo.edges {
            if opened.contains(edge.from.as_str()) {
                opened.insert(&edge.to);
            }
        }
        if opened.len() == count {
            break;
        }
    }
    let waits = |row: &RouteInsertion| {
        opened.contains(row.router.as_str())
            && after
                .repo
                .edges
                .iter()
                .any(|e| e.from == row.router && e.to == row.target)
    };
    // Instructions that a client loads by itself are covered already, and a link to them still helps the reader.
    let links_a_guide = |row: &RouteInsertion| {
        has_edge(&before.repo, &row.router, &row.target)
            && !links_to(&before.repo, &row.router, &row.target)
            && links_to(&after.repo, &row.router, &row.target)
    };
    if gap_after >= gap_before
        && !plan.iter().all(waits)
        && !plan.iter().any(links_a_guide)
        && weight(after) >= weight(before)
        && a.strict_jit_reachable_docs <= b.strict_jit_reachable_docs
    {
        let shown: Vec<String> = plan
            .iter()
            .take(3)
            .map(|row| explain_no_effect(after, row))
            .collect();
        let more = plan.len().saturating_sub(shown.len());
        let more = if more > 0 {
            format!("; {more} more edits did the same")
        } else {
            String::new()
        };
        return Some(format!(
            "no edit had an effect (coverage gaps stayed at {}, fat-hub savings at {} tokens): {}{more}",
            gap_after,
            weight(after),
            shown.join("; ")
        ));
    }
    None
}

/// A note for each routed document that uses names the code no longer has: a reader sent there would act on them.
fn gone_names<'a>(
    repo_root: &Path,
    repo: &ParsedRepo,
    rows: impl Iterator<Item = &'a RouteInsertion>,
) -> Vec<String> {
    let targets: BTreeSet<&str> = rows.map(|row| row.target.as_str()).collect();
    let scope = crate::names::Scope {
        repo_root,
        rev: None,
        root_doc: &repo.root_doc,
        config: &repo.config,
        docs: &[],
        only: Some(&targets),
    };
    if targets.is_empty() {
        return Vec::new();
    }
    // Without a Git history nothing is known to be gone, and `fix` works all the same.
    let Ok(names) = crate::names::find(&scope) else {
        return Vec::new();
    };
    let mut gone: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in names.missing.iter().filter(|name| name.gone == Some(true)) {
        gone.entry(name.path.clone())
            .or_default()
            .push(format!("`{}` at line {}", name.name, name.line));
    }
    gone.into_iter()
        .map(|(path, names)| {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            format!(
                "`{path}` gets a route above and uses names that are gone from the code: {}; correct it before sending readers there",
                routeless::sample(&names)
            )
        })
        .collect()
}

pub fn run_fix(
    repo_root: &Path,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
    apply: bool,
) -> Result<FixOutcome, String> {
    run_fix_with(
        repo_root,
        root_doc,
        fat_hub_override,
        skill_dirs,
        config_path,
        apply,
        &FixOptions::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_fix_with(
    repo_root: &Path,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
    apply: bool,
    opts: &FixOptions,
) -> Result<FixOutcome, String> {
    let before = analyze_repo_with_options(
        repo_root,
        root_doc,
        fat_hub_override,
        skill_dirs,
        config_path,
    )?;
    let FixPlan {
        rows: plan,
        unplaced,
        needs_route,
        mut notes,
    } = plan_fixes_with(repo_root, &before, opts);
    notes.extend(gone_names(
        repo_root,
        &before.repo,
        plan.iter().chain(&unplaced),
    ));
    let outcome = |plan, applied, files_changed, rollback_reason| FixOutcome {
        root_doc: before.repo.root_doc.clone(),
        plan,
        unplaced: unplaced.clone(),
        needs_route: needs_route.clone(),
        notes: notes.clone(),
        applied,
        files_changed,
        rollback_reason,
    };
    if !apply || plan.is_empty() {
        return Ok(outcome(plan, false, 0, None));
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
        Ok(after) => regression(&before, after, &plan, &unplaced),
        Err(e) => Some(format!("re-analysis failed: {e}")),
    };
    if let Some(reason) = verdict {
        restore(repo_root, &originals);
        return Ok(outcome(plan, false, 0, Some(reason)));
    }
    let changed = originals.len();
    let mut done = outcome(plan, true, changed, None);
    if let Ok(after) = &after {
        let more = plan_fixes_with(repo_root, after, opts).rows.len();
        if more > 0 {
            done.notes.push(format!(
                "these edits opened {more} more route{}: run fix again",
                if more == 1 { "" } else { "s" }
            ));
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests;
