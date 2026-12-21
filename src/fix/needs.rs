//! The orphans no existing file owns, grouped into one decision each for the author.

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

/// One group per folder of orphans that no file owns and no drafted row reaches, with the indexes that could route it.
pub(super) fn needs_routes(
    repo: &ParsedRepo,
    search: &OwnerSearch<'_>,
    unowned: &[&str],
    covered: &BTreeSet<String>,
) -> Vec<NeedsRoute> {
    let mut by_folder: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for orphan in unowned {
        if covered.contains(*orphan) {
            continue;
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
    group_lone_siblings(by_folder, |folder, documents| {
        search
            .existing_indexes(folder)
            .iter()
            .all(|index| documents.iter().any(|doc| doc == index))
    })
    .into_iter()
    .map(|(folder, documents)| {
        let folder = folder.as_str();
        let mut existing: BTreeSet<&str> = search.existing_indexes(folder).into_iter().collect();
        // A page anywhere that already links or names the whole group is the one to route.
        existing.extend(
            linked
                .iter()
                .filter(|(_, to)| documents.iter().all(|doc| to.contains(doc.as_str())))
                .map(|(from, _)| *from),
        );
        // Also a page whose code spans name every document, including by a path written from another folder.
        let mut named: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for doc in &documents {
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
                // The front page owns no top-folder document that it does not name.
                .filter(|index| !documents.iter().any(|doc| doc == index))
                .filter(|index| {
                    !(folder.is_empty()
                        && (**index == repo.root_doc || index.eq_ignore_ascii_case("README.md")))
                })
                .map(str::to_string)
                .collect(),
            documents,
        }
    })
    .collect()
}
