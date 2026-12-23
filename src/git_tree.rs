//! Fast, zero-worktree Git revision tree loader (`git ls-tree` + batched `git cat-file --batch`)
//! with in-memory tracked symlink resolution and tracked `.gitignore` evaluation.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const MAX_SYMLINK_HOPS: usize = 32;

#[derive(Debug, Clone)]
struct IgnoreRule {
    negated: bool,
    dir_only: bool,
    anchored: bool,
    pattern: String,
}

#[derive(Debug, Clone)]
struct IgnoreFile {
    base_dir: String,
    rules: Vec<IgnoreRule>,
}

#[derive(Debug, Clone)]
pub struct GitTree {
    pub tree_oid: String,
    blobs: HashMap<String, String>,
    symlinks: BTreeMap<String, String>,
    dirs: HashSet<String>,
    submodules: HashSet<String>,
    blob_cache: HashMap<String, Vec<u8>>,
    ignore_files: IgnoreFiles,
}

pub fn validate_rev_arg(rev: &str) -> Result<(), String> {
    if rev.is_empty() {
        return Err("invalid --rev: revision must not be empty".to_string());
    }
    if rev.starts_with('-') {
        return Err(format!(
            "invalid --rev `{rev}`: revision must not start with `-`"
        ));
    }
    if rev.bytes().any(|b| matches!(b, 0 | b'\n' | b'\r')) {
        return Err(format!(
            "invalid --rev `{rev}`: revision contains control characters"
        ));
    }
    Ok(())
}

pub fn resolve_tree_oid(repo_root: &Path, rev: &str) -> Result<String, String> {
    validate_rev_arg(rev)?;
    let spec = format!("{rev}^{{tree}}");
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ])
        .output()
        .map_err(|e| format!("failed to run git rev-parse: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            return Err(format!("invalid or unknown git revision `{rev}`"));
        }
        return Err(format!("invalid or unknown git revision `{rev}`: {detail}"));
    }
    let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if oid.is_empty() || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "git rev-parse returned unexpected tree object id `{oid}` for `{rev}`"
        ));
    }
    Ok(oid)
}

fn is_markdown_path(path: &str) -> bool {
    path.len() >= 3 && path[path.len() - 3..].eq_ignore_ascii_case(".md")
}

fn insert_parent_dirs(dirs: &mut HashSet<String>, path: &str) {
    let mut cur = path;
    while let Some((parent, _)) = cur.rsplit_once('/') {
        if !dirs.insert(parent.to_string()) {
            break;
        }
        cur = parent;
    }
}

impl GitTree {
    pub fn load<F>(
        repo_root: &Path,
        rev: &str,
        is_active_doc: F,
        workspace_skill_prefixes: &[String],
        extra_paths: &[&str],
    ) -> Result<Self, String>
    where
        F: Fn(&str) -> bool,
    {
        let tree_oid = resolve_tree_oid(repo_root, rev)?;
        let out = Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(["ls-tree", "--full-tree", "-r", "-t", "-z", &tree_oid])
            .output()
            .map_err(|e| format!("failed to run git ls-tree: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "git ls-tree failed for `{rev}`: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }

        let mut blobs = HashMap::new();
        let mut symlink_oids = BTreeMap::new();
        let mut dirs = HashSet::new();
        let mut submodules = HashSet::new();
        dirs.insert(String::new());

        for raw_entry in out
            .stdout
            .split(|&b| b == 0)
            .filter(|part| !part.is_empty())
        {
            let rec = std::str::from_utf8(raw_entry)
                .map_err(|_| "git ls-tree emitted non-UTF-8 path".to_string())?;
            let (meta, path) = rec
                .split_once('\t')
                .ok_or_else(|| format!("malformed git ls-tree entry `{rec}`"))?;
            let mut parts = meta.split_whitespace();
            let mode = parts.next().ok_or("missing mode in git ls-tree")?;
            let obj_type = parts.next().ok_or("missing object type in git ls-tree")?;
            let oid = parts.next().ok_or("missing object id in git ls-tree")?;

            insert_parent_dirs(&mut dirs, path);
            if mode == "040000" || obj_type == "tree" {
                dirs.insert(path.to_string());
            } else if mode == "120000" {
                symlink_oids.insert(path.to_string(), oid.to_string());
            } else if mode == "160000" || obj_type == "commit" {
                submodules.insert(path.to_string());
            } else {
                blobs.insert(path.to_string(), oid.to_string());
            }
        }

        let mut needed_oids = BTreeSet::new();
        for oid in symlink_oids.values() {
            needed_oids.insert(oid.clone());
        }
        let mut gitignore_paths = BTreeSet::new();
        for (path, oid) in &blobs {
            let is_gitignore = path == ".gitignore" || path.ends_with("/.gitignore");
            if is_gitignore {
                gitignore_paths.insert(path.clone());
                needed_oids.insert(oid.clone());
                continue;
            }
            let is_extra = extra_paths.contains(&path.as_str());
            let is_active_md = is_markdown_path(path) && is_active_doc(path);
            let is_ws_skill_md = is_markdown_path(path)
                && workspace_skill_prefixes
                    .iter()
                    .any(|prefix| is_under_dir(path, prefix));
            if is_extra || is_active_md || is_ws_skill_md {
                needed_oids.insert(oid.clone());
            }
        }

        let oid_list: Vec<String> = needed_oids.into_iter().collect();
        let mut blob_cache = fetch_blobs_batched(repo_root, &oid_list)?;

        let mut symlinks = BTreeMap::new();
        for (path, oid) in &symlink_oids {
            let raw = blob_cache
                .get(oid)
                .ok_or_else(|| format!("missing symlink blob `{oid}` for `{path}`"))?;
            let target = std::str::from_utf8(raw)
                .map_err(|_| format!("symlink `{path}` target is not valid UTF-8"))?;
            symlinks.insert(path.clone(), target.to_string());
        }

        let mut tree = Self {
            tree_oid,
            blobs,
            symlinks,
            dirs,
            submodules,
            blob_cache: HashMap::new(),
            ignore_files: IgnoreFiles::default(),
        };

        // Ensure any symlinked `.md` or manifest targets whose destination blob was not in the
        // initial path filter (e.g. a symlinked `.md` pointing to a `.txt` or vendored blob) are cached.
        let mut extra_oids = BTreeSet::new();
        for path in symlink_oids.keys() {
            let may_read = (is_markdown_path(path) && is_active_doc(path))
                || extra_paths.contains(&path.as_str())
                || (is_markdown_path(path)
                    && workspace_skill_prefixes
                        .iter()
                        .any(|prefix| is_under_dir(path, prefix)));
            if may_read
                && let Some(resolved) = tree.resolve_repo_path(path)
                && let Some(oid) = tree.blobs.get(&resolved)
                && !blob_cache.contains_key(oid)
            {
                extra_oids.insert(oid.clone());
            }
        }
        if !extra_oids.is_empty() {
            let extra_vec: Vec<String> = extra_oids.into_iter().collect();
            let extra_fetched = fetch_blobs_batched(repo_root, &extra_vec)?;
            blob_cache.extend(extra_fetched);
        }

        let texts = gitignore_paths.iter().filter_map(|path| {
            let bytes = blob_cache.get(tree.blobs.get(path)?)?;
            Some((path.as_str(), std::str::from_utf8(bytes).ok()?.to_string()))
        });
        let ignore_files = IgnoreFiles::new(texts);

        tree.blob_cache = blob_cache;
        tree.ignore_files = ignore_files;
        Ok(tree)
    }

    pub fn tracked_markdown<F>(&self, is_active_doc: F) -> BTreeSet<String>
    where
        F: Fn(&str) -> bool,
    {
        let mut set = BTreeSet::new();
        for path in self.blobs.keys().chain(self.symlinks.keys()) {
            // A symlink whose target is not in the tree is not a document.
            if is_markdown_path(path)
                && is_active_doc(path)
                && self
                    .resolve_repo_path(path)
                    .is_some_and(|target| self.blobs.contains_key(&target))
            {
                set.insert(path.clone());
            }
        }
        set
    }

    /// Resolve a repo-relative path through `.`, `..`, and any tracked `120000` relative symlinks.
    /// Returns `None` if the path escapes the repository root, hits an absolute host symlink, or loops.
    pub fn resolve_repo_path(&self, rel_path: &str) -> Option<String> {
        let mut resolved: Vec<String> = Vec::new();
        let mut pending: VecDeque<String> = rel_path
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .map(ToOwned::to_owned)
            .collect();
        let mut hops = 0usize;

        while let Some(seg) = pending.pop_front() {
            if seg == "." || seg.is_empty() {
                continue;
            }
            if seg == ".." {
                resolved.pop()?;
                continue;
            }
            resolved.push(seg);
            let candidate = resolved.join("/");
            if let Some(target) = self.symlinks.get(&candidate) {
                hops += 1;
                if hops > MAX_SYMLINK_HOPS || target.starts_with('/') {
                    return None;
                }
                resolved.pop();
                for part in target.split('/').rev() {
                    if !part.is_empty() && part != "." {
                        pending.push_front(part.to_string());
                    }
                }
            }
        }

        Some(resolved.join("/"))
    }

    pub fn is_symlink(&self, rel_path: &str) -> bool {
        self.symlinks.contains_key(rel_path)
    }

    pub fn dir_exists(&self, rel_dir: &str) -> bool {
        let Some(canon) = self.resolve_repo_path(rel_dir) else {
            return false;
        };
        self.dirs.contains(&canon)
    }

    pub fn file_exists(&self, rel_file: &str) -> bool {
        let Some(canon) = self.resolve_repo_path(rel_file) else {
            return false;
        };
        self.blobs.contains_key(&canon)
    }

    /// Check whether a link target exists in the tracked revision tree (file, directory, or submodule,
    /// after resolving tracked relative symlinks) or targets an intentionally `.gitignore`d path.
    pub fn target_exists(&self, rel_path: &str) -> bool {
        let Some(canon) = self.resolve_repo_path(rel_path) else {
            return false;
        };
        if self.blobs.contains_key(&canon)
            || self.dirs.contains(&canon)
            || self.submodules.iter().any(|sm| {
                canon == *sm
                    || (canon.starts_with(sm) && canon.as_bytes().get(sm.len()) == Some(&b'/'))
            })
        {
            return true;
        }
        self.is_ignored(&canon)
    }

    pub fn read_to_string(&self, rel_path: &str) -> Result<String, String> {
        let canon = self
            .resolve_repo_path(rel_path)
            .ok_or_else(|| format!("failed to resolve `{rel_path}` in git tree"))?;
        let oid = self
            .blobs
            .get(&canon)
            .ok_or_else(|| format!("file `{rel_path}` not found in git revision"))?;
        let bytes = self
            .blob_cache
            .get(oid)
            .ok_or_else(|| format!("blob `{oid}` for `{rel_path}` was not loaded"))?;
        // One badly encoded document must not stop the analysis of the others.
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn read_optional_string(&self, rel_path: &str) -> Option<String> {
        self.read_to_string(rel_path).ok()
    }

    pub fn ensure_cached_paths(
        &mut self,
        repo_root: &Path,
        rel_paths: &[&str],
    ) -> Result<(), String> {
        let mut missing_oids = BTreeSet::new();
        for &rel in rel_paths {
            if let Some(canon) = self.resolve_repo_path(rel)
                && let Some(oid) = self.blobs.get(&canon)
                && !self.blob_cache.contains_key(oid)
            {
                missing_oids.insert(oid.clone());
            }
        }
        if !missing_oids.is_empty() {
            let oid_vec: Vec<String> = missing_oids.into_iter().collect();
            let fetched = fetch_blobs_batched(repo_root, &oid_vec)?;
            self.blob_cache.extend(fetched);
        }
        Ok(())
    }

    /// List direct child subdirectories and direct child `.md` files of a repo-relative directory
    /// (such as `.agents/skills` when tracked in Git).
    pub fn list_skill_dir_entries(&self, rel_dir: &str) -> (Vec<String>, Vec<String>) {
        let Some(canon_dir) = self.resolve_repo_path(rel_dir) else {
            return (Vec::new(), Vec::new());
        };
        let prefix = if canon_dir.is_empty() {
            String::new()
        } else {
            format!("{canon_dir}/")
        };
        let mut subdirs = BTreeSet::new();
        let mut md_files = BTreeSet::new();

        for path in self.blobs.keys().chain(self.symlinks.keys()) {
            let rest = if prefix.is_empty() {
                Some(path.as_str())
            } else {
                path.strip_prefix(&prefix)
            };
            let Some(rest) = rest else {
                continue;
            };
            if let Some((first, _)) = rest.split_once('/') {
                if !first.is_empty() && !first.starts_with('.') {
                    subdirs.insert(first.to_string());
                }
            } else if !rest.starts_with('.') && is_markdown_path(rest) {
                md_files.insert(rest.to_string());
            }
        }
        (
            subdirs.into_iter().collect(),
            md_files.into_iter().collect(),
        )
    }

    pub fn is_ignored(&self, canon_rel: &str) -> bool {
        self.ignore_files.is_ignored(canon_rel)
    }
}

/// Every tracked `.gitignore`, outermost first.
#[derive(Debug, Clone, Default)]
pub struct IgnoreFiles(Vec<IgnoreFile>);

impl IgnoreFiles {
    /// `files` holds the path and text of each.
    pub fn new<'a>(files: impl Iterator<Item = (&'a str, String)>) -> Self {
        let mut found: Vec<IgnoreFile> = files
            .map(|(path, text)| IgnoreFile {
                base_dir: path.strip_suffix("/.gitignore").unwrap_or("").to_string(),
                rules: text.lines().filter_map(parse_gitignore_line).collect(),
            })
            .filter(|file| !file.rules.is_empty())
            .collect();
        let depth = |file: &IgnoreFile| {
            file.base_dir
                .split('/')
                .filter(|part| !part.is_empty())
                .count()
        };
        // Outer to inner, so that the rule nearest to a path decides.
        found.sort_by(|a, b| (depth(a), &a.base_dir).cmp(&(depth(b), &b.base_dir)));
        Self(found)
    }

    /// Those of a working tree, from Git's list, or only the one at the top without Git.
    pub fn of_worktree(root: &Path) -> Self {
        let listed = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["ls-files", "-z", "--", ".gitignore", "**/.gitignore"])
            .output();
        let listed = match &listed {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            _ => ".gitignore".to_string(),
        };
        let paths: BTreeSet<&str> = listed.split('\0').filter(|path| !path.is_empty()).collect();
        Self::new(
            paths
                .into_iter()
                .filter_map(|path| Some((path, std::fs::read_to_string(root.join(path)).ok()?))),
        )
    }

    pub fn is_ignored(&self, canon_rel: &str) -> bool {
        if canon_rel.is_empty() || self.0.is_empty() {
            return false;
        }
        for (idx, byte) in canon_rel.bytes().enumerate() {
            if byte == b'/' && self.is_prefix_ignored(&canon_rel[..idx], true) {
                return true;
            }
        }
        self.is_prefix_ignored(canon_rel, true)
    }

    fn is_prefix_ignored(&self, prefix: &str, allow_dir_only: bool) -> bool {
        let mut matched: Option<bool> = None;
        for ig in &self.0 {
            let subpath = if ig.base_dir.is_empty() {
                prefix
            } else if let Some(rest) = prefix
                .strip_prefix(&ig.base_dir)
                .and_then(|r| r.strip_prefix('/'))
            {
                rest
            } else {
                continue;
            };
            let basename = subpath.rsplit('/').next().unwrap_or(subpath);
            for rule in &ig.rules {
                if rule.dir_only && !allow_dir_only {
                    continue;
                }
                let candidate = if rule.anchored { subpath } else { basename };
                if gitignore_glob_match(rule.pattern.as_bytes(), candidate.as_bytes()) {
                    matched = Some(!rule.negated);
                }
            }
        }
        matched.unwrap_or(false)
    }
}

fn is_under_dir(path: &str, dir: &str) -> bool {
    if dir.is_empty() {
        return true;
    }
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn fetch_blobs_batched(
    repo_root: &Path,
    oids: &[String],
) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut git = Command::new("git");
    git.arg("-C").arg(repo_root);
    let mut out = HashMap::with_capacity(oids.len());
    stream_blobs(git, oids, |oid, data| {
        out.insert(oid.to_string(), data);
    })?;
    Ok(out)
}

/// Read objects one after another and pass each to `each`. `git` is Git with its folder and settings, and no command yet.
pub(crate) fn stream_blobs(
    mut git: Command,
    oids: &[String],
    each: impl FnMut(&str, Vec<u8>),
) -> Result<(), String> {
    if oids.is_empty() {
        return Ok(());
    }
    let mut child = git
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn git cat-file --batch: {e}"))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "missing stdin on git cat-file --batch".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing stdout on git cat-file --batch".to_string())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "missing stderr on git cat-file --batch".to_string())?;

    let mut request = String::with_capacity(oids.len() * 42);
    for oid in oids {
        request.push_str(oid);
        request.push('\n');
    }

    let read_result = std::thread::scope(|scope| -> Result<(), String> {
        let writer = scope.spawn(move || -> Result<(), std::io::Error> {
            stdin.write_all(request.as_bytes())?;
            stdin.flush()?;
            drop(stdin);
            Ok(())
        });
        let parsed = read_cat_file_batch_stream(stdout, oids.len(), each);
        let write_outcome = writer
            .join()
            .map_err(|_| "git cat-file --batch stdin writer panicked".to_string())?;
        if let Err(err) = write_outcome
            && parsed.is_ok()
        {
            return Err(format!("failed writing to git cat-file --batch: {err}"));
        }
        parsed
    });

    let mut stderr_buf = String::new();
    let _ = stderr.read_to_string(&mut stderr_buf);
    let status = child
        .wait()
        .map_err(|e| format!("failed waiting on git cat-file --batch: {e}"))?;
    read_result?;
    if !status.success() {
        return Err(format!(
            "git cat-file --batch failed: {}",
            stderr_buf.trim()
        ));
    }
    Ok(())
}

fn read_cat_file_batch_stream<R: Read>(
    stdout: R,
    expected: usize,
    mut each: impl FnMut(&str, Vec<u8>),
) -> Result<(), String> {
    let mut reader = BufReader::new(stdout);
    let mut header = Vec::with_capacity(96);

    for _ in 0..expected {
        header.clear();
        let n = reader
            .read_until(b'\n', &mut header)
            .map_err(|e| format!("failed reading git cat-file --batch header: {e}"))?;
        if n == 0 {
            return Err("unexpected EOF from git cat-file --batch".to_string());
        }
        let header_str = std::str::from_utf8(&header)
            .map_err(|_| "non-UTF-8 header from git cat-file --batch".to_string())?
            .trim_end_matches(['\r', '\n']);
        let mut parts = header_str.split_whitespace();
        let oid = parts
            .next()
            .ok_or_else(|| format!("malformed cat-file header `{header_str}`"))?;
        let obj_type = parts
            .next()
            .ok_or_else(|| format!("malformed cat-file header `{header_str}`"))?;
        if obj_type == "missing" {
            return Err(format!("git object `{oid}` is missing from repository"));
        }
        let size_str = parts
            .next()
            .ok_or_else(|| format!("missing size in cat-file header `{header_str}`"))?;
        let size: usize = size_str
            .parse()
            .map_err(|_| format!("invalid size `{size_str}` in cat-file header"))?;

        let mut data = vec![0u8; size];
        reader
            .read_exact(&mut data)
            .map_err(|e| format!("failed reading blob `{oid}` ({size} bytes): {e}"))?;
        let mut lf = [0u8; 1];
        reader
            .read_exact(&mut lf)
            .map_err(|e| format!("failed reading trailing newline for `{oid}`: {e}"))?;
        if lf[0] != b'\n' {
            return Err(format!(
                "expected trailing newline after blob `{oid}`, got byte {}",
                lf[0]
            ));
        }
        each(oid, data);
    }
    Ok(())
}

fn trim_unescaped_trailing_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        let mut backslashes = 0usize;
        let mut k = end - 1;
        while k > 0 && bytes[k - 1] == b'\\' {
            backslashes += 1;
            k -= 1;
        }
        if backslashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

fn parse_gitignore_line(raw_line: &str) -> Option<IgnoreRule> {
    let no_cr = raw_line.strip_suffix('\r').unwrap_or(raw_line);
    let line = trim_unescaped_trailing_spaces(no_cr);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negated, rest) = if let Some(after_bang) = line.strip_prefix('!') {
        (true, after_bang)
    } else {
        (false, line)
    };
    if rest.is_empty() {
        return None;
    }
    let (dir_only, without_trailing) = if let Some(stripped) = rest.strip_suffix('/')
        && !ends_with_odd_backslashes(stripped)
    {
        (true, stripped.trim_end_matches('/'))
    } else {
        (false, rest)
    };
    if without_trailing.is_empty() {
        return None;
    }
    let anchored = without_trailing.contains('/');
    let pattern = without_trailing
        .strip_prefix('/')
        .unwrap_or(without_trailing)
        .to_string();
    if pattern.is_empty() {
        return None;
    }
    Some(IgnoreRule {
        negated,
        dir_only,
        anchored,
        pattern,
    })
}

fn ends_with_odd_backslashes(s: &str) -> bool {
    s.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

fn gitignore_glob_match(pat: &[u8], text: &[u8]) -> bool {
    if !pat.iter().any(|&b| matches!(b, b'*' | b'?' | b'[' | b'\\')) {
        return pat == text;
    }
    let cols = text.len() + 1;
    let mut failed = vec![false; (pat.len() + 1) * cols];
    glob_step(pat, text, 0, 0, cols, &mut failed)
}

fn glob_step(
    pat: &[u8],
    text: &[u8],
    pi: usize,
    ti: usize,
    cols: usize,
    failed: &mut [bool],
) -> bool {
    if pi == pat.len() {
        return ti == text.len();
    }
    let idx = pi * cols + ti;
    if failed[idx] {
        return false;
    }

    let matched = if pat[pi..].starts_with(b"**/") {
        if glob_step(pat, text, pi + 3, ti, cols, failed) {
            true
        } else {
            let mut ok = false;
            for (offset, &b) in text[ti..].iter().enumerate() {
                if b == b'/' && glob_step(pat, text, pi + 3, ti + offset + 1, cols, failed) {
                    ok = true;
                    break;
                }
            }
            ok
        }
    } else if pat[pi..] == *b"**" {
        true
    } else if pat[pi] == b'*' {
        let next_pi = if pi + 1 < pat.len() && pat[pi + 1] == b'*' {
            pi + 2
        } else {
            pi + 1
        };
        glob_step(pat, text, next_pi, ti, cols, failed)
            || (ti < text.len()
                && text[ti] != b'/'
                && glob_step(pat, text, pi, ti + 1, cols, failed))
    } else if pat[pi] == b'?' {
        ti < text.len() && text[ti] != b'/' && glob_step(pat, text, pi + 1, ti + 1, cols, failed)
    } else if pat[pi] == b'[' {
        if ti < text.len()
            && text[ti] != b'/'
            && let Some((class_end, ok)) = match_char_class(&pat[pi + 1..], text[ti])
        {
            ok && glob_step(pat, text, pi + 1 + class_end, ti + 1, cols, failed)
        } else {
            ti < text.len()
                && text[ti] == b'['
                && glob_step(pat, text, pi + 1, ti + 1, cols, failed)
        }
    } else if pat[pi] == b'\\' && pi + 1 < pat.len() {
        ti < text.len()
            && pat[pi + 1] == text[ti]
            && glob_step(pat, text, pi + 2, ti + 1, cols, failed)
    } else {
        ti < text.len() && pat[pi] == text[ti] && glob_step(pat, text, pi + 1, ti + 1, cols, failed)
    };

    if !matched {
        failed[idx] = true;
    }
    matched
}

fn match_char_class(class_pat: &[u8], ch: u8) -> Option<(usize, bool)> {
    if class_pat.is_empty() {
        return None;
    }
    let mut i = 0usize;
    let invert = matches!(class_pat[0], b'!' | b'^');
    if invert {
        i += 1;
    }
    let start = i;
    let mut hit = false;
    while i < class_pat.len() {
        if class_pat[i] == b']' && i > start {
            return Some((i + 1, if invert { !hit } else { hit }));
        }
        let lo = if class_pat[i] == b'\\' && i + 1 < class_pat.len() {
            i += 1;
            class_pat[i]
        } else {
            class_pat[i]
        };
        if i + 2 < class_pat.len() && class_pat[i + 1] == b'-' && class_pat[i + 2] != b']' {
            let hi = if class_pat[i + 2] == b'\\' && i + 3 < class_pat.len() {
                let b = class_pat[i + 3];
                i += 4;
                b
            } else {
                let b = class_pat[i + 2];
                i += 3;
                b
            };
            if lo <= ch && ch <= hi {
                hit = true;
            }
        } else {
            if ch == lo {
                hit = true;
            }
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_rev_arguments() {
        assert!(validate_rev_arg("").is_err());
        assert!(validate_rev_arg("-n").is_err());
        assert!(validate_rev_arg("--upload-pack=evil").is_err());
        assert!(validate_rev_arg("HEAD\nmain").is_err());
        assert!(validate_rev_arg("HEAD").is_ok());
        assert!(validate_rev_arg("HEAD~1").is_ok());
        assert!(validate_rev_arg("efccd4dc").is_ok());
    }

    #[test]
    fn gitignore_rules_support_anchoring_negation_char_classes_and_doublestar() {
        let root_rules: Vec<_> = "/.local/\n**/.worktrees/\n/SiblingRepo\n*.py[cod]\n\\#literal\n"
            .lines()
            .filter_map(parse_gitignore_line)
            .collect();
        let sub_rules: Vec<_> = "*.tar.gz\n!/docs/evidence/raw.tar.gz\ndata/raw/\n/.local/\n"
            .lines()
            .filter_map(parse_gitignore_line)
            .collect();
        let tree = GitTree {
            tree_oid: "0".repeat(40),
            blobs: HashMap::new(),
            symlinks: BTreeMap::new(),
            dirs: HashSet::new(),
            submodules: HashSet::new(),
            blob_cache: HashMap::new(),
            ignore_files: IgnoreFiles(vec![
                IgnoreFile {
                    base_dir: String::new(),
                    rules: root_rules,
                },
                IgnoreFile {
                    base_dir: "SubProj".to_string(),
                    rules: sub_rules,
                },
            ]),
        };

        assert!(tree.is_ignored(".local/work/receipt.json"));
        assert!(tree.is_ignored("SiblingRepo/README.md"));
        assert!(tree.is_ignored("SubProj/.worktrees/wt1/AGENTS.md"));
        assert!(tree.is_ignored("tools/cache.pyc"));
        assert!(tree.is_ignored("#literal"));
        assert!(tree.is_ignored("SubProj/data/raw/2025/manifest.json"));
        assert!(tree.is_ignored("SubProj/.local/run/out.json"));
        assert!(tree.is_ignored("SubProj/docs/evidence/unlisted.tar.gz"));
        assert!(!tree.is_ignored("SubProj/docs/evidence/raw.tar.gz"));
        assert!(!tree.is_ignored("docs/missing.md"));
        assert!(!tree.is_ignored("SubProj/src/Missing.ts"));
    }

    #[test]
    fn target_exists_matches_submodule_prefixes_and_child_paths() {
        let tree = GitTree {
            tree_oid: "0".repeat(40),
            blobs: HashMap::new(),
            symlinks: BTreeMap::new(),
            dirs: HashSet::new(),
            submodules: HashSet::from(["vendor/sub".to_string()]),
            blob_cache: HashMap::new(),
            ignore_files: IgnoreFiles::default(),
        };
        assert!(tree.target_exists("vendor/sub"));
        assert!(tree.target_exists("vendor/sub/README.md"));
        assert!(!tree.target_exists("vendor/sub_other/README.md"));
    }
}
