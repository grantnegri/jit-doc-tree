//! `names`: code names that instructions and guides still use and the code no longer has.
//!
//! A name counts as code when it stands alone in backticks and looks like an identifier someone chose: `parse_config`,
//! `parseConfig()`. It is missing when no other file in the repository contains it as a whole word.
//!
//! Most missing names were never here: they belong to another tool, or stand for something the reader fills in. A name is
//! gone when the code had it at the commit that last changed the guide's line.

mod history;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::{RepoConfig, matches_scope_pattern};
use crate::parser::is_client_instruction_file;
use history::{Line, any_text, git};

/// Files people and agents act on, along with every file an agent client loads. Change logs, plans and records may name
/// what is gone.
const GUIDES: &[&str] = &[
    "README.md",
    "CONTRIBUTING.md",
    "SKILL.md",
    "ARCHITECTURE.md",
    "copilot-instructions.md",
];

/// Languages whose names are worth offering as what a missing one became.
const CODE: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte", "rs", "py", "go",
    "java", "kt", "swift", "rb", "php", "cs", "c", "h", "cc", "cpp", "hpp", "scala",
];

/// What a pattern for more guides takes. Any other file has to be named by its whole path.
const PROSE: &[&str] = &["md", "mdc", "mdx", "markdown", "txt", "rst", "adoc"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Missing {
    pub name: String,
    pub file: String,
    pub line: usize,
    /// The code had it when this line, or another that names it, was written.
    pub gone: bool,
    /// Names the code does have that contain this one, or that it contains: often what it was renamed to.
    pub near: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Names {
    pub guides: usize,
    pub checked: usize,
    /// Those that are gone first.
    pub missing: Vec<Missing>,
    /// There was a full history to look in.
    pub history: bool,
    /// Guides under a folder that the inventory leaves out unless the configuration opts it in.
    pub left_out: Vec<String>,
}

fn is_guide(path: &str, root_doc: &str, config: &RepoConfig) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    GUIDES.contains(&name)
        || path.contains(".cursor/rules/")
        || path.contains(".claude/rules/")
        || is_client_instruction_file(path, root_doc, config)
}

/// Check the guides under `folder` against the whole repository that holds it. `extra` are patterns for more files to
/// read as guides, whatever the configuration leaves out.
pub fn find(
    folder: &Path,
    root_doc: &str,
    config: &RepoConfig,
    extra: &[String],
) -> Result<Names, String> {
    let top = git(folder, &["rev-parse", "--show-toplevel"], None)?;
    let root = PathBuf::from(top.trim_end_matches(['\r', '\n']));
    let root = root
        .canonicalize()
        .map_err(|error| format!("cannot open {}: {error}", root.display()))?;
    // Paths in the configuration and in the answer start at the folder asked about.
    let inside = git(folder, &["rev-parse", "--show-prefix"], None)?;
    let inside = inside.trim_end_matches(['\r', '\n']);

    // New files count before their first commit; ignored ones never do.
    let every = [
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    let every = git(&root, &every, None)?;
    let marked = marked_files(&root, &every)?;
    let every: BTreeSet<&str> = every.split('\0').filter(|file| !file.is_empty()).collect();
    let is_ours = |file: &str| {
        !marked.contains(file)
            && !file.ends_with(".min.js")
            && !file
                .split('/')
                .any(|part| matches!(part, "node_modules" | "vendor" | "third_party"))
    };
    // A folder of guides can hold scripts, and those are code.
    let is_asked = |path: &str| {
        let is_prose = path
            .rsplit_once('.')
            .is_some_and(|(_, extension)| PROSE.contains(&extension));
        extra.iter().any(|pattern| {
            is_prose && matches_scope_pattern(path, pattern)
                || pattern.trim_start_matches("./") == path
        })
    };
    // A guide is no evidence that the code has a name, not even one that is out of scope.
    let holds_guidance = |file: &str| match file.strip_prefix(inside) {
        Some(path) => is_asked(path) || is_guide(path, root_doc, config),
        None => is_guide(file, root_doc, config),
    };
    let (mut guides, mut left_out) = (Vec::new(), Vec::new());
    for file in &every {
        let Some(path) = file.strip_prefix(inside) else {
            continue;
        };
        if is_asked(path) {
            guides.push(*file);
        } else if is_ours(file) && is_guide(path, root_doc, config) {
            if config.is_active_doc_path(path) {
                guides.push(*file);
            } else if RepoConfig::default_excluded_folder(path).is_some() {
                left_out.push(path.to_string());
            }
        }
    }
    let mut wanted: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for guide in &guides {
        for (line, name) in code_names(&text(&root, guide).unwrap_or_default()) {
            let places = wanted.entry(name).or_default();
            places.push(((*guide).to_string(), line));
        }
    }
    // Vendored and generated files are searched too: a name that lives there is not gone.
    let is_code =
        |file: &str| !holds_guidance(file) && !file.ends_with(".md") && !file.ends_with(".mdx");
    let code: Vec<&str> = every.iter().copied().filter(|file| is_code(file)).collect();
    let asked: HashSet<&str> = wanted.keys().map(String::as_str).collect();
    let found = parallel(&code, |file| {
        let text = text(&root, file).unwrap_or_default();
        // A file can also be named after what it holds.
        let all = || words(file).chain(words(&text));
        let known: HashSet<String> = all()
            .filter(|word| asked.contains(word))
            .map(str::to_string)
            .collect();
        // Hints come from code. Data files hold millions of words and name nothing.
        let hints: HashSet<String> = if is_source(file) && is_ours(file) {
            all()
                .filter(|word| is_code_name(word))
                .map(str::to_string)
                .collect()
        } else {
            HashSet::new()
        };
        (known, hints)
    });
    let (mut known, mut hints) = (HashSet::new(), HashSet::new());
    for (words, names) in found {
        known.extend(words);
        hints.extend(names);
    }
    let hints: Vec<(String, String)> = hints.into_iter().map(|name| (plain(&name), name)).collect();
    let checked = wanted.len();
    let mut missing: Vec<Missing> = wanted
        .into_iter()
        .filter(|(name, _)| !known.contains(name))
        .flat_map(|(name, places)| {
            let near = near(&name, &hints);
            places.into_iter().map(move |(file, line)| Missing {
                name: name.clone(),
                file,
                line,
                gone: false,
                near: near.clone(),
            })
        })
        .collect();
    let lines: Vec<Line> = missing
        .iter()
        .map(|missing| Line {
            name: &missing.name,
            file: &missing.file,
            line: missing.line,
        })
        .collect();
    let gone = history::once_had(&root, &lines, is_code, |text| words(text).collect());
    let history = gone.is_some();
    // A line may have been touched after the code dropped the name. One line written before that settles it for all.
    let gone: HashSet<String> = missing
        .iter()
        .zip(gone.unwrap_or_default())
        .filter(|(_, gone)| *gone)
        .map(|(missing, _)| missing.name.clone())
        .collect();
    for missing in &mut missing {
        missing.gone = gone.contains(&missing.name);
    }
    missing.sort_by(|a, b| {
        (!a.gone, &a.file, a.line, &a.name).cmp(&(!b.gone, &b.file, b.line, &b.name))
    });
    for missing in &mut missing {
        missing.file.drain(..inside.len());
    }
    Ok(Names {
        guides: guides.len(),
        checked,
        missing,
        history,
        left_out,
    })
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
        .filter(|word| !word.is_empty())
}

/// An underscore inside, or a capital after a small letter. `config`, `README` and `HTTP` are ordinary words too often.
fn is_code_name(word: &str) -> bool {
    let bytes = word.as_bytes();
    let starts = bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'$'));
    starts
        && word.len() > 3
        && (word.trim_matches('_').contains('_')
            || bytes
                .windows(2)
                .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase()))
}

/// Names in backticks, outside fenced blocks: an example block may show anything.
fn code_names(text: &str) -> BTreeSet<(usize, String)> {
    let mut found = BTreeSet::new();
    let mut fence: Option<&str> = None;
    for (index, line) in text.lines().enumerate() {
        let start = line.trim_start();
        if let Some(mark) = ["```", "~~~"]
            .into_iter()
            .find(|mark| start.starts_with(mark))
        {
            match fence {
                Some(open) if open == mark => fence = None,
                None => fence = Some(mark),
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        for part in line.split('`').skip(1).step_by(2) {
            let name = part.trim().trim_end_matches("()");
            if is_code_name(name) && words(name).next() == Some(name) {
                found.insert((index + 1, name.to_string()));
            }
        }
    }
    found
}

/// `parse_config` and `parseConfig` are one name in two styles.
fn plain(word: &str) -> String {
    word.replace('_', "").to_lowercase()
}

/// `hints` pairs each name's plain form with the name.
fn near(name: &str, hints: &[(String, String)]) -> Vec<String> {
    let wanted = plain(name);
    let mut near: Vec<&String> = hints
        .iter()
        .filter(|(other, _)| {
            // A short name is inside too many others to be a hint.
            other.contains(&wanted)
                || (other.len() * 3 > wanted.len() * 2 && wanted.contains(other.as_str()))
        })
        .map(|(_, name)| name)
        .collect();
    near.sort_by_key(|other| (other.len().abs_diff(name.len()), (*other).clone()));
    near.into_iter().take(3).cloned().collect()
}

/// Where a file is, unless it is a link or lies behind one that leaves the repository.
fn inside(root: &Path, file: &str) -> Option<PathBuf> {
    let path = root.join(file);
    let inside =
        path.symlink_metadata().ok()?.is_file() && path.canonicalize().ok()?.starts_with(root);
    inside.then_some(path)
}

/// A file in any encoding. Letters outside ASCII may come out wrong; names in code do not.
fn text(root: &Path, file: &str) -> Option<String> {
    any_text(&std::fs::read(inside(root, file)?).ok()?)
}

/// Files `.gitattributes` calls generated or vendored.
fn marked_files(root: &Path, listed: &str) -> Result<BTreeSet<String>, String> {
    let out = git(
        root,
        &[
            "check-attr",
            "-z",
            "--stdin",
            "linguist-generated",
            "linguist-vendored",
        ],
        Some(listed),
    )?;
    let fields: Vec<&str> = out.split('\0').collect();
    Ok(fields
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|field| matches!(field[2], "set" | "true"))
        .map(|field| field[0].to_string())
        .collect())
}

/// Tests, stories and fixtures repeat themselves on purpose and may import anything.
fn is_test(path: &str) -> bool {
    const FOLDERS: &[&str] = &[
        "test",
        "tests",
        "testing",
        "testdata",
        "testutils",
        "__tests__",
        "__mocks__",
        "mocks",
        "spec",
        "e2e",
        "stories",
        "fixtures",
        "benches",
        "examples",
    ];
    const NAMES: &[&str] = &[
        ".test.",
        ".spec.",
        ".stories.",
        ".e2e.",
        "_test.",
        "_tests.",
        ".test_",
        ".test-",
    ];
    let part = |part: &str| {
        FOLDERS.contains(&part) || part.starts_with("test-") || part.starts_with("test_")
    };
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    folders.split('/').any(part)
        || part(name)
        || NAMES.iter().any(|part| name.contains(part))
        || name == "conftest.py"
}

/// Code that offers names: a language listed above, and not a test.
fn is_source(file: &str) -> bool {
    !is_test(file)
        && file
            .rsplit_once('.')
            .is_some_and(|(_, extension)| CODE.contains(&extension))
}

/// Run `work` over the items on every core and keep the order. Each core takes the next item when it is free, because
/// one file can cost as much as a thousand others.
fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let running: Vec<_> = (0..threads.min(items.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(at) else {
                            return done;
                        };
                        done.push((at, work(item)));
                    }
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|thread| thread.join().expect("a worker panicked"))
            .collect()
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lone_identifiers_in_backticks_count() {
        let found: Vec<String> = code_names(
            "Call `parse_config()` or `readFile`, not `config`, `npm run build_all`, `a.b_c`, `HTTP` or parse_other.\n```\n`in_fence`\n```\n`MAX_SIZE` `__init__`\n",
        )
        .into_iter()
        .map(|(_, name)| name)
        .collect();
        assert_eq!(found, ["parse_config", "readFile", "MAX_SIZE"]);
    }

    #[test]
    fn a_renamed_function_is_offered_as_a_hint() {
        let hints = ["is_always_forbidden_async", "unrelated_name", "forbidden"]
            .map(|name| (plain(name), name.to_string()));
        assert_eq!(
            near("is_always_forbidden", &hints),
            ["is_always_forbidden_async"]
        );
    }
}
