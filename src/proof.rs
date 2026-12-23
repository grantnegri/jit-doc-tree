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

use crate::content::{Statement, fingerprint};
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

/// The lines of a file that are not blank, with their numbers, and how many lines it has in all.
struct Lines {
    lines: Vec<(usize, String)>,
    all: usize,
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
                all: text.lines().count(),
            })
        });
        self.read
            .borrow_mut()
            .insert(path.to_string(), lines.clone());
        lines
    }

    /// Where in `path` the lines that `mark` holds stand now.
    fn places(&self, path: &str, mark: &Mark) -> Vec<(usize, usize)> {
        let Some(file) = self.lines(path) else {
            return Vec::new();
        };
        file.lines
            .windows(mark.count.max(1))
            .filter(|window| hash(window) == mark.hash)
            .map(|window| (window[0].0, window[window.len() - 1].0))
            .collect()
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
        match &self.mark {
            Some(mark) if mark.from == mark.to => format!("{}:{}", self.path, mark.from),
            Some(mark) => format!("{}:{}-{}", self.path, mark.from, mark.to),
            None => self.path.clone(),
        }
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

/// A link for each place in `evidence`: `src/a.rs:12-14, package.json:8, src/server/`. An address outside the repository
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
            Some((from, to)) => Some(mark(tree, path, from, to)?),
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

fn mark(tree: &Tree, path: &str, from: usize, to: usize) -> Result<Mark, String> {
    let place = if from == to {
        format!("`{path}:{from}`")
    } else {
        format!("`{path}:{from}-{to}`")
    };
    let file = tree
        .lines(path)
        .ok_or_else(|| format!("`{path}` is not a text file; name it without lines"))?;
    if from == 0 || from > to || to > file.all {
        return Err(format!(
            "{place} is outside the file, which has {} lines",
            file.all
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
    };
    // If one of two equal places changed, the other would hide it.
    match tree.places(path, &mark).len() {
        1 => Ok(mark),
        times => Err(format!(
            "{place} stands {times} times in the file; add a line that tells it apart",
        )),
    }
}

/// The links of `text`, which `write_links` wrote.
pub fn read_links(text: &str) -> Result<Vec<Link>, String> {
    let mut links = Vec::new();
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
        let parts: Vec<&str> = line.splitn(5, ' ').collect();
        let [id, hash, count, lines, path] = parts[..] else {
            return Err(bad());
        };
        let mark = if hash == "-" {
            None
        } else {
            let (from, to) = lines.split_once('-').ok_or_else(bad)?;
            let number = |text: &str| text.parse::<usize>().map_err(|_| bad());
            Some(Mark {
                hash: hash.to_string(),
                count: number(count)?,
                from: number(from)?,
                to: number(to)?,
            })
        };
        links.push(Link {
            path: path.to_string(),
            id: id.to_string(),
            mark,
        });
    }
    Ok(links)
}

pub fn write_links(links: &BTreeSet<Link>) -> String {
    let mut out = HEADER.to_string();
    for link in links {
        let _ = match &link.mark {
            Some(mark) => writeln!(
                out,
                "{} {} {} {}-{} {}",
                link.id, mark.hash, mark.count, mark.from, mark.to, link.path
            ),
            None => writeln!(out, "{} - - - {}", link.id, link.path),
        };
    }
    out
}

/// The links file of the working tree or a revision, `None` when there is none.
pub fn load_links(root: &Path, rev: Option<&str>) -> Result<Option<Vec<Link>>, String> {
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
        };
        let links = BTreeSet::from([link("a file.rs", Some(mark)), link("src/", None)]);
        let text = write_links(&links);
        assert_eq!(
            read_links(&text)
                .unwrap()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            links
        );
        assert!(
            read_links("<<<<<<< HEAD\n")
                .unwrap_err()
                .contains(":1 is damaged")
        );
    }
}
