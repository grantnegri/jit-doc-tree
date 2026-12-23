//! Documents that no task opens by a route of its own: a record of one day or one release, a translation or an exact
//! copy of another document, a test's input, a legal text, evidence kept from a check, and a form that the code host fills
//! in. `fix` counts them by kind instead of drafting a row for each.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// ISO 639-1 language codes, without `en`: the English page is the one that others translate.
const LANGUAGES: &str = "aa ab ae af ak am an ar as av ay az ba be bg bh bi bm bn bo br bs ca ce ch co cr cs cu cv cy \
da de dv dz ee el eo es et eu fa ff fi fj fo fr fy ga gd gl gn gu gv ha he hi ho hr ht hu hy hz ia id ie ig ii ik io \
is it iu ja jv ka kg ki kj kk kl km kn ko kr ks ku kv kw ky la lb lg li ln lo lt lu lv mg mh mi mk ml mn mr ms mt my \
na nb nd ne ng nl nn no nr nv ny oc oj om or os pa pi pl ps pt qu rm rn ro ru rw sa sc sd se sg si sk sl sm sn so sq \
sr ss st su sv sw ta te tg th ti tk tl tn to tr ts tt tw ty ug uk ur uz ve vi vo wa wo xh yi yo za zh zu";

/// Folders that hold the language folders of translated pages.
const TRANSLATION_FOLDERS: [&str; 4] = ["translations", "i18n", "locales", "l10n"];

/// `ja`, `pt-BR`, `zh_Hans`.
fn is_language(tag: &str) -> bool {
    let (language, region) = tag.split_once(['-', '_']).unwrap_or((tag, ""));
    LANGUAGES
        .split_whitespace()
        .any(|code| language.eq_ignore_ascii_case(code))
        && (region.is_empty()
            || matches!(region.len(), 2 | 4) && region.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Whether `path` says another language's page again: it sits in a language folder or carries a language suffix, and
/// the page it translates is in the tree.
fn is_translation(path: &str, exists: &impl Fn(&str) -> bool) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let (name, folders) = parts.split_last().unwrap_or((&"", &[]));
    for (at, folder) in folders.iter().enumerate() {
        if !is_language(folder) {
            continue;
        }
        let wrapper = at.checked_sub(1).map(|i| folders[i]);
        if wrapper.is_some_and(|w| TRANSLATION_FOLDERS.contains(&w)) {
            return true;
        }
        let without = |from: usize| [&parts[..from], &parts[at + 1..]].concat().join("/");
        if exists(&without(at)) || wrapper == Some("docs") && exists(&without(at - 1)) {
            return true;
        }
    }
    let Some(stem) = name.strip_suffix(".md") else {
        return false;
    };
    stem.match_indices(['.', '_', '-']).any(|(at, _)| {
        let original = [folders, &[&format!("{}.md", &stem[..at])]]
            .concat()
            .join("/");
        is_language(&stem[at + 1..]) && exists(&original)
    })
}

/// Whether a text ends or starts with a date, `2026-11-03` or `20261103`.
fn is_dated(name: &str) -> bool {
    let is_date = |text: &str| {
        let digits: String = text.chars().filter(|c| *c != '-').collect();
        (text.len() == 8 || text.len() == 10 && text.split('-').map(str::len).eq([4, 2, 2]))
            && digits.len() == 8
            && digits.chars().all(|c| c.is_ascii_digit())
            && matches!(&digits[..2], "19" | "20")
            && matches!(digits[4..6].parse(), Ok(1..=12))
            && matches!(digits[6..].parse(), Ok(1..=31))
    };
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_digit());
    [8, 10].iter().any(|&length| {
        name.get(..length)
            .is_some_and(|start| is_date(start) && edge(name[length..].chars().next()))
            || name
                .len()
                .checked_sub(length)
                .and_then(|at| Some((name.get(at..)?, at)))
                .is_some_and(|(end, at)| is_date(end) && edge(name[..at].chars().next_back()))
    })
}

/// Whether the file is named for a date, or sits in a folder that is, `2026-11-03.md` or `tier-audit-2026-09-15.md`, or for a release, `v2.4.1.md`:
/// a record that a task opens by looking through the series rather than through a row of its own.
fn is_record(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let version = stem.strip_prefix(['v', 'V']).unwrap_or(stem);
    is_dated(stem)
        || path.split('/').rev().skip(1).any(is_dated)
        || version.contains('.')
            && version
                .split('.')
                .all(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

fn is_fixture(path: &str) -> bool {
    path.split('/')
        .rev()
        .skip(1)
        .any(|folder| matches!(folder, "fixtures" | "__fixtures__" | "testdata"))
}

/// Whether `path` sits in a folder of evidence, such as `docs/qa-evidence/`. The folder's own index is no evidence.
fn is_evidence(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let index = ["README.md", "index.md"]
        .iter()
        .any(|index| name.eq_ignore_ascii_case(index));
    let folder = if index {
        folder.rsplit_once('/').map_or("", |(above, _)| above)
    } else {
        folder
    };
    folder.split(['/', '-', '_']).any(|word| word == "evidence")
}

/// Whether the code host copies the file into a new issue or pull request.
fn is_forge_template(path: &str) -> bool {
    path.to_ascii_lowercase().split('/').any(|part| {
        let stem = part.strip_suffix(".md").unwrap_or(part);
        let stem = stem.strip_suffix('s').unwrap_or(stem);
        matches!(
            stem,
            "issue_template" | "pull_request_template" | "merge_request_template"
        )
    })
}

/// The first few of `paths`, and how many more there are.
pub(super) fn sample(paths: &[&str]) -> String {
    let shown = paths[..paths.len().min(3)].join(", ");
    match paths.len().saturating_sub(3) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

fn is_legal(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    ["license", "licence", "copying", "notice"]
        .iter()
        .any(|word| {
            name.strip_prefix(word)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphabetic()))
        })
}

/// The orphans among `orphans` that need no route of their own, and a note for each kind that counts them.
pub(super) fn routeless<'a>(
    repo_root: &Path,
    orphans: &[&'a str],
    documents: &BTreeSet<&str>,
) -> (BTreeSet<&'a str>, Vec<String>) {
    let exists = |path: &str| documents.contains(path);
    let mut copies: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for doc in documents {
        // Two pages that hold only the same headings are both still to be written, not one copied.
        if let Ok(text) = fs::read_to_string(repo_root.join(doc))
            && text
                .lines()
                .any(|line| !line.trim().is_empty() && !line.starts_with('#'))
        {
            copies.entry(text).or_default().push(doc);
        }
    }
    let orphaned: BTreeSet<&str> = orphans.iter().copied().collect();
    let copied: BTreeSet<&str> = copies
        .values()
        .filter(|same| same.len() > 1)
        .flat_map(|same| {
            // One of them keeps its place: a copy that is already routed, or the one with the shortest path.
            let keeper = same
                .iter()
                .copied()
                .min_by_key(|doc| (orphaned.contains(doc), doc.len(), *doc));
            same.iter().copied().filter(move |doc| Some(*doc) != keeper)
        })
        .collect();
    let mut kinds: [(&str, Vec<&str>); 7] = [
        ("record named for its date or release", Vec::new()),
        ("translation", Vec::new()),
        ("copy of another document", Vec::new()),
        ("test fixture", Vec::new()),
        ("legal text", Vec::new()),
        ("template for issues or pull requests", Vec::new()),
        ("piece of evidence from a past check", Vec::new()),
    ];
    for &orphan in orphans {
        let kind = if is_record(orphan) {
            0
        } else if is_translation(orphan, &exists) {
            1
        } else if copied.contains(orphan) {
            2
        } else if is_fixture(orphan) {
            3
        } else if is_legal(orphan) {
            4
        } else if is_forge_template(orphan) {
            5
        } else if is_evidence(orphan) {
            6
        } else {
            continue;
        };
        kinds[kind].1.push(orphan);
    }
    let mut found = BTreeSet::new();
    let mut notes = Vec::new();
    for (kind, paths) in kinds {
        if paths.is_empty() {
            continue;
        }
        notes.push(format!(
            "{} document{} not drafted, because each is a {kind}: {}; route the folder that holds them, or mark them `jit-unrouted`",
            paths.len(),
            if paths.len() == 1 { "" } else { "s" },
            sample(&paths)
        ));
        found.extend(paths);
    }
    (found, notes)
}

#[cfg(test)]
mod tests {
    use super::{is_evidence, is_forge_template, is_record, is_translation};

    #[test]
    fn a_translation_is_a_language_page_of_one_that_exists() {
        let exists = |path: &str| {
            [
                "README.md",
                "docs/guide.md",
                "skills/go/SKILL.md",
                "docs/api.md",
            ]
            .contains(&path)
        };
        for path in [
            "README.zh-CN.md",
            "README_ja.md",
            "docs/ja-JP/guide.md",
            "docs/zh/skills/go/SKILL.md",
            "translations/ar/anything.md",
        ] {
            assert!(is_translation(path, &exists), "{path}");
        }
        // A short folder or suffix that is not a language, or has no original, is an ordinary page.
        for path in [
            "docs/db/guide.md",
            "docs/ml/only.md",
            "docs/api-v2.md",
            "notes.de.md",
        ] {
            assert!(!is_translation(path, &exists), "{path}");
        }
        assert!(is_record("releases/2026.8.2.md") && is_record("v1.0.0.md"));
        assert!(!is_record("python-3.md") && !is_record("v2.md"));
        assert!(is_record("runs/login-20260910/RESULT.md") && is_record("2026-11-03/notes.md"));
        assert!(!is_record("ids/12345678.md") && !is_record("runs/120260910/a.md"));
    }

    #[test]
    fn templates_and_evidence_are_told_by_their_place() {
        for path in [
            ".github/PULL_REQUEST_TEMPLATE.md",
            "docs/pull_request_template.md",
            ".github/ISSUE_TEMPLATE/bug.md",
            ".gitlab/merge_request_templates/Default.md",
        ] {
            assert!(is_forge_template(path), "{path}");
        }
        assert!(!is_forge_template("docs/templates/issue.md"));
        assert!(is_evidence("docs/qa-evidence/login/README.md"));
        assert!(!is_evidence("docs/evidence/README.md") && !is_evidence("docs/evidence.md"));
    }
}
