//! Zero-dependency `.jit-doc-tree.toml` repository configuration parser and zero-config defaults.

use crate::guard::DocRole;

pub const DEFAULT_CONFIG_FILE: &str = ".jit-doc-tree.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoveragePolicy {
    #[default]
    Startup,
    EntryPoints,
}

impl CoveragePolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::EntryPoints => "entry-points",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubsystemRule {
    pub name: String,
    pub prefix: Option<String>,
    pub file: Option<String>,
    pub router: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShortPrefixRule {
    pub strip: String,
    pub replace: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestRule {
    pub path: String,
    pub source_doc: Option<String>,
    pub id_field: String,
    pub name_field: Option<String>,
    pub group_field: Option<String>,
    pub topic_field: Option<String>,
    pub topic_default: String,
    pub topic_guard_key: Option<String>,
    pub topic_guard_label: String,
    pub question_field: Option<String>,
    pub guard_key: String,
    pub template_target: Option<String>,
    pub template_guard_label: String,
    pub template_context: String,
    pub targets_field: Option<String>,
    pub target_prefix: Option<String>,
    pub target_guard_label: String,
    pub target_context: String,
    pub validate_targets: bool,
    pub error_label: String,
    pub error_target_noun: String,
}

impl Default for ManifestRule {
    fn default() -> Self {
        Self {
            path: String::new(),
            source_doc: None,
            id_field: "id".to_string(),
            name_field: None,
            group_field: None,
            topic_field: None,
            topic_default: "general".to_string(),
            topic_guard_key: None,
            topic_guard_label: "Topic: {topic}".to_string(),
            question_field: None,
            guard_key: "manifest.id".to_string(),
            template_target: None,
            template_guard_label: "Entry {label} ({id})".to_string(),
            template_context: "Manifest doc for {label}".to_string(),
            targets_field: None,
            target_prefix: None,
            target_guard_label: "Entry {id}".to_string(),
            target_context: "Manifest target: {target}".to_string(),
            validate_targets: true,
            error_label: "Manifest entry".to_string(),
            error_target_noun: "Markdown target".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoConfig {
    pub has_explicit_config: bool,
    pub coverage: CoveragePolicy,
    pub entry_points: Vec<String>,
    pub default_subsystem: String,
    pub default_router: String,
    pub exclude_prefixes: Vec<String>,
    pub unrouted_files: Vec<String>,
    pub read_in_full_files: Vec<String>,
    pub read_only_files: Vec<String>,
    pub startup_files: Vec<String>,
    /// Pages whose `#fragments` a docs site defines by its own slug rules and a check of the repository verifies.
    pub site_checked_anchors: Vec<String>,
    /// Documents whose code names `names` checks besides the usual guides, or leaves out with `!`.
    pub name_check_files: Vec<String>,
    /// Whether `validate` fails on a name that is gone from the code.
    pub validate_names: bool,
    pub hub_files: Vec<String>,
    pub evidence_prefixes: Vec<String>,
    pub sealed_prefixes: Vec<String>,
    pub reference_prefixes: Vec<String>,
    pub reference_files: Vec<String>,
    pub subsystems: Vec<SubsystemRule>,
    pub short_prefixes: Vec<ShortPrefixRule>,
    pub manifests: Vec<ManifestRule>,
}

impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            has_explicit_config: false,
            coverage: CoveragePolicy::Startup,
            entry_points: Vec::new(),
            default_subsystem: "Workspace".to_string(),
            default_router: "docs/index.md".to_string(),
            exclude_prefixes: Vec::new(),
            unrouted_files: Vec::new(),
            read_in_full_files: Vec::new(),
            read_only_files: Vec::new(),
            startup_files: Vec::new(),
            site_checked_anchors: Vec::new(),
            name_check_files: Vec::new(),
            validate_names: false,
            hub_files: Vec::new(),
            evidence_prefixes: Vec::new(),
            sealed_prefixes: Vec::new(),
            reference_prefixes: Vec::new(),
            reference_files: Vec::new(),
            subsystems: Vec::new(),
            short_prefixes: Vec::new(),
            manifests: Vec::new(),
        }
    }
}

fn match_segment(seg: &str, pat: &str) -> bool {
    let s: Vec<char> = seg.chars().collect();
    let p: Vec<char> = pat.chars().collect();
    let mut si = 0usize;
    let mut pi = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_si = 0usize;
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            si += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_si = si;
            pi += 1;
        } else if let Some(sp) = star_pi {
            star_si += 1;
            si = star_si;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_glob_segments(path_segs: &[&str], pat_segs: &[&str]) -> bool {
    if pat_segs.is_empty() {
        return path_segs.is_empty();
    }
    if pat_segs[0] == "**" {
        if match_glob_segments(path_segs, &pat_segs[1..]) {
            return true;
        }
        return !path_segs.is_empty() && match_glob_segments(&path_segs[1..], pat_segs);
    }
    if path_segs.is_empty() {
        return false;
    }
    match_segment(path_segs[0], pat_segs[0]) && match_glob_segments(&path_segs[1..], &pat_segs[1..])
}

/// Match a normalized repo-relative path against a prefix or glob (`*`, `?`, `**`).
pub fn matches_scope_pattern(path: &str, pattern: &str) -> bool {
    let pat = pattern.trim().trim_start_matches("./");
    if pat.is_empty() {
        return false;
    }
    if pat.contains('*') || pat.contains('?') {
        let path_segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
        // A trailing slash names a folder, as it does without a glob.
        if pat.ends_with('/') {
            pat_segs.extend(["**", "*"]);
        }
        return match_glob_segments(&path_segs, &pat_segs);
    }
    path.starts_with(pat) || (!pat.ends_with('/') && path == pat.trim_end_matches('/'))
}

fn eval_rule_list(path: &str, rules: &[String], initial: bool) -> bool {
    let mut matched = initial;
    for raw in rules {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(neg) = trimmed.strip_prefix('!') {
            if matches_scope_pattern(path, neg) {
                matched = false;
            }
        } else if matches_scope_pattern(path, trimmed) {
            matched = true;
        }
    }
    matched
}

impl RepoConfig {
    pub fn is_active_doc_path(&self, path: &str) -> bool {
        if path.starts_with(".worktrees/")
            || path.contains("/.worktrees/")
            || path.starts_with(".local/")
            || path.contains("/.local/")
            || path.contains("node_modules/")
        {
            return false;
        }
        !eval_rule_list(
            path,
            &self.exclude_prefixes,
            Self::default_excluded_folder(path).is_some(),
        )
    }

    /// The folder that the inventory leaves out unless the configuration opts it in.
    pub fn default_excluded_folder(path: &str) -> Option<&'static str> {
        [".claude/", "crates/vendor/"]
            .into_iter()
            .find(|folder| path.starts_with(folder))
    }

    pub fn is_unrouted(&self, path: &str) -> bool {
        eval_rule_list(path, &self.unrouted_files, false)
    }

    pub fn is_read_in_full(&self, path: &str) -> bool {
        eval_rule_list(path, &self.read_in_full_files, false)
    }

    /// Generated, upstream or published files that `fix` must not write.
    pub fn is_read_only(&self, path: &str) -> bool {
        eval_rule_list(path, &self.read_only_files, false)
    }

    pub fn is_explicit_startup(&self, path: &str) -> bool {
        eval_rule_list(path, &self.startup_files, false)
    }

    pub fn is_site_checked(&self, path: &str) -> bool {
        eval_rule_list(path, &self.site_checked_anchors, false)
    }

    /// Whether `names` checks a document. `usual` is the answer without a configuration.
    pub fn is_name_checked(&self, path: &str, usual: bool) -> bool {
        eval_rule_list(path, &self.name_check_files, usual)
    }

    pub fn is_sealed_evidence(&self, path: &str) -> bool {
        eval_rule_list(path, &self.sealed_prefixes, false)
    }

    pub fn classify_subsystem(&self, path: &str) -> String {
        for rule in &self.subsystems {
            if let Some(file) = &rule.file
                && path == file
            {
                return rule.name.clone();
            }
            if let Some(prefix) = &rule.prefix
                && !prefix.is_empty()
                && path.starts_with(prefix)
            {
                return rule.name.clone();
            }
        }
        if self.has_explicit_config {
            return self.default_subsystem.clone();
        }
        // Zero-config heuristic when `.jit-doc-tree.toml` is absent.
        if path.starts_with("evidence/")
            || path.starts_with("docs/evidence/")
            || path.contains("/evidence/")
        {
            return "Evidence".to_string();
        }
        let mut parts = path.split('/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("docs"), Some(sub), Some(_)) => title_case_slug(sub),
            (Some(top), Some(_), _) if top != "docs" => top.to_string(),
            _ => self.default_subsystem.clone(),
        }
    }

    pub fn default_role(&self, path: &str, root_doc: &str) -> DocRole {
        if path == root_doc {
            return DocRole::Root;
        }
        if self
            .evidence_prefixes
            .iter()
            .any(|prefix| !prefix.is_empty() && path.starts_with(prefix))
        {
            return DocRole::Evidence;
        }
        if self.evidence_prefixes.is_empty()
            && (path.starts_with("evidence/")
                || path.starts_with("docs/evidence/")
                || path.contains("/evidence/"))
        {
            return DocRole::Evidence;
        }
        if self.hub_files.iter().any(|hub| hub == path) {
            return DocRole::Hub;
        }
        if self.hub_files.is_empty()
            && (matches!(path, "docs/index.md" | "docs/README.md")
                || path.ends_with("/docs/README.md")
                || path.ends_with("/docs/index.md"))
        {
            return DocRole::Hub;
        }
        if self.reference_files.iter().any(|f| f == path)
            || self
                .reference_prefixes
                .iter()
                .any(|prefix| !prefix.is_empty() && path.starts_with(prefix))
        {
            return DocRole::Reference;
        }
        DocRole::Guide
    }

    pub fn is_declared_subsystem_router(&self, path: &str) -> bool {
        self.subsystems
            .iter()
            .any(|rule| rule.router.as_deref() == Some(path))
    }

    pub fn recommended_router_candidates(&self, path: &str, root_doc: &str) -> Vec<String> {
        let mut out = Vec::new();
        for rule in &self.subsystems {
            let matched = rule.file.as_deref() == Some(path)
                || rule.prefix.as_deref().is_some_and(|prefix| {
                    !prefix.is_empty() && matches_scope_pattern(path, prefix)
                });
            if matched {
                if let Some(router) = &rule.router {
                    out.push(router.clone());
                }
                break;
            }
        }
        if self.subsystems.is_empty() {
            let mut parts = path.split('/');
            match (parts.next(), parts.next(), parts.next()) {
                (Some("docs"), Some(sub), Some(_)) => {
                    out.push(format!("docs/{sub}/index.md"));
                    out.push(format!("docs/{sub}/README.md"));
                }
                (Some(top), Some(_), _) if top != "docs" => {
                    out.push(format!("{top}/docs/index.md"));
                    out.push(format!("{top}/docs/README.md"));
                    out.push(format!("{top}/README.md"));
                }
                _ => {}
            }
        }
        out.push(self.default_router.clone());
        if self.subsystems.is_empty() {
            out.push("docs/README.md".to_string());
            if root_doc == "README.md" {
                out.push("README.md".to_string());
            }
        }
        out.push(root_doc.to_string());
        out
    }

    pub fn short_doc_name(&self, path: &str) -> String {
        for rule in &self.short_prefixes {
            if let Some(rest) = path.strip_prefix(&rule.strip) {
                return format!("{}{rest}", rule.replace);
            }
        }
        path.to_string()
    }

    pub fn manifest_paths(&self) -> Vec<&str> {
        self.manifests
            .iter()
            .filter(|m| !m.path.is_empty())
            .map(|m| m.path.as_str())
            .collect()
    }
}

fn title_case_slug(slug: &str) -> String {
    let mut chars = slug.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TomlVal {
    Str(String),
    Bool(bool),
    StrList(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Root,
    Subsystem,
    ShortPrefix,
    Manifest,
}

pub fn parse_repo_config(raw: &str) -> Result<RepoConfig, String> {
    let mut cfg = RepoConfig {
        has_explicit_config: true,
        ..RepoConfig::default()
    };
    let stmts = parse_statements(raw)?;
    let mut section = SectionKind::Root;

    for (line_no, stmt) in stmts {
        match stmt {
            Stmt::ArrayTable(name) => match name.as_str() {
                "subsystem" => {
                    cfg.subsystems.push(SubsystemRule::default());
                    section = SectionKind::Subsystem;
                }
                "short_prefix" => {
                    cfg.short_prefixes.push(ShortPrefixRule::default());
                    section = SectionKind::ShortPrefix;
                }
                "manifest" => {
                    cfg.manifests.push(ManifestRule::default());
                    section = SectionKind::Manifest;
                }
                other => {
                    return Err(format!(
                        ".jit-doc-tree.toml:{line_no}: unknown table `[[{other}]]`"
                    ));
                }
            },
            Stmt::KeyVal(key, val) => match section {
                SectionKind::Root => apply_root_kv(&mut cfg, line_no, &key, val)?,
                SectionKind::Subsystem => {
                    let rule = cfg.subsystems.last_mut().expect("active subsystem");
                    apply_subsystem_kv(rule, line_no, &key, val)?;
                }
                SectionKind::ShortPrefix => {
                    let rule = cfg.short_prefixes.last_mut().expect("active short_prefix");
                    apply_short_prefix_kv(rule, line_no, &key, val)?;
                }
                SectionKind::Manifest => {
                    let rule = cfg.manifests.last_mut().expect("active manifest");
                    apply_manifest_kv(rule, line_no, &key, val)?;
                }
            },
        }
    }

    for (idx, rule) in cfg.subsystems.iter().enumerate() {
        if rule.name.trim().is_empty() {
            return Err(format!(
                ".jit-doc-tree.toml: [[subsystem]] #{} missing non-empty `name`",
                idx + 1
            ));
        }
        if rule.prefix.is_none() && rule.file.is_none() {
            return Err(format!(
                ".jit-doc-tree.toml: [[subsystem]] `{}` must set `prefix` or `file`",
                rule.name
            ));
        }
    }
    for (idx, rule) in cfg.short_prefixes.iter().enumerate() {
        if rule.strip.is_empty() {
            return Err(format!(
                ".jit-doc-tree.toml: [[short_prefix]] #{} missing non-empty `strip`",
                idx + 1
            ));
        }
    }
    for (idx, rule) in cfg.manifests.iter().enumerate() {
        if rule.path.trim().is_empty() {
            return Err(format!(
                ".jit-doc-tree.toml: [[manifest]] #{} missing non-empty `path`",
                idx + 1
            ));
        }
    }

    Ok(cfg)
}

fn expect_str(line_no: usize, key: &str, val: TomlVal) -> Result<String, String> {
    match val {
        TomlVal::Str(s) => Ok(s),
        _ => Err(format!(
            ".jit-doc-tree.toml:{line_no}: `{key}` expects a string"
        )),
    }
}

fn expect_bool(line_no: usize, key: &str, val: TomlVal) -> Result<bool, String> {
    match val {
        TomlVal::Bool(b) => Ok(b),
        _ => Err(format!(
            ".jit-doc-tree.toml:{line_no}: `{key}` expects a boolean"
        )),
    }
}

fn expect_str_list(line_no: usize, key: &str, val: TomlVal) -> Result<Vec<String>, String> {
    match val {
        TomlVal::StrList(list) => Ok(list),
        _ => Err(format!(
            ".jit-doc-tree.toml:{line_no}: `{key}` expects an array of strings"
        )),
    }
}

fn apply_root_kv(
    cfg: &mut RepoConfig,
    line_no: usize,
    key: &str,
    val: TomlVal,
) -> Result<(), String> {
    match key {
        "coverage" => {
            cfg.coverage = match expect_str(line_no, key, val)?.as_str() {
                "startup" => CoveragePolicy::Startup,
                "entry-points" => CoveragePolicy::EntryPoints,
                other => {
                    return Err(format!(
                        ".jit-doc-tree.toml:{line_no}: unknown coverage policy `{other}`; use `startup` or `entry-points`"
                    ));
                }
            };
        }
        "entry_points" => cfg.entry_points = expect_str_list(line_no, key, val)?,
        "default_subsystem" => cfg.default_subsystem = expect_str(line_no, key, val)?,
        "default_router" => cfg.default_router = expect_str(line_no, key, val)?,
        "exclude_prefixes" => cfg.exclude_prefixes = expect_str_list(line_no, key, val)?,
        "unrouted_files" => cfg.unrouted_files = expect_str_list(line_no, key, val)?,
        "read_in_full_files" => cfg.read_in_full_files = expect_str_list(line_no, key, val)?,
        "read_only_files" => cfg.read_only_files = expect_str_list(line_no, key, val)?,
        "startup_files" => cfg.startup_files = expect_str_list(line_no, key, val)?,
        "site_checked_anchors" => cfg.site_checked_anchors = expect_str_list(line_no, key, val)?,
        "name_check_files" => cfg.name_check_files = expect_str_list(line_no, key, val)?,
        "validate_names" => cfg.validate_names = expect_bool(line_no, key, val)?,
        "hub_files" => cfg.hub_files = expect_str_list(line_no, key, val)?,
        "evidence_prefixes" => cfg.evidence_prefixes = expect_str_list(line_no, key, val)?,
        "sealed_prefixes" => cfg.sealed_prefixes = expect_str_list(line_no, key, val)?,
        "reference_prefixes" => cfg.reference_prefixes = expect_str_list(line_no, key, val)?,
        "reference_files" => cfg.reference_files = expect_str_list(line_no, key, val)?,
        other => {
            return Err(format!(
                ".jit-doc-tree.toml:{line_no}: unknown top-level key `{other}`"
            ));
        }
    }
    Ok(())
}

fn apply_subsystem_kv(
    rule: &mut SubsystemRule,
    line_no: usize,
    key: &str,
    val: TomlVal,
) -> Result<(), String> {
    match key {
        "name" => rule.name = expect_str(line_no, key, val)?,
        "prefix" => rule.prefix = Some(expect_str(line_no, key, val)?),
        "file" => rule.file = Some(expect_str(line_no, key, val)?),
        "router" => rule.router = Some(expect_str(line_no, key, val)?),
        other => {
            return Err(format!(
                ".jit-doc-tree.toml:{line_no}: unknown [[subsystem]] key `{other}`"
            ));
        }
    }
    Ok(())
}

fn apply_short_prefix_kv(
    rule: &mut ShortPrefixRule,
    line_no: usize,
    key: &str,
    val: TomlVal,
) -> Result<(), String> {
    match key {
        "strip" => rule.strip = expect_str(line_no, key, val)?,
        "replace" => rule.replace = expect_str(line_no, key, val)?,
        other => {
            return Err(format!(
                ".jit-doc-tree.toml:{line_no}: unknown [[short_prefix]] key `{other}`"
            ));
        }
    }
    Ok(())
}

fn apply_manifest_kv(
    rule: &mut ManifestRule,
    line_no: usize,
    key: &str,
    val: TomlVal,
) -> Result<(), String> {
    match key {
        "path" => rule.path = expect_str(line_no, key, val)?,
        "source_doc" => rule.source_doc = Some(expect_str(line_no, key, val)?),
        "id_field" => rule.id_field = expect_str(line_no, key, val)?,
        "name_field" => rule.name_field = Some(expect_str(line_no, key, val)?),
        "group_field" => rule.group_field = Some(expect_str(line_no, key, val)?),
        "topic_field" => rule.topic_field = Some(expect_str(line_no, key, val)?),
        "topic_default" => rule.topic_default = expect_str(line_no, key, val)?,
        "topic_guard_key" => rule.topic_guard_key = Some(expect_str(line_no, key, val)?),
        "topic_guard_label" => rule.topic_guard_label = expect_str(line_no, key, val)?,
        "question_field" => rule.question_field = Some(expect_str(line_no, key, val)?),
        "guard_key" => rule.guard_key = expect_str(line_no, key, val)?,
        "template_target" => rule.template_target = Some(expect_str(line_no, key, val)?),
        "template_guard_label" => rule.template_guard_label = expect_str(line_no, key, val)?,
        "template_context" => rule.template_context = expect_str(line_no, key, val)?,
        "targets_field" => rule.targets_field = Some(expect_str(line_no, key, val)?),
        "target_prefix" => rule.target_prefix = Some(expect_str(line_no, key, val)?),
        "target_guard_label" => rule.target_guard_label = expect_str(line_no, key, val)?,
        "target_context" => rule.target_context = expect_str(line_no, key, val)?,
        "validate_targets" => rule.validate_targets = expect_bool(line_no, key, val)?,
        "error_label" => rule.error_label = expect_str(line_no, key, val)?,
        "error_target_noun" => rule.error_target_noun = expect_str(line_no, key, val)?,
        other => {
            return Err(format!(
                ".jit-doc-tree.toml:{line_no}: unknown [[manifest]] key `{other}`"
            ));
        }
    }
    Ok(())
}

enum Stmt {
    ArrayTable(String),
    KeyVal(String, TomlVal),
}

struct Cursor<'a> {
    bytes: &'a [u8],
    src: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> Cursor<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            src,
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn advance(&mut self) -> Option<u8> {
        let b = self.bytes.get(self.pos).copied()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
        }
        Some(b)
    }

    fn skip_hspace_and_comment(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r') {
                self.advance();
            } else if b == b'#' {
                while let Some(c) = self.peek() {
                    if c == b'\n' {
                        break;
                    }
                    self.advance();
                }
            } else {
                break;
            }
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            self.skip_hspace_and_comment();
            if self.peek() == Some(b'\n') {
                self.advance();
            } else {
                break;
            }
        }
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-') {
                self.advance();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(format!(
                ".jit-doc-tree.toml:{}: expected identifier",
                self.line
            ));
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let quote = self
            .advance()
            .ok_or_else(|| format!(".jit-doc-tree.toml:{}: unexpected EOF in string", self.line))?;
        let line_start = self.line;
        if quote == b'\'' {
            let start = self.pos;
            while let Some(b) = self.advance() {
                if b == b'\'' {
                    return Ok(self.src[start..self.pos - 1].to_string());
                }
                if b == b'\n' {
                    return Err(format!(
                        ".jit-doc-tree.toml:{line_start}: unterminated literal string"
                    ));
                }
            }
            return Err(format!(
                ".jit-doc-tree.toml:{line_start}: unterminated literal string"
            ));
        }
        if quote != b'"' {
            return Err(format!(
                ".jit-doc-tree.toml:{line_start}: expected string quote"
            ));
        }
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let ch = self.src[self.pos..].chars().next().unwrap();
            self.pos += ch.len_utf8();
            if ch == '\n' {
                self.line += 1;
                return Err(format!(
                    ".jit-doc-tree.toml:{line_start}: unterminated string"
                ));
            }
            if ch == '"' {
                return Ok(out);
            }
            if ch == '\\' {
                let esc = self.advance().ok_or_else(|| {
                    format!(".jit-doc-tree.toml:{line_start}: trailing escape in string")
                })?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    other => {
                        return Err(format!(
                            ".jit-doc-tree.toml:{}: unsupported escape `\\{}`",
                            self.line, other as char
                        ));
                    }
                }
            } else {
                out.push(ch);
            }
        }
        Err(format!(
            ".jit-doc-tree.toml:{line_start}: unterminated string"
        ))
    }

    fn parse_value(&mut self) -> Result<TomlVal, String> {
        self.skip_hspace_and_comment();
        match self.peek() {
            Some(b'"' | b'\'') => Ok(TomlVal::Str(self.parse_string()?)),
            Some(b'[') => {
                let line_start = self.line;
                self.advance();
                let mut items = Vec::new();
                loop {
                    self.skip_ws_and_comments();
                    if self.peek() == Some(b']') {
                        self.advance();
                        return Ok(TomlVal::StrList(items));
                    }
                    if self.peek().is_none() {
                        return Err(format!(
                            ".jit-doc-tree.toml:{line_start}: unterminated array"
                        ));
                    }
                    items.push(self.parse_string()?);
                    self.skip_ws_and_comments();
                    match self.peek() {
                        Some(b',') => {
                            self.advance();
                        }
                        Some(b']') => {
                            self.advance();
                            return Ok(TomlVal::StrList(items));
                        }
                        _ => {
                            return Err(format!(
                                ".jit-doc-tree.toml:{}: expected `,` or `]` in array",
                                self.line
                            ));
                        }
                    }
                }
            }
            Some(_) => {
                let line_no = self.line;
                let word = self.parse_ident()?;
                match word.as_str() {
                    "true" => Ok(TomlVal::Bool(true)),
                    "false" => Ok(TomlVal::Bool(false)),
                    _ => Err(format!(
                        ".jit-doc-tree.toml:{line_no}: expected string, boolean, or array, got `{word}`"
                    )),
                }
            }
            None => Err(format!(
                ".jit-doc-tree.toml:{}: expected value before EOF",
                self.line
            )),
        }
    }
}

fn parse_statements(raw: &str) -> Result<Vec<(usize, Stmt)>, String> {
    let mut cur = Cursor::new(raw);
    let mut out = Vec::new();
    loop {
        cur.skip_ws_and_comments();
        let Some(b) = cur.peek() else {
            break;
        };
        let line_no = cur.line;
        if b == b'[' {
            cur.advance();
            if cur.peek() != Some(b'[') {
                return Err(format!(
                    ".jit-doc-tree.toml:{line_no}: single `[table]` headers are unsupported; use `[[subsystem]]`, `[[short_prefix]]`, or `[[manifest]]`"
                ));
            }
            cur.advance();
            cur.skip_hspace_and_comment();
            let name = cur.parse_ident()?;
            cur.skip_hspace_and_comment();
            if cur.advance() != Some(b']') || cur.advance() != Some(b']') {
                return Err(format!(
                    ".jit-doc-tree.toml:{line_no}: expected closing `]]`"
                ));
            }
            cur.skip_hspace_and_comment();
            if let Some(next) = cur.peek()
                && next != b'\n'
            {
                return Err(format!(
                    ".jit-doc-tree.toml:{line_no}: unexpected trailing text after `[[{name}]]`"
                ));
            }
            out.push((line_no, Stmt::ArrayTable(name)));
        } else {
            let key = cur.parse_ident()?;
            cur.skip_hspace_and_comment();
            if cur.advance() != Some(b'=') {
                return Err(format!(
                    ".jit-doc-tree.toml:{line_no}: expected `=` after `{key}`"
                ));
            }
            let val = cur.parse_value()?;
            cur.skip_hspace_and_comment();
            if let Some(next) = cur.peek()
                && next != b'\n'
            {
                return Err(format!(
                    ".jit-doc-tree.toml:{}: unexpected trailing text after `{key}` value",
                    cur.line
                ));
            }
            out.push((line_no, Stmt::KeyVal(key, val)));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_table_config_and_applies_rules() {
        let toml = r#"
# Repository config
default_subsystem = "Core"
default_router = "docs/router.md"
exclude_prefixes = ["third_party/"]
hub_files = ["README.md", "docs/router.md"]
evidence_prefixes = ["research/evidence/"]
sealed_prefixes = ["research/evidence/"]
reference_prefixes = ["staff/memory/"]
reference_files = ["docs/VALUES.md"]

[[subsystem]]
name = "Evidence"
prefix = "research/evidence/"
router = "research/README.md"

[[subsystem]]
name = "Research"
prefix = "research/"
router = "research/README.md"

[[short_prefix]]
strip = "research/docs/"
replace = "Res/"

[[manifest]]
path = "staff/directory.json"
source_doc = "staff/README.md"
guard_key = "staff.role"
template_target = "staff/memory/{id}.md"
targets_field = "authorities"
validate_targets = false
"#;
        let cfg = parse_repo_config(toml).expect("valid config");
        assert!(cfg.has_explicit_config);
        assert!(!cfg.is_active_doc_path("third_party/foo.md"));
        assert!(cfg.is_active_doc_path("research/study.md"));
        assert!(cfg.is_sealed_evidence("research/evidence/run1.md"));
        assert_eq!(
            cfg.classify_subsystem("research/evidence/run1.md"),
            "Evidence"
        );
        assert_eq!(cfg.classify_subsystem("research/study.md"), "Research");
        assert_eq!(cfg.classify_subsystem("docs/other.md"), "Core");
        assert_eq!(cfg.default_role("AGENTS.md", "AGENTS.md"), DocRole::Root);
        assert_eq!(
            cfg.default_role("docs/router.md", "AGENTS.md"),
            DocRole::Hub
        );
        assert_eq!(
            cfg.default_role("research/evidence/run1.md", "AGENTS.md"),
            DocRole::Evidence
        );
        assert_eq!(
            cfg.default_role("staff/memory/lead.md", "AGENTS.md"),
            DocRole::Reference
        );
        assert_eq!(
            cfg.default_role("docs/VALUES.md", "AGENTS.md"),
            DocRole::Reference
        );
        assert_eq!(cfg.short_doc_name("research/docs/plan.md"), "Res/plan.md");
        assert_eq!(cfg.manifests.len(), 1);
        assert!(!cfg.manifests[0].validate_targets);
    }

    #[test]
    fn zero_config_defaults_classify_generic_repositories() {
        let cfg = RepoConfig::default();
        assert!(!cfg.has_explicit_config);
        assert_eq!(cfg.default_role("CLAUDE.md", "CLAUDE.md"), DocRole::Root);
        assert_eq!(cfg.default_role("docs/index.md", "CLAUDE.md"), DocRole::Hub);
        assert_eq!(
            cfg.default_role("services/auth/docs/README.md", "CLAUDE.md"),
            DocRole::Hub
        );
        assert_eq!(
            cfg.default_role("docs/evidence/bench.md", "CLAUDE.md"),
            DocRole::Evidence
        );
        assert_eq!(cfg.classify_subsystem("docs/design/tokens.md"), "Design");
        assert_eq!(cfg.classify_subsystem("services/auth/guide.md"), "services");
    }

    #[test]
    fn rejects_unknown_keys_and_unterminated_values() {
        assert!(parse_repo_config("unknown_key = \"x\"\n").is_err());
        assert!(parse_repo_config("[[bogus]]\n").is_err());
        assert!(parse_repo_config("hub_files = [\"a\"\n").is_err());
    }

    #[test]
    fn readme_is_not_treated_as_hub_or_router_when_root_is_agents_md() {
        let cfg = RepoConfig::default();
        assert_eq!(cfg.default_role("README.md", "AGENTS.md"), DocRole::Guide);
        assert_eq!(cfg.default_role("README.md", "README.md"), DocRole::Root);
        let candidates = cfg.recommended_router_candidates("docs/guide.md", "AGENTS.md");
        assert!(!candidates.contains(&"README.md".to_string()));
        let readme_candidates = cfg.recommended_router_candidates("docs/guide.md", "README.md");
        assert!(readme_candidates.contains(&"README.md".to_string()));
    }

    #[test]
    fn scope_patterns_support_globs_negation_claude_opt_in_and_hub_inference() {
        let toml = r#"
exclude_prefixes = ["docs/i18n/**", "!docs/i18n/en/**", "!.claude/CLAUDE.md"]
unrouted_files = ["**/README.md", "!docs/important/README.md"]
read_in_full_files = ["docs/SYSTEM.md"]
startup_files = [".github/copilot-instructions.md"]
"#;
        let cfg = parse_repo_config(toml).expect("valid config");
        assert!(!cfg.is_active_doc_path("docs/i18n/zh/guide.md"));
        assert!(cfg.is_active_doc_path("docs/i18n/en/guide.md"));
        assert!(!cfg.is_active_doc_path(".claude/worktrees/x.md"));
        assert!(cfg.is_active_doc_path(".claude/CLAUDE.md"));
        assert!(cfg.is_unrouted("src/api/README.md"));
        assert!(!cfg.is_unrouted("docs/important/README.md"));
        assert!(cfg.is_read_in_full("docs/SYSTEM.md"));
        assert!(cfg.is_explicit_startup(".github/copilot-instructions.md"));
        assert_eq!(
            cfg.default_role("docs/README.md", "AGENTS.md"),
            DocRole::Hub
        );
        assert_eq!(
            cfg.default_role("docs/evidence/run1.md", "AGENTS.md"),
            DocRole::Evidence
        );
    }
}
