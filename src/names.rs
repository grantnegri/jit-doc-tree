//! `names`: code names and file paths that guides still use and the repository no longer has.
//!
//! A name counts as code when it stands alone in a code span and looks like an identifier someone chose: `parse_config`,
//! `parseConfig()`. It is missing when no other file of the repository contains it as a whole word.
//!
//! Most missing names were never here: they belong to another tool, or stand for something the reader fills in. A name is
//! gone when the code had it at the commit that last changed the guide's line.

mod history;
mod paths;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::{RepoConfig, matches_scope_pattern};
use crate::git_tree::IgnoreFiles;
use crate::guard::DocRole;
use crate::json_min::json_escape;
use crate::parser::{
    extract_explicit_role, is_client_loaded, is_fixture_or_example_path,
    read_documents_with_aliases,
};
use crate::tokens::{inline_code_spans, markdown_lines};
use history::Line;

/// Files people and agents act on, besides those a client loads by itself. Change logs, plans and records may name what
/// is gone.
const GUIDES: [&str; 4] = [
    "README.md",
    "CONTRIBUTING.md",
    "SKILL.md",
    "ARCHITECTURE.md",
];

/// Claude Code's tools whose names could hardly be a project's own. Skills and instructions tell an agent to use them, and
/// code that once held a prompt makes them look gone. `TaskList` or `SendMessage` may well be a project's, so they are not
/// here.
const CLAUDE_CODE_TOOLS: [&str; 20] = [
    "AskUserQuestion",
    "BashOutput",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "KillBash",
    "KillShell",
    "ListMcpResourcesTool",
    "MultiEdit",
    "NotebookEdit",
    "NotebookRead",
    "ReadMcpResourceTool",
    "ScheduleWakeup",
    "SlashCommand",
    "TodoRead",
    "TodoWrite",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
];

/// Where to look.
pub struct Scope<'a> {
    pub repo_root: &'a Path,
    pub rev: Option<&'a str>,
    pub root_doc: &'a str,
    pub config: &'a RepoConfig,
    /// Patterns of documents to check besides the usual guides.
    pub docs: &'a [String],
    /// Check these documents instead of the guides, except change logs, plans and records.
    pub only: Option<&'a BTreeSet<&'a str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub name: String,
    /// It is a file or folder, not a name in the code.
    pub is_path: bool,
    pub path: String,
    pub line: usize,
    /// The code had it when this line, or another that names it, was written, or Git once had the path. Unknown without the
    /// history.
    pub gone: Option<bool>,
    /// Names the code does have that contain this one, or that it contains: often what it was renamed to.
    pub near: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Names {
    pub guides: usize,
    pub checked: usize,
    pub paths: usize,
    /// Those that are gone first.
    pub missing: Vec<Missing>,
    /// `docs` patterns that match no document.
    pub unmatched: Vec<String>,
}

pub fn find(scope: &Scope) -> Result<Names, String> {
    let (top, prefix) = repository(scope)?;
    // The inventory leaves the root `.claude/` folder out, because it needs no routes. Its skills and instructions are
    // read all the same. The owner's own patterns come after this one and can leave it out again.
    let mut config = scope.config.clone();
    config.exclude_prefixes.insert(0, "!.claude/".to_string());
    let (docs, aliases) = read_documents_with_aliases(scope.repo_root, scope.rev, &config)?;
    // A link such as `CLAUDE.md` makes a guide of the document it names.
    let mut called: BTreeMap<&str, Vec<&str>> = docs
        .keys()
        .map(|path| (path.as_str(), vec![path.as_str()]))
        .collect();
    for (alias, owner) in &aliases {
        called.entry(owner).or_default().push(alias);
    }
    let guides: Vec<(&str, &str)> = docs
        .iter()
        .filter(|(path, text)| match scope.only {
            Some(only) => only.contains(path.as_str()) && !is_record(scope, path, text),
            None => called[path.as_str()]
                .iter()
                .any(|path| is_guide(scope, path, text)),
        })
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let unmatched = scope
        .docs
        .iter()
        .filter(|pattern| {
            !called
                .values()
                .flatten()
                .any(|path| matches_scope_pattern(path, pattern))
        })
        .cloned()
        .collect();

    let mut wanted: BTreeMap<String, Vec<(&str, usize)>> = BTreeMap::new();
    for (path, text) in &guides {
        for (line, name) in code_names(text) {
            wanted.entry(name).or_default().push((path, line));
        }
    }
    let checked = wanted.len();
    let (known, hints) = words_of_code(scope, &top, &wanted)?;
    let hints: Vec<(String, String)> = hints.into_iter().map(|name| (plain(&name), name)).collect();
    let mut missing: Vec<Missing> = Vec::new();
    for (name, places) in wanted {
        if known.contains(&name) {
            continue;
        }
        let near = near(&name, &hints);
        missing.extend(places.into_iter().map(|(path, line)| Missing {
            name: name.clone(),
            is_path: false,
            path: path.to_string(),
            line,
            gone: None,
            near: near.clone(),
        }));
    }
    let (paths, lost) = lost_paths(scope, &top, &prefix, &guides)?;
    if !missing.is_empty() {
        let lines: Vec<Line> = missing
            .iter()
            .map(|missing| Line {
                name: &missing.name,
                file: format!("{prefix}{}", missing.path),
                line: missing.line,
            })
            .collect();
        if let Some(gone) = history::once_had(&top, scope.rev, &lines) {
            // A line may have been touched after the code dropped the name. One line written before that settles it for all.
            let gone: HashSet<String> = missing
                .iter()
                .zip(gone)
                .filter(|(_, gone)| *gone)
                .map(|(missing, _)| missing.name.clone())
                .collect();
            for missing in &mut missing {
                missing.gone = Some(gone.contains(&missing.name));
            }
        }
    }
    for missing in &mut missing {
        if CLAUDE_CODE_TOOLS.contains(&missing.name.as_str()) {
            missing.gone = Some(false);
        }
    }
    missing.extend(lost);
    missing.sort_by(|a, b| {
        (a.gone != Some(true), &a.path, a.line, &a.name).cmp(&(
            b.gone != Some(true),
            &b.path,
            b.line,
            &b.name,
        ))
    });
    Ok(Names {
        guides: guides.len(),
        checked,
        paths,
        missing,
        unmatched,
    })
}

/// How many different paths the guides name, and each place that names one no file of today answers.
fn lost_paths(
    scope: &Scope,
    top: &Path,
    prefix: &str,
    guides: &[(&str, &str)],
) -> Result<(usize, Vec<Missing>), String> {
    let mut named = Vec::new();
    for (guide, text) in guides {
        for (line, path) in paths::named_paths(text) {
            named.push((path, guide.to_string(), format!("{prefix}{guide}"), line));
        }
    }
    let count = named
        .iter()
        .map(|(path, ..)| path)
        .collect::<HashSet<_>>()
        .len();
    if named.is_empty() {
        return Ok((0, Vec::new()));
    }
    let committed = |rev| {
        let versions = history::versions(top, rev)?;
        Ok::<_, String>(paths::Files::new(
            versions.into_iter().map(|(_, path)| path),
        ))
    };
    let today = match scope.rev {
        Some(rev) => committed(rev)?,
        None => {
            let listed = listed(top)?;
            let there = listed
                .split('\0')
                .filter(|path| !path.is_empty() && top.join(path).symlink_metadata().is_ok());
            paths::Files::new(there.map(str::to_string))
        }
    };
    let lost = paths::lost(named, &today, &IgnoreFiles::of_worktree(top));
    let last = committed(scope.rev.unwrap_or("HEAD")).ok();
    let found = last
        .filter(|_| !lost.is_empty() && history::is_whole(top))
        .and_then(|last| paths::once_there(top, scope.rev, &lost, &last, &today));
    let missing = lost.into_iter().enumerate().map(|(at, lost)| Missing {
        name: lost.path,
        is_path: true,
        path: lost.guide,
        line: lost.line,
        gone: found.as_ref().map(|found| found[at].0),
        near: found
            .as_ref()
            .map_or(Vec::new(), |found| found[at].1.clone()),
    });
    Ok((count, missing.collect()))
}

/// The files Git tracks and new ones it does not ignore, each followed by a NUL.
fn listed(top: &Path) -> Result<String, String> {
    output(git(top).args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]))
}

/// The top of the Git repository, and what the inventory's paths lack in front to start there. The code is searched from
/// the top, so a name used elsewhere in the repository is not missing from a folder in it.
fn repository(scope: &Scope) -> Result<(PathBuf, String), String> {
    let ask = |what| output(git(scope.repo_root).args(["rev-parse", what]));
    let line = |text: String| text.trim_end_matches(['\n', '\r']).to_string();
    match (ask("--show-toplevel"), scope.rev) {
        // The inventory of a revision starts at the top already.
        (Ok(top), Some(_)) => Ok((line(top).into(), String::new())),
        (Ok(top), None) => Ok((line(top).into(), line(ask("--show-prefix")?))),
        // A bare repository has revisions and no working tree.
        (Err(_), Some(_)) => Ok((scope.repo_root.to_path_buf(), String::new())),
        (Err(error), None) => Err(format!("`names` needs a Git repository: {error}")),
    }
}

fn is_guide(scope: &Scope, path: &str, text: &str) -> bool {
    let config = scope.config;
    let name = path.rsplit('/').next().unwrap_or(path);
    let chosen = path == scope.root_doc || config.is_explicit_startup(path);
    let usual = is_client_loaded(path, scope.root_doc, config)
        || path.starts_with(".agents/rules/")
        || GUIDES.contains(&name)
        || path.contains(".cursor/rules/");
    // A README right in a fixture folder says what the folder holds. Deeper ones, and instruction files, are samples.
    let explains = name == "README.md" && !is_fixture_or_example_path(folder_of(folder_of(path)));
    let sample = is_fixture_or_example_path(path) && !explains || is_vendored(path);
    let record = is_evidence(scope, path, text);
    let usual = chosen || usual && !sample && !record;
    config.is_name_checked(path, usual)
        || scope
            .docs
            .iter()
            .any(|pattern| matches_scope_pattern(path, pattern))
}

fn is_evidence(scope: &Scope, path: &str, text: &str) -> bool {
    scope.config.is_sealed_evidence(path)
        || extract_explicit_role(text)
            .unwrap_or_else(|| scope.config.default_role(path, scope.root_doc))
            == DocRole::Evidence
}

/// Whether a document tells what was or will be, which may name what is gone.
fn is_record(scope: &Scope, path: &str, text: &str) -> bool {
    is_evidence(scope, path, text)
        || path
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| {
                matches!(
                    word,
                    "adr"
                        | "adrs"
                        | "archive"
                        | "archived"
                        | "changelog"
                        | "changelogs"
                        | "changes"
                        | "decisions"
                        | "history"
                        | "migration"
                        | "migrations"
                        | "plan"
                        | "plans"
                        | "proposals"
                        | "releases"
                        | "rfc"
                        | "rfcs"
                )
            })
}

/// Everything that is not a document. Vendored and generated files count: a name that lives there is not gone.
fn is_code(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    !["md", "mdx", "mdc", "cursorrules"]
        .iter()
        .any(|document| extension.eq_ignore_ascii_case(document))
        // It repeats paths that were true once.
        && name != crate::proof::LINKS_FILE
        && !is_release_note(path)
}

/// A fragment of a change log, which goes on naming what was removed: reno, changesets and towncrier keep a file for
/// each change.
fn is_release_note(path: &str) -> bool {
    const FOLDERS: &[&str] = &[
        "releasenotes",
        ".changeset",
        ".changesets",
        "newsfragments",
        "changelog.d",
    ];
    // Towncrier lets a project choose the folder; its files are called `123.bugfix.rst`.
    const KINDS: &[&str] = &[
        "feature",
        "bugfix",
        "doc",
        "removal",
        "misc",
        "deprecation",
        "breaking",
    ];
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut parts = name.split('.');
    let kind = parts.nth(1).unwrap_or("");
    let ending = parts.next_back().unwrap_or("");
    folders.split('/').any(|folder| FOLDERS.contains(&folder))
        || KINDS.contains(&kind) && matches!(ending, "rst" | "txt")
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn is_vendored(path: &str) -> bool {
    path.split('/')
        .any(|part| matches!(part, "node_modules" | "vendor" | "third_party"))
}

/// Which of the wanted names the code has, and every name in it that could be a hint.
fn words_of_code<T: Sync>(
    scope: &Scope,
    top: &Path,
    wanted: &BTreeMap<String, T>,
) -> Result<(HashSet<String>, HashSet<String>), String> {
    let (mut known, mut hints) = (HashSet::new(), HashSet::new());
    if wanted.is_empty() {
        return Ok((known, hints));
    }
    let scan = |text: &str, hints: bool| {
        let known: HashSet<String> = words(text)
            .filter(|word| wanted.contains_key(*word))
            .map(str::to_string)
            .collect();
        let hints: HashSet<String> = words(text)
            .filter(|word| hints && is_code_name(word))
            .map(str::to_string)
            .collect();
        (known, hints)
    };
    // Hints come from the project's own code. Data files hold millions of words and name nothing.
    let gives_hints =
        |path: &str| is_source(path) && !is_vendored(path) && scope.config.is_active_doc_path(path);
    // A file can also be named after what it holds.
    let found = if let Some(rev) = scope.rev {
        let files = history::versions(top, rev)?;
        let mut objects: BTreeMap<String, bool> = BTreeMap::new();
        let mut found = Vec::new();
        for (id, path) in files.iter().filter(|(_, path)| is_code(path)) {
            found.push(scan(path, gives_hints(path)));
            *objects.entry(id.clone()).or_default() |= gives_hints(path);
        }
        let ids: Vec<String> = objects.keys().cloned().collect();
        found.extend(history::read_objects(top, &ids, |id, text| {
            scan(text, objects[id])
        })?);
        found
    } else {
        // New files count before their first commit; ignored ones never do.
        let listed = listed(top)?;
        let listed: BTreeSet<&str> = listed
            .split('\0')
            .filter(|path| !path.is_empty() && is_code(path))
            .collect();
        let listed: Vec<&str> = listed.into_iter().collect();
        let real_top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
        parallel(&listed, |path| {
            let text = read_inside(&real_top, path).unwrap_or_default();
            // A line break keeps the path's last word and the text's first apart.
            scan(&format!("{path}\n{text}"), gives_hints(path))
        })
    };
    for (words, names) in found {
        known.extend(words);
        hints.extend(names);
    }
    Ok((known, hints))
}

/// The text of a file, or `None` when it is gone, binary, a link, or behind a link that leaves the repository.
pub(crate) fn read_inside(top: &Path, path: &str) -> Option<String> {
    let path = top.join(path);
    let inside =
        path.symlink_metadata().ok()?.is_file() && path.canonicalize().ok()?.starts_with(top);
    text_of(&std::fs::read(inside.then_some(path)?).ok()?)
}

/// Text in any encoding that keeps ASCII, or `None` for binary data.
pub(crate) fn text_of(bytes: &[u8]) -> Option<String> {
    (!bytes.contains(&0)).then(|| String::from_utf8_lossy(bytes).into_owned())
}

/// Code whose names are worth offering: a programming language, and not a test, which names what it tests.
fn is_source(path: &str) -> bool {
    const LANGUAGES: &str = " c cc cjs cpp cs cts cxx dart ex exs go h hpp java js jsx kt kts lua m mjs mm mts php py rb rs scala sh svelte swift ts tsx vue zig ";
    const TEST_FOLDERS: &str = " test tests testing testdata testutils __tests__ __mocks__ mocks spec e2e stories fixtures benches examples ";
    let listed = |list: &str, word: &str| list.contains(&format!(" {word} "));
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let is_test = |part: &str| part.starts_with("test-") || part.starts_with("test_");
    listed(LANGUAGES, extension)
        && !folders
            .split('/')
            .any(|part| is_test(part) || listed(TEST_FOLDERS, part))
        && !is_test(name)
        && ![
            ".test.",
            ".spec.",
            ".stories.",
            ".e2e.",
            "_test.",
            "_tests.",
        ]
        .iter()
        .any(|mark| name.contains(mark))
        && name != "conftest.py"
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

/// The lone names in code spans, with their lines. A code block may show anything, so it does not count.
fn code_names(text: &str) -> BTreeSet<(usize, String)> {
    let mut found = BTreeSet::new();
    for (index, line) in markdown_lines(text).iter().enumerate() {
        for (start, end) in inline_code_spans(&line.text) {
            let name = line.text[start..end].trim_matches('`').trim();
            let name = name.trim_end_matches("()");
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

/// Git, without the programs a repository's own settings can have it start: a file watcher, or a transport that fetches
/// what a partial clone left out.
pub(crate) fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .args(["-c", "core.fsmonitor=false"])
        .env("GIT_ALLOW_PROTOCOL", "none")
        .stdin(Stdio::null());
    command
}

/// What a Git command prints, or what it says went wrong.
pub(crate) fn output(command: &mut Command) -> Result<String, String> {
    let out = command
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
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

/// Why the history could not tell, and what helps.
pub const NO_HISTORY: &str = "the full Git history is needed to tell a name that is gone from one that was never here (in CI, set `fetch-depth: 0`)";

impl Missing {
    /// `AGENTS.md:3 `parse_config` (the code has `parse_config_file`)`
    pub fn describe(&self) -> String {
        let mut text = format!("{}:{} `{}`", self.path, self.line, self.name);
        if !self.near.is_empty() {
            let has = if self.is_path {
                "it may now be"
            } else {
                "the code has"
            };
            let _ = write!(text, " ({has} `{}`)", self.near.join("`, `"));
        }
        text
    }

    pub fn json(&self) -> String {
        let near: Vec<String> = self.near.iter().map(|name| json_escape(name)).collect();
        format!(
            "{{\"name\":{},\"kind\":{},\"path\":{},\"line\":{},\"gone\":{},\"near\":[{}]}}",
            json_escape(&self.name),
            json_escape(if self.is_path { "path" } else { "name" }),
            json_escape(&self.path),
            self.line,
            self.gone
                .map_or("null".to_string(), |gone| gone.to_string()),
            near.join(",")
        )
    }
}

impl Names {
    pub fn gone(&self) -> Vec<&Missing> {
        self.with(Some(true))
    }

    /// Those the history could not settle.
    pub fn unknown(&self) -> Vec<&Missing> {
        self.with(None)
    }

    fn with(&self, gone: Option<bool>) -> Vec<&Missing> {
        self.missing
            .iter()
            .filter(|missing| missing.gone == gone)
            .collect()
    }

    pub fn json(&self) -> String {
        let missing: Vec<String> = self.missing.iter().map(Missing::json).collect();
        format!(
            "{{\n  \"guides\": {},\n  \"checked\": {},\n  \"paths\": {},\n  \"history\": {},\n  \"missing\": [{}]\n}}\n",
            self.guides,
            self.checked,
            self.paths,
            self.unknown().is_empty(),
            missing.join(",")
        )
    }

    /// The names that are gone, and a count of those that were never here unless `all_names`.
    pub fn text(&self, all_names: bool) -> String {
        let distinct = |missing: &[&Missing]| {
            let names: BTreeSet<&str> = missing.iter().map(|m| m.name.as_str()).collect();
            names.len()
        };
        let list = |out: &mut String, title: &str, missing: &[&Missing]| {
            let _ = writeln!(out, "\n{title}:");
            for missing in missing {
                let _ = writeln!(out, "    {}", missing.describe());
            }
        };
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        let (gone, never, unknown) = (self.gone(), self.with(Some(false)), self.unknown());
        let mut out = format!(
            "names: {} code name{}{} in {} guide{}: ",
            self.checked,
            plural(self.checked),
            if self.paths == 0 {
                String::new()
            } else {
                format!(" and {} path{}", self.paths, plural(self.paths))
            },
            self.guides,
            plural(self.guides)
        );
        if !unknown.is_empty() {
            let _ = writeln!(out, "{} not in the code", distinct(&unknown));
            list(&mut out, "Not in the code", &unknown);
            let _ = writeln!(out, "\nNote: {NO_HISTORY}");
            return out;
        }
        let _ = writeln!(
            out,
            "{} gone from the code, {} not in it when written",
            distinct(&gone),
            distinct(&never)
        );
        let (paths, names): (Vec<&Missing>, Vec<&Missing>) =
            gone.into_iter().partition(|missing| missing.is_path);
        for (title, gone) in [
            ("Gone (the code had it when the line was written)", names),
            ("Files and folders that are gone (Git once had them)", paths),
        ] {
            if !gone.is_empty() {
                list(&mut out, title, &gone);
            }
        }
        if !never.is_empty() {
            let title =
                "Not in the code when written (often another tool's name, sometimes a mistake)";
            if all_names {
                list(&mut out, title, &never);
            } else {
                let _ = writeln!(
                    out,
                    "\n{title}: {}. `--all-names` lists them",
                    distinct(&never)
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lone_identifiers_in_code_spans_count() {
        let found: Vec<String> = code_names(
            "Call `parse_config()` or `readFile`, not `config`, `npm run build_all`, `a.b_c`, `HTTP` or parse_other.\n````\n```\n`in_fence`\n```\n`still_in_fence`\n````\n<!-- `in_comment` -->\n\n    `in_block`\n\n`MAX_SIZE` `` two_ticks `` `__init__`\n",
        )
        .into_iter()
        .map(|(_, name)| name)
        .collect();
        assert_eq!(found, ["parse_config", "readFile", "MAX_SIZE", "two_ticks"]);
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

    #[test]
    fn hints_come_from_code_that_is_not_a_test() {
        for (path, expected) in [
            ("src/a.go", true),
            ("lib/A.java", true),
            ("src/a_test.go", false),
            ("tests/a.py", false),
            ("data/a.json", false),
            ("Makefile", false),
        ] {
            assert_eq!(is_source(path), expected, "{path}");
        }
    }
}
