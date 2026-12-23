//! The orphans no existing file owns, grouped into one decision each for the author.

use super::routeless::sample;
use super::*;

/// Folders that each hold one unrouted document and no index are one decision for the author when they sit side by
/// side: a list of examples, packages or plugins. They are reported as one group under the folder that holds them.
pub(super) fn group_lone_siblings(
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

/// Whether the folder of `readme` holds something besides documents, so that the README describes a package, a script or
/// an asset folder to those who work in it.
fn describes_its_folder(repo: &ParsedRepo, readme: &str) -> bool {
    fs::read_dir(repo.repo_root.join(folder_of(readme))).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            !name.starts_with('.') && !name.ends_with(".md") && !name.ends_with(".mdx")
        })
    })
}

/// Whether the folder of `readme` is a package, whose own documents are for those who work in it.
fn heads_a_package(repo: &ParsedRepo, readme: &str) -> bool {
    const MANIFESTS: [&str; 8] = [
        "package.json",
        "Cargo.toml",
        "pyproject.toml",
        "go.mod",
        "Package.swift",
        "composer.json",
        "pom.xml",
        "build.gradle",
    ];
    let folder = repo.repo_root.join(folder_of(readme));
    MANIFESTS.iter().any(|name| folder.join(name).is_file())
}

/// Documents at the top that a page readers reach names in plain text, with the page and the line. They need a link there
/// and no route of their own.
fn named_in_plain_text(
    repo: &ParsedRepo,
    documents: &[String],
    covered: &BTreeSet<String>,
) -> BTreeMap<String, (String, usize)> {
    let mut found = BTreeMap::new();
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '.');
    let names = |line: &str, doc: &str| {
        line.match_indices(doc).any(|(at, _)| {
            let before = line[..at].strip_suffix("./").unwrap_or(&line[..at]);
            let after = line[at + doc.len()..].trim_start_matches('.');
            !before.ends_with(part) && !after.starts_with(part)
        })
    };
    let others = covered.iter().filter(|page| **page != repo.root_doc);
    for page in std::iter::once(&repo.root_doc).chain(others) {
        let wanted: Vec<&String> = documents
            .iter()
            .filter(|doc| *doc != page && !found.contains_key(*doc))
            .collect();
        if wanted.is_empty() {
            break;
        }
        // The bare name on a page in some folder means the file beside it.
        let beside = |doc: &str| {
            let folder = folder_of(page);
            !folder.is_empty() && repo.repo_root.join(folder).join(doc).exists()
        };
        let Ok(text) = fs::read_to_string(repo.repo_root.join(page)) else {
            continue;
        };
        for (index, line) in markdown_lines(&text).iter().enumerate() {
            for doc in &wanted {
                if names(&line.text, doc) && !beside(doc) {
                    found
                        .entry((*doc).clone())
                        .or_insert_with(|| (page.clone(), index + 1));
                }
            }
        }
    }
    found
}

/// The topmost folder at or above `doc` whose own README or `index.md` is among `heads`.
fn head_folder<'a>(doc: &'a str, heads: &BTreeMap<&str, &str>) -> Option<&'a str> {
    let mut folder = folder_of(doc);
    let mut found = None;
    while !folder.is_empty() {
        if heads.contains_key(folder) {
            found = Some(folder);
        }
        folder = folder_of(folder);
    }
    found
}

/// A reached document that links `folder` or a folder above it, or names `folder` itself in a code span. A top folder
/// such as `docs/` stands in every description of the repository, which leads no reader to a document in it.
fn named_by<'a>(
    repo: &'a ParsedRepo,
    folder: &'a str,
    covered: &BTreeSet<String>,
) -> Option<(&'a str, &'a str)> {
    let reached = |sources: &'a BTreeSet<String>| {
        sources
            .iter()
            .map(String::as_str)
            .find(|doc| *doc == repo.root_doc || covered.contains(*doc))
    };
    if !folder.contains('/') {
        return None;
    }
    if let Some(source) = repo.folder_mentions.get(folder).and_then(reached) {
        return Some((folder, source));
    }
    let mut above = folder;
    while above.contains('/') {
        if let Some(source) = repo.folder_links.get(above).and_then(reached) {
            return Some((above, source));
        }
        above = folder_of(above);
    }
    None
}

/// The groups that still need a route, and those that need none because a page outside them names each of their
/// documents, with that page. The page is reached, or is itself still reported, so no two groups vanish behind each other.
fn without_listed<'a>(
    groups: Vec<NeedsRoute>,
    listing: &impl Fn(&[String]) -> BTreeSet<&'a str>,
    covered: &BTreeSet<String>,
) -> (Vec<NeedsRoute>, Vec<(NeedsRoute, &'a str)>) {
    let group_of: BTreeMap<String, usize> = groups
        .iter()
        .enumerate()
        .flat_map(|(at, group)| group.documents.iter().map(move |doc| (doc.clone(), at)))
        .collect();
    let mut behind: BTreeMap<usize, &str> = BTreeMap::new();
    for (at, group) in groups.iter().enumerate() {
        // Naming one document is a passing mention.
        if group.documents.len() < 2 || group.folder.is_empty() {
            continue;
        }
        let holds = |page: &str| {
            let mut page = page;
            loop {
                if covered.contains(page) {
                    return true;
                }
                match group_of.get(page) {
                    None => return false,
                    Some(&other) if other == at => return false,
                    Some(other) => match behind.get(other) {
                        None => return true,
                        Some(next) => page = next,
                    },
                }
            }
        };
        let found = listing(&group.documents)
            .into_iter()
            .filter(|page| holds(page))
            .min_by_key(|page| (!covered.contains(*page), *page));
        if let Some(page) = found {
            behind.insert(at, page);
        }
    }
    let mut needed = Vec::new();
    let mut listed = Vec::new();
    for (at, group) in groups.into_iter().enumerate() {
        match behind.get(&at) {
            Some(page) => listed.push((group, *page)),
            None => needed.push(group),
        }
    }
    (needed, listed)
}

/// One group per folder of orphans that no file owns and no drafted row reaches, with the indexes that could route it. A
/// folder with a README of its own is one group with all that lies below it. Groups that need no route are counted in a
/// note for each kind instead.
pub(super) fn needs_routes(
    repo: &ParsedRepo,
    search: &OwnerSearch<'_>,
    unowned: &[&str],
    covered: &BTreeSet<String>,
) -> (Vec<NeedsRoute>, Vec<String>) {
    let heads: BTreeMap<&str, &str> = unowned
        .iter()
        .filter(|doc| !covered.contains(**doc) && !folder_of(doc).is_empty())
        .filter(|doc| {
            let name = doc.rsplit('/').next().unwrap_or(doc);
            name.eq_ignore_ascii_case("README.md") || name.eq_ignore_ascii_case("index.md")
        })
        .map(|doc| (folder_of(doc), *doc))
        .collect();
    let mut under: BTreeMap<&str, usize> = BTreeMap::new();
    for doc in unowned.iter().filter(|doc| !covered.contains(**doc)) {
        if let Some(folder) = head_folder(doc, &heads) {
            *under.entry(folder).or_default() += 1;
        }
    }
    let mut headed: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut lone: Vec<&str> = Vec::new();
    let mut by_folder: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for orphan in unowned {
        if covered.contains(*orphan) {
            continue;
        }
        if let Some(folder) = head_folder(orphan, &heads) {
            if under[folder] > 1 {
                headed
                    .entry(folder.to_string())
                    .or_default()
                    .push((*orphan).to_string());
                continue;
            }
            let documents = repo.docs.keys();
            let alone = !documents
                .into_iter()
                .any(|doc| doc != orphan && doc.starts_with(&format!("{folder}/")));
            if alone && describes_its_folder(repo, orphan) {
                lone.push(orphan);
            }
        }
        by_folder
            .entry(folder_of(orphan))
            .or_default()
            .push((*orphan).to_string());
    }
    // Indexed once: scanning every edge for every group and document takes minutes on a large repository.
    let mut linked: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for edge in &repo.edges {
        linked.entry(&edge.from).or_default().insert(&edge.to);
    }
    // A folder's own README is no index for itself.
    let grouped = group_lone_siblings(by_folder, |folder, documents| {
        // One that is only counted leaves its siblings as they are.
        if documents.iter().all(|doc| lone.contains(&doc.as_str())) {
            return false;
        }
        search
            .existing_indexes(folder)
            .iter()
            .all(|index| documents.iter().any(|doc| doc == index))
    });
    let grouped = grouped
        .into_iter()
        .map(|(folder, docs)| (folder, docs, None));
    let headed = headed.into_iter().map(|(folder, docs)| {
        let index = heads[folder.as_str()].to_string();
        (folder, docs, Some(index))
    });
    // The pages that link or name every one of `documents`.
    let listing = |documents: &[String]| -> BTreeSet<&str> {
        // A page anywhere that already links the whole group.
        let mut listing: BTreeSet<&str> = linked
            .iter()
            .filter(|(_, to)| documents.iter().all(|doc| to.contains(doc.as_str())))
            .map(|(from, _)| *from)
            .collect();
        // Also a page whose code spans name every document, including by a path written from another folder.
        let mut named: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for doc in documents {
            for (source, ..) in repo.code_mentions.get(doc).into_iter().flatten() {
                named.entry(source).or_default().insert(doc);
            }
        }
        // A bare name that fits several files, such as `README.md`, names none of them.
        for mention in repo
            .unresolved_code_mentions
            .iter()
            .filter(|mention| mention.reference.contains('/') || mention.candidates.len() == 1)
        {
            for doc in documents
                .iter()
                .filter(|doc| mention.candidates.contains(doc))
            {
                named.entry(&mention.source).or_default().insert(doc);
            }
        }
        listing.extend(
            named
                .into_iter()
                // Naming one file is a passing mention; naming every file of a group is a list of them.
                .filter(|(_, docs)| docs.len() == documents.len() && documents.len() > 1)
                .map(|(source, _)| source),
        );
        listing
    };
    let groups = grouped.chain(headed).map(|(folder, documents, index)| {
        let folder = folder.as_str();
        // Only the folder's own index needs a route from elsewhere: it takes the rest.
        let all = documents;
        let documents = index
            .clone()
            .map_or_else(|| all.clone(), |index| vec![index]);
        let mut existing: BTreeSet<&str> = search.existing_indexes(folder).into_iter().collect();
        existing.extend(listing(&documents));
        // A folder named in passing by a changelog or a report says nothing about who owns it.
        existing.extend(
            repo.folder_mentions
                .get(folder)
                .into_iter()
                .flatten()
                .map(String::as_str)
                .filter(|source| {
                    // A skill or a nested instruction file elsewhere in the tree describes its own subject.
                    let home = folder_of(source);
                    let above = home.is_empty()
                        || folder == home
                        || folder.starts_with(&format!("{home}/"));
                    above && documents.iter().any(|doc| search.is_index_for(source, doc))
                }),
        );
        NeedsRoute {
            folder: folder.to_string(),
            existing_indexes: existing
                .into_iter()
                // A page that nobody reaches leads nobody on, and two of them would each point at the other.
                .filter(|index| **index == repo.root_doc || covered.contains(*index))
                // The front page owns no top-folder document that it does not name.
                .filter(|index| !documents.iter().any(|doc| doc == index))
                .filter(|index| {
                    !(folder.is_empty()
                        && (**index == repo.root_doc || index.eq_ignore_ascii_case("README.md")))
                })
                .map(str::to_string)
                .collect(),
            documents: all,
            index,
        }
    });
    let (groups, listed) = without_listed(groups.collect(), &listing, covered);
    let mut needed: Vec<NeedsRoute> = Vec::new();
    let mut named: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut described: Vec<&str> = Vec::new();
    let mut packages: Vec<&str> = Vec::new();
    let mut packaged = 0;
    let mut in_text: Vec<String> = Vec::new();
    for mut group in groups {
        if group.folder.is_empty() {
            let named = named_in_plain_text(repo, &group.documents, covered);
            group.documents.retain(|doc| !named.contains_key(doc));
            in_text.extend(
                named
                    .iter()
                    .map(|(doc, (page, line))| format!("{doc} at {page}:{line}")),
            );
        }
        if group.existing_indexes.is_empty() {
            if let Some(readme) = &group.index
                && heads_a_package(repo, readme)
            {
                packages.push(repo.docs[readme].path.as_str());
                packaged += group.documents.len();
                continue;
            }
            let head = group
                .index
                .as_ref()
                .and_then(|index| named_by(repo, folder_of(&repo.docs[index].path), covered));
            group.documents.retain(|doc| {
                let by = head.or_else(|| named_by(repo, folder_of(&repo.docs[doc].path), covered));
                if let Some(by) = by {
                    *named.entry(by).or_default() += 1;
                    return false;
                }
                let alone = lone.iter().find(|readme| *readme == doc);
                described.extend(alone);
                alone.is_none()
            });
        }
        if !group.documents.is_empty() {
            needed.push(group);
        }
    }
    needed.sort_by(|a, b| a.folder.cmp(&b.folder));
    let mut notes = Vec::new();
    if !listed.is_empty() {
        let count: usize = listed.iter().map(|(group, _)| group.documents.len()).sum();
        let places: Vec<String> = listed
            .iter()
            .map(|(group, page)| format!("{}/ in {page}", group.folder))
            .collect();
        let places: Vec<&str> = places.iter().map(String::as_str).collect();
        notes.push(format!(
            "{count} documents not listed, because another page names each of them: {}; whoever reads that page finds them",
            sample(&places)
        ));
    }
    if !named.is_empty() {
        let count: usize = named.values().sum();
        let places: Vec<String> = named
            .keys()
            .map(|(folder, source)| format!("{folder}/ in {source}"))
            .collect();
        let places: Vec<&str> = places.iter().map(String::as_str).collect();
        notes.push(format!(
            "{count} document{} not listed, because a reached document already names the folder that holds them: {}",
            if count == 1 { "" } else { "s" },
            sample(&places)
        ));
    }
    if !in_text.is_empty() {
        notes.push(format!(
            "{} named in plain text only: {}; make the name a link there if a task needs the document",
            if in_text.len() == 1 {
                "1 document is".to_string()
            } else {
                format!("{} documents are", in_text.len())
            },
            in_text.join(", ")
        ));
    }
    if !packages.is_empty() {
        notes.push(format!(
            "{packaged} documents not listed, because each belongs to a package with a README of its own: {}; link the ones a task should open from elsewhere",
            sample(&packages)
        ));
    }
    if !described.is_empty() {
        notes.push(format!(
            "{} document{} not listed, because each is the README of a folder with no other document: {}; link the ones a task should open from elsewhere",
            described.len(),
            if described.len() == 1 { "" } else { "s" },
            sample(&described)
        ));
    }
    (needed, notes)
}
