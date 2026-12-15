//! Deterministic Markdown link, directive, table-guard, and manifest parser.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::config::{DEFAULT_CONFIG_FILE, ManifestRule, RepoConfig, parse_repo_config};
use crate::git_tree::GitTree;
use crate::guard::{DocRole, GuardExpr, ReadMode, guard_slug, parse_guard_dsl};
use crate::json_min::parse_json;
use crate::tokens::{
    DocMetrics, MarkdownLine, in_spans, inline_code_spans, markdown_lines, parse_doc_metrics,
    strip_md_links_and_code,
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
    pub metrics: DocMetrics,
    pub subsystem: String,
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
        .args(["ls-files", "-z", "--", "*.md"])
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
            ".git" | ".worktrees" | ".local" | "node_modules" | "target" | ".claude"
        ) {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|e| format!("file type {}: {e}", path.display()))?;
        if kind.is_dir() {
            walk_markdown_fallback(root, &path, config, out)?;
        } else if kind.is_file()
            && path.extension().and_then(|s| s.to_str()) == Some("md")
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
    Worktree(PathBuf),
    GitRev(Box<GitTree>),
}

impl RepoSource {
    fn repo_target_exists(&self, rel_path: &str) -> bool {
        match self {
            Self::Worktree(root) => root.join(rel_path).exists(),
            Self::GitRev(tree) => tree.target_exists(rel_path),
        }
    }

    fn read_optional_file(&self, rel_path: &str) -> Option<String> {
        match self {
            Self::Worktree(root) => fs::read_to_string(root.join(rel_path)).ok(),
            Self::GitRev(tree) => tree.read_optional_string(rel_path),
        }
    }
}

/// The text of every active document and Cursor rule, at `rev` or in the working tree. A tracked file deleted from the
/// working tree is not a document there.
pub fn read_documents(
    repo_root: &Path,
    rev: Option<&str>,
    config: &RepoConfig,
) -> Result<BTreeMap<String, String>, String> {
    let is_rule = |path: &str| path.ends_with(".mdc") && config.is_active_doc_path(path);
    let Some(rev) = rev else {
        let mut paths = discover_tracked_markdown_with_config(repo_root, config)?;
        paths.extend(
            git_paths(repo_root, &["ls-files", "-z", "--", "*.mdc"])
                .into_iter()
                .filter(|p| is_rule(p)),
        );
        return paths
            .into_iter()
            .filter(|path| repo_root.join(path).is_file())
            .map(|path| {
                let text = fs::read(repo_root.join(&path))
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .map_err(|e| format!("failed to read `{path}`: {e}"))?;
                Ok((path, text))
            })
            .collect();
    };
    let mut tree = GitTree::load(repo_root, rev, is_base_active_doc_path, &[], &[])?;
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
    paths
        .into_iter()
        .map(|path| Ok((path.clone(), tree.read_to_string(&path)?)))
        .collect()
}

/// NUL-separated paths from a Git listing; none outside a Git repository.
fn git_paths(repo_root: &Path, args: &[&str]) -> Vec<String> {
    let listed = Command::new("git")
        .arg("-C")
        .arg(repo_root)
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
pub fn load_config(repo_root: &Path, explicit: Option<&Path>) -> Result<RepoConfig, String> {
    load_config_for_source(explicit, &RepoSource::Worktree(repo_root.to_path_buf()))
}

/// Files that coding agents load by themselves: a directory's instructions when work starts there, and skills.
fn is_client_loaded(path: &str) -> bool {
    matches!(
        path.rsplit('/').next(),
        Some("AGENTS.md" | "CLAUDE.md" | "GEMINI.md" | "SKILL.md")
    )
}

/// `@path` lines, which Claude Code and Gemini replace with the named file. Returns (line, path as written).
fn imports(content: &str) -> impl Iterator<Item = (usize, &str)> {
    content.lines().enumerate().filter_map(|(index, line)| {
        let line = line.trim().trim_start_matches("- ");
        let path = line.strip_prefix('@')?;
        (path.ends_with(".md") && !path.contains(char::is_whitespace)).then_some((index + 1, path))
    })
}

fn push_client_loads(
    root_doc: &str,
    docs: &BTreeMap<String, DocNode>,
    contents: &BTreeMap<String, String>,
    edges: &mut Vec<DocEdge>,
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
    for path in docs.keys().filter(|path| is_client_loaded(path)) {
        add(
            root_doc,
            path,
            1,
            format!("{path} is loaded by the agent client"),
        );
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        for (line, target) in contents
            .get(path)
            .into_iter()
            .flat_map(|text| imports(text))
        {
            let target = normalize_rel(&format!("{folder}/{target}"));
            let target = target.trim_start_matches('/');
            if docs.contains_key(target) {
                add(path, target, line, format!("import of {target}"));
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
        RepoSource::Worktree(repo_root.to_path_buf()),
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
        let manifest_paths = config.manifest_paths();
        if !manifest_paths.is_empty() {
            tree.ensure_cached_paths(repo_root, &manifest_paths)?;
        }
    }
    let tracked = match &repo_source {
        RepoSource::Worktree(_) => discover_tracked_markdown_with_config(repo_root, &config)?,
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
    for path in &tracked {
        let (content, canon) = match &repo_source {
            RepoSource::Worktree(_) => {
                let abs = repo_root.join(path);
                let text = fs::read(&abs)
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .map_err(|e| format!("failed to read {}: {e}", abs.display()))?;
                let canon = canonical_or_normalized(&abs);
                (text, canon)
            }
            RepoSource::GitRev(tree) => {
                let text = tree.read_to_string(path)?;
                let resolved_rel = tree
                    .resolve_repo_path(path)
                    .unwrap_or_else(|| normalize_rel(path));
                let canon = virtual_repo_root.join(resolved_rel);
                (text, canon)
            }
        };
        let metrics = parse_doc_metrics(&content);
        let explicit_role = extract_explicit_role(&content);
        let role = explicit_role.unwrap_or_else(|| config.default_role(path, root_doc));
        let sealed_evidence = config.is_sealed_evidence(path);
        docs.insert(
            path.clone(),
            DocNode {
                path: path.clone(),
                role,
                explicit_role,
                sealed_evidence,
                metrics,
                subsystem: config.classify_subsystem(path),
            },
        );
        contents.insert(path.clone(), content);
        abs_to_node.insert(canon.clone(), path.clone());
        node_abs_paths.insert(path.clone(), canon);
    }

    let mut skills = Vec::new();
    let mut edges = Vec::new();
    let mut dead_links = Vec::new();
    let mut dead_anchors = Vec::new();
    let mut directive_errors = Vec::new();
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
        let headings: BTreeMap<_, _> = docs[source]
            .metrics
            .section_lines
            .iter()
            .map(|(slug, range)| (range.start, slug.as_str()))
            .collect();
        let mut current_heading = "top";
        let mut route_table_task = None;

        for (line_idx, row) in visible.iter().enumerate() {
            let line_no = line_idx + 1;
            let line = row.text.as_str();
            let trimmed = line.trim_start();
            if !trimmed.contains('|') {
                route_table_task = None;
            } else if is_table_separator(trimmed) {
                route_table_task = line_idx
                    .checked_sub(1)
                    .and_then(|previous| route_task_column(&visible[previous].text));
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
                                        .any(|a| a == anch)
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
                                    let read_mode = match dir.mode.as_deref() {
                                        Some("head9") => ReadMode::Head9,
                                        Some("section") => res
                                            .anchor
                                            .clone()
                                            .map(ReadMode::Section)
                                            .unwrap_or(ReadMode::Full),
                                        _ => res
                                            .anchor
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
                                        anchor: res.anchor,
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
            let is_bullet_route = (trimmed.starts_with("- ") || trimmed.starts_with("* "))
                && matches!(docs[source].role, DocRole::Root | DocRole::Hub);

            for link in line_links {
                if let Some(anchor_only) = link.target.strip_prefix('#') {
                    let Some(anchor) = decode_percent_escapes(anchor_only.trim()) else {
                        continue;
                    };
                    if !anchor.is_empty()
                        && !docs[source].metrics.anchors.iter().any(|a| a == &anchor)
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
                    repo_root,
                    &virtual_repo_root,
                    &abs_input_root,
                    &repo_source,
                    source,
                    &node_abs_paths[source],
                    &link.target,
                    &abs_to_node,
                    &skill_roots,
                ) else {
                    continue;
                };

                if docs.contains_key(&res.rel_path) {
                    if res.rel_path == *source {
                        if let Some(ref anch) = res.anchor
                            && !docs[source].metrics.anchors.iter().any(|a| a == anch)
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
                        && !docs[&res.rel_path]
                            .metrics
                            .anchors
                            .iter()
                            .any(|a| a == anch)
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
                        let desc = clean_routing_label(trimmed, &link.label);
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

                    let read_mode = match res.anchor {
                        Some(ref anch) => ReadMode::Section(anch.clone()),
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
                        anchor: res.anchor,
                        line: line_no,
                        context: ctx_label,
                        source_file: None,
                    });
                } else {
                    // Validate non-markdown files (e.g. Cargo.toml, scripts, .json, .py, .ts).
                    let target_exists = match (&repo_source, &res.disk_path) {
                        (_, Some(disk_path)) => disk_path.exists(),
                        // Documentation sites link to `guide.mdx` as `guide`.
                        (backend, None) => {
                            backend.repo_target_exists(&res.rel_path)
                                || backend.repo_target_exists(&format!("{}.mdx", res.rel_path))
                        }
                    };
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
    push_client_loads(root_doc, &docs, &contents, &mut edges, &mut edge_id);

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
    })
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

fn extract_explicit_role(content: &str) -> Option<DocRole> {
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
}

fn collect_reference_definitions(lines: &[MarkdownLine]) -> BTreeMap<String, String> {
    let mut defs = BTreeMap::new();
    for row in lines {
        let trimmed = row.text.trim_start();
        if let Some(after_open) = trimmed.strip_prefix('[')
            && let Some(close) = after_open.find("]:")
        {
            let id = after_open[..close].trim().to_ascii_lowercase();
            let target = after_open[close + 2..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(['<', '>']);
            if !id.is_empty() && !target.is_empty() {
                defs.insert(id, target.to_string());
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
                if paren_depth == 0 {
                    let raw_inner = line[j + 2..k].trim();
                    let target = raw_inner
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_matches(['<', '>']);
                    if !target.is_empty() {
                        out.push(RawLink {
                            label: label.to_string(),
                            target: target.to_string(),
                        });
                    }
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
            if close1 + 1 < bytes.len()
                && bytes[close1 + 1] == b'['
                && let Some(close2_rel) = line[close1 + 2..].find(']')
            {
                let close2 = close1 + 2 + close2_rel;
                let label = &line[i + 1..close1];
                let id_raw = &line[close1 + 2..close2];
                let key = if id_raw.is_empty() {
                    label.to_ascii_lowercase()
                } else {
                    id_raw.to_ascii_lowercase()
                };
                if let Some(target) = defs.get(&key) {
                    out.push(RawLink {
                        label: label.to_string(),
                        target: target.clone(),
                    });
                }
                i = close2 + 1;
                continue;
            }
        }
        i += 1;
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
        RepoSource::Worktree(_) => collect_skill_roots(repo_root, skill_dirs),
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
        if docs.contains_key(&vpath) {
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
                metrics,
                subsystem: "Skills".to_string(),
            },
        );
        contents.insert(vpath.clone(), content);
        abs_to_node.insert(canon.clone(), vpath.clone());
        node_abs_paths.insert(vpath, canon);
    }

    for (dir_name, content, canon, has_scripts) in loaded.skills {
        let vpath = format!("{virtual_prefix}/{dir_name}/SKILL.md");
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
                    metrics,
                    subsystem: "Skills".to_string(),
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
fn resolve_edge_target(
    repo_root: &Path,
    virtual_repo_root: &Path,
    abs_input_root: &Path,
    repo_source: &RepoSource,
    source_rel: &str,
    source_abs: &Path,
    raw_target: &str,
    abs_to_node: &BTreeMap<PathBuf, String>,
    skill_roots: &[(PathBuf, String, String)],
) -> Option<ResolvedTarget> {
    if has_external_scheme(raw_target) || raw_target.contains('<') || raw_target.contains('>') {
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
        RepoSource::Worktree(_) => repo_root,
        RepoSource::GitRev(_) => virtual_repo_root,
    };
    let candidate_abs = if file_part.starts_with('/') {
        PathBuf::from(&file_part)
    } else {
        source_abs.parent().unwrap_or(base_root).join(&file_part)
    };
    let normalized_abs = match repo_source {
        RepoSource::Worktree(_) => canonical_or_normalized(&candidate_abs),
        RepoSource::GitRev(tree) => normalize_candidate_in_rev(
            virtual_repo_root,
            abs_input_root,
            &candidate_abs,
            tree,
            skill_roots,
        ),
    };
    // A link to a folder leads to its README, as on GitHub.
    let readme_abs = normalized_abs.join("README.md");
    // Documentation sites link to `guide.md` as `guide`.
    let page_abs = normalized_abs
        .file_name()
        .map(|name| normalized_abs.with_file_name(format!("{}.md", name.to_string_lossy())));
    let normalized_abs = if abs_to_node.contains_key(&normalized_abs) {
        normalized_abs
    } else if abs_to_node.contains_key(&readme_abs) {
        readme_abs
    } else {
        page_abs
            .filter(|page| abs_to_node.contains_key(page))
            .unwrap_or(normalized_abs)
    };
    if let Some(node_rel) = abs_to_node.get(&normalized_abs) {
        let disk_path = match repo_source {
            RepoSource::Worktree(_) => Some(normalized_abs),
            RepoSource::GitRev(_) => None,
        };
        return Some(ResolvedTarget {
            rel_path: node_rel.clone(),
            anchor: anchor_part,
            disk_path,
        });
    }

    if !skill_roots.is_empty() {
        let global_only = matches!(repo_source, RepoSource::GitRev(_));
        let source_in_skills = skill_roots
            .iter()
            .filter(|(_, _, kind)| !global_only || kind == "global")
            .any(|(dir, _, _)| source_abs.starts_with(dir));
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

fn has_external_scheme(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("file://")
        || lower.starts_with("conversation://")
        || lower.starts_with("data:")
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
    if has_external_scheme(raw_target) || raw_target.contains('<') || raw_target.contains('>') {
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

pub(crate) fn route_task_column(header: &str) -> Option<usize> {
    if !header.contains('|') {
        return None;
    }
    let columns: Vec<_> = table_cells(header)
        .map(|cell| strip_md_links_and_code(cell).to_ascii_lowercase())
        .collect();
    let has_destination = columns.iter().any(|cell| {
        matches!(
            cell.as_str(),
            "read" | "read first" | "guide" | "documentation" | "destination" | "staff entry"
        )
    });
    if !has_destination {
        return None;
    }
    columns.iter().position(|cell| {
        matches!(
            cell.as_str(),
            "task" | "question" | "for" | "purpose" | "topic" | "when" | "use for"
        )
    })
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
}
