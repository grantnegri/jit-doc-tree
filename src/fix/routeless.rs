//! Documents that no task opens by a route of its own: a record of one day or one release, a translation or an exact
//! copy of another document, a test's input, a legal text, evidence kept from a check, and a form that the code host fills
//! in, a page that says it is archived or replaced, and one in a folder whose README says so. `fix` counts them by kind instead of drafting a row for each.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::readers::loaded_by_code;
use super::target::{body_after_frontmatter, first_sentence, frontmatter_lines};
use crate::tokens::{markdown_lines, parse_atx_heading, strip_md_links_and_code};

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
    path.split('/').rev().skip(1).any(|folder| {
        matches!(
            folder,
            "fixtures" | "__fixtures__" | "test-fixtures" | "test_fixtures" | "testdata"
        )
    })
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

/// Words that say a page is out of use, when they are about the page itself.
const RETIRED: [&str; 5] = [
    "archived",
    "superseded",
    "obsolete",
    "retired",
    "historical",
];

/// What a page calls itself: "This runbook is archived."
const PAGE_WORDS: [&str; 18] = [
    "page",
    "document",
    "doc",
    "file",
    "guide",
    "runbook",
    "playbook",
    "plan",
    "spec",
    "specification",
    "design",
    "proposal",
    "readme",
    "note",
    "adr",
    "rfc",
    "checklist",
    "tutorial",
];

/// Whether `text`, in lowercase, starts by saying that its subject is out of use. "Archived plans live here" speaks of
/// other things, and a page that is only deprecated still holds until something replaces it.
fn says_retired(text: &str) -> bool {
    // What is replaced only in part still holds for the rest: "superseded in part by B", "replaced by B, partly".
    let sentence = first_sentence(text);
    let all: Vec<&str> = sentence
        .split_whitespace()
        // A dash stays as an empty word: "Historical — partially built" is retired as a whole.
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .collect();
    let retired = |word: &str| RETIRED.contains(&word) || matches!(word, "replaced" | "deprecated");
    let after = all.iter().position(|word| retired(word));
    let after = after.map_or(&all[..0], |at| &all[at + 1..]);
    if matches!(after, ["partly" | "partially", ..] | ["in", "part", ..])
        || matches!(after, [.., "partly" | "partially"] | [.., "in", "part"])
    {
        return false;
    }
    let mut words = text
        .split(|c: char| c.is_whitespace() || "—–".contains(c))
        .filter(|word| !word.is_empty())
        .skip_while(|word| matches!(*word, "now" | "been" | "being" | "fully" | "since"));
    let Some(first) = words.next() else {
        return false;
    };
    let word = first.trim_matches(|c: char| !c.is_alphanumeric());
    let dash_follows = text
        .split_once(first)
        .is_some_and(|(_, rest)| rest.trim_start().starts_with(['—', '–']));
    let stops = first.ends_with(|c: char| !c.is_alphanumeric()) || dash_follows;
    let next = words.next().unwrap_or_default();
    let goes_on = next.is_empty()
        || !next.starts_with(char::is_alphanumeric)
        || matches!(
            next,
            "by" | "in" | "on" | "as" | "since" | "and" | "with" | "after" | "from" | "for"
        );
    match word {
        "replaced" => matches!(next, "by" | "with"),
        "deprecated" => {
            (stops || goes_on)
                && [
                    "use",
                    "see",
                    "replaced",
                    "superseded",
                    "favor",
                    "favour",
                    "instead",
                ]
                .iter()
                .any(|cue| {
                    text.split(|c: char| !c.is_alphanumeric())
                        .any(|word| word == *cue)
                })
        }
        "no" => {
            next == "longer" && {
                let rest = words.next().unwrap_or_default();
                ["maintained", "used", "current", "valid", "applies", "in"]
                    .iter()
                    .any(|word| rest.starts_with(word))
            }
        }
        "kept" => text.contains("for history") || text.contains("for historical"),
        _ => RETIRED.contains(&word) && (stops || goes_on),
    }
}

/// Whether one sentence of a page's opening says that the page is archived or replaced: "Archived.", "Status:
/// superseded by B", "This runbook has been replaced by B."
fn retires_the_page(sentence: &str) -> bool {
    let lower = sentence.to_lowercase();
    let mut text = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
    for label in ["status", "state", "note", "warning", "notice", "important"] {
        if let Some(rest) = text.strip_prefix(label)
            && let Some(rest) = rest.trim_start().strip_prefix(':')
        {
            text = rest.trim_start_matches(|c: char| !c.is_alphanumeric());
        }
    }
    let Some(after_this) = text.strip_prefix("this ") else {
        return says_retired(text);
    };
    let words: Vec<&str> = after_this.split_whitespace().collect();
    // "This page is", "This old setup guide has been".
    (0..words.len().min(4)).any(|at| {
        PAGE_WORDS.contains(&words[at])
            && words
                .get(at + 1)
                .is_some_and(|verb| matches!(*verb, "is" | "was" | "has" | "are"))
            && says_retired(
                words[at + 2..]
                    .join(" ")
                    .trim_start_matches("an ")
                    .trim_start_matches("a "),
            )
    })
}

/// Whether a page's frontmatter, title or first paragraphs say that it is archived or replaced.
fn is_retired(text: &str) -> bool {
    let in_header = frontmatter_lines(text).is_some_and(|header| {
        header.lines().any(|line| {
            line.split_once(':').is_some_and(|(key, value)| {
                let value = value.trim().trim_matches(['"', '\'']).to_lowercase();
                match key.trim().to_lowercase().as_str() {
                    "status" | "state" => says_retired(&value),
                    "archived" | "superseded" | "obsolete" => value == "true",
                    "superseded_by" | "superseded-by" | "replaced_by" | "replaced-by" => {
                        !matches!(value.as_str(), "" | "null" | "~" | "none" | "[]")
                    }
                    _ => false,
                }
            })
        })
    });
    if in_header {
        return true;
    }
    let (title, paragraphs) = opening(text);
    let marked = RETIRED[..4].iter().any(|word| {
        title.contains(&format!("({word}"))
            || title.contains(&format!("[{word}]"))
            || title.starts_with(&format!("{word}:"))
    });
    marked
        || paragraphs.iter().any(|paragraph| {
            let mut rest = strip_md_links_and_code(paragraph);
            // The notice opens its paragraph; a later sentence can be about something else.
            for _ in 0..2 {
                let sentence = first_sentence(&rest);
                if retires_the_page(&sentence) {
                    return true;
                }
                rest = rest[sentence.len()..].trim_start().to_string();
            }
            false
        })
}

/// The title of a page in lowercase, and the first three paragraphs before its next heading.
fn opening(text: &str) -> (String, Vec<String>) {
    let mut title = None;
    let mut paragraphs = vec![String::new()];
    for line in markdown_lines(body_after_frontmatter(text)) {
        let line = line.text.trim_start_matches(['>', ' ', '\t']).trim_end();
        if let Some((_, heading)) = parse_atx_heading(line) {
            if title.is_some() {
                break;
            }
            title = Some(heading.to_lowercase());
        } else if line.is_empty() || line.starts_with("[!") {
            paragraphs.push(String::new());
        } else if let Some(last) = paragraphs.last_mut() {
            last.push_str(line);
            last.push(' ');
        }
    }
    paragraphs.retain(|paragraph| !paragraph.trim().is_empty());
    paragraphs.truncate(3);
    (title.unwrap_or_default(), paragraphs)
}

/// What a folder's README calls the pages beside it.
const FILE_WORDS: [&str; 8] = [
    "files",
    "documents",
    "docs",
    "pages",
    "plans",
    "notes",
    "designs",
    "reports",
];

/// Whether the README of a folder says that what the folder holds is out of use: "Docs to review (archival)", "Files
/// here are archived", "Archived plans live here", or that the README itself is.
fn archives_its_folder(text: &str) -> bool {
    let retired = |word: &str| RETIRED.contains(&word) || matches!(word, "archive" | "archival");
    let says_so = |sentence: &str| {
        let lower = sentence.to_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        let rest = match words.as_slice() {
            [adjective, files, ..] if FILE_WORDS.contains(files) && retired(adjective) => {
                return true;
            }
            ["this", "folder" | "directory", rest @ ..] => rest,
            [files, "here", rest @ ..] | ["these", files, rest @ ..]
                if FILE_WORDS.contains(files) =>
            {
                rest
            }
            _ => return false,
        };
        // "This folder holds the code that restores archived projects" is about something else.
        matches!(
            rest,
            ["is" | "are" | "holds" | "contains" | "keeps", said @ ..]
                if said.iter().take(4).any(|word| retired(word)) && !said.contains(&"not")
        )
    };
    let (title, paragraphs) = opening(text);
    let aside = title.split(['(', '[']).nth(1).unwrap_or_default();
    is_retired(text)
        || retired(title.trim())
        || retired(aside.trim_end_matches([')', ']', ' ']))
        || says_so(&title)
        || paragraphs
            .iter()
            .any(|paragraph| says_so(&first_sentence(&strip_md_links_and_code(paragraph))))
}

/// The folders below the root whose README says that they hold what is out of use, each with a `/` behind it.
fn archived_folders(repo_root: &Path, documents: &BTreeSet<&str>) -> Vec<String> {
    documents
        .iter()
        .filter_map(|doc| {
            let (folder, name) = doc.rsplit_once('/')?;
            let is_index = ["README.md", "index.md"]
                .iter()
                .any(|index| name.eq_ignore_ascii_case(index));
            let text = is_index.then(|| fs::read_to_string(repo_root.join(doc)).ok())??;
            archives_its_folder(&text).then(|| format!("{folder}/"))
        })
        .collect()
}

/// The first few of `paths`, and how many more there are.
pub(super) fn sample(paths: &[&str]) -> String {
    let shown = paths[..paths.len().min(3)].join(", ");
    match paths.len().saturating_sub(3) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Whether `path` came with somebody else's code.
fn is_vendored(path: &str) -> bool {
    path.split('/')
        .rev()
        .skip(1)
        .any(|folder| matches!(folder, "vendor" | "third_party" | "node_modules"))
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
    let archived = archived_folders(repo_root, documents);
    let mut kinds: [(&str, Vec<&str>); 11] = [
        ("record named for its date or release", Vec::new()),
        ("translation", Vec::new()),
        ("copy of another document", Vec::new()),
        ("test fixture", Vec::new()),
        ("legal text", Vec::new()),
        ("template for issues or pull requests", Vec::new()),
        ("piece of evidence from a past check", Vec::new()),
        (
            "page whose opening says it is archived or replaced",
            Vec::new(),
        ),
        (
            "page in a folder whose README says it holds archived pages",
            Vec::new(),
        ),
        ("page of vendored code", Vec::new()),
        ("prompt or other text that the code loads", Vec::new()),
    ];
    let mut others = Vec::new();
    for &orphan in orphans {
        let kind = if is_vendored(orphan) {
            9
        } else if is_record(orphan) {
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
        } else if archived
            .iter()
            .any(|folder| orphan.starts_with(folder.as_str()))
        {
            8
        } else if fs::read_to_string(repo_root.join(orphan)).is_ok_and(|text| is_retired(&text)) {
            7
        } else {
            others.push(orphan);
            continue;
        };
        kinds[kind].1.push(orphan);
    }
    kinds[10].1.extend(loaded_by_code(repo_root, &others));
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
    use super::{
        archives_its_folder, is_evidence, is_forge_template, is_record, is_retired, is_translation,
    };

    #[test]
    fn a_page_is_retired_when_its_own_opening_says_so() {
        for text in [
            "# Old\n\n> **Archived.** Kept for the record.\n",
            "# Old (archived)\n\nHow to run it.\n",
            "---\nstatus: superseded\n---\n# Old\n",
            "# Old\n\nStatus: Superseded by [B](b.md)\n",
            "# Old\n\n> [!WARNING]\n> This runbook has been replaced by [B](b.md).\n\nText.\n",
            "# Old\n\n**Status:** Historical — partially implemented, then superseded on 2026-07-16\n",
            "# Old\n\nThis page is no longer maintained.\n",
            "# Old\n\nThis page is deprecated: use b.md.\n",
            "# Old\n\nThis is about X. This old guide is obsolete.\n",
        ] {
            assert!(is_retired(text), "{text}");
        }
        for text in [
            "# Why\n\n> Status: superseded in part by [B](b.md).\n",
            "# Why\n\n> **Superseded in part.** The rest holds.\n",
            "# Why\n\nThis page is superseded by [B](b.md) in part.\n",
            "# Why\n\nThis page has been partly replaced by [B](b.md).\n",
            "---\nstatus: superseded in part\n---\n# Why\n",
            "# Plans\n\nArchived plans live in this folder.\n",
            "# Errors\n\nDeprecated options and their replacements.\n",
            "> [!WARNING]\n> Deprecated.\n\nHow to build the old core.\n",
            "# Restore\n\nHow to restore an archived project.\n",
            "# Jobs\n\nThis page is about jobs.\n\n## Old runner\n\nArchived.\n",
            "# Users\n\nThis project is archived when its owner leaves.\n",
            "---\nstatus: active\n---\n# New\n\nIt replaced the old guide.\n",
        ] {
            assert!(!is_retired(text), "{text}");
        }
    }

    #[test]
    fn a_folder_is_archived_when_its_readme_says_so() {
        for text in [
            "# Docs To Review (archival)\n\nNot published.\n",
            "# Archive\n\nOld plans.\n",
            "# Old plans\n\nFiles here are internal / archival.\n",
            "# Old plans\n\nThis folder holds archived designs.\n",
            "# Plans\n\nArchived plans live in this folder.\n",
        ] {
            assert!(archives_its_folder(text), "{text}");
        }
        for text in [
            "# Projects\n\nThis folder holds the code that restores archived projects.\n",
            "# Archive API\n\nHow to call it.\n",
            "# Plans\n\nFiles here are not archived.\n",
            "# Plans\n\nCurrent work.\n\n## Archived\n\nFiles here are archived.\n",
        ] {
            assert!(!archives_its_folder(text), "{text}");
        }
    }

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
