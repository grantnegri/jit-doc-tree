//! Which file should route an orphan. The same choice drives the router that `validate` and `report` suggest and the
//! rows `fix` writes, so a suggestion is never a place `fix` would not write.
//!
//! In order:
//! 1. an index that already names the orphan in a code span: that span becomes a link in place. An index is a startup
//!    or nested instruction file, a `SKILL.md`, a hub, or a README or `index.md` in the orphan's folder or one above it.
//!    A passing mention in any other guide (an inventory, a design note, a rejected proposal) is not ownership;
//! 2. the declared `[[subsystem]]` router;
//! 3. the nearest existing index in the orphan's folder or above it: a nested `AGENTS.md`, the `SKILL.md` of the skill
//!    that holds the file, a marked or inferred hub, the folder's own README or `index.md`, or a README above it that
//!    already links the files below it. The startup file owns a deeper folder that it already routes into document by
//!    document, or whose orphan is itself an index (routed once; a README with nothing to list is not one). The same
//!    holds for any index above the orphan's folder, except the `SKILL.md` that holds the file, and a nested index
//!    also owns a folder it names in a code span. Beside the startup file, it takes only an index: every session
//!    reads it, so another orphan there is the author's to route unless a code span or a subsystem rule names it.
//!    For every owner above a folder, when listing the folder's documents in it would cost more tokens than an index
//!    for the folder (the saving `fix` computes for a folder index), the folder is reported as a group, whatever the
//!    index already links into it;
//! 4. otherwise nobody: the orphans of that folder need a domain route that a person names.
//!
//! An orphan is routed only through a file that a reader can reach, or through an orphan that is itself routed. Orphans
//! are resolved shallowest first, so an index that is an orphan gets its own route and its children get none of their
//! own when it already links them.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use crate::config::matches_scope_pattern;
use crate::entries::lists_folder;
use crate::graph::{CompiledGraph, CompiledPath};
use crate::guard::{DocRole, ReadMode};
use crate::parser::{MentionForm, ParsedRepo};
use crate::tokens::OVERVIEW_LINE_BUDGET;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// `doc` names the orphan in a code span on `line`: link that span.
    Mention { doc: String, line: usize },
    /// Add an entry to this router, index or hub.
    Router(String),
    /// No existing file owns the orphan's folder.
    Unowned,
}

impl Owner {
    /// The file to edit, when there is one.
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Mention { doc, .. } => Some(doc),
            Self::Router(router) => Some(router),
            Self::Unowned => None,
        }
    }
}

pub fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn depth(folder: &str) -> usize {
    folder.split('/').filter(|s| !s.is_empty()).count()
}

/// `check` remembered per path: whether a file is generated is read from disk, and the search asks about each
/// candidate for every orphan.
pub fn cached_writable<'a>(check: impl Fn(&str) -> bool + 'a) -> impl Fn(&str) -> bool + 'a {
    let seen: RefCell<BTreeMap<String, bool>> = RefCell::new(BTreeMap::new());
    move |path: &str| {
        if let Some(known) = seen.borrow().get(path) {
            return *known;
        }
        let answer = check(path);
        seen.borrow_mut().insert(path.to_string(), answer);
        answer
    }
}

pub struct OwnerSearch<'a> {
    repo: &'a ParsedRepo,
    compiled: &'a CompiledGraph,
    writable: &'a dyn Fn(&str) -> bool,
    by_folder: BTreeMap<&'a str, Vec<&'a str>>,
    links_from: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// Indexes that a reader reaches only through part of the file, so an entry added to them would stay unseen.
    partial: RefCell<BTreeSet<String>>,
}

impl<'a> OwnerSearch<'a> {
    /// `writable` says whether `fix` may edit a file (not read-only, not generated).
    pub fn new(
        repo: &'a ParsedRepo,
        compiled: &'a CompiledGraph,
        writable: &'a dyn Fn(&str) -> bool,
    ) -> Self {
        let mut by_folder: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for path in repo.docs.keys() {
            by_folder.entry(folder_of(path)).or_default().push(path);
        }
        let mut links_from: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for edge in &repo.edges {
            links_from
                .entry(edge.from.as_str())
                .or_default()
                .insert(edge.to.as_str());
        }
        Self {
            repo,
            compiled,
            writable,
            by_folder,
            links_from,
            partial: RefCell::new(BTreeSet::new()),
        }
    }

    /// How early `path` is resolved: shallow folders first, authoritative indexes before the guides they hold.
    fn rank<'p>(&self, path: &'p str) -> (usize, u8, &'p str) {
        (depth(folder_of(path)), self.class(path), path)
    }

    fn class(&self, path: &str) -> u8 {
        let lower = file_name(path).to_ascii_lowercase();
        if path == self.repo.root_doc
            || matches!(
                lower.as_str(),
                "agents.md" | "claude.md" | "gemini.md" | "qwen.md"
            )
        {
            0
        } else if lower == "skill.md" {
            1
        } else if self
            .repo
            .docs
            .get(path)
            .is_some_and(|d| d.role == DocRole::Hub)
        {
            2
        } else if matches!(lower.as_str(), "readme.md" | "index.md") {
            3
        } else {
            9
        }
    }

    fn path_of(&self, doc: &str) -> Option<&'a CompiledPath> {
        self.compiled.paths.get(doc)
    }

    fn reachable(&self, doc: &str) -> bool {
        doc == self.repo.root_doc
            || self
                .path_of(doc)
                .is_some_and(|p| p.reachable && p.constraint.satisfiable)
    }

    /// Whether some route reads `doc` whole, so a line added anywhere in it is seen.
    fn read_whole(&self, doc: &str) -> bool {
        if doc == self.repo.root_doc {
            return true;
        }
        self.path_of(doc).is_some_and(|path| {
            std::iter::once(&path.hops)
                .chain(&path.alt_paths)
                .any(|hops| {
                    hops.last()
                        .is_none_or(|hop| hop.read_mode == ReadMode::Full)
                })
        })
    }

    /// Whether a reader would see a new entry in `doc` (`entry`), or at least reaches part of it.
    pub fn seen(&self, doc: &str, entry: bool) -> bool {
        self.reachable(doc) && (!entry || self.read_whole(doc))
    }

    /// Whether some route to `doc` shows `line`.
    pub(super) fn shows_line(&self, doc: &str, line: usize) -> bool {
        if doc == self.repo.root_doc {
            return true;
        }
        let Some(path) = self
            .path_of(doc)
            .filter(|path| path.reachable && path.constraint.satisfiable)
        else {
            return false;
        };
        let node = &self.repo.docs[doc];
        std::iter::once(&path.hops)
            .chain(&path.alt_paths)
            .any(|hops| match hops.last().map(|hop| &hop.read_mode) {
                None | Some(ReadMode::Full) => true,
                Some(ReadMode::Head9) => line <= OVERVIEW_LINE_BUDGET,
                Some(ReadMode::Section(anchor)) => node
                    .metrics
                    .section_lines
                    .get(anchor)
                    .is_some_and(|range| range.contains(&line)),
            })
    }

    /// Every route to `doc` passes through `hub`.
    fn only_through(&self, doc: &str, hub: &str) -> bool {
        self.path_of(doc).is_some_and(|path| {
            std::iter::once(&path.hops)
                .chain(&path.alt_paths)
                .all(|hops| hops.iter().any(|hop| hop.to == hub))
        })
    }

    /// A file that may take a route for `target`: editable, a guide rather than evidence or a stub of unrouted text,
    /// and reachable, or an orphan already resolved.
    fn editable(&self, candidate: &str, target: &str, resolved: &BTreeSet<String>) -> bool {
        candidate != target
            && self.repo.docs.get(candidate).is_some_and(|doc| {
                !doc.intentionally_unrouted && !doc.sealed_evidence && doc.role != DocRole::Evidence
            })
            && (self.writable)(candidate)
            && (self.reachable(candidate) || resolved.contains(candidate))
    }

    fn accepts_entry(
        &self,
        candidate: &str,
        target: &str,
        resolved: &BTreeSet<String>,
        avoid_hub: Option<&str>,
    ) -> bool {
        if !self.editable(candidate, target, resolved)
            || avoid_hub.is_some_and(|hub| candidate == hub || self.only_through(candidate, hub))
        {
            return false;
        }
        if resolved.contains(candidate) || self.read_whole(candidate) {
            return true;
        }
        if self.class(candidate) < 9 {
            self.partial.borrow_mut().insert(candidate.to_string());
        }
        false
    }

    fn declared_router(&self, target: &str) -> Option<&'a str> {
        let rule = self.repo.config.subsystems.iter().find(|rule| {
            rule.file.as_deref() == Some(target)
                || rule.prefix.as_deref().is_some_and(|prefix| {
                    !prefix.is_empty() && matches_scope_pattern(target, prefix)
                })
        })?;
        rule.router.as_deref()
    }

    /// Existing indexes of `folder`, most authoritative first, for documents of `own` (that folder or one below it).
    /// A README or `index.md` is the index of its own folder whatever it lists; above `own` it must list the files
    /// below it.
    fn indexes_in(&self, folder: &str, own: &str, target: &str) -> Vec<&'a str> {
        let mut out: Vec<&str> = Vec::new();
        let here: &[&str] = self.by_folder.get(folder).map_or(&[], Vec::as_slice);
        let named = |lower: &str| {
            here.iter()
                .copied()
                .filter(move |path| file_name(path).eq_ignore_ascii_case(lower))
                .collect::<Vec<_>>()
        };
        if folder.is_empty() {
            out.push(self.repo.root_doc.as_str());
        }
        let nested = named("AGENTS.md");
        out.extend(if nested.is_empty() {
            named("CLAUDE.md")
        } else {
            nested
        });
        out.extend(named("SKILL.md"));
        out.extend(here.iter().copied().filter(|path| {
            self.repo
                .docs
                .get(*path)
                .is_some_and(|doc| doc.role == DocRole::Hub)
        }));
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        for name in ["README.md", "index.md"] {
            for path in named(name) {
                let lists_neighbors = self.links_from.get(path).is_some_and(|links| {
                    links
                        .iter()
                        .any(|to| *to != path && *to != target && to.starts_with(&prefix))
                });
                // A folder's index is also where the index pages of its own subfolders are listed.
                if folder == own
                    || lists_neighbors
                    || (!folder.is_empty() && folder_of(own) == folder && self.class(target) == 3)
                {
                    out.push(path);
                }
            }
        }
        let mut seen = BTreeSet::new();
        out.retain(|path| seen.insert(*path));
        out
    }

    /// Existing indexes of `folder` (whether or not a reader can reach them).
    pub fn existing_indexes(&self, folder: &str) -> Vec<&'a str> {
        self.indexes_in(folder, folder, "")
    }

    /// Documents of `folder` that `router` links, one by one.
    fn links_into(&self, router: &str, folder: &str) -> Vec<&'a str> {
        self.links_from
            .get(router)
            .map(|links| {
                links
                    .iter()
                    .copied()
                    .filter(|to| folder_of(to) == folder)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A document that points at others, so that naming `target` in it is ownership: a startup or nested
    /// instruction file, a `SKILL.md`, a hub, or a README or `index.md` in the folder of `target` or above it.
    pub(super) fn is_index_for(&self, doc: &str, target: &str) -> bool {
        let lower = file_name(doc).to_ascii_lowercase();
        if doc == self.repo.root_doc
            || matches!(
                lower.as_str(),
                "agents.md" | "claude.md" | "gemini.md" | "qwen.md" | "skill.md"
            )
            || self
                .repo
                .docs
                .get(doc)
                .is_some_and(|d| d.role == DocRole::Hub)
        {
            return true;
        }
        let here = folder_of(doc);
        matches!(lower.as_str(), "readme.md" | "index.md")
            && (here.is_empty()
                || folder_of(target) == here
                || folder_of(target).starts_with(&format!("{here}/")))
    }

    /// The owner of `target`. `routed` holds orphans already given an owner; `mentions` allows turning a code span into
    /// a link (not for a document that is merely behind a fat hub); `avoid_hub` excludes that hub and anything only
    /// reachable through it; an index in `crowded` does not take the orphans of the folder it is paired with.
    pub fn choose(
        &self,
        target: &str,
        routed: &BTreeSet<String>,
        mentions: bool,
        avoid_hub: Option<&str>,
    ) -> Owner {
        self.choose_uncrowded(target, routed, mentions, avoid_hub, &BTreeSet::new())
    }

    fn choose_uncrowded(
        &self,
        target: &str,
        routed: &BTreeSet<String>,
        mentions: bool,
        avoid_hub: Option<&str>,
        crowded: &BTreeSet<(String, String)>,
    ) -> Owner {
        if mentions
            && let Some((doc, line, _)) = self
                .repo
                .code_mentions
                .get(target)
                .into_iter()
                .flatten()
                .filter(|(doc, _, form)| {
                    *form != MentionForm::ProseFolder && self.is_index_for(doc, target)
                })
                .filter(|(doc, line, _)| {
                    self.editable(doc, target, routed)
                        && (routed.contains(doc) || self.shows_line(doc, *line))
                })
                // The index closest to the orphan names it best, then the file's own path over its folder, then
                // the first place that does.
                .min_by_key(|(doc, line, form)| (Reverse(depth(folder_of(doc))), *form, *line))
        {
            return Owner::Mention {
                doc: doc.clone(),
                line: *line,
            };
        }
        if let Some(router) = self.declared_router(target)
            && self.accepts_entry(router, target, routed, avoid_hub)
        {
            return Owner::Router(router.to_string());
        }
        let own = folder_of(target);
        let mut folder = own;
        loop {
            for candidate in self.indexes_in(folder, own, target) {
                let crowded_out = folder != own
                    && self.class(target) == 9
                    && crowded.contains(&(candidate.to_string(), own.to_string()));
                if !crowded_out
                    && self.owns_folder_of(candidate, folder, own, target, avoid_hub.is_some())
                    && self.accepts_entry(candidate, target, routed, avoid_hub)
                {
                    return Owner::Router(candidate.to_string());
                }
            }
            if folder.is_empty() {
                break;
            }
            folder = folder_of(folder);
        }
        // A declared router is a domain's entry point: the startup file routes to it.
        let root = self.repo.root_doc.as_str();
        if self.repo.config.is_declared_subsystem_router(target)
            && self.accepts_entry(root, target, routed, avoid_hub)
        {
            return Owner::Router(root.to_string());
        }
        Owner::Unowned
    }

    /// Whether `path` is an index that other documents are read through: an instruction file, `SKILL.md` or hub, or
    /// a README or `index.md` that lists documents of its folder or has some beside or below it to take.
    fn indexes_something(&self, path: &str) -> bool {
        match self.class(path) {
            3 => {
                let folder = folder_of(path);
                lists_folder(self.repo, path)
                    || self.repo.docs.keys().any(|doc| {
                        doc != path
                            && (folder.is_empty()
                                || doc
                                    .strip_prefix(folder)
                                    .is_some_and(|rest| rest.starts_with('/')))
                    })
            }
            class => class < 3,
        }
    }

    /// Whether `index`, below the repository's startup file, names `folder` in a code span.
    fn names_folder(&self, index: &str, folder: &str) -> bool {
        index != self.repo.root_doc
            && self
                .repo
                .folder_mentions
                .get(folder)
                .is_some_and(|sources| sources.contains(index))
    }

    /// An index above the orphan's folder owns it only when the index already routes into that folder document by
    /// document or names the folder, or the orphan is itself an index (it is routed once, and its folder follows),
    /// or the index is the `SKILL.md` of the skill folder that holds the file (a `SKILL.md` at the repository root
    /// is shipped to users and holds nothing by position). Linking one other folder's documents does not make an
    /// index the owner of this one, and the startup file's map of folders does not either.
    fn owns_folder_of(
        &self,
        index: &str,
        index_folder: &str,
        own: &str,
        target: &str,
        bypass: bool,
    ) -> bool {
        // Every session pays for the startup file, and visitors read the repository's README, so a document beside
        // them that opens nothing and that no one names is the author's to route: such a file is as often a changelog
        // or a policy as a guide. Below the top folders, a folder's index page belongs to the folders above it, not to
        // the front page.
        // A fat-hub bypass is different: the reader already has the document and asked for a shorter way.
        let front_page = index == self.repo.root_doc || index.eq_ignore_ascii_case("README.md");
        if !bypass && front_page {
            if own.is_empty() {
                return self.indexes_something(target);
            }
            if self.class(target) == 3 && depth(own) > 1 {
                return !self.links_into(index, own).is_empty() || self.names_folder(index, own);
            }
        }
        // An index page belongs to an instruction file above it, or to the index of the folder that holds its folder.
        // Further up, a README's place for it is a guess.
        if self.class(target) == 3
            && !index_folder.is_empty()
            && (self.class(index) == 0
                || (self.class(index) == 3 && folder_of(own) == index_folder))
        {
            return true;
        }
        index_folder == own
            || self.indexes_something(target)
            || (!index_folder.is_empty() && file_name(index).eq_ignore_ascii_case("SKILL.md"))
            || !self.links_into(index, own).is_empty()
            || self.names_folder(index, own)
    }

    /// Pairs of an index above a folder and that folder, where listing the folder's documents in the index costs more
    /// tokens than an index for the folder would. A folder's own index is never crowded: it is where they belong.
    fn crowded_indexes(&self, owners: &BTreeMap<String, Owner>) -> BTreeSet<(String, String)> {
        let mut by_pair: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
        for (orphan, owner) in owners {
            if let Owner::Router(router) = owner
                && folder_of(router) != folder_of(orphan)
                && self.class(orphan) == 9
            {
                by_pair
                    .entry((router, folder_of(orphan)))
                    .or_default()
                    .push(orphan);
            }
        }
        let listed: Vec<((&str, &str), Vec<&str>)> = by_pair
            .into_iter()
            .map(|((router, folder), orphans)| {
                let mut paths = self.links_into(router, folder);
                paths.extend(orphans);
                ((router, folder), paths)
            })
            .collect();
        listed
            .iter()
            .filter(|((_, folder), paths)| {
                super::indexes::rows_cost(paths)
                    > super::indexes::folder_index_cost(folder, paths.len())
            })
            .map(|((router, folder), _)| ((*router).to_string(), (*folder).to_string()))
            .collect()
    }

    /// Owners for every orphan, resolved shallowest first so that an index that is itself an orphan is known to be
    /// routed before its children ask for it. An index that readers reach only through part of it is routed like an
    /// orphan, once, when an orphan's nearest index is one: it is returned with the orphans.
    pub fn plan_owners(&self, orphans: &[&str]) -> BTreeMap<String, Owner> {
        let mut crowded: BTreeSet<(String, String)> = BTreeSet::new();
        let mut extra: BTreeSet<String> = BTreeSet::new();
        loop {
            self.partial.borrow_mut().clear();
            let mut ordered: Vec<&str> = orphans.to_vec();
            ordered.extend(extra.iter().map(String::as_str));
            ordered.sort_by(|a, b| self.rank(a).cmp(&self.rank(b)));
            ordered.dedup();
            let mut routed: BTreeSet<String> = BTreeSet::new();
            let mut owners = BTreeMap::new();
            for orphan in &ordered {
                let owner = self.choose_uncrowded(orphan, &routed, true, None, &crowded);
                if owner != Owner::Unowned {
                    routed.insert((*orphan).to_string());
                }
                owners.insert((*orphan).to_string(), owner);
            }
            let worse = self.crowded_indexes(&owners);
            let wanted: BTreeSet<String> = self.partial.borrow().clone();
            if worse.is_subset(&crowded) && wanted.is_subset(&extra) {
                return owners;
            }
            crowded.extend(worse);
            extra.extend(wanted);
        }
    }
}

/// Owners of every orphan under the files `fix` may edit: not declared `read_only_files`, not generated. This is
/// what `validate` and `report` print as the suggested router.
pub fn owners_for(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    orphans: &[&str],
) -> BTreeMap<String, Owner> {
    let writable =
        cached_writable(|path: &str| !super::is_protected(&repo.repo_root, &repo.config, path));
    OwnerSearch::new(repo, compiled, &writable).plan_owners(orphans)
}

/// The index that would take the rows for the documents behind the fat hub `hub`: the one most of them share.
pub fn bypass_router(
    repo: &ParsedRepo,
    compiled: &CompiledGraph,
    hub: &str,
    children: &[&str],
) -> Option<String> {
    let writable =
        cached_writable(|path: &str| !super::is_protected(&repo.repo_root, &repo.config, path));
    let search = OwnerSearch::new(repo, compiled, &writable);
    let mut votes: BTreeMap<String, usize> = BTreeMap::new();
    for child in children {
        if let Owner::Router(router) = search.choose(child, &BTreeSet::new(), false, Some(hub)) {
            *votes.entry(router).or_default() += 1;
        }
    }
    votes
        .into_iter()
        .max_by_key(|(router, count)| (*count, std::cmp::Reverse(router.clone())))
        .map(|(router, _)| router)
}
