//! Which routes a file's limits or a target's nature rule out, and the notes that say why.

use super::target::body_after_frontmatter;
use super::*;

/// Whether the file is named for a date, `2026-11-03.md` or `tier-audit-2026-09-15.md`: a record of one day, which a
/// task opens by looking through the series rather than through a row of its own.
pub(super) fn is_dated_record(path: &str) -> bool {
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
pub(super) fn is_redirect_stub(text: &str) -> bool {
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
pub(super) fn is_public_readme(repo_root: &Path, repo: &ParsedRepo, path: &str) -> bool {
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

/// Refuses an edit that the file's limits or the target's nature rule out, and remembers why.
pub(super) struct Gate<'a> {
    repo_root: &'a Path,
    bundle: &'a AnalysisBundle,
    opts: &'a FixOptions,
    /// Per file over its limit: its size, and each refused route as the code span to link or the document to add.
    oversized: BTreeMap<String, (usize, BTreeSet<String>)>,
    stubs: Vec<String>,
    public_readmes: Vec<String>,
    home_pages: BTreeSet<String>,
}

impl<'a> Gate<'a> {
    pub(super) fn new(
        repo_root: &'a Path,
        bundle: &'a AnalysisBundle,
        opts: &'a FixOptions,
    ) -> Self {
        Self {
            repo_root,
            bundle,
            opts,
            oversized: BTreeMap::new(),
            stubs: Vec::new(),
            public_readmes: Vec::new(),
            home_pages: BTreeSet::new(),
        }
    }

    pub(super) fn is_startup(&self, file: &str) -> bool {
        let repo = &self.bundle.repo;
        is_client_instruction_file(file, &repo.root_doc, &repo.config)
    }

    /// Whether `file` may take a route (or link) for `target`.
    pub(super) fn allows(&mut self, file: &str, target: &str, placement: &Placement) -> bool {
        if fs::read_to_string(self.repo_root.join(file)).is_ok_and(|text| is_vitepress_home(&text))
        {
            self.home_pages.insert(file.to_string());
            return false;
        }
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

    /// `rows` without those that would take an instruction file over its limit. Links made in place are kept first,
    /// since each replaces a mention the file already pays for.
    pub(super) fn fit(&mut self, rows: Vec<RouteInsertion>) -> Vec<RouteInsertion> {
        let mut refused = vec![false; rows.len()];
        let routers: BTreeSet<&str> = rows.iter().map(|row| row.router.as_str()).collect();
        for file in routers {
            if !self.is_startup(file) {
                continue;
            }
            let Ok(original) = fs::read_to_string(self.repo_root.join(file)) else {
                continue;
            };
            let mut order: Vec<usize> = (0..rows.len())
                .filter(|&i| rows[i].router == file)
                .collect();
            order.sort_by_key(|&i| rows[i].placement == Placement::Entry);
            let mut kept: Vec<&RouteInsertion> = Vec::new();
            for i in order {
                kept.push(&rows[i]);
                if edited(&original, file, &kept).len() > self.opts.max_startup_bytes {
                    kept.pop();
                    refused[i] = true;
                    let target = match &rows[i].placement {
                        Placement::InPlace { line, named } => format!("{file}:{line} `{named}`"),
                        Placement::Entry => rows[i].target.clone(),
                    };
                    self.oversized
                        .entry(file.to_string())
                        .or_insert((original.len(), BTreeSet::new()))
                        .1
                        .insert(target);
                }
            }
        }
        rows.into_iter()
            .zip(refused)
            .filter_map(|(row, refused)| (!refused).then_some(row))
            .collect()
    }

    pub(super) fn notes(&self, limit: usize) -> Vec<String> {
        let mut notes = Vec::new();
        for (file, (bytes, refused)) in &self.oversized {
            let size = if *bytes > limit {
                format!("is {bytes} bytes, over its {limit}-byte limit")
            } else {
                format!("is {bytes} bytes of its {limit}-byte limit, and every route would not fit")
            };
            notes.push(format!(
                "`{file}` {size}: {} route{} not added to it; once it fits, add by hand: {}",
                refused.len(),
                if refused.len() == 1 { " was" } else { "s were" },
                refused.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if !self.home_pages.is_empty() {
            notes.push(format!(
                "not edited, because each is a VitePress home page (`layout: home`): {}",
                self.home_pages
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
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
