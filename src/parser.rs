//! Deterministic Markdown link, directive, table-guard, and manifest parser.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::config::{
    DEFAULT_CONFIG_FILE, ManifestRule, RepoConfig, matches_scope_pattern, parse_repo_config,
};
use crate::git_tree::{GitTree, IgnoreFiles};
use crate::guard::{DocRole, GuardExpr, ReadMode, guard_slug, parse_guard_dsl};
use crate::json_min::parse_json;
use crate::links::{link_destination, possible_definitions, undefined_references, wrapped};
use crate::tokens::{
    DocMetrics, MarkdownLine, in_spans, inline_code_spans, markdown_lines, parse_doc_metrics,
    reference_label, strip_md_links_and_code,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    Startup,
    JitDirective,
    RouteTable,
    RouteList,
    Manifest,
    CrossRef,
}

impl EdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::JitDirective => "jit_directive",
            Self::RouteTable => "route_table",
            Self::RouteList => "route_list",
            Self::Manifest => "manifest",
            Self::CrossRef => "cross_ref",
        }
    }

    pub fn is_strict_jit(self) -> bool {
        !matches!(self, Self::CrossRef)
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Startup => 0,
            Self::JitDirective => 1,
            Self::RouteTable => 2,
            Self::RouteList => 3,
            Self::Manifest => 4,
            Self::CrossRef => 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocNode {
    pub path: String,
    pub role: DocRole,
    pub explicit_role: Option<DocRole>,
    pub sealed_evidence: bool,
    pub intentionally_unrouted: bool,
    pub read_in_full: bool,
    pub metrics: DocMetrics,
    pub subsystem: String,
    /// Other tracked names of this file: symlinks to it, read as the same document.
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocEdge {
    pub id: usize,
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub guard: GuardExpr,
    pub read_mode: ReadMode,
    pub anchor: Option<String>,
    pub line: usize,
    pub context: String,
    pub source_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadTarget {
    pub from: String,
    pub line: usize,
    pub raw_target: String,
    pub resolved: String,
    pub reason: String,
    pub sealed_source: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseErrorNote {
    pub path: String,
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub path: String,
    pub source_kind: String,
    pub frontmatter_tokens: usize,
    pub body_tokens: usize,
    pub has_scripts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedCodeMention {
    pub source: String,
    pub line: usize,
    pub reference: String,
    pub candidates: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedRepo {
    pub repo_root: PathBuf,
    pub root_doc: String,
    pub config: RepoConfig,
    pub docs: BTreeMap<String, DocNode>,
    pub skills: Vec<SkillEntry>,
    pub edges: Vec<DocEdge>,
    pub dead_links: Vec<DeadTarget>,
    pub dead_anchors: Vec<DeadTarget>,
    pub directive_errors: Vec<ParseErrorNote>,
    /// Findings to review that do not fail `validate`.
    pub notes: Vec<String>,
    /// Documents named in a code span, with every place that names each, in reading order.
    pub code_mentions: BTreeMap<String, Vec<(String, usize, MentionForm)>>,
    pub unresolved_code_mentions: Vec<UnresolvedCodeMention>,
    /// Folders with no README or `index.md` that a code span names, with every document that names each.
    pub folder_mentions: BTreeMap<String, BTreeSet<String>>,
    /// Folders that hold documents and have no index of their own, with the documents that link the folder itself.
    pub folder_links: BTreeMap<String, BTreeSet<String>>,
}

/// How a code span names a document, from the strongest sign that its line points there to the weakest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MentionForm {
    /// The span is the file's path.
    File,
    /// The span is a folder, in a table row or list item.
    ListedFolder,
    /// The span is a folder in running text, where it more often says what a sentence covers than where to read.
    ProseFolder,
}

/// Whether a span after `before` names a kind of file, as in "just a `PLAN.md` file", rather than the one that exists.
fn follows_indefinite_article(before: &str) -> bool {
    before
        .split_whitespace()
        .next_back()
        .is_some_and(|word| word.eq_ignore_ascii_case("a") || word.eq_ignore_ascii_case("an"))
}

/// A table row or a list item. A bold or italic sentence also starts with `*`, and is neither.
fn is_row_or_item(trimmed: &str) -> bool {
    let number = trimmed.trim_start_matches(|c: char| c.is_ascii_digit());
    trimmed.starts_with('|')
        || ["- ", "* ", "+ "]
            .iter()
            .any(|bullet| trimmed.starts_with(bullet))
        || (number.len() < trimmed.len() && number.starts_with(". "))
}

/// Whether the folder span at `start` of a table row or list item is what the entry points to: it leads its cell or
/// item, or follows a label ("Guides: `ops/`"), another span or a word that sends the reader there. After other words,
/// as in "Store screenshots in `media/`", it is a place that the sentence is about.
fn points_to_folder(line: &str, start: usize) -> bool {
    let before = &line[..start];
    let cell = if line.trim_start().starts_with('|') {
        before.rsplit('|').next().unwrap_or(before)
    } else {
        before
            .trim_start()
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start_matches(['-', '*', '+', '.', ' '])
    };
    let cell = cell.trim_end_matches(['*', '_', '(', '[', ' ']).trim_end();
    let word = cell
        .rsplit(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    cell.is_empty()
        || cell.ends_with([':', '-', '–', '—', '→', '>', '=', '`'])
        || (cell.ends_with([',', '/', '+', '&']) || matches!(word.as_str(), "or" | "and"))
            && cell
                .trim_end_matches(|c: char| c.is_alphanumeric() || " ,/+&".contains(c))
                .ends_with('`')
        || matches!(
            word.as_str(),
            "see" | "read" | "open" | "consult" | "check" | "follow" | "browse"
        )
}

/// Whether `line` already links a file in the folder of `index`. A folder span on such a line says what the line
/// covers, and the link says where to read.
fn links_inside(repo_root: &Path, source: &str, line: &str, index: &str) -> bool {
    let Some((folder, _)) = index.rsplit_once('/') else {
        return false;
    };
    let prefix = format!("{folder}/");
    line.split("](").skip(1).any(|rest| {
        let target = rest.split([')', '#', ' ']).next().unwrap_or("");
        resolve_local_target(repo_root, source, target)
            .is_some_and(|found| found.rel_path.starts_with(&prefix))
    })
}

/// Whether the code span at `start` is a whole table cell of a README or `index.md` holding one word, the way a
/// folder table names its folders.
fn names_folder_in_cell(source: &str, line: &str, start: usize, named: &str) -> bool {
    let file = source.rsplit('/').next().unwrap_or(source);
    if !(file.eq_ignore_ascii_case("README.md") || file.eq_ignore_ascii_case("index.md"))
        || named.is_empty()
        || named.contains(['/', '.'])
    {
        return false;
    }
    let Some(&(_, end)) = inline_code_spans(line).iter().find(|span| span.0 == start) else {
        return false;
    };
    let after = line[end..].trim_start();
    line.trim_start().starts_with('|')
        && line[..start].trim_end().ends_with('|')
        && (after.is_empty() || after.starts_with('|'))
}

pub fn discover_tracked_markdown(repo_root: &Path) -> Result<BTreeSet<String>, String> {
    let cfg_path = repo_root.join(DEFAULT_CONFIG_FILE);
    let cfg = if cfg_path.is_file() {
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("failed to read `{}`: {e}", cfg_path.display()))?;
        parse_repo_config(&raw)?
    } else {
        RepoConfig::default()
    };
    discover_tracked_markdown_with_config(repo_root, &cfg)
}

pub fn discover_tracked_markdown_with_config(
    repo_root: &Path,
    config: &RepoConfig,
) -> Result<BTreeSet<String>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        // The file watcher is a program the repository's own settings can name.
        .args(["-c", "core.fsmonitor=false"])
        .args(["ls-files", "-z", "--", ":(icase)*.md"])
        .output()
        .map_err(|e| format!("failed to run git ls-files: {e}"))?;
    if out.status.success() {
        let mut set = BTreeSet::new();
        for entry in out
            .stdout
            .split(|&byte| byte == 0)
            .filter(|part| !part.is_empty())
        {
            let path = std::str::from_utf8(entry)
                .map_err(|_| "Markdown file path is not UTF-8".to_string())?;
            if !config.is_active_doc_path(path) {
                continue;
            }
            let on_disk = repo_root.join(path);
            if on_disk.is_file() {
                set.insert(path.to_owned());
            } else if on_disk.is_symlink() {
                eprintln!("note: skipped {path}: the link points to a file that does not exist");
            }
        }
        return Ok(set);
    }
    if repo_root.ancestors().any(|dir| dir.join(".git").exists()) {
        return Err(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut set = BTreeSet::new();
    walk_markdown_fallback(repo_root, repo_root, config, &mut set)?;
    Ok(set)
}

fn is_base_active_doc_path(path: &str) -> bool {
    !path.starts_with(".worktrees/")
        && !path.starts_with(".claude/")
        && !path.contains("/.worktrees/")
        && !path.starts_with(".local/")
        && !path.contains("/.local/")
        && !path.contains("node_modules/")
        // Third-party crates committed by `cargo vendor`, like `node_modules`.
        && !path.starts_with("crates/vendor/")
}

fn walk_markdown_fallback(
    root: &Path,
    dir: &Path,
    config: &RepoConfig,
    out: &mut BTreeSet<String>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(
            name.as_str(),
            ".git" | ".worktrees" | ".local" | "node_modules" | "target"
        ) {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|e| format!("file type {}: {e}", path.display()))?;
        if kind.is_dir() {
            walk_markdown_fallback(root, &path, config, out)?;
        } else if (kind.is_file() || (kind.is_symlink() && path.is_file()))
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if config.is_active_doc_path(&rel) {
                out.insert(rel);
            }
        }
    }
    Ok(())
}

enum RepoSource {
    Worktree {
        root: PathBuf,
        uninit_submodules: Vec<String>,
        /// Read when the first target is missing.
        ignored: std::cell::OnceCell<IgnoreFiles>,
    },
    GitRev(Box<GitTree>),
}

/// Where the MkDocs configuration of `doc` can be: in its folder or in one above it.
fn mkdocs_files(doc: &str) -> impl Iterator<Item = String> + '_ {
    let ends = doc.match_indices('/').map(|(at, _)| at + 1);
    std::iter::once(0)
        .chain(ends)
        .flat_map(|end| ["mkdocs.yml", "mkdocs.yaml"].map(|name| format!("{}{name}", &doc[..end])))
}

fn path_in_prefix_list(rel_path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|sm| {
        rel_path == sm
            || (rel_path.starts_with(sm) && rel_path.as_bytes().get(sm.len()) == Some(&b'/'))
    })
}

fn collect_uninitialized_submodules(root: &Path) -> Vec<String> {
    let mut candidates = BTreeSet::new();
    if let Ok(gitmodules) = fs::read_to_string(root.join(".gitmodules")) {
        for raw_line in gitmodules.lines() {
            let trimmed = raw_line.trim();
            if let Some(after_key) = trimmed.strip_prefix("path")
                && let Some(eq_rest) = after_key.trim_start().strip_prefix('=')
            {
                let path = eq_rest
                    .trim()
                    .trim_matches('"')
                    .trim_start_matches("./")
                    .trim_end_matches('/');
                if !path.is_empty() {
                    candidates.insert(path.to_string());
                }
            }
        }
    }
    if let Ok(output) = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--stage"])
        .output()
        && output.status.success()
    {
        for entry in output.stdout.split(|&b| b == 0) {
            if let Ok(text) = std::str::from_utf8(entry)
                && let Some((meta, path)) = text.split_once('\t')
                && meta.starts_with("160000 ")
            {
                let trimmed = path.trim_end_matches('/');
                if !trimmed.is_empty() {
                    candidates.insert(trimmed.to_string());
                }
            }
        }
    }
    candidates
        .into_iter()
        .filter(|sm| !root.join(sm).join(".git").exists())
        .collect()
}

impl RepoSource {
    fn worktree(root: PathBuf) -> Self {
        let uninit_submodules = collect_uninitialized_submodules(&root);
        Self::Worktree {
            root,
            uninit_submodules,
            ignored: Default::default(),
        }
    }

    /// Whether the target is there, or is a file that Git ignores and that each person may or may not have.
    fn repo_target_exists(&self, rel_path: &str) -> bool {
        match self {
            Self::Worktree {
                root,
                uninit_submodules,
                ignored,
            } => {
                root.join(rel_path).exists()
                    || path_in_prefix_list(rel_path, uninit_submodules)
                    || ignored
                        .get_or_init(|| IgnoreFiles::of_worktree(root))
                        .is_ignored(rel_path)
            }
            Self::GitRev(tree) => tree.target_exists(rel_path),
        }
    }

    /// Whether MkDocs builds the document with a plugin that answers `[text][name]` from the code or from headings
    /// anywhere on the site, so that a reference without a definition is no mistake.
    fn site_resolves_references(&self, doc: &str) -> bool {
        mkdocs_files(doc).any(|path| {
            self.read_optional_file(&path)
                .is_some_and(|text| text.contains("mkdocstrings") || text.contains("autorefs"))
        })
    }

    fn is_in_uninitialized_submodule(&self, rel_path: &str) -> bool {
        match self {
            Self::Worktree {
                uninit_submodules, ..
            } => path_in_prefix_list(rel_path, uninit_submodules),
            Self::GitRev(_) => false,
        }
    }

    fn read_optional_file(&self, rel_path: &str) -> Option<String> {
        match self {
            Self::Worktree { root, .. } => fs::read_to_string(root.join(rel_path)).ok(),
            Self::GitRev(tree) => tree.read_optional_string(rel_path),
        }
    }
}

/// Which tracked file stands for several names of one file: `root_doc` when it is one of them, else a real file
/// before a symlink, then by path.
fn alias_owner<'a>(group: &'a [(String, bool)], root_doc: Option<&str>) -> &'a str {
    group
        .iter()
        .min_by(|a, b| {
            (Some(a.0.as_str()) != root_doc, a.1, &a.0).cmp(&(
                Some(b.0.as_str()) != root_doc,
                b.1,
                &b.0,
            ))
        })
        .map_or("", |(path, _)| path.as_str())
}

/// Document texts by path, and each name left out of them with the document that stands for it.
pub type DocumentTexts = (BTreeMap<String, String>, BTreeMap<String, String>);

/// The documents with every other name of a file removed, and each removed name with the document that stands for it.
fn deduplicate_symlink_aliases<K: Ord>(entries: Vec<(String, String, K, bool)>) -> DocumentTexts {
    let mut groups: BTreeMap<K, Vec<(String, bool)>> = BTreeMap::new();
    let mut texts: BTreeMap<String, String> = BTreeMap::new();
    for (path, text, key, is_sym) in entries {
        groups.entry(key).or_default().push((path.clone(), is_sym));
        texts.insert(path, text);
    }
    let mut aliases = BTreeMap::new();
    for group in groups.into_values().filter(|group| group.len() > 1) {
        let owner = alias_owner(&group, None).to_string();
        for (path, _) in group.into_iter().filter(|(path, _)| *path != owner) {
            aliases.insert(path, owner.clone());
        }
    }
    texts.retain(|path, _| !aliases.contains_key(path));
    (texts, aliases)
}

/// The text of every active document and Cursor rule, at `rev` or in the working tree. A tracked file deleted from the
/// working tree is not a document there, and a symlink to another document is not a second one.
pub fn read_documents(
    repo_root: &Path,
    rev: Option<&str>,
    config: &RepoConfig,
) -> Result<BTreeMap<String, String>, String> {
    read_documents_with_aliases(repo_root, rev, config).map(|(docs, _)| docs)
}

/// `read_documents`, and each symlink it leaves out with the document that stands for it. A file replaced by a
/// symlink to another document reads as that document's text.
pub fn read_documents_with_aliases(
    repo_root: &Path,
    rev: Option<&str>,
    config: &RepoConfig,
) -> Result<DocumentTexts, String> {
    let is_rule = |path: &str| path.ends_with(".mdc") && config.is_active_doc_path(path);
    let Some(rev) = rev else {
        let mut paths = discover_tracked_markdown_with_config(repo_root, config)?;
        paths.extend(
            git_paths(repo_root, &["ls-files", "-z", "--", "*.mdc"])
                .into_iter()
                .filter(|p| is_rule(p)),
        );
        let mut entries = Vec::new();
        for path in paths
            .into_iter()
            .filter(|path| repo_root.join(path).is_file())
        {
            let abs = repo_root.join(&path);
            let text = fs::read(&abs)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .map_err(|e| format!("failed to read `{path}`: {e}"))?;
            let is_sym = fs::symlink_metadata(&abs).is_ok_and(|m| m.file_type().is_symlink());
            let canon = canonical_or_normalized(&abs);
            entries.push((path, text, canon, is_sym));
        }
        return Ok(deduplicate_symlink_aliases(entries));
    };
    let mut tree = GitTree::load(repo_root, rev, |p| config.is_active_doc_path(p), &[], &[])?;
    let rules: BTreeSet<String> =
        git_paths(repo_root, &["ls-tree", "-r", "-z", "--name-only", rev])
            .into_iter()
            .filter(|p| is_rule(p))
            .collect();
    tree.ensure_cached_paths(
        repo_root,
        &rules.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    let mut paths = tree.tracked_markdown(|p| config.is_active_doc_path(p));
    paths.extend(rules);
    let mut entries = Vec::new();
    for path in paths {
        let text = tree.read_to_string(&path)?;
        let is_sym = tree.is_symlink(&path);
        let canon = tree
            .resolve_repo_path(&path)
            .unwrap_or_else(|| normalize_rel(&path));
        entries.push((path, text, canon, is_sym));
    }
    Ok(deduplicate_symlink_aliases(entries))
}

/// Before-revision documents partitioned by current configuration.
#[derive(Debug, Clone, Default)]
pub struct PreserveBeforeDocs {
    pub docs: BTreeMap<String, String>,
    pub excluded_still_present: usize,
    pub excluded_deleted: Vec<String>,
}

/// Read `before_rev` documents for `preserve`: active documents under `current_config`, plus any
/// documents active under `before_config` that are now excluded by `current_config` AND deleted
/// at `after_rev` (or in the working tree when `after_rev` is `None`). Untouched newly-excluded
/// files are counted in `excluded_still_present` so scoping stays transparent.
pub fn read_preserve_before_documents(
    repo_root: &Path,
    before_rev: &str,
    after_rev: Option<&str>,
    before_config: &RepoConfig,
    current_config: &RepoConfig,
) -> Result<PreserveBeforeDocs, String> {
    let mut before_tree = GitTree::load(
        repo_root,
        before_rev,
        |p| current_config.is_active_doc_path(p),
        &[],
        &[],
    )?;
    let before_rules: BTreeSet<String> = git_paths(
        repo_root,
        &["ls-tree", "-r", "-z", "--name-only", before_rev],
    )
    .into_iter()
    .filter(|p| {
        p.ends_with(".mdc")
            && (before_config.is_active_doc_path(p) || current_config.is_active_doc_path(p))
    })
    .collect();
    let in_either =
        |p: &str| before_config.is_active_doc_path(p) || current_config.is_active_doc_path(p);
    let mut before_paths = before_tree.tracked_markdown(in_either);
    before_paths.extend(before_rules);

    let mut to_read = Vec::new();
    let mut newly_excluded = Vec::new();
    for path in before_paths {
        if current_config.is_active_doc_path(&path) {
            to_read.push(path);
        } else {
            newly_excluded.push(path);
        }
    }

    let mut excluded_still_present = 0usize;
    let mut excluded_deleted = Vec::new();
    if !newly_excluded.is_empty() {
        let after_tree = match after_rev {
            Some(rev) => Some(GitTree::load(repo_root, rev, |_| false, &[], &[])?),
            None => None,
        };
        for path in newly_excluded {
            let exists_after = match &after_tree {
                Some(tree) => tree.target_exists(&path),
                None => repo_root.join(&path).is_file(),
            };
            if exists_after {
                excluded_still_present += 1;
            } else {
                excluded_deleted.push(path.clone());
                to_read.push(path);
            }
        }
    }

    let extra_to_cache: Vec<&str> = to_read
        .iter()
        .filter(|p| p.ends_with(".mdc") || !current_config.is_active_doc_path(p))
        .map(String::as_str)
        .collect();
    if !extra_to_cache.is_empty() {
        before_tree.ensure_cached_paths(repo_root, &extra_to_cache)?;
    }

    let mut entries = Vec::new();
    for path in to_read {
        let text = before_tree.read_to_string(&path)?;
        let is_sym = before_tree.is_symlink(&path);
        let canon = before_tree
            .resolve_repo_path(&path)
            .unwrap_or_else(|| normalize_rel(&path));
        entries.push((path, text, canon, is_sym));
    }
    Ok(PreserveBeforeDocs {
        docs: deduplicate_symlink_aliases(entries).0,
        excluded_still_present,
        excluded_deleted,
    })
}

/// NUL-separated paths from a Git listing; none outside a Git repository.
pub(crate) fn git_paths(repo_root: &Path, args: &[&str]) -> Vec<String> {
    let listed = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .output();
    let stdout = listed
        .ok()
        .filter(|out| out.status.success())
        .map_or_else(Vec::new, |out| out.stdout);
    stdout
        .split(|&byte| byte == 0)
        .filter_map(|part| std::str::from_utf8(part).ok())
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The configuration named on the command line, or the repository's own.
/// What the configuration and the inventory leave out without saying so.
pub fn scope_notes(repo_root: &Path, rev: Option<&str>, config: &RepoConfig) -> Vec<String> {
    let files = match rev {
        Some(rev) => git_paths(repo_root, &["ls-tree", "-r", "-z", "--name-only", rev]),
        None => git_paths(repo_root, &["ls-files", "-z"]),
    };
    let mut notes = Vec::new();
    if files.is_empty() {
        return notes;
    }
    for (key, patterns) in [
        ("exclude_prefixes", &config.exclude_prefixes),
        ("unrouted_files", &config.unrouted_files),
        ("read_in_full_files", &config.read_in_full_files),
        ("read_only_files", &config.read_only_files),
        ("startup_files", &config.startup_files),
        ("sealed_prefixes", &config.sealed_prefixes),
        ("name_check_files", &config.name_check_files),
    ] {
        // Built-in defaults are not the owner's mistake.
        for pattern in patterns.iter().filter(|_| config.has_explicit_config) {
            let bare = pattern.trim().trim_start_matches('!');
            if !files.iter().any(|file| matches_scope_pattern(file, bare)) {
                notes.push(format!("{key}: `{pattern}` matches no tracked file"));
            }
        }
    }
    let rules = files
        .iter()
        .filter(|file| config.is_active_doc_path(file))
        .fold((0usize, 0usize), |(mdc, cursorrules), file| {
            (
                mdc + usize::from(file.ends_with(".mdc")),
                cursorrules + usize::from(file.ends_with(".cursorrules")),
            )
        });
    if rules.0 + rules.1 > 0 {
        notes.push(format!(
            "{} Cursor rule files are not checked by validate ({} .mdc, which inventory and preserve read; {} .cursorrules, which no command reads)",
            rules.0 + rules.1,
            rules.0,
            rules.1
        ));
    }
    let mdx = files
        .iter()
        .filter(|file| file.ends_with(".mdx") && config.is_active_doc_path(file))
        .count();
    if mdx > 0 {
        notes.push(format!("{mdx} .mdx files are not analyzed"));
    }
    notes
}

pub fn load_config(repo_root: &Path, explicit: Option<&Path>) -> Result<RepoConfig, String> {
    load_config_for_source(
        explicit,
        &RepoSource::Worktree {
            root: repo_root.to_path_buf(),
            uninit_submodules: Vec::new(),
            ignored: Default::default(),
        },
    )
}

/// The configuration named on the command line, or the repository's own at `rev`.
pub fn load_config_at_rev(
    repo_root: &Path,
    rev: &str,
    explicit: Option<&Path>,
) -> Result<RepoConfig, String> {
    if let Some(cfg_path) = explicit {
        let raw = fs::read_to_string(cfg_path)
            .map_err(|e| format!("failed to read config {}: {e}", cfg_path.display()))?;
        return parse_repo_config(&raw);
    }
    let tree = GitTree::load(repo_root, rev, |_| false, &[], &[DEFAULT_CONFIG_FILE])?;
    load_config_for_source(None, &RepoSource::GitRev(Box::new(tree)))
}

pub(crate) fn is_fixture_or_example_path(path: &str) -> bool {
    path.split('/').any(|seg| {
        matches!(
            seg,
            "fixtures"
                | "fixture"
                | "__fixtures__"
                | "testdata"
                | "snapshots"
                | "__snapshots__"
                | "mocks"
                | "__mocks__"
                | "golden"
                | "templates"
        )
    })
}

pub(crate) fn is_standard_skill_file(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    match segs.as_slice() {
        ["skills", dir, "SKILL.md"] => !dir.is_empty(),
        [root, "skills", dir, "SKILL.md"]
            if matches!(
                *root,
                // `.github/skills`: https://docs.github.com/en/copilot/concepts/agents/about-agent-skills
                ".agents" | ".codex" | ".claude" | ".gemini" | ".github" | ".qwen" | ".omp"
            ) =>
        {
            !dir.is_empty()
        }
        _ => false,
    }
}

/// Files inspected by the startup/nested instruction byte-limit check.
pub fn is_client_instruction_file(path: &str, root_doc: &str, config: &RepoConfig) -> bool {
    if path == root_doc || config.is_explicit_startup(path) || path.starts_with(".agents/rules/") {
        return true;
    }
    if is_fixture_or_example_path(path) {
        return false;
    }
    matches!(
        path.rsplit('/').next(),
        Some("AGENTS.md" | "AGENTS.override.md" | "CLAUDE.md" | "GEMINI.md" | "QWEN.md")
    )
}

/// Files that coding agents load by themselves: directory instruction files, explicit startup files, and active skills.
pub(crate) fn is_client_loaded(path: &str, root_doc: &str, config: &RepoConfig) -> bool {
    if path == root_doc || config.is_explicit_startup(path) {
        return true;
    }
    if is_fixture_or_example_path(path) {
        return false;
    }
    if is_standard_skill_file(path) {
        return true;
    }
    matches!(
        path.rsplit('/').next(),
        Some("AGENTS.md" | "AGENTS.override.md" | "CLAUDE.md" | "GEMINI.md" | "QWEN.md")
    ) || path == ".github/copilot-instructions.md"
}

/// A file beside the startup file that opens by importing it, such as `CODEX.md` holding `@AGENTS.md`: it was
/// written for a client to load.
fn is_import_shim(path: &str, root_doc: &str, content: Option<&String>) -> bool {
    !path.contains('/')
        && content
            .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
            .and_then(|line| line.trim().strip_prefix('@'))
            .is_some_and(|import| import.trim_start_matches("./") == root_doc)
}

/// What the route to a file says when the client loads it by itself, not because a document links to it.
const CLIENT_LOAD_CONTEXT: &str = " is loaded by the agent client";

pub(crate) fn implicit_client_load(edge: &DocEdge) -> bool {
    edge.kind == EdgeKind::Startup && edge.context.ends_with(CLIENT_LOAD_CONTEXT)
}

/// The documents, and the other names of each, that a link route from the startup file reaches. A nested instruction
/// file that only its folder's tasks load is not reached by that alone.
pub fn link_routed_docs(repo: &ParsedRepo) -> BTreeSet<String> {
    let mut reached = BTreeSet::from([repo.root_doc.clone()]);
    let mut queue = vec![repo.root_doc.as_str()];
    while let Some(from) = queue.pop() {
        for edge in repo
            .edges
            .iter()
            .filter(|edge| edge.from == from && !implicit_client_load(edge))
        {
            if reached.insert(edge.to.clone()) {
                queue.push(edge.to.as_str());
            }
        }
    }
    let aliases: Vec<String> = reached
        .iter()
        .filter_map(|path| repo.docs.get(path))
        .flat_map(|doc| doc.aliases.iter().cloned())
        .collect();
    reached.extend(aliases);
    reached
}

struct Import {
    line: usize,
    path: String,
    /// Alone on its line or explicitly relative, so a missing file is a defect and not a mention.
    certain: bool,
}

/// `@path` references outside code, which Claude Code and Gemini replace with the named file.
fn imports(content: &str) -> Vec<Import> {
    let mut out = Vec::new();
    for (index, row) in markdown_lines(content).into_iter().enumerate() {
        let text = row.text.as_str();
        let spans = inline_code_spans(text);
        for (at, _) in text.match_indices('@') {
            let opens = text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || c == '(');
            if !opens || in_spans(at, &spans) {
                continue;
            }
            let word = text[at + 1..].split_whitespace().next().unwrap_or("");
            let path = word.trim_end_matches(['.', ',', ';', ':', ')', '"', '\'']);
            if !path.ends_with(".md") || path.starts_with(['~', '/']) {
                continue;
            }
            let alone = text.trim().trim_start_matches("- ") == format!("@{path}");
            out.push(Import {
                line: index + 1,
                path: path.to_string(),
                certain: alone || path.starts_with("./") || path.starts_with("../"),
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn push_client_loads(
    repo_root: &Path,
    root_doc: &str,
    config: &RepoConfig,
    repo_source: &RepoSource,
    docs: &BTreeMap<String, DocNode>,
    contents: &BTreeMap<String, String>,
    edges: &mut Vec<DocEdge>,
    dead_links: &mut Vec<DeadTarget>,
    edge_id: &mut usize,
) {
    let mut add = |from: &str, to: &str, line: usize, context: String| {
        if to == root_doc || from == to || edges.iter().any(|e| e.from == from && e.to == to) {
            return;
        }
        *edge_id += 1;
        edges.push(DocEdge {
            id: *edge_id,
            from: from.to_string(),
            to: to.to_string(),
            kind: EdgeKind::Startup,
            guard: GuardExpr::True,
            read_mode: ReadMode::Full,
            anchor: None,
            line,
            context,
            source_file: None,
        });
    };
    let loaded = docs.iter().filter(|(path, doc)| {
        is_client_loaded(path, root_doc, config)
            || is_import_shim(path, root_doc, contents.get(*path))
            || doc
                .aliases
                .iter()
                .any(|alias| is_client_loaded(alias, root_doc, config))
    });
    for path in loaded.map(|(path, _)| path) {
        add(root_doc, path, 1, format!("{path}{CLIENT_LOAD_CONTEXT}"));
        for import in contents
            .get(path)
            .into_iter()
            .flat_map(|text| imports(text))
        {
            let target =
                resolve_local_target(repo_root, path, &import.path).map(|target| target.rel_path);
            let (resolved, reason) = match target {
                Some(target) if docs.contains_key(&target) => {
                    add(path, &target, import.line, format!("import of {target}"));
                    continue;
                }
                Some(target) if repo_source.repo_target_exists(&target) => continue,
                Some(target) => (target, "Imported file does not exist"),
                None => (import.path.clone(), "Import leaves the repository"),
            };
            if import.certain {
                dead_links.push(DeadTarget {
                    from: path.clone(),
                    line: import.line,
                    raw_target: format!("@{}", import.path),
                    resolved,
                    reason: reason.to_string(),
                    sealed_source: docs[path].sealed_evidence,
                });
            }
        }
    }
}

pub fn discover_tracked_markdown_at_rev(
    repo_root: &Path,
    rev: &str,
) -> Result<BTreeSet<String>, String> {
    Ok(markdown_tree(repo_root, rev)?.1)
}

fn markdown_tree(repo_root: &Path, rev: &str) -> Result<(GitTree, BTreeSet<String>), String> {
    let tree = GitTree::load(
        repo_root,
        rev,
        is_base_active_doc_path,
        &[],
        &[DEFAULT_CONFIG_FILE],
    )?;
    let cfg = match tree.read_optional_string(DEFAULT_CONFIG_FILE) {
        Some(raw) => parse_repo_config(&raw)?,
        None => RepoConfig::default(),
    };
    let docs = tree.tracked_markdown(|p| cfg.is_active_doc_path(p));
    Ok((tree, docs))
}

pub fn parse_repo(repo_root: &Path, root_doc: &str) -> Result<ParsedRepo, String> {
    parse_repo_with_skills(repo_root, root_doc, &[])
}

pub fn parse_repo_with_skills(
    repo_root: &Path,
    root_doc: &str,
    skill_dirs: &[PathBuf],
) -> Result<ParsedRepo, String> {
    parse_repo_with_options(repo_root, root_doc, skill_dirs, None)
}

pub fn parse_repo_with_options(
    repo_root: &Path,
    root_doc: &str,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
) -> Result<ParsedRepo, String> {
    parse_repo_with_source(
        repo_root,
        root_doc,
        skill_dirs,
        config_path,
        RepoSource::worktree(repo_root.to_path_buf()),
    )
}

pub fn parse_repo_at_rev(
    repo_root: &Path,
    rev: &str,
    root_doc: &str,
) -> Result<ParsedRepo, String> {
    parse_repo_at_rev_with_skills(repo_root, rev, root_doc, &[])
}

pub fn parse_repo_at_rev_with_skills(
    repo_root: &Path,
    rev: &str,
    root_doc: &str,
    skill_dirs: &[PathBuf],
) -> Result<ParsedRepo, String> {
    parse_repo_at_rev_with_options(repo_root, rev, root_doc, skill_dirs, None)
}

pub fn parse_repo_at_rev_with_options(
    repo_root: &Path,
    rev: &str,
    root_doc: &str,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
) -> Result<ParsedRepo, String> {
    let virtual_repo_root = canonical_or_normalized(repo_root);
    let abs_input_root = abs_lexical_root(repo_root, &virtual_repo_root);
    let ws_prefixes: Vec<String> = skill_dirs
        .iter()
        .filter_map(|raw| repo_relative_skill_prefix(raw, &virtual_repo_root, &abs_input_root))
        .collect();
    let tree = GitTree::load(
        repo_root,
        rev,
        is_base_active_doc_path,
        &ws_prefixes,
        &[DEFAULT_CONFIG_FILE],
    )?;
    parse_repo_with_source(
        repo_root,
        root_doc,
        skill_dirs,
        config_path,
        RepoSource::GitRev(Box::new(tree)),
    )
}

fn load_config_for_source(
    explicit_config: Option<&Path>,
    repo_source: &RepoSource,
) -> Result<RepoConfig, String> {
    if let Some(cfg_path) = explicit_config {
        let raw = fs::read_to_string(cfg_path)
            .map_err(|e| format!("failed to read config {}: {e}", cfg_path.display()))?;
        return parse_repo_config(&raw);
    }
    if let Some(raw) = repo_source.read_optional_file(DEFAULT_CONFIG_FILE) {
        return parse_repo_config(&raw);
    }
    Ok(RepoConfig::default())
}

fn parse_repo_with_source(
    repo_root: &Path,
    root_doc: &str,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
    mut repo_source: RepoSource,
) -> Result<ParsedRepo, String> {
    let config = load_config_for_source(config_path, &repo_source)?;
    if let RepoSource::GitRev(ref mut tree) = repo_source {
        // The tree was loaded before its configuration was read, so a folder that the configuration opts back in,
        // such as `.claude/`, has no contents yet.
        let inventoried = tree.tracked_markdown(|p| config.is_active_doc_path(p));
        let mut wanted: Vec<&str> = inventoried.iter().map(String::as_str).collect();
        wanted.extend(config.manifest_paths());
        let sites: BTreeSet<String> = inventoried
            .iter()
            .flat_map(|doc| mkdocs_files(doc))
            .filter(|path| tree.target_exists(path))
            .collect();
        wanted.extend(sites.iter().map(String::as_str));
        tree.ensure_cached_paths(repo_root, &wanted)?;
    }
    let tracked = match &repo_source {
        RepoSource::Worktree { .. } => discover_tracked_markdown_with_config(repo_root, &config)?,
        RepoSource::GitRev(tree) => tree.tracked_markdown(|p| config.is_active_doc_path(p)),
    };
    if !tracked.contains(root_doc) {
        return Err(format!(
            "Root document `{root_doc}` not found in tracked markdown files"
        ));
    }

    let virtual_repo_root = canonical_or_normalized(repo_root);
    let abs_input_root = abs_lexical_root(repo_root, &virtual_repo_root);

    let mut docs = BTreeMap::new();
    let mut contents = BTreeMap::new();
    let mut node_abs_paths = BTreeMap::new();
    let mut abs_to_node = BTreeMap::new();
    let mut paths_by_canon: BTreeMap<PathBuf, Vec<(String, bool)>> = BTreeMap::new();
    for path in &tracked {
        let (content, canon, is_sym) = match &repo_source {
            RepoSource::Worktree { .. } => {
                let abs = repo_root.join(path);
                let text = fs::read(&abs)
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .map_err(|e| format!("failed to read {}: {e}", abs.display()))?;
                let is_sym = fs::symlink_metadata(&abs).is_ok_and(|m| m.file_type().is_symlink());
                let canon = canonical_or_normalized(&abs);
                (text, canon, is_sym)
            }
            RepoSource::GitRev(tree) => {
                let text = tree.read_to_string(path)?;
                let is_sym = tree.is_symlink(path);
                let resolved_rel = tree
                    .resolve_repo_path(path)
                    .unwrap_or_else(|| normalize_rel(path));
                let canon = virtual_repo_root.join(resolved_rel);
                (text, canon, is_sym)
            }
        };
        let metrics = parse_doc_metrics(&content);
        let explicit_role = extract_explicit_role(&content);
        let role = explicit_role.unwrap_or_else(|| config.default_role(path, root_doc));
        let sealed_evidence = config.is_sealed_evidence(path);
        let intentionally_unrouted =
            config.is_unrouted(path) || has_marker_annotation(&content, "jit-unrouted");
        let read_in_full =
            config.is_read_in_full(path) || has_marker_annotation(&content, "jit-read-in-full");
        docs.insert(
            path.clone(),
            DocNode {
                path: path.clone(),
                role,
                explicit_role,
                sealed_evidence,
                intentionally_unrouted,
                read_in_full,
                metrics,
                subsystem: config.classify_subsystem(path),
                aliases: Vec::new(),
            },
        );
        contents.insert(path.clone(), content);
        abs_to_node.insert(canon.clone(), path.clone());
        paths_by_canon
            .entry(canon.clone())
            .or_default()
            .push((path.clone(), is_sym));
        node_abs_paths.insert(path.clone(), canon);
    }
    let mut notes = Vec::new();
    // A symlink to another document is that document under a second name: it is not a node of its own, and a link
    // to it, or a client loading it, reaches the file it names.
    for group in paths_by_canon.into_values().filter(|group| group.len() > 1) {
        let owner = alias_owner(&group, Some(root_doc)).to_string();
        if let Some(canon_abs) = node_abs_paths.get(&owner).cloned() {
            abs_to_node.insert(canon_abs, owner.clone());
        }
        for (alias_path, is_sym) in group.into_iter().filter(|(path, _)| *path != owner) {
            docs.remove(&alias_path);
            contents.remove(&alias_path);
            node_abs_paths.remove(&alias_path);
            let (link, file) = if is_sym {
                (&alias_path, &owner)
            } else {
                (&owner, &alias_path)
            };
            notes.push(format!(
                "{link} is a symlink to {file}: one document, counted and checked once as {owner}"
            ));
            if let Some(node) = docs.get_mut(&owner) {
                node.aliases.push(alias_path);
            }
        }
    }

    let mut skills = Vec::new();
    let mut edges = Vec::new();
    let mut dead_links = Vec::new();
    let mut dead_anchors = Vec::new();
    let mut directive_errors = Vec::new();
    let mut case_only_anchor_notes = Vec::new();
    let mut code_mentions = BTreeMap::new();
    let mut unresolved_code_mentions = Vec::new();
    let mut folder_mentions = BTreeMap::new();
    let mut folder_links: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unverified_links = 0usize;
    // Links from startup and hub files into a folder the inventory leaves out by default, by file and folder.
    let mut excluded_links: BTreeMap<(String, &'static str), BTreeSet<String>> = BTreeMap::new();
    let mut edge_id = 0usize;

    let skill_roots = collect_skill_roots_for_source(
        repo_root,
        &virtual_repo_root,
        &abs_input_root,
        skill_dirs,
        &repo_source,
    );
    for (skill_dir, virtual_prefix, source_kind) in &skill_roots {
        let loaded = match (&repo_source, source_kind.as_str()) {
            (RepoSource::GitRev(tree), "workspace") => {
                read_skill_dir_from_tree(tree, &virtual_repo_root, virtual_prefix)?
            }
            _ => read_skill_dir_from_fs(skill_dir)?,
        };
        ingest_skill_dir_entries(
            loaded,
            virtual_prefix,
            source_kind,
            root_doc,
            &mut docs,
            &mut contents,
            &mut node_abs_paths,
            &mut abs_to_node,
            &mut skills,
            &mut edges,
            &mut directive_errors,
            &mut edge_id,
        );
    }

    for (source, content) in &contents {
        let sealed_source = docs[source].sealed_evidence;
        let visible = markdown_lines(content);
        let ref_defs = collect_reference_definitions(&visible);
        let defined = possible_definitions(content);
        let headings: BTreeMap<_, _> = docs[source]
            .metrics
            .section_lines
            .iter()
            .map(|(slug, range)| (range.start, slug.as_str()))
            .collect();
        let mut current_heading = "top";
        let mut route_table_task = None;
        let mut unrecognized_table = None;

        let resolved_ctx = TargetResolveCtx {
            repo_root,
            virtual_repo_root: &virtual_repo_root,
            abs_input_root: &abs_input_root,
            repo_source: &repo_source,
            abs_to_node: &abs_to_node,
            skill_roots: &skill_roots,
        };
        for (line_idx, row) in visible.iter().enumerate() {
            let line_no = line_idx + 1;
            let line = row.text.as_str();
            let trimmed = line.trim_start();
            if !trimmed.contains('|') {
                route_table_task = None;
                unrecognized_table = None;
            } else if is_table_separator(trimmed) {
                let header = line_idx
                    .checked_sub(1)
                    .map_or("", |i| visible[i].text.trim());
                route_table_task = route_columns(header).map(|(task, _)| task);
                unrecognized_table = (matches!(docs[source].role, DocRole::Root | DocRole::Hub)
                    && header.contains('|')
                    && route_columns(header).is_none())
                .then_some((line_idx, header));
            }
            for (start, end) in inline_code_spans(line) {
                let named = line[start..end].trim_matches(['`', ' ']);
                let is_file = named.to_ascii_lowercase().ends_with(".md");
                let bare_folder = names_folder_in_cell(source, line, start, named);
                if already_linked_span(line, start, end)
                    || follows_indefinite_article(&line[..start])
                    || (!is_file && !named.ends_with('/') && !bare_folder)
                    || named.contains(char::is_whitespace)
                {
                    continue;
                }
                let candidates = code_span_targets(repo_root, &docs, source, line, start, named);
                if candidates.is_empty() && bare_folder {
                    continue;
                }
                if let [doc] = candidates.as_slice() {
                    if doc == source {
                        continue;
                    }
                    if let Some((header_line, header)) = unrecognized_table.take() {
                        notes.push(unrecognized_table_note(source, header_line, header));
                    }
                    let form = if is_file {
                        MentionForm::File
                    } else if is_row_or_item(trimmed)
                        && points_to_folder(line, start)
                        && !links_inside(repo_root, source, line, doc)
                    {
                        MentionForm::ListedFolder
                    } else {
                        MentionForm::ProseFolder
                    };
                    code_mentions
                        .entry(doc.clone())
                        .or_insert_with(Vec::new)
                        .push((source.clone(), line_no, form));
                } else if !candidates.is_empty() {
                    unresolved_code_mentions.push(UnresolvedCodeMention {
                        source: source.clone(),
                        line: line_no,
                        reference: named.to_string(),
                        candidates,
                    });
                } else {
                    // The paths the span can mean: from its own folder, or from the repository root.
                    let meant: Vec<String> = [source.as_str(), ""]
                        .iter()
                        .filter_map(|base| {
                            resolve_local_target(repo_root, base, named.trim_end_matches('/'))
                        })
                        .map(|target| target.rel_path)
                        .collect();
                    if named.ends_with('/') {
                        for folder in &meant {
                            let prefix = format!("{folder}/");
                            if docs.keys().any(|doc| doc.starts_with(&prefix)) {
                                folder_mentions
                                    .entry(folder.clone())
                                    .or_insert_with(BTreeSet::new)
                                    .insert(source.clone());
                            }
                        }
                    } else if !meant.iter().any(|path| {
                        !docs.contains_key(path) && repo_source.repo_target_exists(path)
                    }) {
                        // A path written from some other folder: offer the documents that end with it.
                        let suffix = format!("/{named}");
                        unresolved_code_mentions.push(UnresolvedCodeMention {
                            source: source.clone(),
                            line: line_no,
                            reference: named.to_string(),
                            candidates: docs
                                .keys()
                                .filter(|doc| *doc == named || doc.ends_with(&suffix))
                                .cloned()
                                .collect(),
                        });
                    }
                }
            }
            if let Some(heading) = headings.get(&line_no) {
                current_heading = heading;
            }

            // 1. Parse embedded `<!-- jit: ... -->` directives.
            if let Some(jit_res) = row.annotation.as_deref().and_then(parse_jit_directive) {
                match jit_res {
                    Ok(dir) => {
                        let resolved = resolve_local_target(repo_root, source, &dir.target);
                        if let Some(res) = resolved {
                            if docs.contains_key(&res.rel_path) {
                                if let Some(ref anch) = res.anchor
                                    && !docs[&res.rel_path]
                                        .metrics
                                        .anchors
                                        .iter()
                                        .any(|a| a.eq_ignore_ascii_case(anch))
                                {
                                    dead_anchors.push(DeadTarget {
                                        from: source.clone(),
                                        line: line_no,
                                        raw_target: dir.target.clone(),
                                        resolved: format!("{}#{anch}", res.rel_path),
                                        reason: format!("Missing anchor `#{anch}`"),
                                        sealed_source,
                                    });
                                } else {
                                    edge_id += 1;
                                    let anchor = res.anchor.clone().map(|anch| {
                                        canonical_anchor(
                                            &docs[&res.rel_path].metrics.anchors,
                                            anch,
                                            &mut case_only_anchor_notes,
                                            (source, line_no, &res.rel_path),
                                        )
                                    });
                                    let read_mode = match dir.mode.as_deref() {
                                        Some("head9") => ReadMode::Head9,
                                        _ => anchor
                                            .clone()
                                            .map(ReadMode::Section)
                                            .unwrap_or(ReadMode::Full),
                                    };
                                    edges.push(DocEdge {
                                        id: edge_id,
                                        from: source.clone(),
                                        to: res.rel_path,
                                        kind: EdgeKind::JitDirective,
                                        guard: dir.guard,
                                        read_mode,
                                        anchor,
                                        line: line_no,
                                        context: "jit-directive".to_string(),
                                        source_file: None,
                                    });
                                }
                            } else if !repo_source.repo_target_exists(&res.rel_path) {
                                dead_links.push(DeadTarget {
                                    from: source.clone(),
                                    line: line_no,
                                    raw_target: dir.target.clone(),
                                    resolved: res.rel_path,
                                    reason: "Target file does not exist".to_string(),
                                    sealed_source,
                                });
                            }
                        }
                    }
                    Err(msg) => directive_errors.push(ParseErrorNote {
                        path: source.clone(),
                        line: line_no,
                        message: msg,
                    }),
                }
            }

            // 2. Parse Markdown links on this line (outside inline code).
            let mut line_links = extract_inline_links(line);
            line_links.extend(extract_reference_links(line, &ref_defs));
            line_links.extend(extract_html_links(line));
            let mut undefined = undefined_references(line, &defined);
            if let Some((joined, length)) = wrapped(&visible, line_idx) {
                let wraps = |(start, end): (usize, usize)| start < length && end > length;
                line_links.extend(
                    extract_inline_links(&joined)
                        .into_iter()
                        .chain(extract_reference_links(&joined, &ref_defs))
                        .filter(|link| wraps(link.span) && !link.label.contains("](")),
                );
                undefined.extend(
                    undefined_references(&joined, &defined)
                        .into_iter()
                        .filter(|reference| wraps((reference.start, reference.end))),
                );
            }
            if !undefined.is_empty() && !repo_source.site_resolves_references(source) {
                dead_links.extend(undefined.into_iter().map(|reference| DeadTarget {
                    from: source.clone(),
                    line: line_no,
                    raw_target: reference.written,
                    resolved: format!("[{}]: (not defined)", reference.id),
                    reason: "The document defines no such reference".to_string(),
                    sealed_source,
                }));
            }
            let multiple_destinations = route_table_task.is_some()
                && line_links
                    .iter()
                    .filter_map(|link| resolve_local_target(repo_root, source, &link.target))
                    .filter(|target| {
                        target.rel_path != *source && docs.contains_key(&target.rel_path)
                    })
                    .map(|target| (target.rel_path, target.anchor))
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 1;
            let wrapped_bullet_parent = if (line.starts_with(' ') || line.starts_with('\t'))
                && !(trimmed.starts_with("- ") || trimmed.starts_with("* "))
                && matches!(docs[source].role, DocRole::Root | DocRole::Hub)
            {
                line_idx
                    .checked_sub(1)
                    .map(|prev_idx| visible[prev_idx].text.trim_start())
                    .filter(|prev| {
                        (prev.starts_with("- ") || prev.starts_with("* ")) && !prev.contains("](")
                    })
            } else {
                None
            };
            let is_bullet_route = matches!(docs[source].role, DocRole::Root | DocRole::Hub)
                && (trimmed.starts_with("- ")
                    || trimmed.starts_with("* ")
                    || wrapped_bullet_parent.is_some());

            for link in line_links {
                if let Some(anchor_only) = link.target.strip_prefix('#') {
                    let Some(anchor) = decode_percent_escapes(anchor_only.trim()) else {
                        continue;
                    };
                    if !anchor.is_empty()
                        && !is_github_line_anchor(&anchor)
                        && !docs[source]
                            .metrics
                            .anchors
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case(&anchor))
                    {
                        dead_anchors.push(DeadTarget {
                            from: source.clone(),
                            line: line_no,
                            raw_target: link.target,
                            resolved: format!("{source}#{anchor}"),
                            reason: format!("Missing internal anchor `#{anchor}`"),
                            sealed_source,
                        });
                    }
                    continue;
                }

                let Some(res) = resolve_edge_target(
                    &resolved_ctx,
                    source,
                    &node_abs_paths[source],
                    &link.target,
                ) else {
                    continue;
                };

                if docs.contains_key(&res.rel_path) {
                    if res.rel_path == *source {
                        if let Some(ref anch) = res.anchor
                            && !is_github_line_anchor(anch)
                            && !docs[source]
                                .metrics
                                .anchors
                                .iter()
                                .any(|a| a.eq_ignore_ascii_case(anch))
                        {
                            dead_anchors.push(DeadTarget {
                                from: source.clone(),
                                line: line_no,
                                raw_target: link.target,
                                resolved: format!("{}#{anch}", res.rel_path),
                                reason: format!("Missing anchor `#{anch}`"),
                                sealed_source,
                            });
                        }
                        continue;
                    }
                    if let Some(ref anch) = res.anchor
                        && !is_github_line_anchor(anch)
                        && !docs[&res.rel_path]
                            .metrics
                            .anchors
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case(anch))
                    {
                        dead_anchors.push(DeadTarget {
                            from: source.clone(),
                            line: line_no,
                            raw_target: link.target,
                            resolved: format!("{}#{anch}", res.rel_path),
                            reason: format!("Missing anchor `#{anch}`"),
                            sealed_source,
                        });
                        continue;
                    }
                    if let Some((header_line, header)) = unrecognized_table.take() {
                        notes.push(unrecognized_table_note(source, header_line, header));
                    }
                    let (kind, guard, ctx_label) = if let Some(task_column) = route_table_task {
                        let label = link.label.trim();
                        let task = table_cells(trimmed)
                            .nth(task_column)
                            .map(strip_md_links_and_code)
                            .unwrap_or_default();
                        let desc = if task.is_empty() || task == label {
                            label.to_string()
                        } else if multiple_destinations {
                            format!("{task} — {label}")
                        } else {
                            task
                        };
                        let slug = guard_slug(&desc);
                        (EdgeKind::RouteTable, GuardExpr::task(&slug, &desc), desc)
                    } else if is_bullet_route {
                        let bullet_line = wrapped_bullet_parent.unwrap_or(trimmed);
                        let desc = clean_routing_label(bullet_line, &link.label);
                        let slug = guard_slug(&desc);
                        (EdgeKind::RouteList, GuardExpr::topic(&slug, &desc), desc)
                    } else {
                        let label = clean_clause_label(current_heading, &link.label);
                        (
                            EdgeKind::CrossRef,
                            GuardExpr::cross_ref(current_heading, &label),
                            label,
                        )
                    };

                    let anchor = res.anchor.map(|anch| {
                        canonical_anchor(
                            &docs[&res.rel_path].metrics.anchors,
                            anch,
                            &mut case_only_anchor_notes,
                            (source, line_no, &res.rel_path),
                        )
                    });
                    let read_mode = match &anchor {
                        Some(anch) => ReadMode::Section(anch.clone()),
                        None => ReadMode::Full,
                    };
                    edge_id += 1;
                    edges.push(DocEdge {
                        id: edge_id,
                        from: source.clone(),
                        to: res.rel_path,
                        kind,
                        guard,
                        read_mode,
                        anchor,
                        line: line_no,
                        context: ctx_label,
                        source_file: None,
                    });
                } else {
                    // A site's link to `guide.md` as `guide`, when the inventory leaves that page out.
                    let excluded_page = Some(format!("{}.md", res.rel_path)).filter(|page| {
                        !config.is_active_doc_path(page) && repo_source.repo_target_exists(page)
                    });
                    let page = excluded_page.as_ref().unwrap_or(&res.rel_path);
                    // Validate non-markdown files (e.g. Cargo.toml, scripts, .json, .py, .ts).
                    let target_exists = match &res.disk_path {
                        Some(disk_path) if disk_path.exists() => true,
                        _ => {
                            repo_source.repo_target_exists(&res.rel_path)
                                || repo_source.repo_target_exists(&format!("{}.mdx", res.rel_path))
                                || excluded_page.is_some()
                        }
                    };
                    if target_exists && repo_source.is_in_uninitialized_submodule(&res.rel_path) {
                        unverified_links += 1;
                    }
                    let inside = format!("{}/", res.rel_path.trim_end_matches('/'));
                    if docs
                        .range(inside.clone()..)
                        .next()
                        .is_some_and(|(doc, _)| doc.starts_with(&inside))
                    {
                        folder_links
                            .entry(inside.trim_end_matches('/').to_string())
                            .or_default()
                            .insert(source.clone());
                    }
                    if target_exists
                        && page.ends_with(".md")
                        && !config.is_active_doc_path(page)
                        && let Some(folder) = RepoConfig::default_excluded_folder(page)
                        && (matches!(docs[source].role, DocRole::Root | DocRole::Hub)
                            || is_client_loaded(source, root_doc, &config))
                    {
                        excluded_links
                            .entry((source.clone(), folder))
                            .or_default()
                            .insert(page.clone());
                    }
                    if !target_exists {
                        dead_links.push(DeadTarget {
                            from: source.clone(),
                            line: line_no,
                            raw_target: link.target,
                            resolved: res.rel_path,
                            reason: "Target file does not exist".to_string(),
                            sealed_source,
                        });
                    }
                }
            }
        }
    }

    // 3. Parse structured JSON manifests declared in `.jit-doc-tree.toml` when present.
    for rule in &config.manifests {
        emit_manifest_rule_edges(
            rule,
            &repo_source,
            root_doc,
            &docs,
            &mut edges,
            &mut edge_id,
            &mut dead_links,
            &mut dead_anchors,
        );
    }

    // 4. Files the agent client loads without a link.
    push_client_loads(
        repo_root,
        root_doc,
        &config,
        &repo_source,
        &docs,
        &contents,
        &mut edges,
        &mut dead_links,
        &mut edge_id,
    );

    if unverified_links > 0 {
        notes.push(format!(
            "{unverified_links} links into uninitialized submodules were not checked; run `git submodule update --init` to check them"
        ));
    }
    for ((source, folder), docs_linked) in excluded_links {
        let count = docs_linked.len();
        notes.push(format!(
            "{source} links to {count} document{} under `{folder}`, which is left out by default, so {} not checked or routed; list `!{folder}**` in `exclude_prefixes` to include them",
            if count == 1 { "" } else { "s" },
            if count == 1 { "it is" } else { "they are" },
        ));
    }
    notes.extend(case_only_anchor_notes);

    skills.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    edges.sort_by(|a, b| {
        a.from
            .cmp(&b.from)
            .then_with(|| a.to.cmp(&b.to))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.id.cmp(&b.id))
    });
    dead_links.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.line.cmp(&b.line)));
    dead_anchors.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.line.cmp(&b.line)));

    let found = dead_anchors.len();
    dead_anchors.retain(|dead| {
        let page = dead.resolved.split('#').next().unwrap_or_default();
        !config.is_site_checked(page)
    });
    let left = found - dead_anchors.len();
    if left > 0 {
        notes.push(format!(
            "{left} anchor{} not found under GitHub's slug rules, into pages that `site_checked_anchors` leaves to the site's own check",
            if left == 1 { " was" } else { "s were" }
        ));
    }

    Ok(ParsedRepo {
        repo_root: repo_root.to_path_buf(),
        root_doc: root_doc.to_string(),
        config,
        docs,
        skills,
        edges,
        dead_links,
        dead_anchors,
        directive_errors,
        notes,
        code_mentions,
        unresolved_code_mentions,
        folder_mentions,
        folder_links,
    })
}

/// A code span that is already inside a Markdown link label is not a new navigation hint.
pub(crate) fn already_linked_span(line: &str, start: usize, end: usize) -> bool {
    line[..start].rfind('[').is_some_and(|open| {
        !line[open..start].contains(']')
            && line[end..]
                .split_once(']')
                .is_some_and(|(label, _)| !label.contains('['))
    })
}

/// Candidate destinations for a literal path. A row headed by `folder/` gives later bare filenames
/// the scope of that folder. A same-named file at repository root does not resolve a bare filename.
pub(crate) fn code_span_targets(
    repo_root: &Path,
    docs: &BTreeMap<String, DocNode>,
    source: &str,
    line: &str,
    start: usize,
    named: &str,
) -> Vec<String> {
    let mut named = named.replace('\\', "/");
    if names_folder_in_cell(source, line, start, &named) {
        named.push('/');
    }
    let row_folder = || {
        if named.contains('/') {
            return None;
        }
        let body = line.trim_start();
        let body = body.strip_prefix('|').unwrap_or(body);
        let (first, _) = body.split_once('|')?;
        let first = first.trim();
        let folder = first.strip_prefix('`')?.strip_suffix('`')?;
        let folder = folder.strip_suffix('/')?;
        let first_start = line.find(first)?;
        (start > first_start + first.len()).then_some(folder)
    };
    let names = if let Some(folder) = row_folder() {
        vec![(source, format!("{folder}/{named}"))]
    } else if named.contains('/')
        && !["./", "../", "/"]
            .iter()
            .any(|prefix| named.starts_with(prefix))
        && named.trim_end_matches('/').contains('/')
    {
        vec![(source, named.clone()), ("", named.clone())]
    } else {
        vec![(source, named.clone())]
    };
    let mut candidates = BTreeSet::new();
    for (source, path) in names {
        if let Some(folder) = path.strip_suffix('/') {
            // Its instructions are written for the reader this link serves, so they go before its other indexes.
            if let Some(target) =
                resolve_local_target(repo_root, source, &format!("{folder}/AGENTS.md"))
                && docs.contains_key(&target.rel_path)
            {
                candidates.insert(target.rel_path);
                continue;
            }
            for index in ["README.md", "index.md"] {
                if let Some(target) =
                    resolve_local_target(repo_root, source, &format!("{folder}/{index}"))
                    && docs.contains_key(&target.rel_path)
                {
                    candidates.insert(target.rel_path);
                }
            }
        } else if let Some(target) = resolve_local_target(repo_root, source, &path)
            && docs.contains_key(&target.rel_path)
        {
            candidates.insert(target.rel_path);
        }
    }
    candidates.into_iter().collect()
}

fn expand_manifest_template(
    tpl: &str,
    id: &str,
    name: &str,
    label: &str,
    topic: &str,
    question: &str,
    target: &str,
) -> String {
    tpl.replace("{id}", id)
        .replace("{name}", name)
        .replace("{label}", label)
        .replace("{topic}", topic)
        .replace("{question}", question)
        .replace("{target}", target)
}

fn build_manifest_guard(
    rule: &ManifestRule,
    id: &str,
    topic: &str,
    id_guard_label: &str,
    topic_guard_label: &str,
) -> GuardExpr {
    let id_guard = GuardExpr::eq(&rule.guard_key, id, id_guard_label);
    if let Some(ref topic_key) = rule.topic_guard_key {
        GuardExpr::and(vec![
            GuardExpr::eq(topic_key, topic, topic_guard_label),
            id_guard,
        ])
    } else {
        id_guard
    }
}

fn apply_manifest_target_prefix(file: &str, prefix: Option<&str>) -> String {
    let clean = normalize_rel(file);
    match prefix {
        Some(p) if !p.is_empty() => {
            let dir = p.trim_end_matches('/');
            if dir.is_empty() {
                return clean;
            }
            let with_slash = format!("{dir}/");
            if clean == dir || clean.starts_with(&with_slash) {
                clean
            } else {
                format!("{with_slash}{clean}")
            }
        }
        _ => clean,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_manifest_rule_edges(
    rule: &ManifestRule,
    repo_source: &RepoSource,
    root_doc: &str,
    docs: &BTreeMap<String, DocNode>,
    edges: &mut Vec<DocEdge>,
    edge_id: &mut usize,
    dead_links: &mut Vec<DeadTarget>,
    dead_anchors: &mut Vec<DeadTarget>,
) {
    let Some(raw) = repo_source.read_optional_file(&rule.path) else {
        return;
    };
    let Ok(val) = parse_json(&raw) else {
        return;
    };
    let Some(arr) = val.as_arr() else {
        return;
    };
    let source = rule
        .source_doc
        .as_deref()
        .filter(|doc| docs.contains_key(*doc))
        .unwrap_or(root_doc)
        .to_string();

    for entry in arr {
        let Some(id) = entry.get(&rule.id_field).and_then(|v| v.as_str()) else {
            continue;
        };
        let name = rule
            .name_field
            .as_deref()
            .and_then(|f| entry.get(f))
            .and_then(|v| v.as_str())
            .unwrap_or(id);
        let group = rule
            .group_field
            .as_deref()
            .and_then(|f| entry.get(f))
            .and_then(|v| v.as_str());
        let label = group.map_or_else(|| name.to_string(), |g| format!("{name} ({g})"));
        let topic = rule
            .topic_field
            .as_deref()
            .and_then(|f| entry.get(f))
            .and_then(|v| v.as_str())
            .unwrap_or(&rule.topic_default);
        let question = rule
            .question_field
            .as_deref()
            .and_then(|f| entry.get(f))
            .and_then(|v| v.as_str())
            .unwrap_or(topic);
        let topic_label = expand_manifest_template(
            &rule.topic_guard_label,
            id,
            name,
            &label,
            topic,
            question,
            "",
        );

        if let Some(ref tpl_target) = rule.template_target {
            let target_path =
                expand_manifest_template(tpl_target, id, name, &label, topic, question, "");
            if target_path != root_doc && docs.contains_key(&target_path) {
                let guard_label = expand_manifest_template(
                    &rule.template_guard_label,
                    id,
                    name,
                    &label,
                    topic,
                    question,
                    &target_path,
                );
                let context = expand_manifest_template(
                    &rule.template_context,
                    id,
                    name,
                    &label,
                    topic,
                    question,
                    &target_path,
                );
                *edge_id += 1;
                edges.push(DocEdge {
                    id: *edge_id,
                    from: source.clone(),
                    to: target_path,
                    kind: EdgeKind::Manifest,
                    guard: build_manifest_guard(rule, id, topic, &guard_label, &topic_label),
                    read_mode: ReadMode::Full,
                    anchor: None,
                    line: 1,
                    context,
                    source_file: Some(rule.path.clone()),
                });
            }
        }

        let Some(ref targets_field) = rule.targets_field else {
            continue;
        };
        let Some(targets) = entry.get(targets_field).and_then(|v| v.as_arr()) else {
            continue;
        };
        for target_val in targets {
            let Some(raw_rel) = target_val.as_str() else {
                continue;
            };
            if !rule.validate_targets {
                let normalized =
                    apply_manifest_target_prefix(raw_rel, rule.target_prefix.as_deref());
                if normalized != root_doc && docs.contains_key(&normalized) {
                    let guard_label = expand_manifest_template(
                        &rule.target_guard_label,
                        id,
                        name,
                        &label,
                        topic,
                        question,
                        &normalized,
                    );
                    let context = expand_manifest_template(
                        &rule.target_context,
                        id,
                        name,
                        &label,
                        topic,
                        question,
                        &normalized,
                    );
                    *edge_id += 1;
                    edges.push(DocEdge {
                        id: *edge_id,
                        from: source.clone(),
                        to: normalized,
                        kind: EdgeKind::Manifest,
                        guard: build_manifest_guard(rule, id, topic, &guard_label, &topic_label),
                        read_mode: ReadMode::Full,
                        anchor: None,
                        line: 1,
                        context,
                        source_file: Some(rule.path.clone()),
                    });
                }
                continue;
            }

            let (file, anchor) = raw_rel.split_once('#').unwrap_or((raw_rel, ""));
            if !file.ends_with(".md") || has_external_scheme(file) {
                continue;
            }
            let normalized = apply_manifest_target_prefix(file, rule.target_prefix.as_deref());
            if let Some(doc) = docs.get(&normalized) {
                if !anchor.is_empty() && !doc.metrics.anchors.iter().any(|a| a == anchor) {
                    dead_anchors.push(DeadTarget {
                        from: rule.path.clone(),
                        line: 1,
                        raw_target: raw_rel.to_string(),
                        resolved: format!("{normalized}#{anchor}"),
                        reason: format!("{} {id}: missing anchor `#{anchor}`", rule.error_label),
                        sealed_source: false,
                    });
                    continue;
                }
                let guard_label = expand_manifest_template(
                    &rule.target_guard_label,
                    id,
                    name,
                    &label,
                    topic,
                    question,
                    &normalized,
                );
                let context = expand_manifest_template(
                    &rule.target_context,
                    id,
                    name,
                    &label,
                    topic,
                    question,
                    &normalized,
                );
                *edge_id += 1;
                edges.push(DocEdge {
                    id: *edge_id,
                    from: source.clone(),
                    to: normalized,
                    kind: EdgeKind::Manifest,
                    guard: build_manifest_guard(rule, id, topic, &guard_label, &topic_label),
                    read_mode: if anchor.is_empty() {
                        ReadMode::Full
                    } else {
                        ReadMode::Section(anchor.to_string())
                    },
                    anchor: (!anchor.is_empty()).then(|| anchor.to_string()),
                    line: 1,
                    context,
                    source_file: Some(rule.path.clone()),
                });
            } else if !repo_source.repo_target_exists(&normalized) {
                dead_links.push(DeadTarget {
                    from: rule.path.clone(),
                    line: 1,
                    raw_target: raw_rel.to_string(),
                    resolved: normalized,
                    reason: format!(
                        "{} {id}: {} does not exist",
                        rule.error_label, rule.error_target_noun
                    ),
                    sealed_source: false,
                });
            }
        }
    }
}

fn has_marker_annotation(content: &str, marker: &str) -> bool {
    markdown_lines(content)
        .into_iter()
        .take(25)
        .filter_map(|row| row.annotation)
        .any(|trimmed| {
            trimmed
                .strip_prefix("<!--")
                .and_then(|rest| rest.strip_suffix("-->"))
                .is_some_and(|inner| inner.trim().eq_ignore_ascii_case(marker))
        })
}

pub(crate) fn extract_explicit_role(content: &str) -> Option<DocRole> {
    for row in markdown_lines(content).into_iter().take(25) {
        let Some(trimmed) = row.annotation else {
            continue;
        };
        if let Some(rest) = trimmed.strip_prefix("<!--")
            && let Some(inner) = rest.strip_suffix("-->")
            && let Some(val) = inner.trim().strip_prefix("jit-role:")
        {
            return DocRole::parse_role(val);
        }
    }
    None
}

struct JitDirective {
    target: String,
    mode: Option<String>,
    guard: GuardExpr,
}

fn parse_jit_directive(line: &str) -> Option<Result<JitDirective, String>> {
    let start = line.find("<!--")?;
    let end = line[start + 4..].find("-->")?;
    let inner = line[start + 4..start + 4 + end].trim();
    let body = inner.strip_prefix("jit:")?.trim();
    let attrs = match parse_kv_attrs(body) {
        Ok(a) => a,
        Err(e) => return Some(Err(e)),
    };
    let Some(target) = attrs.get("target").cloned() else {
        return Some(Err(
            "`<!-- jit: ... -->` directive missing `target=\"...\"`".to_string(),
        ));
    };
    let mode = attrs.get("mode").cloned();
    let guard = if let Some(when) = attrs.get("when") {
        match parse_guard_dsl(when) {
            Ok(g) => g,
            Err(e) => return Some(Err(e)),
        }
    } else {
        GuardExpr::True
    };
    Some(Ok(JitDirective {
        target,
        mode,
        guard,
    }))
}

fn parse_kv_attrs(s: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let k_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
        {
            i += 1;
        }
        let key = &s[k_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(format!("Expected `=` after directive attribute `{key}`"));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(format!("Expected quoted value for `{key}`"));
        }
        let quote = bytes[i];
        i += 1;
        let mut val = String::new();
        let mut closed = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                val.push(bytes[i + 1] as char);
                i += 2;
            } else if bytes[i] == quote {
                closed = true;
                i += 1;
                break;
            } else {
                let rest = &s[i..];
                let ch = rest.chars().next().ok_or("unexpected EOF in directive")?;
                val.push(ch);
                i += ch.len_utf8();
            }
        }
        if !closed {
            return Err(format!("Unterminated value for `{key}`"));
        }
        map.insert(key.to_string(), val);
    }
    Ok(map)
}

#[derive(Debug)]
struct RawLink {
    label: String,
    target: String,
    /// The bytes of the line that the link takes.
    span: (usize, usize),
}

fn collect_reference_definitions(lines: &[MarkdownLine]) -> BTreeMap<String, String> {
    let mut defs = BTreeMap::new();
    for (index, row) in lines.iter().enumerate() {
        let trimmed = row.text.trim_start_matches(['>', ' ', '\t']);
        if let Some(after_open) = trimmed.strip_prefix('[')
            && let Some(close) = after_open.find("]:")
        {
            let id = reference_label(&after_open[..close]);
            // `[^id]: text` defines a footnote, whose text is not a link destination.
            if id.starts_with('^') {
                continue;
            }
            // The destination can stand on the line below its label.
            let written = match after_open[close + 2..].trim() {
                "" => lines.get(index + 1).map_or("", |next| next.text.trim()),
                written => written,
            };
            if !id.is_empty()
                && let Some(target) = link_destination(written)
            {
                defs.entry(id).or_insert_with(|| target.to_string());
            }
        }
    }
    defs
}

fn extract_inline_links(line: &str) -> Vec<RawLink> {
    let mut out = Vec::new();
    let spans = inline_code_spans(line);
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'[' && !in_spans(i, &spans) {
            if i > 0 && bytes[i - 1] == b'!' {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            let mut bracket_depth = 1usize;
            while j < bytes.len() && bracket_depth > 0 {
                if bytes[j] == b'[' {
                    bracket_depth += 1;
                } else if bytes[j] == b']' {
                    bracket_depth -= 1;
                    if bracket_depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if bracket_depth == 0 && j + 1 < bytes.len() && bytes[j + 1] == b'(' {
                let label = &line[i + 1..j];
                let mut k = j + 2;
                let mut paren_depth = 1usize;
                while k < bytes.len() && paren_depth > 0 {
                    if bytes[k] == b'(' {
                        paren_depth += 1;
                    } else if bytes[k] == b')' {
                        paren_depth -= 1;
                        if paren_depth == 0 {
                            break;
                        }
                    }
                    k += 1;
                }
                if paren_depth == 0
                    && let Some(target) = link_destination(&line[j + 2..k])
                {
                    out.push(RawLink {
                        label: label.to_string(),
                        target: target.to_string(),
                        span: (i, k + 1),
                    });
                    i = k + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn extract_reference_links(line: &str, defs: &BTreeMap<String, String>) -> Vec<RawLink> {
    if defs.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let spans = inline_code_spans(line);
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'['
            && !in_spans(i, &spans)
            && !(i > 0 && bytes[i - 1] == b'!')
            && let Some(close1_rel) = line[i + 1..].find(']')
        {
            let close1 = i + 1 + close1_rel;
            let label = &line[i + 1..close1];
            if close1 + 1 < bytes.len()
                && bytes[close1 + 1] == b'['
                && let Some(close2_rel) = line[close1 + 2..].find(']')
            {
                let close2 = close1 + 2 + close2_rel;
                let id_raw = &line[close1 + 2..close2];
                let key = reference_label(if id_raw.trim().is_empty() {
                    label
                } else {
                    id_raw
                });
                if let Some(target) = defs.get(&key) {
                    out.push(RawLink {
                        label: label.to_string(),
                        target: target.clone(),
                        span: (i, close2 + 1),
                    });
                }
                i = close2 + 1;
                continue;
            }
            let next_byte = bytes.get(close1 + 1).copied();
            if !matches!(next_byte, Some(b'(' | b'[' | b':'))
                && let Some(target) = defs.get(&reference_label(label))
            {
                out.push(RawLink {
                    label: label.to_string(),
                    target: target.clone(),
                    span: (i, close1 + 1),
                });
                i = close1 + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn extract_html_links(line: &str) -> Vec<RawLink> {
    let mut out = Vec::new();
    let spans = inline_code_spans(line);
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<a") {
        let start = pos + rel;
        pos = start + 2;
        if in_spans(start, &spans)
            || !bytes
                .get(start + 2)
                .is_some_and(|b| b.is_ascii_whitespace())
        {
            continue;
        }
        let Some(gt_rel) = line[start..].find('>') else {
            break;
        };
        let gt = start + gt_rel;
        let attrs = &line[start + 2..gt];
        let attrs_lower = &lower[start + 2..gt];
        if let Some(href_rel) = attrs_lower.find("href=") {
            let val_raw = attrs[href_rel + 5..].trim_start();
            let href = if let Some(q) = val_raw.strip_prefix('"') {
                q.split('"').next().unwrap_or("").trim()
            } else if let Some(q) = val_raw.strip_prefix('\'') {
                q.split('\'').next().unwrap_or("").trim()
            } else {
                val_raw.split_whitespace().next().unwrap_or("").trim()
            };
            if !href.is_empty() {
                let text = line[gt + 1..]
                    .split_once('<')
                    .map(|(t, _)| t.trim())
                    .filter(|t| !t.is_empty())
                    .unwrap_or(href);
                out.push(RawLink {
                    label: text.to_string(),
                    target: href.to_string(),
                    span: (start, gt + 1),
                });
            }
        }
        pos = gt + 1;
    }
    out
}

struct ResolvedTarget {
    rel_path: String,
    anchor: Option<String>,
    disk_path: Option<PathBuf>,
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn canonical_or_normalized(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    lexical_normalize(path)
}

fn abs_lexical_root(repo_root: &Path, virtual_repo_root: &Path) -> PathBuf {
    if repo_root.is_absolute() {
        lexical_normalize(repo_root)
    } else {
        env::current_dir()
            .map(|cwd| lexical_normalize(&cwd.join(repo_root)))
            .unwrap_or_else(|_| virtual_repo_root.to_path_buf())
    }
}

fn repo_relative_skill_prefix(
    raw: &Path,
    virtual_repo_root: &Path,
    abs_input_root: &Path,
) -> Option<String> {
    let abs_raw = if raw.is_absolute() {
        lexical_normalize(raw)
    } else {
        env::current_dir()
            .map(|cwd| lexical_normalize(&cwd.join(raw)))
            .unwrap_or_else(|_| lexical_normalize(raw))
    };
    let rel = abs_raw
        .strip_prefix(virtual_repo_root)
        .or_else(|_| abs_raw.strip_prefix(abs_input_root))
        .ok()?;
    Some(normalize_rel(&rel.to_string_lossy()))
}

fn collect_skill_roots_for_source(
    repo_root: &Path,
    virtual_repo_root: &Path,
    abs_input_root: &Path,
    skill_dirs: &[PathBuf],
    repo_source: &RepoSource,
) -> Vec<(PathBuf, String, String)> {
    match repo_source {
        RepoSource::Worktree { .. } => collect_skill_roots(repo_root, skill_dirs),
        RepoSource::GitRev(tree) => {
            let mut seen = BTreeSet::new();
            let mut entries = Vec::new();
            let mut external_count = 0usize;

            for raw in skill_dirs {
                if let Some(rel_str) =
                    repo_relative_skill_prefix(raw, virtual_repo_root, abs_input_root)
                {
                    if !tree.dir_exists(&rel_str) {
                        continue;
                    }
                    let vdir = if rel_str.is_empty() {
                        virtual_repo_root.to_path_buf()
                    } else {
                        virtual_repo_root.join(&rel_str)
                    };
                    if seen.insert(vdir.clone()) {
                        entries.push((vdir, rel_str, "workspace".to_string()));
                    }
                } else {
                    if !raw.is_dir() {
                        continue;
                    }
                    let canon = canonical_or_normalized(raw);
                    if seen.insert(canon.clone()) {
                        external_count += 1;
                        entries.push((canon, String::new(), "global".to_string()));
                    }
                }
            }
            assign_global_skill_prefixes(&mut entries, external_count);
            entries
        }
    }
}

fn collect_skill_roots(repo_root: &Path, skill_dirs: &[PathBuf]) -> Vec<(PathBuf, String, String)> {
    let canon_repo = canonical_or_normalized(repo_root);
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    let mut external_count = 0usize;

    for raw in skill_dirs {
        if !raw.is_dir() {
            continue;
        }
        let canon = canonical_or_normalized(raw);
        if !seen.insert(canon.clone()) {
            continue;
        }
        if let Ok(rel) = canon.strip_prefix(&canon_repo) {
            let rel_str = normalize_rel(&rel.to_string_lossy());
            entries.push((canon, rel_str, "workspace".to_string()));
        } else {
            external_count += 1;
            entries.push((canon, String::new(), "global".to_string()));
        }
    }

    assign_global_skill_prefixes(&mut entries, external_count);
    entries
}

fn assign_global_skill_prefixes(entries: &mut [(PathBuf, String, String)], external_count: usize) {
    let mut used_prefixes = BTreeSet::new();
    for (dir, prefix, kind) in entries {
        if kind == "global" {
            let base = if external_count == 1 {
                "skills".to_string()
            } else {
                let label = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("external");
                format!("skills/{label}")
            };
            let mut candidate = base.clone();
            let mut idx = 2usize;
            while !used_prefixes.insert(candidate.clone()) {
                candidate = format!("{base}-{idx}");
                idx += 1;
            }
            *prefix = candidate;
        } else {
            used_prefixes.insert(prefix.clone());
        }
    }
}

struct LoadedSkillDir {
    shared_files: Vec<(String, String, PathBuf)>,
    skills: Vec<(String, String, PathBuf, bool)>,
}

fn read_skill_dir_from_fs(skill_dir: &Path) -> Result<LoadedSkillDir, String> {
    let mut subdirs = Vec::new();
    let mut shared = Vec::new();
    for entry in
        fs::read_dir(skill_dir).map_err(|e| format!("read_dir {}: {e}", skill_dir.display()))?
    {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            subdirs.push((name, path));
        } else if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
            shared.push((name, path));
        }
    }
    subdirs.sort_by(|a, b| a.0.cmp(&b.0));
    shared.sort_by(|a, b| a.0.cmp(&b.0));

    let mut shared_files = Vec::with_capacity(shared.len());
    for (name, file_path) in shared {
        let content = fs::read_to_string(&file_path)
            .map_err(|e| format!("failed to read {}: {e}", file_path.display()))?;
        let canon = canonical_or_normalized(&file_path);
        shared_files.push((name, content, canon));
    }

    let mut skills = Vec::new();
    for (dir_name, subdir) in subdirs {
        let skill_file = subdir.join("SKILL.md");
        if !skill_file.is_file() {
            continue;
        }
        let content = fs::read_to_string(&skill_file)
            .map_err(|e| format!("failed to read {}: {e}", skill_file.display()))?;
        let canon = canonical_or_normalized(&skill_file);
        let has_scripts = subdir.join("scripts").is_dir();
        skills.push((dir_name, content, canon, has_scripts));
    }

    Ok(LoadedSkillDir {
        shared_files,
        skills,
    })
}

fn read_skill_dir_from_tree(
    tree: &GitTree,
    virtual_repo_root: &Path,
    virtual_prefix: &str,
) -> Result<LoadedSkillDir, String> {
    let (subdirs, md_files) = tree.list_skill_dir_entries(virtual_prefix);
    let mut shared_files = Vec::with_capacity(md_files.len());
    for name in md_files {
        let rel = if virtual_prefix.is_empty() {
            name.clone()
        } else {
            format!("{virtual_prefix}/{name}")
        };
        let content = tree.read_to_string(&rel)?;
        let resolved = tree.resolve_repo_path(&rel).unwrap_or(rel);
        shared_files.push((name, content, virtual_repo_root.join(resolved)));
    }

    let mut skills = Vec::new();
    for dir_name in subdirs {
        let skill_rel = if virtual_prefix.is_empty() {
            format!("{dir_name}/SKILL.md")
        } else {
            format!("{virtual_prefix}/{dir_name}/SKILL.md")
        };
        if !tree.file_exists(&skill_rel) {
            continue;
        }
        let content = tree.read_to_string(&skill_rel)?;
        let resolved = tree
            .resolve_repo_path(&skill_rel)
            .unwrap_or_else(|| skill_rel.clone());
        let scripts_rel = if virtual_prefix.is_empty() {
            format!("{dir_name}/scripts")
        } else {
            format!("{virtual_prefix}/{dir_name}/scripts")
        };
        let has_scripts = tree.dir_exists(&scripts_rel);
        skills.push((
            dir_name,
            content,
            virtual_repo_root.join(resolved),
            has_scripts,
        ));
    }

    Ok(LoadedSkillDir {
        shared_files,
        skills,
    })
}

#[allow(clippy::too_many_arguments)]
fn ingest_skill_dir_entries(
    loaded: LoadedSkillDir,
    virtual_prefix: &str,
    source_kind: &str,
    root_doc: &str,
    docs: &mut BTreeMap<String, DocNode>,
    contents: &mut BTreeMap<String, String>,
    node_abs_paths: &mut BTreeMap<String, PathBuf>,
    abs_to_node: &mut BTreeMap<PathBuf, String>,
    skills: &mut Vec<SkillEntry>,
    edges: &mut Vec<DocEdge>,
    directive_errors: &mut Vec<ParseErrorNote>,
    edge_id: &mut usize,
) {
    for (name, content, canon) in loaded.shared_files {
        let vpath = format!("{virtual_prefix}/{name}");
        if docs.contains_key(&vpath) || abs_to_node.contains_key(&canon) {
            continue;
        }
        let metrics = parse_doc_metrics(&content);
        let explicit_role = extract_explicit_role(&content);
        let role = explicit_role.unwrap_or(DocRole::Reference);
        docs.insert(
            vpath.clone(),
            DocNode {
                path: vpath.clone(),
                role,
                explicit_role,
                sealed_evidence: false,
                intentionally_unrouted: false,
                read_in_full: false,
                metrics,
                subsystem: "Skills".to_string(),
                aliases: Vec::new(),
            },
        );
        contents.insert(vpath.clone(), content);
        abs_to_node.insert(canon.clone(), vpath.clone());
        node_abs_paths.insert(vpath, canon);
    }

    for (dir_name, content, canon, has_scripts) in loaded.skills {
        // A skill folder can be a link to one the repository tracks elsewhere. That document is the skill.
        let vpath = abs_to_node
            .get(&canon)
            .cloned()
            .unwrap_or_else(|| format!("{virtual_prefix}/{dir_name}/SKILL.md"));
        let metrics = parse_doc_metrics(&content);
        let explicit_role = extract_explicit_role(&content);
        let role = explicit_role.unwrap_or(DocRole::Guide);
        let fm = parse_skill_frontmatter(&content);
        let name = fm.name.clone().unwrap_or_else(|| dir_name.clone());
        let description = fm.description.clone().unwrap_or_default();
        if fm.name.is_none() || fm.description.is_none() {
            directive_errors.push(ParseErrorNote {
                path: vpath.clone(),
                line: 1,
                message: "Skill missing YAML frontmatter `name` or `description`".to_string(),
            });
        }
        for (line, message) in fm.errors {
            directive_errors.push(ParseErrorNote {
                path: vpath.clone(),
                line,
                message,
            });
        }
        let frontmatter_tokens = crate::tokens::estimate_tokens(&format!("{name}: {description}"));
        let body_tokens = metrics.full_tokens;

        if !docs.contains_key(&vpath) {
            docs.insert(
                vpath.clone(),
                DocNode {
                    path: vpath.clone(),
                    role,
                    explicit_role,
                    sealed_evidence: false,
                    intentionally_unrouted: false,
                    read_in_full: false,
                    metrics,
                    subsystem: "Skills".to_string(),
                    aliases: Vec::new(),
                },
            );
            contents.insert(vpath.clone(), content);
            abs_to_node.insert(canon.clone(), vpath.clone());
            node_abs_paths.insert(vpath.clone(), canon);
        }

        skills.push(SkillEntry {
            name: name.clone(),
            path: vpath.clone(),
            source_kind: source_kind.to_string(),
            frontmatter_tokens,
            body_tokens,
            has_scripts,
        });

        *edge_id += 1;
        edges.push(DocEdge {
            id: *edge_id,
            from: root_doc.to_string(),
            to: vpath,
            kind: EdgeKind::Manifest,
            guard: GuardExpr::eq("skill.name", &name, &format!("Skill {name}")),
            read_mode: ReadMode::Full,
            anchor: None,
            line: 1,
            context: if description.is_empty() {
                format!("Skill {name}")
            } else {
                description
            },
            source_file: None,
        });
    }
}

/// The `description` of a file's YAML frontmatter, which skills and agents write to say when to read the file.
pub(crate) fn frontmatter_description(content: &str) -> Option<String> {
    parse_skill_frontmatter(content).description
}

struct SkillFrontmatter {
    name: Option<String>,
    description: Option<String>,
    errors: Vec<(usize, String)>,
}

fn parse_skill_frontmatter(content: &str) -> SkillFrontmatter {
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return SkillFrontmatter {
            name: None,
            description: None,
            errors: Vec::new(),
        };
    }
    let mut fm_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            closed = true;
            break;
        }
        fm_lines.push(line);
    }
    if !closed {
        return SkillFrontmatter {
            name: None,
            description: None,
            errors: vec![(
                1,
                "Skill YAML frontmatter block is not closed by `---`".to_string(),
            )],
        };
    }

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut active_key: Option<&str> = None;
    let mut desc_parts: Vec<String> = Vec::new();
    let mut errors: Vec<(usize, String)> = Vec::new();
    let mut block_scalar_parent_indent: Option<usize> = None;

    for (idx, line) in fm_lines.into_iter().enumerate() {
        let line_no = idx + 2;
        if line.contains("---") {
            errors.push((
                line_no,
                "Skill YAML frontmatter contains embedded `---`, which truncates substring-based frontmatter splitters".to_string(),
            ));
        }
        if line
            .chars()
            .take_while(|c| c.is_whitespace())
            .any(|c| c == '\t')
        {
            errors.push((
                line_no,
                "Skill YAML frontmatter uses tab indentation, which YAML forbids".to_string(),
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.chars().take_while(|&c| c == ' ').count();
        if let Some(parent_indent) = block_scalar_parent_indent {
            if indent > parent_indent {
                if active_key == Some("description") {
                    desc_parts.push(trimmed.to_string());
                }
                continue;
            }
            block_scalar_parent_indent = None;
        }

        let mapping_entry = trimmed.split_once(':').and_then(|(raw_k, raw_v)| {
            let key = raw_k.trim();
            if !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                Some((key, raw_v.trim()))
            } else {
                None
            }
        });

        if let Some((key, val)) = mapping_entry {
            let is_block = matches!(val, "|" | ">" | "|-" | ">-" | "|+" | ">+");
            if is_block {
                block_scalar_parent_indent = Some(indent);
            } else if let Some(err_msg) = validate_yaml_scalar_value(val) {
                errors.push((line_no, err_msg.to_string()));
            }
            if indent == 0 {
                active_key = None;
                match key {
                    "name" => {
                        let clean = unquote_yaml_scalar(val);
                        if !clean.is_empty() {
                            name = Some(clean);
                        }
                        active_key = Some("name");
                    }
                    "description" => {
                        active_key = Some("description");
                        if !is_block && !val.is_empty() {
                            let clean = unquote_yaml_scalar(val);
                            if !clean.is_empty() {
                                desc_parts.push(clean);
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                active_key = None;
            }
        } else if indent > 0 && active_key == Some("description") {
            if let Some(err_msg) = validate_yaml_scalar_value(trimmed) {
                errors.push((line_no, err_msg.to_string()));
            }
            desc_parts.push(unquote_yaml_scalar(trimmed));
        } else if !trimmed.starts_with("- ") && trimmed != "-" {
            errors.push((
                line_no,
                "Skill YAML frontmatter line is not a valid `key: value` mapping entry".to_string(),
            ));
        }
    }

    if !desc_parts.is_empty() {
        description = Some(desc_parts.join(" "));
    }
    SkillFrontmatter {
        name,
        description,
        errors,
    }
}

fn validate_yaml_scalar_value(val: &str) -> Option<&'static str> {
    let trimmed = val.trim();
    if trimmed.is_empty()
        || matches!(trimmed, "|" | ">" | "|-" | ">-" | "|+" | ">+")
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('{') && trimmed.ends_with('}'))
    {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut chars = rest.chars();
        let mut closed = false;
        while let Some(c) = chars.next() {
            if c == '\\' {
                if chars.next().is_none() {
                    return Some(
                        "Skill YAML frontmatter double-quoted scalar ends with trailing backslash",
                    );
                }
            } else if c == '"' {
                closed = true;
                break;
            }
        }
        if !closed {
            return Some("Skill YAML frontmatter double-quoted scalar is unclosed");
        }
        let trailing = chars.as_str();
        let trailing_trimmed = trailing.trim_start();
        if !trailing_trimmed.is_empty()
            && !(trailing.starts_with(char::is_whitespace) && trailing_trimmed.starts_with('#'))
        {
            return Some(
                "Skill YAML frontmatter double-quoted scalar has unescaped inner quote or trailing text",
            );
        }
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('\'') {
        let mut chars = rest.chars().peekable();
        let mut closed = false;
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    let _ = chars.next();
                } else {
                    closed = true;
                    break;
                }
            }
        }
        if !closed {
            return Some("Skill YAML frontmatter single-quoted scalar is unclosed");
        }
        let trailing: String = chars.collect();
        let trailing_trimmed = trailing.trim_start();
        if !trailing_trimmed.is_empty()
            && !(trailing.starts_with(char::is_whitespace) && trailing_trimmed.starts_with('#'))
        {
            return Some(
                "Skill YAML frontmatter single-quoted scalar has unescaped inner quote or trailing text",
            );
        }
        return None;
    }
    if trimmed.starts_with('@') || trimmed.starts_with('`') {
        return Some(
            "Skill YAML frontmatter unquoted scalar starts with reserved YAML indicator `@` or `` ` ``; quote the value",
        );
    }
    let without_comment = match trimmed.find(" #") {
        Some(idx) => trimmed[..idx].trim_end(),
        None => trimmed,
    };
    if without_comment.contains(": ") || without_comment.ends_with(':') {
        return Some(
            "Skill YAML frontmatter unquoted scalar contains `: `; quote the value so YAML parsers do not treat it as a nested mapping",
        );
    }
    None
}

fn unquote_yaml_scalar(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        return trimmed[1..trimmed.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    trimmed.to_string()
}

fn normalize_candidate_in_rev(
    virtual_repo_root: &Path,
    abs_input_root: &Path,
    candidate_abs: &Path,
    tree: &GitTree,
    skill_roots: &[(PathBuf, String, String)],
) -> PathBuf {
    let lex = lexical_normalize(candidate_abs);
    if let Ok(rel) = lex
        .strip_prefix(virtual_repo_root)
        .or_else(|_| lex.strip_prefix(abs_input_root))
    {
        let rel_str = normalize_rel(&rel.to_string_lossy());
        if rel_str.is_empty() {
            return virtual_repo_root.to_path_buf();
        }
        if let Some(resolved_rel) = tree.resolve_repo_path(&rel_str) {
            return virtual_repo_root.join(resolved_rel);
        }
        return virtual_repo_root.join(rel_str);
    }
    if skill_roots.iter().any(|(_, _, kind)| kind == "global") {
        let canon = canonical_or_normalized(&lex);
        if skill_roots
            .iter()
            .any(|(dir, _, kind)| kind == "global" && canon.starts_with(dir))
        {
            return canon;
        }
    }
    lex
}

#[allow(clippy::too_many_arguments)]
struct TargetResolveCtx<'a> {
    repo_root: &'a Path,
    virtual_repo_root: &'a Path,
    abs_input_root: &'a Path,
    repo_source: &'a RepoSource,
    abs_to_node: &'a BTreeMap<PathBuf, String>,
    skill_roots: &'a [(PathBuf, String, String)],
}

fn folder_readme_candidate(
    normalized_abs: &Path,
    abs_to_node: &BTreeMap<PathBuf, String>,
) -> Option<PathBuf> {
    for name in ["README.md", "README.MD", "readme.md"] {
        let candidate = normalized_abs.join(name);
        if abs_to_node.contains_key(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn resolve_edge_target(
    ctx: &TargetResolveCtx<'_>,
    source_rel: &str,
    source_abs: &Path,
    raw_target: &str,
) -> Option<ResolvedTarget> {
    let repo_root = ctx.repo_root;
    let virtual_repo_root = ctx.virtual_repo_root;
    let abs_input_root = ctx.abs_input_root;
    let repo_source = ctx.repo_source;
    let abs_to_node = ctx.abs_to_node;
    let skill_roots = ctx.skill_roots;
    if has_external_scheme(raw_target)
        || is_non_file_pseudo_target(raw_target)
        || raw_target.contains('<')
        || raw_target.contains('>')
    {
        return None;
    }
    let (file_part_raw, anchor_part) = match raw_target.split_once('#') {
        Some((f, a)) => (
            f,
            Some(decode_percent_escapes(a.trim())?).filter(|s| !s.is_empty()),
        ),
        None => (raw_target, None),
    };
    let file_part = decode_percent_escapes(file_part_raw.split('?').next()?.trim())?;
    if file_part.is_empty() {
        return None;
    }

    let base_root = match repo_source {
        RepoSource::Worktree { .. } => repo_root,
        RepoSource::GitRev(_) => virtual_repo_root,
    };
    let candidate_abs = if file_part.starts_with('/') {
        let abs = PathBuf::from(&file_part);
        let root_rel = file_part.trim_start_matches('/');
        let root_joined = base_root.join(root_rel);
        let norm_abs = match repo_source {
            RepoSource::Worktree { .. } => canonical_or_normalized(&abs),
            RepoSource::GitRev(tree) => normalize_candidate_in_rev(
                virtual_repo_root,
                abs_input_root,
                &abs,
                tree,
                skill_roots,
            ),
        };
        if abs_to_node.contains_key(&norm_abs)
            || folder_readme_candidate(&norm_abs, abs_to_node).is_some()
        {
            abs
        } else {
            root_joined
        }
    } else {
        source_abs.parent().unwrap_or(base_root).join(&file_part)
    };
    let normalized_abs = match repo_source {
        RepoSource::Worktree { .. } => canonical_or_normalized(&candidate_abs),
        RepoSource::GitRev(tree) => normalize_candidate_in_rev(
            virtual_repo_root,
            abs_input_root,
            &candidate_abs,
            tree,
            skill_roots,
        ),
    };
    // Documentation sites link to `guide.md` as `guide`.
    let page_abs = normalized_abs
        .file_name()
        .map(|name| normalized_abs.with_file_name(format!("{}.md", name.to_string_lossy())));
    let normalized_abs = if abs_to_node.contains_key(&normalized_abs) {
        normalized_abs
    } else if let Some(readme_abs) = folder_readme_candidate(&normalized_abs, abs_to_node) {
        readme_abs
    } else {
        page_abs
            .filter(|page| abs_to_node.contains_key(page))
            .unwrap_or(normalized_abs)
    };
    if let Some(node_rel) = abs_to_node.get(&normalized_abs) {
        let disk_path = match repo_source {
            RepoSource::Worktree { .. } => Some(normalized_abs),
            RepoSource::GitRev(_) => None,
        };
        return Some(ResolvedTarget {
            rel_path: node_rel.clone(),
            anchor: anchor_part,
            disk_path,
        });
    }

    if file_part.starts_with('/') {
        let root_rel = normalize_rel(file_part.trim_start_matches('/'));
        if !root_rel.is_empty()
            && (repo_source.repo_target_exists(&root_rel)
                || repo_source.repo_target_exists(&format!("{root_rel}.mdx")))
        {
            return Some(ResolvedTarget {
                rel_path: root_rel,
                anchor: anchor_part,
                disk_path: match repo_source {
                    RepoSource::Worktree { .. } => Some(normalized_abs),
                    RepoSource::GitRev(_) => None,
                },
            });
        }
    }

    if !skill_roots.is_empty() {
        let global_only = matches!(repo_source, RepoSource::GitRev(_));
        let source_in_skills = skill_roots
            .iter()
            .filter(|(_, _, kind)| !global_only || kind == "global")
            .any(|(dir, prefix, kind)| {
                source_abs.starts_with(dir)
                    // The skill's folder can be a link to somewhere else on this machine.
                    || kind == "global"
                        && source_rel
                            .strip_prefix(prefix.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                        && !source_abs.starts_with(canonical_or_normalized(repo_root))
            });
        let target_in_skills = skill_roots
            .iter()
            .filter(|(_, _, kind)| !global_only || kind == "global")
            .any(|(dir, _, _)| normalized_abs.starts_with(dir));
        if (source_in_skills && !file_part.starts_with('/')) || target_in_skills {
            return Some(ResolvedTarget {
                rel_path: normalize_rel(&candidate_abs.to_string_lossy()),
                anchor: anchor_part,
                disk_path: Some(normalized_abs),
            });
        }
    }

    resolve_local_target(repo_root, source_rel, raw_target)
}

pub(crate) fn has_external_scheme(target: &str) -> bool {
    let before_delim = target
        .split(['/', '?', '#', ' ', '\t'])
        .next()
        .unwrap_or("");
    let Some((scheme, _)) = before_delim.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    scheme.len() >= 2
        && first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn is_non_file_pseudo_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.starts_with('-') && trimmed.contains('=') {
        return true;
    }
    let head = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    head.contains("::") && !trimmed.contains('/')
}

/// The heading slug an anchor names. A match that differs only in case adds a note for the link at
/// `(from, line, to)`; line anchors and unknown anchors pass through.
fn canonical_anchor(
    anchors: &[String],
    anchor: String,
    notes: &mut Vec<String>,
    (from, line, to): (&str, usize, &str),
) -> String {
    if anchors.contains(&anchor) {
        return anchor;
    }
    match anchors.iter().find(|a| a.eq_ignore_ascii_case(&anchor)) {
        Some(found) => {
            notes.push(format!(
                "{from}:{line}: `{to}#{anchor}` matches its heading only when case is ignored; some renderers do not"
            ));
            found.clone()
        }
        None => anchor,
    }
}

fn is_github_line_anchor(anchor: &str) -> bool {
    let Some(rest) = anchor.strip_prefix('L') else {
        return false;
    };
    if let Some((start, end)) = rest.split_once('-') {
        let end_digits = end.strip_prefix('L').unwrap_or(end);
        !start.is_empty()
            && start.bytes().all(|b| b.is_ascii_digit())
            && !end_digits.is_empty()
            && end_digits.bytes().all(|b| b.is_ascii_digit())
    } else {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
    }
}

fn decode_percent_escapes(value: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = (bytes.next()? as char).to_digit(16)?;
            let low = (bytes.next()? as char).to_digit(16)?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

fn resolve_local_target(
    repo_root: &Path,
    source_rel: &str,
    raw_target: &str,
) -> Option<ResolvedTarget> {
    if has_external_scheme(raw_target)
        || is_non_file_pseudo_target(raw_target)
        || raw_target.contains('<')
        || raw_target.contains('>')
    {
        return None;
    }
    let (file_part_raw, anchor_part) = match raw_target.split_once('#') {
        Some((f, a)) => (
            f,
            Some(decode_percent_escapes(a.trim())?).filter(|s| !s.is_empty()),
        ),
        None => (raw_target, None),
    };
    let file_part = decode_percent_escapes(file_part_raw.split('?').next()?.trim())?;
    if file_part.is_empty() {
        return None;
    }

    if file_part.starts_with('/') {
        let abs = Path::new(&file_part);
        if let Ok(rel) = abs.strip_prefix(repo_root) {
            return Some(ResolvedTarget {
                rel_path: normalize_rel(&rel.to_string_lossy()),
                anchor: anchor_part,
                disk_path: None,
            });
        }
        // Ignore external absolute host paths outside the repository root.
        return None;
    }

    let source_dir = Path::new(source_rel)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = source_dir.join(file_part);
    let mut stack: Vec<String> = Vec::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                // Escapes repository root (e.g., `../sibling-repo/...` or `../../AGENTS.md`).
                stack.pop()?;
            }
            Component::Normal(seg) => stack.push(seg.to_string_lossy().into_owned()),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if stack.is_empty() {
        return None;
    }
    Some(ResolvedTarget {
        rel_path: stack.join("/"),
        anchor: anchor_part,
        disk_path: None,
    })
}

fn normalize_rel(s: &str) -> String {
    s.replace('\\', "/").trim_start_matches("./").to_string()
}

pub(crate) fn table_cells(line: &str) -> impl Iterator<Item = &str> {
    line.trim().trim_matches('|').split('|').map(str::trim)
}

pub(crate) fn is_table_separator(line: &str) -> bool {
    line.contains('|')
        && table_cells(line).all(|cell| {
            let dashes = cell.trim_matches(':');
            !dashes.is_empty() && dashes.bytes().all(|byte| byte == b'-')
        })
}

/// Headers of a column that names something to read.
const READING_HEADERS: &[&str] = &[
    "read",
    "read first",
    "read next",
    "guide",
    "documentation",
    "docs",
    "doc",
    "destination",
    "staff entry",
    "local docs",
    "skill",
    "skills",
    "target",
];

/// Headers that also title plain inventories such as `| Path | Purpose |`.
const LOCATION_HEADERS: &[&str] = &[
    "path",
    "file",
    "link",
    "source",
    "entry",
    "reference",
    "where",
];

fn header_cells(header: &str) -> Vec<String> {
    table_cells(header)
        .map(|cell| {
            strip_md_links_and_code(cell)
                .to_ascii_lowercase()
                .trim_end_matches(['.', '…', ':', '?'])
                .trim()
                .to_string()
        })
        .collect()
}

/// A header that asks what the reader is doing, so its cells can choose a destination.
fn is_question_header(cell: &str) -> bool {
    matches!(
        cell,
        "task" | "question" | "for" | "topic" | "when" | "use for" | "read when" | "use when"
    ) || ["when ", "read when ", "use when ", "if you", "your change"]
        .iter()
        .any(|lead| cell.starts_with(lead))
}

fn is_reading_header(cell: &str) -> bool {
    !is_question_header(cell)
        && (READING_HEADERS.contains(&cell)
            || cell.split_whitespace().next_back().is_some_and(|word| {
                matches!(
                    word,
                    "reading" | "guide" | "guides" | "docs" | "documentation"
                )
            }))
}

/// A header that describes the row. It routes only beside a column that names something to read.
fn is_description_header(cell: &str) -> bool {
    matches!(cell, "purpose" | "directory" | "area" | "domain" | "scope")
}

/// The question and destination columns of a route table's header.
pub(crate) fn route_columns(header: &str) -> Option<(usize, usize)> {
    if !header.contains('|') {
        return None;
    }
    let cells = header_cells(header);
    let reading = cells.iter().position(|cell| is_reading_header(cell));
    if let Some(task) = cells.iter().position(|cell| is_question_header(cell)) {
        let location = || {
            cells
                .iter()
                .position(|c| LOCATION_HEADERS.contains(&c.as_str()))
        };
        return Some((task, reading.or_else(location)?));
    }
    Some((
        cells.iter().position(|cell| is_description_header(cell))?,
        reading?,
    ))
}

/// The note for a table in a startup or hub file that names documents but is not read as routes.
fn unrecognized_table_note(source: &str, header_line: usize, header: &str) -> String {
    format!(
        "{source}:{header_line}: the table `{}` names documents, but its header is not read as routes, so its rows count as prose links (not strict_jit); give it a question column (`Task`, `Question`, `When ...`) beside a reading column (`Read`, `Guide`, `Docs`) if it routes",
        header.trim()
    )
}

fn clean_routing_label(line: &str, fallback: &str) -> String {
    let stripped = line.trim_start_matches(['-', '*', ' ']);
    let clean = strip_md_links_and_code(stripped);
    if clean.is_empty() {
        fallback.trim().to_string()
    } else {
        clean
    }
}

fn clean_clause_label(heading: &str, link_label: &str) -> String {
    let h = heading.replace('-', " ");
    let l = strip_md_links_and_code(link_label);
    if h == "top" || h.is_empty() {
        l
    } else {
        format!("{h}: {l}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_inline_links_skips_code_and_images() {
        let line = "See `[skip](a.md)` and ![img](pic.png) and [Guide](docs/GUIDE.md#sec-1) here.";
        let links = extract_inline_links(line);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].label, "Guide");
        assert_eq!(links[0].target, "docs/GUIDE.md#sec-1");
    }

    #[test]
    fn test_parse_jit_directive() {
        let line = r#"<!-- jit: target="docs/DEPLOYMENT.md#rollback" mode="section" when="task.deploy && env == \"prod\"" -->"#;
        let d = parse_jit_directive(line).expect("directive").expect("ok");
        assert_eq!(d.target, "docs/DEPLOYMENT.md#rollback");
        assert_eq!(d.mode.as_deref(), Some("section"));
        assert!(d.guard.format_expr().contains("task.deploy"));
    }

    #[test]
    fn only_visible_links_and_standalone_directives_supply_routes() {
        let source = concat!(
            "<!-- Hidden\n",
            "[hidden](hidden.md)\n",
            "[link]: hidden.md\n",
            "--> [visible](visible.md)\n\n",
            "    [literal](literal.md)\n\n",
            "~~~md\n<!-- jit: target=\"fenced.md\" -->\n~~~\n",
            "`<!-- jit: target=\"inline.md\" -->`\n",
            "<!-- jit: target=\"routed.md\" -->\n",
            "[link]: reference.md\n"
        );
        let lines = markdown_lines(source);
        let refs = collect_reference_definitions(&lines);
        let inline: Vec<_> = lines
            .iter()
            .flat_map(|row| extract_inline_links(&row.text))
            .map(|link| link.target)
            .collect();
        let directives: Vec<_> = lines
            .iter()
            .filter_map(|row| row.annotation.as_deref().and_then(parse_jit_directive))
            .map(|route| route.expect("valid route").target)
            .collect();
        assert_eq!(inline, ["visible.md"]);
        assert_eq!(directives, ["routed.md"]);
        assert_eq!(refs.values().collect::<Vec<_>>(), &["reference.md"]);
    }

    #[test]
    fn markdown_url_parts_are_decoded_without_treating_data_as_delimiters() {
        let root = Path::new("/repo");
        let target = resolve_local_target(
            root,
            "docs/index.md",
            "Player%20Guide%23A.md?raw=1#caf%C3%A9",
        )
        .expect("encoded local destination");
        assert_eq!(target.rel_path, "docs/Player Guide#A.md");
        assert_eq!(target.anchor.as_deref(), Some("café"));
        assert!(resolve_local_target(root, "index.md", "%2E%2E/outside.md").is_none());
    }

    #[test]
    fn skips_external_uris_rustdoc_cli_flags_and_github_line_anchors() {
        let root = Path::new("/repo");
        for uri in [
            "irc://irc.libera.chat/ytdl",
            "stun:stun.l.google.com:19302",
            "jetbrains://idea",
        ] {
            assert!(has_external_scheme(uri), "{uri}");
            assert!(resolve_local_target(root, "README.md", uri).is_none());
        }
        assert!(resolve_local_target(root, "README.md", "crate::module::Item").is_none());
        assert!(resolve_local_target(root, "README.md", "-march=native").is_none());
        assert!(is_github_line_anchor("L42"));
        assert!(is_github_line_anchor("L10-L25"));
        assert!(!is_github_line_anchor("custom-heading"));

        let refs = collect_reference_definitions(&markdown_lines("[guide]: docs/GUIDE.MD"));
        let ref_links =
            extract_reference_links("See [guide] or <a href=\"docs/EXTRA.md\">Extra</a>.", &refs);
        assert_eq!(ref_links.len(), 1);
        assert_eq!(ref_links[0].target, "docs/GUIDE.MD");
        let html_links = extract_html_links("See <a href=\"docs/EXTRA.md#sec\">Extra</a>.");
        assert_eq!(html_links.len(), 1);
        assert_eq!(html_links[0].target, "docs/EXTRA.md#sec");
    }

    #[test]
    fn parser_supports_expanded_headers_qwen_omp_skills_wrapped_bullets_case_anchors_and_tests_docs()
     {
        assert_ne!(route_columns("| Directory | Local docs |"), None);
        assert_ne!(route_columns("| Area | Skill |"), None);
        assert_ne!(route_columns("| Domain | Target |"), None);
        assert_ne!(route_columns("| Scope | Guide |"), None);

        assert!(is_standard_skill_file(".qwen/skills/foo/SKILL.md"));
        assert!(is_standard_skill_file(".omp/skills/bar/SKILL.md"));
        assert!(!is_fixture_or_example_path("test/AGENTS.md"));
        assert!(!is_fixture_or_example_path("tests/CLAUDE.md"));
        assert!(!is_fixture_or_example_path("examples/AGENTS.md"));
        assert!(is_fixture_or_example_path("tests/fixtures/AGENTS.md"));
        assert!(is_fixture_or_example_path("__snapshots__/foo.md"));

        let root = std::env::temp_dir().join(format!(
            "jit_parser_upgrade_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::create_dir_all(root.join("test")).unwrap();
        fs::write(
            root.join("AGENTS.md"),
            "# Root\n\n- **Wrapped Auth**\n  [docs/auth.md](docs/auth.md#Overview)\n\nSee [Missing import test](test/CLAUDE.md).\n",
        )
        .unwrap();
        fs::write(root.join("docs/auth.md"), "## Overview\nDetails.\n").unwrap();
        fs::write(root.join("test/CLAUDE.md"), "@missing.md\n").unwrap();
        fs::write(root.join(".gitmodules"), "[submodule \"vendor/sub\"]\n\tpath = vendor/sub\n\turl = https://example.com/sub.git\n").unwrap();
        fs::write(
            root.join("docs/sublink.md"),
            "<!-- jit-unrouted -->\nSee [Sub doc](../vendor/sub/README.md).\n",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("AGENTS.md", root.join("CLAUDE.md")).unwrap();
        // Track the files in a repository of its own: a temp dir inside another checkout would
        // otherwise list nothing, since the enclosing repository does not track these files.
        for args in [&["init", "-q"][..], &["add", "-A"][..]] {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        }

        let parsed = parse_repo(&root, "AGENTS.md").unwrap();
        assert!(parsed.dead_anchors.is_empty(), "{:?}", parsed.dead_anchors);
        assert!(
            parsed.edges.iter().any(|e| e.from == "AGENTS.md"
                && e.to == "docs/auth.md"
                && e.kind == EdgeKind::RouteList),
            "{:?}",
            parsed.edges
        );
        assert!(
            parsed
                .dead_links
                .iter()
                .any(|d| d.from == "test/CLAUDE.md" && d.raw_target == "@missing.md"),
            "{:?}",
            parsed.dead_links
        );
        assert!(
            !parsed
                .dead_links
                .iter()
                .any(|d| d.from == "docs/sublink.md"),
            "{:?}",
            parsed.dead_links
        );
        #[cfg(unix)]
        {
            assert!(!parsed.docs.contains_key("CLAUDE.md"));
            assert_eq!(parsed.docs["AGENTS.md"].aliases, ["CLAUDE.md"]);
            let docs_map = read_documents(&root, None, &RepoConfig::default()).unwrap();
            assert!(docs_map.contains_key("AGENTS.md"));
            assert!(!docs_map.contains_key("CLAUDE.md"));
        }
        let _ = fs::remove_dir_all(&root);
    }
}
