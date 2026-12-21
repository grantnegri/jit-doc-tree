//! Scoped routes from places where a reader can enter the documentation.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::{CompiledGraph, EntryRoute, RouteIndex};
use crate::parser::{DocNode, ParsedRepo, is_client_instruction_file, is_standard_skill_file};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    RepositoryReadme,
    DirectoryIndex,
    LocalInstructions,
    Skill,
    Declared,
}

impl EntryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RepositoryReadme => "repository_readme",
            Self::DirectoryIndex => "directory_index",
            Self::LocalInstructions => "local_instructions",
            Self::Skill => "skill",
            Self::Declared => "declared",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentCoverage {
    Startup,
    OtherEntry,
    IntentionallyLocal,
    NoKnownRoute,
}

impl DocumentCoverage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::OtherEntry => "other_entry",
            Self::IntentionallyLocal => "intentionally_local",
            Self::NoKnownRoute => "no_known_route",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EntryPoint {
    pub path: String,
    pub kind: EntryKind,
    pub scope: String,
    /// The documents this entry reaches. Their routes are built only where they are printed or merged.
    pub documents: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct Coverage {
    pub startup: BTreeMap<String, EntryRoute>,
    pub entries: Vec<EntryPoint>,
    pub documents: BTreeMap<String, DocumentCoverage>,
    pub memberships: BTreeMap<String, Vec<String>>,
    pub uncovered: Vec<String>,
    pub other_entry: usize,
    pub intentionally_local: usize,
    pub missing_entries: Vec<String>,
}

fn entry_kind(repo: &ParsedRepo, doc: &DocNode) -> Option<(EntryKind, String)> {
    let names = || std::iter::once(&doc.path).chain(&doc.aliases);
    let infer = |path: &str| {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let kind = if is_standard_skill_file(path)
            || repo.skills.iter().any(|skill| skill.path == path)
        {
            EntryKind::Skill
        } else if is_client_instruction_file(path, &repo.root_doc, &repo.config) {
            if folder.is_empty() || repo.config.is_explicit_startup(path) {
                return None;
            }
            EntryKind::LocalInstructions
        } else if name.eq_ignore_ascii_case("README.md") && folder.is_empty() {
            EntryKind::RepositoryReadme
        } else if name.eq_ignore_ascii_case("README.md") || name.eq_ignore_ascii_case("index.md") {
            EntryKind::DirectoryIndex
        } else {
            return None;
        };
        Some((kind, folder.to_string()))
    };
    if let Some(path) = names().find(|path| repo.config.entry_points.contains(path)) {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        return Some((EntryKind::Declared, folder.to_string()));
    }
    names().find_map(|path| infer(path))
}

/// Whether `path` links another document in its own folder or below it. A README or `index.md` that does not is a
/// page about its folder, not an index of it, so reading it opens no branch.
pub(crate) fn lists_folder(repo: &ParsedRepo, path: &str) -> bool {
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    repo.edges.iter().any(|edge| {
        edge.from == path
            && edge.to != path
            && (folder.is_empty()
                || edge
                    .to
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('/')))
    })
}

impl EntryPoint {
    /// The route from this entry to each of its documents.
    pub fn routes(&self, repo: &ParsedRepo) -> BTreeMap<String, EntryRoute> {
        RouteIndex::new(repo).alternate(&self.path)
    }
}

impl Coverage {
    /// Documents counted under another entry that startup coverage still reaches, because the agent client loads a
    /// nested instruction file or skill on the way. They are why `docs=` can exceed the repository-wide count.
    pub fn loaded_by_client(&self, compiled: &CompiledGraph) -> usize {
        self.documents
            .iter()
            .filter(|(path, state)| {
                **state == DocumentCoverage::OtherEntry
                    && compiled.paths.get(*path).is_some_and(|p| p.reachable)
            })
            .count()
    }
}

/// Start each branch with a full read of its entry and compile every continuation
/// with the same scope and guard checks as a startup route.
pub fn coverage(repo: &ParsedRepo) -> Coverage {
    let index = RouteIndex::new(repo);
    let startup = index.startup();
    let candidates: Vec<(&DocNode, EntryKind, _)> = repo
        .docs
        .values()
        .filter(|doc| doc.path != repo.root_doc)
        .filter_map(|doc| {
            let (kind, scope) = entry_kind(repo, doc)?;
            (kind != EntryKind::DirectoryIndex || lists_folder(repo, &doc.path))
                .then_some((doc, kind, scope))
        })
        .collect();
    // Each entry is searched on its own, and a large repository has hundreds, so they share the processors.
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let share = candidates.len().div_ceil(workers).max(1);
    let routes: Vec<_> = std::thread::scope(|threads| {
        let started: Vec<_> = candidates
            .chunks(share)
            .map(|chunk| {
                let index = &index;
                threads.spawn(move || {
                    chunk
                        .iter()
                        .map(|(doc, ..)| index.reached(&doc.path))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        started
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|p| std::panic::resume_unwind(p))
            })
            .collect()
    });
    let mut memberships = BTreeMap::<String, Vec<String>>::new();
    let mut entries = Vec::new();
    for ((doc, kind, scope), documents) in candidates.into_iter().zip(routes) {
        for path in &documents {
            memberships
                .entry(path.clone())
                .or_default()
                .push(doc.path.clone());
        }
        entries.push(EntryPoint {
            path: doc.path.clone(),
            kind,
            scope,
            documents,
        });
    }
    let mut documents = BTreeMap::new();
    let mut uncovered = Vec::new();
    let mut other_entry = 0;
    let mut intentionally_local = 0;
    for (path, doc) in &repo.docs {
        let state = if startup.contains_key(path) {
            DocumentCoverage::Startup
        } else if doc.intentionally_unrouted {
            intentionally_local += 1;
            DocumentCoverage::IntentionallyLocal
        } else if memberships.contains_key(path) {
            other_entry += 1;
            DocumentCoverage::OtherEntry
        } else {
            uncovered.push(path.clone());
            DocumentCoverage::NoKnownRoute
        };
        documents.insert(path.clone(), state);
    }
    let missing_entries = repo
        .config
        .entry_points
        .iter()
        .filter(|path| {
            !repo.docs.contains_key(*path)
                && !repo.docs.values().any(|doc| doc.aliases.contains(path))
        })
        .cloned()
        .collect();
    Coverage {
        startup,
        entries,
        documents,
        memberships,
        uncovered,
        other_entry,
        intentionally_local,
        missing_entries,
    }
}
