//! Which instruction files each agent client loads when it starts in a folder, where a size limit cuts them, and which
//! files it leaves out.
//!
//! The rules come from the clients' documentation and source; REFERENCE.md lists the pages and the date they were read.
//! Personal files in the home folder are not read: they are not part of the repository.

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use crate::content::statements;
use crate::json_min::{JsonValue, parse_json};

/// Codex: `project_doc_max_bytes`, shared by the files from the repository root to the working folder.
const CODEX_PROJECT_BYTES: usize = 32_768;
/// Antigravity: each rule file, after its includes are expanded.
const ANTIGRAVITY_FILE_BYTES: usize = 24_000;
/// Claude Code follows an import this many hops; Gemini CLI follows one more.
const CLAUDE_IMPORT_HOPS: usize = 4;
const GEMINI_IMPORT_HOPS: usize = 5;
const CLAUDE_FILES: [&str; 3] = ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"];
const ANTIGRAVITY_TRIGGERS: [&str; 4] = ["always_on", "model_decision", "glob", "manual"];

/// Where a client stops reading a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub line: usize,
    pub heading: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub path: String,
    pub bytes: usize,
    /// The file that imports this one.
    pub imported_by: Option<String>,
    pub cut: Option<Cut>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Client {
    pub name: &'static str,
    pub loaded: Vec<Loaded>,
    /// Facts to know that need no change.
    pub notes: Vec<String>,
    /// Text that somebody wrote for an agent and this client does not receive.
    pub problems: Vec<String>,
}

/// The repository and the folder an agent starts in.
pub struct Start<'a> {
    pub repo: &'a Path,
    /// Relative to `repo`; empty for the root.
    pub folder: &'a Path,
}

impl Start<'_> {
    /// The folders from the repository root down to the starting folder.
    fn chain(&self) -> Vec<PathBuf> {
        let mut out = vec![PathBuf::new()];
        let mut here = PathBuf::new();
        for part in self.folder.components() {
            here.push(part);
            out.push(here.clone());
        }
        out
    }

    fn read(&self, path: &Path) -> Option<String> {
        fs::read(self.repo.join(path))
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn json(&self, path: &str) -> Option<JsonValue> {
        parse_json(&without_json_comments(&self.read(Path::new(path))?)).ok()
    }
}

fn show(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// JSON with `//` and `/* */` comments blanked, which some clients accept in their settings.
pub(crate) fn without_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '/' && chars.peek() == Some(&'/') {
            for skipped in chars.by_ref() {
                if skipped == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            let mut last = ' ';
            for skipped in chars.by_ref().skip(1) {
                if last == '*' && skipped == '/' {
                    break;
                }
                last = skipped;
            }
        } else {
            in_string = c == '"';
            out.push(c);
        }
    }
    out
}

fn cut_at(text: &str, keep: usize) -> Cut {
    let mut seen = 0;
    let mut heading = None;
    let mut fenced = false;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        if seen + line.len() > keep {
            return Cut {
                line: index + 1,
                heading,
            };
        }
        seen += line.len();
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced && line.starts_with('#') && line.trim_start_matches('#').starts_with(' ')
        {
            heading = Some(line.trim_end().to_string());
        }
    }
    Cut {
        line: text.lines().count(),
        heading,
    }
}

/// The value of `key` in a TOML file, ignoring tables: enough for the two Codex settings below. A list can span lines.
fn toml_value(text: &str, key: &str) -> Option<String> {
    let mut lines = text
        .lines()
        .map(|line| line.split('#').next().unwrap_or(""))
        .skip_while(|line| {
            !line
                .split_once('=')
                .is_some_and(|(name, _)| name.trim() == key)
        });
    let mut value = lines.next()?.split_once('=')?.1.trim().to_string();
    while value.starts_with('[') && !value.contains(']') {
        value.push_str(lines.next()?.trim());
    }
    Some(value)
}

fn codex(start: &Start) -> Client {
    let config = start.read(Path::new(".codex/config.toml"));
    let setting = |key| config.as_deref().and_then(|text| toml_value(text, key));
    let limit = setting("project_doc_max_bytes")
        .and_then(|value| value.replace('_', "").parse().ok())
        .unwrap_or(CODEX_PROJECT_BYTES);
    let fallbacks: Vec<String> = setting("project_doc_fallback_filenames")
        .map(|value| {
            value
                .split(['"', '\''])
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut client = Client::new("Codex");
    let mut left = limit;
    for folder in start.chain() {
        let names = ["AGENTS.override.md", "AGENTS.md"]
            .into_iter()
            .chain(fallbacks.iter().map(String::as_str));
        let mut found = names.filter_map(|name| {
            let path = folder.join(name);
            start.read(&path).map(|text| (path, text))
        });
        let Some((path, text)) = found.next() else {
            continue;
        };
        let path = show(&path);
        if path.ends_with("AGENTS.override.md")
            && let Some((hidden, _)) = found.next()
        {
            client
                .notes
                .push(format!("{path} replaces {}", show(&hidden)));
        }
        if text.trim().is_empty() {
            continue;
        }
        if left == 0 {
            client.problems.push(format!(
                "{path} is not loaded: the files above it use all {limit} bytes that Codex reads"
            ));
            continue;
        }
        let cut = (text.len() > left).then(|| cut_at(&text, left));
        left = left.saturating_sub(text.len());
        client.load(path, text, None, cut, limit);
    }
    if client.loaded.is_empty() {
        client.nothing(if start.repo.join("AGENTS.md").is_file() {
            "AGENTS.md is empty"
        } else {
            "there is no AGENTS.md"
        });
    }
    client
}

/// Words that start with `@` outside code, as the clients read imports.
fn import_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let outside_code: String = line.split('`').step_by(2).collect::<Vec<_>>().join(" ` ");
        for word in outside_code.split_whitespace() {
            if let Some(path) = word.strip_prefix('@') {
                let path = path.trim_end_matches(['.', ',', ';', ':', ')', '!', '?']);
                if !path.is_empty() {
                    out.push(path.to_string());
                }
            }
        }
    }
    out
}

/// `folder/../name` without the `..`; `None` when the path leaves the repository.
fn tidy(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// Load `roots` and everything they import, nearest first, so that a file several routes reach is found by the shortest.
fn load_with_imports(client: &mut Client, start: &Start, roots: &[PathBuf], hops: usize) {
    let mut queue: VecDeque<(PathBuf, Option<String>, usize)> = VecDeque::new();
    let mut seen: BTreeSet<PathBuf> = client
        .loaded
        .iter()
        .map(|file| PathBuf::from(&file.path))
        .collect();
    for root in roots {
        if seen.insert(root.clone()) {
            queue.push_back((root.clone(), None, 0));
        }
    }
    while let Some((path, imported_by, depth)) = queue.pop_front() {
        let Some(text) = start.read(&path) else {
            continue;
        };
        let name = show(&path);
        for word in import_words(&text) {
            let beside = path.parent().unwrap_or(Path::new("")).join(&word);
            let Some(target) = tidy(&beside).filter(|_| !word.starts_with('~')) else {
                if word.ends_with(".md") {
                    client
                        .notes
                        .push(format!("{name} imports {word} from outside the repository"));
                }
                continue;
            };
            if seen.contains(&target) {
                continue;
            }
            if !start.repo.join(&target).is_file() {
                // `@name` and `@scope/package` are ordinary words. A Markdown path is a broken import.
                if word.ends_with(".md") {
                    client
                        .problems
                        .push(format!("{name} imports {word}, which does not exist"));
                }
            } else if depth == hops {
                client.problems.push(format!(
                    "{name} imports {word}, which is too many imports deep for {} to follow",
                    client.name
                ));
            } else {
                seen.insert(target.clone());
                queue.push_back((target, Some(name.clone()), depth + 1));
            }
        }
        client.load(name, text, imported_by, None, usize::MAX);
    }
}

/// The value of a one-line frontmatter key, empty when the value is on the following lines.
fn frontmatter<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    lines
        .take_while(|line| line.trim() != "---")
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().trim_matches(['"', '\'']))
        })
}

fn markdown_in(repo: &Path, folder: &Path, deep: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(repo.join(folder)) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = folder.join(entry.file_name());
        let full = repo.join(&path);
        if full.is_dir() {
            // A linked folder can lead back to one of its parents.
            if deep && !full.is_symlink() {
                out.extend(markdown_in(repo, &path, deep));
            }
        } else if path.extension().is_some_and(|ext| ext == "md") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Says that `AGENTS.md` is left out, and how much of it the client misses. A copy that says the same is no problem.
fn left_out(client: &mut Client, start: &Start, folder: &Path, because: &str, own_file: &str) {
    let path = folder.join("AGENTS.md");
    let Some(text) = start.read(&path) else {
        return;
    };
    let name = show(&path);
    if client.loaded.iter().any(|file| file.path == name) {
        return;
    }
    let received: BTreeSet<String> = client
        .loaded
        .iter()
        .flat_map(|file| statements(&file.path, &file.text))
        .map(|statement| statement.id())
        .collect();
    let written = statements(&name, &text);
    let missing = written
        .iter()
        .filter(|statement| !received.contains(&statement.id()))
        .count();
    if missing == 0 {
        return;
    }
    let beside = folder.join(own_file);
    let hidden = folder.join(".claude/CLAUDE.md");
    let remedy = if start.repo.join(&beside).is_file() {
        format!("put the line `@AGENTS.md` in {}", show(&beside))
    } else if own_file == "CLAUDE.md" && start.repo.join(&hidden).is_file() {
        format!("put the line `@../AGENTS.md` in {}", show(&hidden))
    } else {
        format!("create {} with the line `@AGENTS.md`", show(&beside))
    };
    client.problems.push(format!(
        "{name} is not loaded: {because}, and {missing} of its {} statements are in no file that {} does load. To load both, {remedy}",
        written.len(),
        client.name
    ));
}

fn claude(start: &Start, home: Option<&Path>) -> Client {
    let mut client = Client::new("Claude Code");
    let above: Vec<PathBuf> = start
        .repo
        .ancestors()
        .skip(1)
        .filter(|folder| folder.parent().is_some())
        .map(Path::to_path_buf)
        .collect();
    // `~/.claude/CLAUDE.md` is the user's own file, which does not count as a project file.
    let above_files: Vec<PathBuf> = above
        .iter()
        .flat_map(|folder| CLAUDE_FILES.map(|name| (folder, name)))
        .filter(|(folder, name)| !(*name == ".claude/CLAUDE.md" && Some(folder.as_path()) == home))
        .map(|(folder, name)| folder.join(name))
        .filter(|path| path.is_file())
        .collect();
    let chain = start.chain();
    let own: Vec<PathBuf> = chain
        .iter()
        .flat_map(|folder| CLAUDE_FILES.map(|name| folder.join(name)))
        .filter(|path| start.repo.join(path).is_file())
        .collect();
    for path in &above_files {
        client.notes.push(format!(
            "{} is above the repository and loads too",
            show(path)
        ));
    }
    if own.is_empty() && above_files.is_empty() {
        for folder in above.iter().filter(|dir| dir.join("AGENTS.md").is_file()) {
            client.notes.push(format!(
                "{} is above the repository and loads too",
                show(&folder.join("AGENTS.md"))
            ));
        }
        let files: Vec<PathBuf> = chain
            .iter()
            .map(|folder| folder.join("AGENTS.md"))
            .collect();
        load_with_imports(&mut client, start, &files, CLAUDE_IMPORT_HOPS);
    }
    load_with_imports(&mut client, start, &own, CLAUDE_IMPORT_HOPS);
    if let Some(first) = own.first().or(above_files.first()) {
        let because = format!("Claude Code skips it when there is a {}", show(first));
        for folder in &chain {
            left_out(&mut client, start, folder, &because, "CLAUDE.md");
        }
    }
    let mut scoped = 0;
    for path in markdown_in(start.repo, Path::new(".claude/rules"), true) {
        let text = start.read(&path).unwrap_or_default();
        if frontmatter(&text, "paths").is_some() {
            scoped += 1;
        } else {
            load_with_imports(&mut client, start, &[path], CLAUDE_IMPORT_HOPS);
        }
    }
    if scoped > 0 {
        client.notes.push(format!(
            "{scoped} more in .claude/rules load only with the files they name"
        ));
    }
    if client.loaded.is_empty() {
        client.nothing("there is no CLAUDE.md or AGENTS.md");
    }
    client
}

fn gemini(start: &Start) -> Client {
    let mut client = Client::new("Gemini CLI");
    let settings = start.json(".gemini/settings.json");
    let named = settings
        .as_ref()
        .and_then(|json| json.get("context")?.get("fileName"));
    let names: Vec<String> = match named {
        Some(JsonValue::Str(name)) => vec![name.clone()],
        Some(JsonValue::Arr(names)) => names
            .iter()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    let names = if names.is_empty() {
        vec!["GEMINI.md".to_string()]
    } else {
        names
    };
    let chain = start.chain();
    let files: Vec<PathBuf> = chain
        .iter()
        .flat_map(|folder| names.iter().map(|name| folder.join(name)))
        .collect();
    load_with_imports(&mut client, start, &files, GEMINI_IMPORT_HOPS);
    let list = names.join(" or ");
    if client.loaded.is_empty() {
        client.nothing(&format!("it looks for {list} here"));
        if start.repo.join("AGENTS.md").is_file() && !names.iter().any(|name| name == "AGENTS.md") {
            client.notes.push(
                "to load AGENTS.md, set context.fileName to it in .gemini/settings.json"
                    .to_string(),
            );
        }
    } else {
        for folder in &chain {
            let because = format!("Gemini CLI reads only {list} here");
            left_out(&mut client, start, folder, &because, &names[0]);
        }
    }
    client
}

/// The files that `@[label](path)` puts into an Antigravity rule file.
fn antigravity_includes(text: &str) -> Vec<&str> {
    text.split("@[")
        .skip(1)
        .filter_map(|rest| {
            let (_, target) = rest.split_once("](")?;
            target.split(')').next()
        })
        .collect()
}

fn antigravity(start: &Start) -> Client {
    let mut client = Client::new("Antigravity");
    let mut paths = Vec::new();
    for folder in start.chain() {
        for name in [
            "AGENTS.md",
            "GEMINI.md",
            ".agents/AGENTS.md",
            ".agents/GEMINI.md",
        ] {
            paths.push(folder.join(name));
        }
        for rules in [".agents/rules", ".agent/rules"] {
            for path in markdown_in(start.repo, &folder.join(rules), false) {
                let text = start.read(&path).unwrap_or_default();
                match frontmatter(&text, "trigger") {
                    Some("always_on") => paths.push(path),
                    Some(trigger) if ANTIGRAVITY_TRIGGERS.contains(&trigger) => {
                        client.notes.push(format!(
                            "{} loads only when needed (trigger: {trigger})",
                            show(&path)
                        ));
                    }
                    _ => client.problems.push(format!(
                        "{} is not loaded: it does not start with a `trigger:` that Antigravity knows ({})",
                        show(&path),
                        ANTIGRAVITY_TRIGGERS.join(", ")
                    )),
                }
            }
        }
    }
    for path in paths {
        let Some(text) = start.read(&path).filter(|text| !text.trim().is_empty()) else {
            continue;
        };
        let included: usize = antigravity_includes(&text)
            .into_iter()
            .filter_map(|target| {
                let beside = path.parent().unwrap_or(Path::new("")).join(target);
                fs::metadata(start.repo.join(tidy(&beside)?)).ok()
            })
            .map(|file| usize::try_from(file.len()).unwrap_or(usize::MAX))
            .sum();
        let name = show(&path);
        let cut =
            (text.len() > ANTIGRAVITY_FILE_BYTES).then(|| cut_at(&text, ANTIGRAVITY_FILE_BYTES));
        if cut.is_none() && text.len() + included > ANTIGRAVITY_FILE_BYTES {
            client.problems.push(format!(
                "{name} is cut: with the files it includes it is {} bytes, and Antigravity reads {ANTIGRAVITY_FILE_BYTES}",
                text.len() + included
            ));
        }
        client.load(name, text, None, cut, ANTIGRAVITY_FILE_BYTES);
    }
    if client.loaded.is_empty() {
        client.nothing("there is no AGENTS.md, GEMINI.md or always-on rule with text in it");
    }
    client
}

impl Client {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            loaded: Vec::new(),
            notes: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn nothing(&mut self, because: &str) {
        self.notes.insert(0, format!("nothing: {because}"));
    }

    fn load(
        &mut self,
        path: String,
        text: String,
        imported_by: Option<String>,
        cut: Option<Cut>,
        limit: usize,
    ) {
        if let Some(cut) = &cut {
            let under = cut
                .heading
                .as_ref()
                .map_or_else(String::new, |heading| format!(", under \"{heading}\""));
            self.problems.push(format!(
                "{path} is cut at line {}{under}: {} reads {limit} bytes{}",
                cut.line,
                self.name,
                if self.name == "Codex" {
                    " of project instructions"
                } else {
                    " of each file"
                }
            ));
        }
        self.loaded.push(Loaded {
            bytes: text.len(),
            path,
            imported_by,
            cut,
            text,
        });
    }
}

/// The names that `--agent` takes.
pub const AGENTS: [&str; 4] = ["codex", "claude", "gemini", "antigravity"];

/// What each named client loads at startup. `home` is the user's home folder, when known.
pub fn clients(names: &[&str], start: &Start, home: Option<&Path>) -> Vec<Client> {
    names
        .iter()
        .filter_map(|name| match *name {
            "codex" => Some(codex(start)),
            "claude" => Some(claude(start, home)),
            "gemini" => Some(gemini(start)),
            "antigravity" => Some(antigravity(start)),
            _ => None,
        })
        .collect()
}

/// The files Git tracks; empty outside a repository.
pub fn tracked_files(repo: &Path) -> BTreeSet<String> {
    crate::parser::git_paths(repo, &["ls-files", "-z"])
        .into_iter()
        .collect()
}

/// Instruction files in folders below the starting one, from the repository's tracked files.
pub fn nested_files(tracked: &BTreeSet<String>, folder: &Path) -> Vec<String> {
    tracked
        .iter()
        .filter(|path| {
            let path = Path::new(path);
            let named = path.file_name().is_some_and(|name| {
                ["AGENTS.md", "AGENTS.override.md", "CLAUDE.md", "GEMINI.md"]
                    .iter()
                    .any(|known| name == *known)
            });
            named
                && path
                    .parent()
                    .is_some_and(|parent| parent.starts_with(folder) && parent != folder)
                && !path
                    .components()
                    .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
                && !crate::parser::is_fixture_or_example_path(&path.to_string_lossy())
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_names_the_line_and_the_heading_above_it() {
        let text = "# A\n\nfirst\n\n## B\n\nsecond line\n";
        let cut = cut_at(text, 20);
        assert_eq!(cut.line, 7);
        assert_eq!(cut.heading.as_deref(), Some("## B"));
    }

    #[test]
    fn imports_skip_code_and_keep_the_path_before_punctuation() {
        let text = "See @docs/a.md.\n`@docs/b.md` and\n```\n@docs/c.md\n```\nmail me@example.com\n";
        assert_eq!(import_words(text), ["docs/a.md"]);
    }

    #[test]
    fn comments_leave_strings_alone() {
        let text = "{ // note\n \"a\": \"http://x\", /* b */ \"c\": 1 }";
        let json = parse_json(&without_json_comments(text)).unwrap();
        assert_eq!(json.get("a").unwrap().as_str(), Some("http://x"));
        assert!(json.get("c").is_some());
    }

    #[test]
    fn a_path_that_leaves_the_repository_has_no_tidy_form() {
        assert_eq!(tidy(Path::new("a/../b.md")), Some(PathBuf::from("b.md")));
        assert_eq!(tidy(Path::new("../b.md")), None);
    }
}
