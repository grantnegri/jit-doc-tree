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
mod owner;
mod publish;

use format::{escape_cell, insert_rows, link_in_place, realign_tables};
use owner::folder_of;
pub use owner::{Owner, OwnerSearch, bypass_router, owners_for};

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

fn frontmatter_lines(text: &str) -> Option<&str> {
    let stripped = text.strip_prefix("\u{feff}").unwrap_or(text);
    let rest = stripped
        .strip_prefix("---\n")
        .or_else(|| stripped.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---").or_else(|| rest.find("\r\n---"))?;
    Some(&rest[..end])
}

fn frontmatter_title(text: &str) -> Option<String> {
    let fm = frontmatter_lines(text)?;
    for line in fm.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("title:") {
            let val = val.trim().trim_matches('"').trim_matches('\'').trim();
            let clean = strip_md_links_and_code(val);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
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

fn is_generic_or_numeric_stem(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "readme"
            | "index"
            | "overview"
            | "changelog"
            | "contributing"
            | "pull_request_template"
            | "issue_template"
            | "license"
            | "code_of_conduct"
            | "security"
    ) || (!stem.is_empty()
        && stem
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '_' | 'v' | 'V')))
}

fn truncate_clean(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", text[..idx].trim_end()),
        None => text.to_string(),
    }
}

fn body_after_frontmatter(text: &str) -> &str {
    if let Some(fm) = frontmatter_lines(text) {
        let after_fm = fm.as_ptr() as usize - text.as_ptr() as usize + fm.len();
        text.get(after_fm..)
            .and_then(|s| s.split_once("---"))
            .map_or(text, |(_, tail)| tail)
    } else {
        text
    }
}

/// The opening of the first paragraph of prose: its first line and the lines that wrap it. A line that continues a
/// list item or table, or sits in a fence or comment, starts no paragraph.
fn first_prose_summary(text: &str) -> Option<String> {
    let mut fenced = false;
    let mut in_comment = false;
    let mut starts_block = true;
    let mut lines = body_after_frontmatter(text).lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if in_comment || trimmed.starts_with("<!--") {
            in_comment = !trimmed.contains("-->");
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            starts_block = true;
            continue;
        }
        if fenced {
            continue;
        }
        let opens = starts_block;
        // A heading, a rule and a line of HTML end their block, as a blank line does.
        starts_block = trimmed.is_empty() || trimmed.starts_with(['#', '<']) || trimmed == "---";
        if starts_block || !opens || !is_prose(trimmed) {
            continue;
        }
        let mut paragraph = vec![trimmed];
        paragraph.extend(
            lines
                .clone()
                .map(str::trim)
                .take_while(|next| is_prose(next)),
        );
        let clean = first_sentence(&strip_md_links_and_code(&paragraph.join(" ")));
        if clean.chars().count() >= 4 {
            return Some(truncate_clean(&clean, 80));
        }
    }
    None
}

/// A line of running text: not a list item, table row, heading, fence, HTML or rule.
fn is_prose(trimmed: &str) -> bool {
    let number = trimmed.trim_start_matches(|c: char| c.is_ascii_digit());
    !(trimmed.is_empty()
        || trimmed == "---"
        || trimmed.starts_with(['#', '|', '<', '>'])
        || trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
        || ["- ", "* ", "+ "]
            .iter()
            .any(|bullet| trimmed.starts_with(bullet))
        || (number.len() < trimmed.len() && number.starts_with(". ")))
}

/// Whether the file is named for a date, `2026-11-03.md` or `tier-audit-2026-09-15.md`: a record of one day, which a
/// task opens by looking through the series rather than through a row of its own.
fn is_dated_record(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let is_date = |text: &[u8]| {
        text.len() == 10
            && text.iter().enumerate().all(|(i, b)| match i {
                4 | 7 => *b == b'-',
                _ => b.is_ascii_digit(),
            })
    };
    let bytes = stem.as_bytes();
    bytes.len() >= 10 && (is_date(&bytes[..10]) || is_date(&bytes[bytes.len() - 10..]))
}

/// A document that only points at another one: a few lines saying it moved, or to read the other file.
fn is_redirect_stub(text: &str) -> bool {
    let prose: Vec<&str> = body_after_frontmatter(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', '<']) && *line != "---")
        .collect();
    let joined = prose.join(" ").to_ascii_lowercase();
    prose.len() <= 5
        && joined.chars().count() <= 400
        && (joined.contains(".md") || joined.contains("]("))
        && [
            "moved to",
            "has moved",
            "see ",
            "points to",
            "pointer",
            "redirect",
            "deprecated",
            "superseded",
            "replaced by",
            "now lives",
            "now at",
            "instead",
        ]
        .iter()
        .any(|cue| joined.contains(cue))
}

/// A README that introduces a package or the repository to outsiders, not to an agent. A package README that lists
/// documents below it is the package's developer index.
fn is_public_readme(repo_root: &Path, repo: &ParsedRepo, path: &str) -> bool {
    if !path
        .rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("README.md"))
    {
        return false;
    }
    if folder_of(path).is_empty() {
        return true;
    }
    let folder = repo_root.join(folder_of(path));
    !lists_folder(repo, path)
        && [
            "MODULE.bazel",
            "lakefile.lean",
            "lakefile.toml",
            "Package.swift",
            "package.json",
            "Cargo.toml",
            "pyproject.toml",
            "setup.py",
            "go.mod",
            "pom.xml",
            "composer.json",
        ]
        .iter()
        .any(|manifest| folder.join(manifest).is_file())
}

fn summarize_index_scope(targets: &[&str], noun: &str) -> (String, String) {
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
    pub placement: Placement,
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
            placement: Placement::Entry,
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
            placement: Placement::InPlace { line, named },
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
                let question = if self.draft {
                    format!("{DRAFT_MARKER}{}", self.question)
                } else {
                    self.question.clone()
                };
                format!(
                    "{}: | {question} | [{}]({}) |  ({})",
                    self.router,
                    self.label,
                    self.link_target(),
                    self.reason
                )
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
}

#[derive(Debug, Clone)]
pub struct FixPlan {
    pub rows: Vec<RouteInsertion>,
    pub needs_route: Vec<NeedsRoute>,
    /// What `fix` declined to write and why: oversized files, stubs, public READMEs, bypasses with no owner.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FixOutcome {
    /// The startup file of the run.
    pub root_doc: String,
    pub plan: Vec<RouteInsertion>,
    pub needs_route: Vec<NeedsRoute>,
    pub notes: Vec<String>,
    pub applied: bool,
    pub files_changed: usize,
    pub rollback_reason: Option<String>,
}

struct Drafted {
    label: String,
    question: String,
    summary: Option<String>,
}

fn drafted(repo_root: &Path, rel: &str) -> Drafted {
    let (label, question) = doc_label_and_question(repo_root, rel);
    let summary = fs::read_to_string(repo_root.join(rel))
        .ok()
        .and_then(|text| first_prose_summary(&text));
    Drafted {
        label,
        question,
        summary,
    }
}

/// The text after a signpost: an opening section headed by a question whose every paragraph links to another site,
/// such as "Looking for the docs?". It says where else to go, not what this page is. `None` for any other opening.
fn after_signpost(text: &str) -> Option<String> {
    let lines = markdown_lines(body_after_frontmatter(text));
    let mut headings = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| parse_atx_heading(&line.text).map(|(_, title)| (i, title)));
    let (start, title) = headings.next()?;
    let end = headings.next().map_or(lines.len(), |(i, _)| i);
    let paragraphs: Vec<String> = lines[start + 1..end]
        .split(|line| line.text.trim().is_empty())
        .map(|block| {
            let text: Vec<&str> = block.iter().map(|line| line.text.trim()).collect();
            text.join(" ")
        })
        // A badge row is decoration, not a paragraph.
        .filter(|block| {
            !block.is_empty() && !block.starts_with(['<', '!']) && !block.starts_with("[![")
        })
        .collect();
    let elsewhere = title.ends_with('?')
        && !paragraphs.is_empty()
        && paragraphs.iter().all(|block| block.contains("://"));
    elsewhere.then(|| {
        lines[end..]
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Pictographs, dingbats and the joiners and selectors that build them.
fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D)
}

/// `text` up to the end of its first sentence.
fn first_sentence(text: &str) -> String {
    let end = text
        .match_indices(['.', '?', '!', '。'])
        .find(|(at, mark)| {
            let after = &text[at + mark.len()..];
            *mark == "。" || after.is_empty() || after.starts_with(' ')
        })
        .map_or(text.len(), |(at, mark)| at + mark.len());
    text[..end].trim().to_string()
}

/// The level-1 heading that titles the page: the first heading in it. A later `#` heading, such as a closing
/// `# License`, names a section.
fn page_title(text: &str) -> Option<String> {
    if after_signpost(text).is_some() {
        return None;
    }
    let first = markdown_lines(body_after_frontmatter(text))
        .into_iter()
        .find_map(|line| {
            parse_atx_heading(&line.text).map(|(level, title)| (level, title.to_string()))
        })?;
    let (1, title) = first else {
        return None;
    };
    // An emoji, written out or as a shortcode, is decoration.
    let plain: String = strip_md_links_and_code(&title)
        .chars()
        .filter(|&c| !is_emoji(c))
        .collect();
    let words = plain
        .split_whitespace()
        .filter(|word| !(word.len() > 2 && word.starts_with(':') && word.ends_with(':')))
        .collect::<Vec<_>>()
        .join(" ");
    (!words.is_empty()).then_some(words)
}

fn doc_label_and_question(repo_root: &Path, rel: &str) -> (String, String) {
    let stem = Path::new(rel)
        .file_stem()
        .map(|s| s.to_string_lossy().replace(['-', '_'], " "))
        .unwrap_or_else(|| rel.to_string());
    let parent_name = Path::new(rel)
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty() && s != ".");
    let fallback_label = if is_generic_or_numeric_stem(&stem.replace(' ', "_")) {
        match &parent_name {
            Some(parent) => format!("{parent}: {stem}"),
            None => stem.clone(),
        }
    } else {
        stem.clone()
    };

    let Ok(text) = fs::read_to_string(repo_root.join(rel)) else {
        let q = match &parent_name {
            Some(parent) => format!("Working in {parent}: TODO summarize {fallback_label}"),
            None => format!("TODO summarize {fallback_label}"),
        };
        return (fallback_label, q);
    };

    let title = page_title(&text).or_else(|| frontmatter_title(&text));
    // Frontmatter `description` is where skills and agent guides say when to read them.
    if let Some(description) = frontmatter_description(&text) {
        let description = first_sentence(&strip_md_links_and_code(&description));
        if !description.is_empty() {
            return (title.unwrap_or(fallback_label), description);
        }
    }
    if let Some(title) = title {
        return (title.clone(), title);
    }

    let subject = after_signpost(&text);
    let question = first_prose_summary(subject.as_deref().unwrap_or(&text)).unwrap_or_else(|| {
        match &parent_name {
            Some(parent) => format!("Working in {parent}: TODO summarize {fallback_label}"),
            None => format!("TODO summarize {fallback_label}"),
        }
    });
    (fallback_label, question)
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

/// Refuses an edit that the file's limits or the target's nature rule out, and remembers why.
struct Gate<'a> {
    repo_root: &'a Path,
    bundle: &'a AnalysisBundle,
    opts: &'a FixOptions,
    /// Per file over its limit: its size, and each refused route as the code span to link or the document to add.
    oversized: BTreeMap<String, (usize, BTreeSet<String>)>,
    stubs: Vec<String>,
    public_readmes: Vec<String>,
}

impl<'a> Gate<'a> {
    fn new(repo_root: &'a Path, bundle: &'a AnalysisBundle, opts: &'a FixOptions) -> Self {
        Self {
            repo_root,
            bundle,
            opts,
            oversized: BTreeMap::new(),
            stubs: Vec::new(),
            public_readmes: Vec::new(),
        }
    }

    fn is_startup(&self, file: &str) -> bool {
        let repo = &self.bundle.repo;
        is_client_instruction_file(file, &repo.root_doc, &repo.config)
    }

    /// Whether `file` may take a route (or link) for `target`.
    fn allows(&mut self, file: &str, target: &str, placement: &Placement) -> bool {
        if !self.is_startup(file) {
            return true;
        }
        let bytes = self
            .bundle
            .repo
            .docs
            .get(file)
            .map_or(0, |doc| doc.metrics.full_bytes);
        if bytes > self.opts.max_startup_bytes {
            let refused = self
                .oversized
                .entry(file.to_string())
                .or_insert((bytes, BTreeSet::new()));
            refused.1.insert(match placement {
                Placement::InPlace { line, named } => format!("{file}:{line} `{named}`"),
                Placement::Entry => target.to_string(),
            });
            return false;
        }
        if *placement == Placement::Entry {
            // A folder's own instruction file may point at the README beside it, whoever that README is for.
            // A folder's own instruction file may point at the README beside it, whoever that README is for.
            let beside = file != self.bundle.repo.root_doc && folder_of(file) == folder_of(target);
            if !beside && is_public_readme(self.repo_root, &self.bundle.repo, target) {
                self.public_readmes.push(target.to_string());
                return false;
            }
            if fs::read_to_string(self.repo_root.join(target)).is_ok_and(|t| is_redirect_stub(&t)) {
                self.stubs.push(target.to_string());
                return false;
            }
        }
        true
    }

    fn notes(&self, limit: usize) -> Vec<String> {
        let mut notes = Vec::new();
        for (file, (bytes, refused)) in &self.oversized {
            notes.push(format!(
                "`{file}` is {bytes} bytes, over its {limit}-byte limit: {} route{} not added to it; once it fits, add by hand: {}",
                refused.len(),
                if refused.len() == 1 { " was" } else { "s were" },
                refused.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if !self.stubs.is_empty() {
            notes.push(format!(
                "not routed from a startup file, because each only points elsewhere: {}",
                self.stubs.join(", ")
            ));
        }
        if !self.public_readmes.is_empty() {
            notes.push(format!(
                "not routed from a startup file, because each is a public README (mark it `jit-unrouted`): {}",
                self.public_readmes.join(", ")
            ));
        }
        notes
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
    let has_edge = |router: &str, target: &str| {
        repo.edges
            .iter()
            .any(|e| e.from == router && e.to == target)
    };
    let mut gate = Gate::new(repo_root, bundle, opts);
    let mut rows: Vec<RouteInsertion> = Vec::new();
    let mut unowned: Vec<&str> = Vec::new();
    let mut records: Vec<&str> = Vec::new();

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
        if !opts.folder_indexes
            && is_dated_record(orphan)
            && orphan_set.contains(orphan.as_str())
            && !matches!(owner, Owner::Mention { .. })
        {
            records.push(orphan);
            continue;
        }
        match owner {
            Owner::Router(router) => {
                let partial = !orphan_set.contains(orphan.as_str());
                if (!partial && has_edge(&router, orphan))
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

    let mut seen: BTreeSet<(String, String)> = rows
        .iter()
        .map(|row| (row.router.clone(), row.target.clone()))
        .collect();
    let mut notes = Vec::new();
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
            if has_edge(&router, child)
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

    let mut needs_route: Vec<NeedsRoute> = Vec::new();
    rows.retain(|row| {
        row.placement != Placement::Entry
            || row.reason == PARTIAL_READ
            || !has_edge(&row.router, &row.target)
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
        records.retain(|record| !covered.contains(*record));
        let mut by_folder: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for orphan in &unowned {
            if covered.contains(*orphan) {
                continue;
            }
            by_folder
                .entry(folder_of(orphan))
                .or_default()
                .push((*orphan).to_string());
        }
        // A folder's own README is no index for itself.
        needs_route = group_lone_siblings(by_folder, |folder, documents| {
            search
                .existing_indexes(folder)
                .iter()
                .all(|index| documents.iter().any(|doc| doc == index))
        })
        .into_iter()
        .map(|(folder, documents)| {
            let folder = folder.as_str();
            let mut existing: BTreeSet<&str> =
                search.existing_indexes(folder).into_iter().collect();
            // A page anywhere that already links or names the whole group is the one to route.
            existing.extend(
                repo.edges
                    .iter()
                    .filter(|edge| documents.iter().all(|doc| has_edge(&edge.from, doc)))
                    .map(|edge| edge.from.as_str()),
            );
            // Also a page whose code spans name every document, including by a path written from another folder.
            let mut named: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for doc in &documents {
                for (source, ..) in repo.code_mentions.get(doc).into_iter().flatten() {
                    named.entry(source).or_default().insert(doc);
                }
            }
            for mention in &repo.unresolved_code_mentions {
                for doc in documents
                    .iter()
                    .filter(|doc| mention.candidates.contains(doc))
                {
                    named.entry(&mention.source).or_default().insert(doc);
                }
            }
            existing.extend(
                named
                    .into_iter()
                    // Naming one file is a passing mention; naming every file of a group is a list of them.
                    .filter(|(_, docs)| docs.len() == documents.len() && documents.len() > 1)
                    .map(|(source, _)| source),
            );
            // A folder named in passing by a changelog or a report says nothing about who owns it.
            existing.extend(
                repo.folder_mentions
                    .get(folder)
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .filter(|source| documents.iter().any(|doc| search.is_index_for(source, doc))),
            );
            NeedsRoute {
                folder: folder.to_string(),
                existing_indexes: existing
                    .into_iter()
                    // The front page owns no top-folder document that it does not name.
                    .filter(|index| !documents.iter().any(|doc| doc == index))
                    .filter(|index| {
                        !(folder.is_empty()
                            && (**index == repo.root_doc
                                || index.eq_ignore_ascii_case("README.md")))
                    })
                    .map(str::to_string)
                    .collect(),
                documents,
            }
        })
        .collect();
    }
    if !records.is_empty() {
        notes.push(format!(
            "not drafted, because each is a record named for its date: {}; route the folder that holds them, or mark them `jit-unrouted`",
            records.join(", ")
        ));
    }
    let siblings = column_siblings(repo_root, repo, &rows, &mut gate);
    rows.extend(siblings);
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
    notes.extend(gate.notes(opts.max_startup_bytes));
    distinguish_labels(&mut rows);
    rows.sort_by(|a, b| {
        (&a.router, &a.target, &a.anchor, &a.placement_line()).cmp(&(
            &b.router,
            &b.target,
            &b.anchor,
            &b.placement_line(),
        ))
    });
    FixPlan {
        rows,
        needs_route,
        notes,
    }
}

/// Folders that each hold one unrouted document and no index are one decision for the author when they sit side by
/// side: a list of examples, packages or plugins. They are reported as one group under the folder that holds them.
fn group_lone_siblings(
    by_folder: BTreeMap<&str, Vec<String>>,
    unindexed: impl Fn(&str, &[String]) -> bool,
) -> BTreeMap<String, Vec<String>> {
    let lone = |folder: &str, docs: &[String]| {
        !folder_of(folder).is_empty() && docs.len() == 1 && unindexed(folder, docs)
    };
    let mut siblings: BTreeMap<&str, usize> = BTreeMap::new();
    for (folder, docs) in &by_folder {
        if lone(folder, docs) {
            *siblings.entry(folder_of(folder)).or_default() += 1;
        }
    }
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (folder, docs) in by_folder {
        let parent = folder_of(folder);
        let key = if lone(folder, &docs) && siblings[parent] > 1 {
            parent
        } else {
            folder
        };
        grouped.entry(key.to_string()).or_default().extend(docs);
    }
    grouped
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
    let mut linked: BTreeSet<(String, usize, String)> = rows
        .iter()
        .filter_map(|row| match row.placement {
            Placement::InPlace { line, .. } => Some((row.router.clone(), line, row.target.clone())),
            Placement::Entry => None,
        })
        .collect();
    let converted: Vec<(&str, usize, &str)> = rows
        .iter()
        .filter_map(|row| match &row.placement {
            Placement::InPlace { line, named } => {
                Some((row.router.as_str(), *line, named.as_str()))
            }
            Placement::Entry => None,
        })
        .collect();
    seen.extend(
        converted
            .iter()
            .map(|(file, line, named)| (file.to_string(), *line, named.to_string())),
    );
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

/// Extend startup visibility only for repositories that chose alternate entries as their coverage contract.
fn coverage_paths(repo: &ParsedRepo, mut compiled: CompiledGraph) -> CompiledGraph {
    if repo.config.coverage != CoveragePolicy::EntryPoints {
        return compiled;
    }
    let coverage = crate::entries::coverage(repo);
    for path in compiled.paths.values_mut() {
        path.reachable = false;
        path.hops.clear();
        path.alt_paths.clear();
    }
    for routes in std::iter::once(coverage.startup)
        .chain(coverage.entries.into_iter().map(|entry| entry.documents))
    {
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

fn usable(compiled: &CompiledGraph, path: &str) -> bool {
    compiled
        .paths
        .get(path)
        .is_some_and(|route| route.reachable && route.constraint.satisfiable)
}

/// Preview a prospective route using the actual route compiler. The insertion goes at a new
/// line, which we conservatively expose to whole-file reads alone; a conversion keeps its line.
fn preview_edge(row: &RouteInsertion, id: usize) -> DocEdge {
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

fn row_visible(search: &OwnerSearch<'_>, row: &RouteInsertion) -> bool {
    match row.placement {
        Placement::Entry => search.seen(&row.router, true),
        Placement::InPlace { line, .. } => search.shows_line(&row.router, line),
    }
}

/// Open the routes that expose other documents before drafting leaf routes. One scoped walk
/// after each selected branch accounts for overlaps, section reads and guard compatibility.
/// Leaf rows cannot expose another source, so they need no walk of their own.
fn prioritize_branches(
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
fn drop_unseen(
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
fn unseen_notes(waiting: BTreeMap<String, Vec<String>>) -> Vec<String> {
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

/// The folder-mirror drafts of the automated batch: orphans that no existing file owns get rows in the startup file,
/// grouped into a `DOC-INDEX.md` per folder where that saves the startup file tokens. Never beside an existing index.
fn mirror_rows(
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
                placement: Placement::Entry,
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
        placement: Placement::Entry,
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
/// tokens than the rows it replaces, counting the index's own heading, except for reserved scanned folders or
/// folders that already own `router` / a declared `[[subsystem]]` router / an existing index.
#[allow(clippy::too_many_arguments)]
fn route_folder(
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
            placement: Placement::Entry,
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
fn rows_cost(paths: &[&str]) -> usize {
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
fn folder_index_cost(folder: &str, n: usize) -> usize {
    let index = if folder.is_empty() {
        INDEX_NAME.to_string()
    } else {
        format!("{folder}/{INDEX_NAME}")
    };
    let row = format!("| {DRAFT_MARKER}{folder}: {n} guides | [{folder}]({index}) |");
    estimate_tokens(&row) + estimate_tokens(&new_index(&index))
}

fn row_tokens(rows: &[&RouteInsertion]) -> usize {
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
        let mut entries: Vec<&RouteInsertion> = Vec::new();
        for row in plan.iter().filter(|p| p.router == file) {
            match &row.placement {
                Placement::InPlace { line, named } => {
                    if let Some(linked) = link_in_place(&text, *line, named, &row.link_target()) {
                        text = linked;
                    }
                }
                Placement::Entry => entries.push(row),
            }
        }
        if let Some(before) = &original {
            text = realign_tables(before, &text);
        }
        if !entries.is_empty() {
            text = insert_rows(&text, file, &entries);
        }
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
    if gap_after >= gap_before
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
        needs_route,
        notes,
    } = plan_fixes_with(repo_root, &before, opts);
    let outcome = |plan, applied, files_changed, rollback_reason| FixOutcome {
        root_doc: before.repo.root_doc.clone(),
        plan,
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
        Ok(after) => regression(&before, after, &plan),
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

/// What the `fix` command prints and returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: u8,
}

/// The report of a run: drafted rows, the groups that need a domain route, what was declined, and the result.
pub fn render_outcome(outcome: &FixOutcome) -> Rendered {
    let mut out = String::new();
    for insertion in &outcome.plan {
        out.push_str(&insertion.describe());
        out.push('\n');
    }
    for group in &outcome.needs_route {
        if group.folder.is_empty() && group.existing_indexes.is_empty() {
            // Few enough to name: these are the files beside the startup file.
            out.push_str(&format!(
                "needs a route: no document names these, and nothing was added to `{}` for {}; add a route there for each one a task needs, or mark it `jit-unrouted`\n",
                outcome.root_doc,
                group.documents.join(", ")
            ));
            continue;
        }
        let folder = if group.folder.is_empty() {
            "."
        } else {
            &group.folder
        };
        let plural = if group.documents.len() == 1 { "" } else { "s" };
        let count = group.documents.len();
        let names = group.documents.join(", ");
        if group.existing_indexes.is_empty() {
            out.push_str(&format!("needs a domain route: {folder} ({count} document{plural}); name an index for them and link it from its owner: {names}\n"));
        } else {
            out.push_str(&format!("needs a route through an existing index: {folder} ({count} document{plural}); check {}: {names}\n", group.existing_indexes.join(", ")));
        }
    }
    for note in &outcome.notes {
        out.push_str(&format!("Note: {note}\n"));
    }
    if outcome.plan.is_empty() {
        out.push_str(
            if outcome.needs_route.is_empty() && outcome.notes.is_empty() {
                "fix: nothing to repair (no orphans or fat-hub bypasses)\n"
            } else if outcome.needs_route.is_empty() {
                "fix: nothing written; see the notes above\n"
            } else {
                "fix: nothing written; review the remaining routes above\n"
            },
        );
        return Rendered {
            stdout: out,
            stderr: String::new(),
            exit_code: 0,
        };
    }
    if let Some(reason) = &outcome.rollback_reason {
        return Rendered {
            stdout: out,
            stderr: format!("fix: rolled back all edits because {reason}\n"),
            exit_code: 1,
        };
    }
    let files: BTreeSet<&str> = outcome.plan.iter().map(|p| p.router.as_str()).collect();
    let drafts = outcome.plan.len();
    if outcome.applied {
        out.push_str(&format!(
            "applied {} routes in {} files; review {drafts} drafted routes marked `{}`, then run validate (it fails while any remain)\n",
            outcome.plan.len(),
            files.len(),
            DRAFT_MARKER.trim_end()
        ));
    } else {
        out.push_str(&format!(
            "{} routes drafted (dry run); rerun with --apply to write them\n",
            outcome.plan.len()
        ));
    }
    Rendered {
        stdout: out,
        stderr: String::new(),
        exit_code: 0,
    }
}

/// Lines (1-based) of `text` with a drafted question: a table cell or list entry that starts with [`DRAFT_MARKER`]
/// outside code and comments.
pub fn drafted_lines(text: &str) -> Vec<usize> {
    let marker = DRAFT_MARKER.trim_end();
    markdown_lines(text)
        .iter()
        .zip(text.lines())
        .enumerate()
        .filter(|(_, (row, raw))| {
            let line = row.text.trim_start();
            if raw.contains(DRAFT_LINK_COMMENT)
                && row.text.contains("](")
                && row.text == raw.replace(DRAFT_LINK_COMMENT, "")
            {
                return true;
            }
            if line.starts_with('|') {
                line.trim_matches('|')
                    .split('|')
                    .any(|cell| cell.trim().starts_with(marker))
            } else if let Some(entry) = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("+ "))
            {
                entry.trim_start().starts_with(marker)
                    || (entry.contains("](") && entry.contains(&format!(" {marker}")))
            } else {
                false
            }
        })
        .map(|(index, _)| index + 1)
        .collect()
}

/// Every drafted row in the documents at `rev` (or the working tree), as `(path, line)`.
pub fn drafted_rows(
    repo_root: &Path,
    rev: Option<&str>,
    config: &RepoConfig,
) -> Result<Vec<(String, usize)>, String> {
    let mut out = Vec::new();
    for (path, text) in read_documents(repo_root, rev, config)? {
        out.extend(
            drafted_lines(&text)
                .into_iter()
                .map(|line| (path.clone(), line)),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
