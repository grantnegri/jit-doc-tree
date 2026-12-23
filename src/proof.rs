//! What the audit of a repository's documents found: a verdict for each statement, and for each true one a link to the
//! code that proves it.
//!
//! The links live in `.jit-doc-tree.links`, which only the tool writes. A link holds the statement's ID, which survives a
//! move, and a fingerprint of the lines that prove it, which survives code that moves up, down or is formatted anew. So a
//! link breaks only when the statement or its proof changes.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::content::{Statement, fingerprint, statements};
use crate::names::{git, output, read_inside, text_of};

pub const LINKS_FILE: &str = ".jit-doc-tree.links";

const HEADER: &str = "\
# Which code proves which statement in the docs. Written by `jit-doc-tree`; do not edit.
# statement, fingerprint of the proof, its lines without blank ones, where it was, file
";

/// The most lines one proof may have, blank ones left out. An author's choice: a longer one breaks with every change to
/// the file.
const LONGEST: usize = 40;

/// The files of the working tree, or of a revision.
pub struct Tree<'a> {
    root: PathBuf,
    rev: Option<&'a str>,
    paths: BTreeSet<String>,
    read: RefCell<HashMap<String, Option<Rc<Lines>>>>,
}

struct Lines {
    /// Those that are not blank, with their numbers and single spaces.
    lines: Vec<(usize, String)>,
    /// Every line as it was written.
    raw: Vec<String>,
}

impl Lines {
    /// The lines that belong to the one at `head`: those indented deeper, or up to the next `[section]`.
    fn below(&self, head: usize) -> &[(usize, String)] {
        let indent = |at: usize| {
            let raw = &self.raw[self.lines[at].0 - 1];
            raw.len() - raw.trim_start().len()
        };
        let is_section = |at: usize| self.lines[at].1.starts_with('[');
        let end = (head + 1..self.lines.len()).find(|at| {
            if is_section(head) {
                is_section(*at)
            } else {
                indent(*at) <= indent(head) && !self.lines[*at].1.starts_with('#')
            }
        });
        &self.lines[head + 1..end.unwrap_or(self.lines.len())]
    }
}

impl<'a> Tree<'a> {
    pub fn new(root: &'a Path, rev: Option<&'a str>) -> Result<Self, String> {
        // Reading compares a file's real place with this.
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut command = git(&root);
        match rev {
            Some(rev) => command.args(["ls-tree", "-r", "-z", "--name-only", "--full-tree", rev]),
            None => command.args(["ls-files", "-z", "-co", "--exclude-standard"]),
        };
        let paths = output(&mut command)?
            .split('\0')
            .filter(|path| !path.is_empty())
            .filter(|path| rev.is_some() || root.join(path).symlink_metadata().is_ok())
            .map(str::to_string)
            .collect();
        Ok(Self {
            root,
            rev,
            paths,
            read: RefCell::default(),
        })
    }

    pub fn has(&self, path: &str) -> bool {
        let below = format!("{}/", path.trim_end_matches('/'));
        self.paths.contains(path)
            || self
                .paths
                .range(below.clone()..)
                .next()
                .is_some_and(|found| found.starts_with(&below))
    }

    fn text(&self, path: &str) -> Option<String> {
        if !self.paths.contains(path) {
            return None;
        }
        let Some(rev) = self.rev else {
            return read_inside(&self.root, path);
        };
        let found = git(&self.root)
            .args(["cat-file", "blob", &format!("{rev}:{path}")])
            .output()
            .ok()?;
        found.status.success().then(|| text_of(&found.stdout))?
    }

    fn lines(&self, path: &str) -> Option<Rc<Lines>> {
        if let Some(known) = self.read.borrow().get(path) {
            return known.clone();
        }
        let lines = self.text(path).map(|text| {
            let words = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
            let numbered = text
                .lines()
                .enumerate()
                .map(|(at, line)| (at + 1, words(line)));
            Rc::new(Lines {
                lines: numbered.filter(|(_, line)| !line.is_empty()).collect(),
                raw: text.lines().map(str::to_string).collect(),
            })
        });
        self.read
            .borrow_mut()
            .insert(path.to_string(), lines.clone());
        lines
    }

    /// The lines from `from` to `to` as they are written, cut short when very long.
    pub fn excerpt(&self, path: &str, from: usize, to: usize) -> Vec<String> {
        let Some(file) = self.lines(path) else {
            return Vec::new();
        };
        let lines = file.raw.iter().enumerate();
        lines
            .filter(|(at, line)| (from..=to).contains(&(at + 1)) && !line.trim().is_empty())
            .map(|(at, line)| {
                let short: String = line.chars().take(200).collect();
                format!("{} | {short}", at + 1)
            })
            .collect()
    }

    /// Where in `path` the lines that `mark` holds stand now.
    fn places(&self, path: &str, mark: &Mark) -> Vec<(usize, usize)> {
        let Some(file) = self.lines(path) else {
            return Vec::new();
        };
        let found = |lines: &[(usize, String)]| -> Vec<(usize, usize)> {
            lines
                .windows(mark.count.max(1))
                .filter(|window| hash(window) == mark.hash)
                .map(|window| (window[0].0, window[window.len() - 1].0))
                .collect()
        };
        let Some((_, head)) = &mark.under else {
            return found(&file.lines);
        };
        let places: BTreeSet<(usize, usize)> = (0..file.lines.len())
            .filter(|at| hash(&file.lines[*at..=*at]) == *head)
            .flat_map(|at| found(file.below(at)))
            .collect();
        places.into_iter().collect()
    }

    /// The one other file with the same lines: the proof was moved there.
    fn elsewhere(&self, path: &str, mark: &Mark) -> Option<(String, (usize, usize))> {
        let ending = |path: &str| path.rsplit_once('.').map(|(_, ending)| ending.to_string());
        let wanted = ending(path);
        let mut found = self
            .paths
            .iter()
            .filter(|other| *other != path && ending(other) == wanted)
            .flat_map(|other| {
                let places = self.places(other, mark);
                places.into_iter().map(move |at| (other.clone(), at))
            });
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }
}

fn hash(lines: &[(usize, String)]) -> String {
    let text: Vec<&str> = lines.iter().map(|(_, line)| line.as_str()).collect();
    fingerprint(&text.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Mark {
    hash: String,
    count: usize,
    from: usize,
    to: usize,
    /// The line it stands under, such as the name of a CI job, with its fingerprint.
    under: Option<(usize, String)>,
}

/// A statement and one place that proves it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub path: String,
    pub id: String,
    /// `None` when the file or folder being there is the proof.
    mark: Option<Mark>,
}

/// What became of a proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
    Same,
    /// The file is gone, and one other file has the same lines.
    Moved(Link),
    /// The file is there and the lines are not. The place holds them now, if one other file does.
    Changed(Option<String>),
    Gone,
}

impl Link {
    /// `src/a.rs:12-14`, or `src/server/`.
    pub fn place(&self) -> String {
        let Some(mark) = &self.mark else {
            return self.path.clone();
        };
        let mut place = format!("{}:{}", self.path, mark.from);
        if mark.from != mark.to {
            let _ = write!(place, "-{}", mark.to);
        }
        if let Some((line, _)) = &mark.under {
            let _ = write!(place, " under {line}");
        }
        place
    }

    /// The lines that prove it, for a reader.
    pub fn excerpt(&self, tree: &Tree) -> Vec<String> {
        let Some(mark) = &self.mark else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if let Some((line, _)) = mark.under {
            lines = tree.excerpt(&self.path, line, line);
        }
        lines.extend(tree.excerpt(&self.path, mark.from, mark.to));
        lines
    }

    pub fn proof(&self, tree: &Tree) -> Proof {
        let Some(mark) = &self.mark else {
            return if tree.has(&self.path) {
                Proof::Same
            } else {
                Proof::Gone
            };
        };
        if !tree.places(&self.path, mark).is_empty() {
            return Proof::Same;
        }
        let moved = tree
            .elsewhere(&self.path, mark)
            .map(|(path, (from, to))| Link {
                path,
                id: self.id.clone(),
                mark: Some(Mark {
                    from,
                    to,
                    ..mark.clone()
                }),
            });
        match moved {
            Some(link) if !tree.has(&self.path) => Proof::Moved(link),
            _ if !tree.has(&self.path) => Proof::Gone,
            moved => Proof::Changed(moved.map(|link| link.place())),
        }
    }
}

/// A link for each place in `evidence`: `src/a.rs:12-14, package.json:8, ci.yml:40 under 31, src/server/`. An address outside the repository
/// is evidence and gives no link. `is_document` tells what the documents are, which prove nothing about themselves.
pub fn links_for(
    id: &str,
    evidence: &str,
    tree: &Tree,
    is_document: &dyn Fn(&str) -> bool,
) -> Result<Vec<Link>, String> {
    let mut links = Vec::new();
    let mut outside = false;
    for part in evidence.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let part = part.trim_matches('`');
        if part.starts_with("https://") || part.starts_with("http://") {
            outside = true;
            continue;
        }
        let (part, under) = match part.rsplit_once(" under ") {
            Some((part, line)) => {
                let line = line.trim().parse::<usize>();
                let line = line.map_err(|_| format!("`{part} under` needs a line number"))?;
                (part.trim(), Some(line))
            }
            None => (part, None),
        };
        let (path, lines) = match part.rsplit_once(':') {
            Some((path, lines)) if lines.starts_with(|c: char| c.is_ascii_digit()) => {
                let (from, to) = lines.split_once('-').unwrap_or((lines, lines));
                let number = |text: &str| text.parse::<usize>().map_err(|_| part.to_string());
                let bad = |part| format!("`{part}` is not `path:12` or `path:12-14`");
                (
                    path,
                    Some((number(from).map_err(bad)?, number(to).map_err(bad)?)),
                )
            }
            _ => (part, None),
        };
        let path = path.strip_prefix("./").unwrap_or(path);
        if !tree.has(path) {
            return Err(format!("`{path}` is not in the repository"));
        }
        if is_document(path) {
            return Err(format!("`{path}` is a document, which proves nothing here"));
        }
        let mark = match lines {
            None => None,
            Some((from, to)) => Some(mark(tree, path, from, to, under)?),
        };
        links.push(Link {
            path: path.to_string(),
            id: id.to_string(),
            mark,
        });
    }
    if links.is_empty() && !outside {
        return Err(
            "a true statement needs the place that proves it, such as `src/a.rs:12-14`".into(),
        );
    }
    Ok(links)
}

fn mark(
    tree: &Tree,
    path: &str,
    from: usize,
    to: usize,
    under: Option<usize>,
) -> Result<Mark, String> {
    let place = if from == to {
        format!("`{path}:{from}`")
    } else {
        format!("`{path}:{from}-{to}`")
    };
    let file = tree
        .lines(path)
        .ok_or_else(|| format!("`{path}` is not a text file; name it without lines"))?;
    if from == 0 || from > to || to > file.raw.len() {
        return Err(format!(
            "{place} is outside the file, which has {} lines",
            file.raw.len()
        ));
    }
    let lines: Vec<(usize, String)> = file
        .lines
        .iter()
        .filter(|(at, _)| (from..=to).contains(at))
        .cloned()
        .collect();
    if !lines
        .iter()
        .any(|(_, line)| line.chars().any(char::is_alphanumeric))
    {
        return Err(format!("{place} holds no text"));
    }
    let ending = path.rsplit('.').next().unwrap_or("");
    let is_header =
        |line: &str| line.starts_with('[') && line.ends_with(']') && !line.contains([',', '=']);
    if matches!(ending, "toml" | "ini" | "cfg" | "conf")
        && lines.iter().all(|(_, line)| is_header(line))
    {
        return Err(format!(
            "{place} is only a section header; name the lines in it that prove the statement"
        ));
    }
    if lines.len() > LONGEST {
        return Err(format!(
            "{place} is {} lines; name the few that prove the statement (at most {LONGEST})",
            lines.len()
        ));
    }
    let mark = Mark {
        hash: hash(&lines),
        count: lines.len(),
        from,
        to,
        under: match under {
            None => None,
            Some(line) => {
                let head = file.lines.iter().find(|(at, _)| *at == line);
                let head = head.ok_or_else(|| format!("line {line} of `{path}` holds no text"))?;
                Some((line, hash(std::slice::from_ref(head))))
            }
        },
    };
    // If one of two equal places changed, the other would hide it.
    let places = tree.places(path, &mark);
    let named = (lines[0].0, lines[lines.len() - 1].0);
    match places.len() {
        _ if !places.contains(&named) => Err(format!(
            "{place} does not belong to line {}; name the line above it that is indented less",
            under.unwrap_or(0)
        )),
        1 => Ok(mark),
        times => Err(format!(
            "{place} stands {times} times in the file; add a line that tells it apart, or name one above it that does, such as the CI job: `{path}:{from} under 12`",
        )),
    }
}

/// What the links file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    pub links: BTreeSet<Link>,
    /// Documents whose statements nobody has judged yet.
    pub unaudited: BTreeSet<String>,
}

const UNAUDITED: &str = "not-audited ";

/// `listed`, by the names its documents have in `now`. One that was moved since `then`, when the list was written, is
/// the new document with half of its statements. The second list holds those that cannot be followed.
pub fn follow(
    listed: &BTreeSet<String>,
    then: Option<&BTreeMap<String, String>>,
    now: &BTreeMap<String, String>,
) -> (BTreeSet<String>, Vec<String>) {
    let ids = |doc: &str, text: &str| -> BTreeSet<String> {
        statements(doc, text).iter().map(Statement::id).collect()
    };
    let (mut found, mut lost) = (BTreeSet::new(), Vec::new());
    for doc in listed {
        if now.contains_key(doc) {
            found.insert(doc.clone());
            continue;
        }
        let Some((then, text)) = then.and_then(|then| Some((then, then.get(doc)?))) else {
            lost.push(doc.clone());
            continue;
        };
        let said = ids(doc, text);
        found.extend(
            now.iter()
                .filter(|(other, _)| !then.contains_key(*other))
                .filter(|(other, text)| {
                    2 * ids(other, text).intersection(&said).count() >= said.len().max(1)
                })
                .map(|(other, _)| other.clone()),
        );
    }
    (found, lost)
}

/// What `write_links` wrote.
pub fn read_links(text: &str) -> Result<Saved, String> {
    let mut saved = Saved::default();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || {
            format!(
                "{LINKS_FILE}:{} is damaged; restore the file from Git",
                index + 1
            )
        };
        if let Some(doc) = line.strip_prefix(UNAUDITED) {
            saved.unaudited.insert(doc.to_string());
            continue;
        }
        let parts: Vec<&str> = line.splitn(5, ' ').collect();
        let [id, hash, count, lines, path] = parts[..] else {
            return Err(bad());
        };
        let mark = if hash == "-" {
            None
        } else {
            let (lines, under) = match lines.split_once('<') {
                Some((lines, under)) => (lines, Some(under.split_once('=').ok_or_else(bad)?)),
                None => (lines, None),
            };
            let (from, to) = lines.split_once('-').ok_or_else(bad)?;
            let number = |text: &str| text.parse::<usize>().map_err(|_| bad());
            Some(Mark {
                hash: hash.to_string(),
                count: number(count)?,
                from: number(from)?,
                to: number(to)?,
                under: match under {
                    Some((line, hash)) => Some((number(line)?, hash.to_string())),
                    None => None,
                },
            })
        };
        saved.links.insert(Link {
            path: path.to_string(),
            id: id.to_string(),
            mark,
        });
    }
    Ok(saved)
}

pub fn write_links(saved: &Saved) -> String {
    let mut out = HEADER.to_string();
    if !saved.unaudited.is_empty() {
        out.push_str("# not-audited: a document whose statements nobody has judged yet\n");
    }
    for doc in &saved.unaudited {
        let _ = writeln!(out, "{UNAUDITED}{doc}");
    }
    for link in &saved.links {
        let _ = match &link.mark {
            Some(mark) => {
                let under = mark.under.as_ref();
                let under = under.map_or(String::new(), |(line, hash)| format!("<{line}={hash}"));
                writeln!(
                    out,
                    "{} {} {} {}-{}{under} {}",
                    link.id, mark.hash, mark.count, mark.from, mark.to, link.path
                )
            }
            None => writeln!(out, "{} - - - {}", link.id, link.path),
        };
    }
    out
}

/// The links file of the working tree or a revision, `None` when there is none.
pub fn load_links(root: &Path, rev: Option<&str>) -> Result<Option<Saved>, String> {
    let text = match rev {
        None => match fs::read_to_string(root.join(LINKS_FILE)) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("cannot read {LINKS_FILE}: {error}")),
        },
        Some(rev) => Tree::new(root, Some(rev))?.text(LINKS_FILE),
    };
    text.map(|text| read_links(&text)).transpose()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    True,
    Wrong,
    /// A rule, a decision or a preference: nothing in the code can prove it.
    Rule,
    Unclear,
    /// An example, a pointer or a heading.
    NoClaim,
    /// It tells what was, in a document that nobody updates.
    Record,
    /// The statement was taken out of the documents.
    Gone,
}

impl Kind {
    const ALL: [(&'static str, Kind); 7] = [
        ("true", Kind::True),
        ("wrong", Kind::Wrong),
        ("rule", Kind::Rule),
        ("unclear", Kind::Unclear),
        ("no-claim", Kind::NoClaim),
        ("record", Kind::Record),
        ("gone", Kind::Gone),
    ];

    pub fn name(self) -> &'static str {
        Kind::ALL
            .iter()
            .find(|(_, kind)| *kind == self)
            .map_or("", |(name, _)| name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub kind: Kind,
    /// The places that prove it, or the reason.
    pub why: String,
    /// The verdict file and line.
    pub from: String,
}

#[derive(Debug, Default)]
pub struct Verdicts {
    pub by_id: BTreeMap<String, Verdict>,
    /// Documents and folders (`docs/log/`) that are records as a whole.
    pub records: Vec<String>,
    pub problems: Vec<String>,
}

impl Verdicts {
    /// Read `path`, or each `.txt` file in it, so that several agents can write at once.
    pub fn read(path: &Path) -> Result<Self, String> {
        let mut files: Vec<PathBuf> = if path.is_dir() {
            fs::read_dir(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.extension().is_some_and(|ending| ending == "txt"))
                .collect()
        } else {
            vec![path.to_path_buf()]
        };
        files.sort();
        let mut verdicts = Self::default();
        for file in files {
            let text = fs::read_to_string(&file)
                .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            verdicts.add(&name, &text);
        }
        Ok(verdicts)
    }

    /// `<id> <verdict> <places or reason>` a line, or `<document or folder/> record <reason>`.
    fn add(&mut self, file: &str, text: &str) {
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let from = format!("{file}:{}", index + 1);
            let mut words = line.splitn(3, char::is_whitespace);
            let subject = words.next().unwrap_or("").trim_matches('`');
            let name = words.next().unwrap_or("");
            let why = words.next().unwrap_or("").trim().to_string();
            let Some((_, kind)) = Kind::ALL.iter().find(|(known, _)| *known == name) else {
                let known: Vec<&str> = Kind::ALL.iter().map(|(name, _)| *name).collect();
                self.problems.push(format!(
                    "{from}: `{name}` is no verdict; use {}",
                    known.join(", ")
                ));
                continue;
            };
            if why.is_empty() && *kind != Kind::NoClaim {
                self.problems
                    .push(format!("{from}: `{name}` needs the evidence or a reason"));
                continue;
            }
            let is_id = subject.len() == 10 && subject.bytes().all(|b| b.is_ascii_hexdigit());
            if !is_id {
                if *kind == Kind::Record && !subject.is_empty() {
                    self.records.push(subject.to_string());
                } else {
                    self.problems.push(format!(
                        "{from}: `{subject}` is no statement ID; a whole document can only be `record`"
                    ));
                }
                continue;
            }
            match self.by_id.get(subject) {
                Some(known) if known.kind != *kind => self.problems.push(format!(
                    "{from}: {subject} is `{name}` here and `{}` at {}",
                    known.kind.name(),
                    known.from
                )),
                _ => {
                    let kind = *kind;
                    self.by_id
                        .insert(subject.to_string(), Verdict { kind, why, from });
                }
            }
        }
    }

    pub fn is_record(&self, doc: &str) -> bool {
        self.records.iter().any(|record| {
            doc == record || record.ends_with('/') && doc.starts_with(record.as_str())
        })
    }

    pub fn kind(&self, statement: &Statement) -> Option<Kind> {
        match self.by_id.get(&statement.id()) {
            Some(verdict) => Some(verdict.kind),
            None if self.is_record(&statement.doc) => Some(Kind::Record),
            None => None,
        }
    }

    /// The links of every statement in `ids` that is true. What does not hold as evidence is a problem.
    pub fn links(
        &self,
        ids: &BTreeSet<String>,
        tree: &Tree,
        is_document: &dyn Fn(&str) -> bool,
    ) -> (BTreeSet<Link>, Vec<String>) {
        let (mut links, mut problems) = (BTreeSet::new(), Vec::new());
        for (id, verdict) in &self.by_id {
            if verdict.kind != Kind::True || !ids.contains(id) {
                continue;
            }
            let evidence = verdict.why.split(" -- ").next().unwrap_or("");
            match links_for(id, evidence, tree, is_document) {
                Ok(found) => links.extend(found),
                Err(error) => problems.push(format!("{}: {id}: {error}", verdict.from)),
            }
        }
        (links, problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verdict_needs_a_known_word_a_reason_and_one_answer() {
        let mut verdicts = Verdicts::default();
        verdicts.add(
            "a.txt",
            "# notes\naaaaaaaaaa true src/a.rs:1\n`bbbbbbbbbb` no-claim\ncccccccccc fine yes\ndddddddddd rule\ndocs/log/ record dated notes\ndocs/a.md true src/a.rs:1\n",
        );
        verdicts.add("b.txt", "aaaaaaaaaa wrong it is not\nbbbbbbbbbb no-claim\n");
        assert_eq!(verdicts.by_id.len(), 2);
        assert!(verdicts.is_record("docs/log/x.md") && !verdicts.is_record("docs/a.md"));
        let problems = verdicts.problems.join("\n");
        for part in [
            "a.txt:4: `fine` is no verdict",
            "a.txt:5: `rule` needs",
            "a.txt:7: `docs/a.md` is no statement ID",
            "b.txt:1: aaaaaaaaaa is `wrong` here and `true` at a.txt:2",
        ] {
            assert!(problems.contains(part), "{part}\n{problems}");
        }
        assert_eq!(verdicts.problems.len(), 4);
    }

    #[test]
    fn links_are_read_as_they_were_written() {
        let link = |path: &str, mark| Link {
            path: path.into(),
            id: "aaaaaaaaaa".into(),
            mark,
        };
        let mark = Mark {
            hash: "bbbbbbbbbb".into(),
            count: 2,
            from: 3,
            to: 5,
            under: None,
        };
        let below = Mark {
            under: Some((1, "cccccccccc".into())),
            ..mark.clone()
        };
        let links = BTreeSet::from([
            link("a file.rs", Some(mark)),
            link("ci.yml", Some(below)),
            link("src/", None),
        ]);
        let saved = Saved {
            links,
            unaudited: BTreeSet::from(["docs/a b.md".to_string()]),
        };
        assert_eq!(read_links(&write_links(&saved)).unwrap(), saved);
        assert!(
            read_links("<<<<<<< HEAD\n")
                .unwrap_err()
                .contains(":1 is damaged")
        );
    }
}
