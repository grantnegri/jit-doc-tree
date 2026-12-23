//! `audit`: the small check on a change. It lists the statements whose proof changed, the ones that lost their link, and
//! the new ones beside others on the same subject, each with the reason it is listed. Whether a sentence is still true is
//! for the reader to judge.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::content::{Statement, all_statements};
use crate::json_min::json_escape;
use crate::proof::{Kind, LINKS_FILE, Link, Proof, Tree, Verdicts};

/// How many other statements to show beside a new one. An author's choice.
const SHOWN: usize = 3;
/// A name that more statements than this use is no subject. An author's choice.
const COMMON: usize = 12;

/// A statement whose proof changed.
pub struct Recheck {
    /// Each place that says it.
    pub statements: Vec<Statement>,
    pub why: Vec<String>,
}

/// A link whose statement the documents no longer have.
pub struct Unmatched {
    pub id: String,
    pub places: Vec<String>,
    /// What it said, if an earlier version of the documents tells.
    pub said: Option<Statement>,
    /// The new statement that reads most like it.
    pub now: Option<Statement>,
}

/// A statement that was not there before, and others it may repeat or contradict.
pub struct Fresh {
    pub statement: Statement,
    pub linked: bool,
    pub others: Vec<(Statement, String)>,
}

pub struct Audit {
    /// `None` when the repository has no links file.
    pub links: Option<usize>,
    pub recheck: Vec<Recheck>,
    pub unmatched: Vec<Unmatched>,
    pub fresh: Vec<Fresh>,
    /// Proofs that now stand in another file, as they were.
    pub moved: Vec<(Link, Link)>,
    /// Statements outside code blocks, each counted once, and those with no link.
    pub statements: usize,
    pub unlinked: usize,
    /// Documents that nobody has audited yet, with their statements outside code blocks. `unlinked` leaves out what
    /// only they say.
    pub unaudited: BTreeMap<String, usize>,
    /// Lines in code blocks, which `init` counts as statements too.
    pub code_lines: usize,
}

/// The documents now, before the change (when there is a before), and when the links were last written.
pub struct Texts<'a> {
    pub now: &'a BTreeMap<String, String>,
    pub before: Option<&'a BTreeMap<String, String>>,
    pub linked: Option<&'a BTreeMap<String, String>>,
    /// Documents that nobody has audited yet.
    pub unaudited: &'a BTreeSet<String>,
}

fn likeness(a: &BTreeSet<&str>, b: &BTreeSet<&str>) -> f64 {
    let common = a.intersection(b).count();
    common as f64 / (a.len() + b.len() - common).max(1) as f64
}

pub fn audit(texts: &Texts, links: Option<&BTreeSet<Link>>, tree: &Tree) -> Audit {
    let now = all_statements(texts.now);
    let mut by_id: BTreeMap<String, Vec<&Statement>> = BTreeMap::new();
    for statement in &now {
        by_id.entry(statement.id()).or_default().push(statement);
    }
    let mut linked: BTreeMap<&str, Vec<&Link>> = BTreeMap::new();
    for link in links.into_iter().flatten() {
        linked.entry(&link.id).or_default().push(link);
    }
    let earlier: Vec<Statement> = [texts.before, texts.linked]
        .into_iter()
        .flatten()
        .flat_map(all_statements)
        .collect();
    let before: Option<BTreeSet<String>> = texts
        .before
        .map(|docs| all_statements(docs).iter().map(Statement::id).collect());
    let is_new = |id: &str| before.as_ref().is_some_and(|before| !before.contains(id));

    let known: BTreeSet<String> = earlier.iter().map(Statement::id).collect();
    let (mut recheck, mut unmatched, mut moved) = (Vec::new(), Vec::new(), Vec::new());
    for (id, links) in &linked {
        let Some(statements) = by_id.get(*id) else {
            let said = earlier
                .iter()
                .find(|statement| statement.id() == *id)
                .cloned();
            let near = said.as_ref().and_then(|said| {
                let like = |other: &Statement| likeness(&said.words(), &other.words());
                now.iter()
                    .filter(|other| !known.contains(&other.id()))
                    .map(|other| (like(other), other))
                    .filter(|(like, _)| *like >= 0.4)
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, other)| other.clone())
            });
            unmatched.push(Unmatched {
                id: id.to_string(),
                places: links.iter().map(|link| link.place()).collect(),
                said,
                now: near,
            });
            continue;
        };
        let mut why = Vec::new();
        for link in links {
            match link.proof(tree) {
                Proof::Same => {}
                Proof::Moved(to) => moved.push(((*link).clone(), to)),
                Proof::Changed(None) => why.push(format!("{} changed", link.place())),
                Proof::Changed(Some(to)) => why.push(format!(
                    "{} changed; {to} has those lines now",
                    link.place()
                )),
                Proof::Gone => why.push(format!("{} is gone", link.place())),
            }
        }
        if !why.is_empty() {
            recheck.push(Recheck {
                statements: statements.iter().map(|s| (*s).clone()).collect(),
                why,
            });
        }
    }

    let subjects = Subjects::new(by_id.values().map(|found| found[0]));
    let mut fresh = Vec::new();
    for (id, statements) in &by_id {
        let statement = statements[0];
        if statement.code || !is_new(id) {
            continue;
        }
        let mut others = subjects.like(statement);
        for copy in &statements[1..] {
            others.insert(0, ((*copy).clone(), "word for word the same".to_string()));
        }
        fresh.push(Fresh {
            statement: statement.clone(),
            linked: linked.contains_key(id.as_str()),
            others,
        });
    }
    let place = |s: &Statement| (s.doc.clone(), s.line);
    fresh.sort_by_key(|fresh| place(&fresh.statement));
    recheck.sort_by_key(|recheck| place(&recheck.statements[0]));

    let prose = by_id.iter().filter(|(_, found)| !found[0].code);
    let without = |id: &&String| {
        !linked.contains_key(id.as_str())
            && by_id[*id].iter().any(|s| !texts.unaudited.contains(&s.doc))
    };
    let mut unaudited: BTreeMap<String, usize> = BTreeMap::new();
    for statement in now
        .iter()
        .filter(|s| !s.code && texts.unaudited.contains(&s.doc))
    {
        *unaudited.entry(statement.doc.clone()).or_default() += 1;
    }
    let prose: Vec<&String> = prose.map(|(id, _)| id).collect();
    Audit {
        links: links.map(BTreeSet::len),
        unaudited,
        recheck,
        unmatched,
        fresh,
        moved,
        code_lines: by_id.len() - prose.len(),
        statements: prose.len(),
        unlinked: prose.iter().filter(|id| without(id)).count(),
    }
}

/// The statements outside code blocks by the names and words in them, to find those on one subject without comparing
/// each with each.
struct Subjects<'a> {
    all: Vec<&'a Statement>,
    /// How many words each has.
    sizes: Vec<usize>,
    names: BTreeMap<String, Vec<usize>>,
    words: BTreeMap<&'a str, Vec<usize>>,
}

impl<'a> Subjects<'a> {
    fn new(statements: impl Iterator<Item = &'a Statement>) -> Self {
        let all: Vec<&Statement> = statements.filter(|statement| !statement.code).collect();
        let mut subjects = Self {
            sizes: Vec::new(),
            names: BTreeMap::new(),
            words: BTreeMap::new(),
            all: Vec::new(),
        };
        for (at, statement) in all.iter().enumerate() {
            for name in statement.names() {
                subjects.names.entry(name).or_default().push(at);
            }
            let words = statement.words();
            subjects.sizes.push(words.len());
            for word in words {
                subjects.words.entry(word).or_default().push(at);
            }
        }
        subjects.all = all;
        subjects
    }

    /// Others that name the same thing, or say something in much the same words, the closest first.
    fn like(&self, statement: &Statement) -> Vec<(Statement, String)> {
        let mut shared: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
        for name in statement.names() {
            if let Some((name, found)) = self.names.get_key_value(&name)
                && found.len() <= COMMON
            {
                for at in found {
                    shared.entry(*at).or_default().push(name);
                }
            }
        }
        let words = statement.words();
        let mut common = vec![0usize; self.all.len()];
        for word in &words {
            for at in self.words.get(word).into_iter().flatten() {
                common[*at] += 1;
            }
        }
        let likeness = |at: usize| {
            let either = words.len() + self.sizes[at] - common[at];
            common[at] as f64 / either.max(1) as f64
        };
        let id = statement.id();
        let mut found: Vec<(usize, f64, usize, String)> = (0..self.all.len())
            .filter_map(|at| {
                let (names, like) = (shared.get(&at), likeness(at));
                let why = match names {
                    Some(names) => format!("both name `{}`", names.join("`, `")),
                    // Three words in common say little.
                    None if like >= 0.5 && words.len() > 3 => "in much the same words".to_string(),
                    None => return None,
                };
                Some((names.map_or(0, Vec::len), like, at, why))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
        found
            .into_iter()
            .filter(|(_, _, at, _)| self.all[*at].id() != id)
            .take(SHOWN)
            .map(|(_, _, at, why)| (self.all[at].clone(), why))
            .collect()
    }
}

/// The links after a reader has judged. Fails while a listed statement has no verdict, so that no link is lost unseen.
pub fn settle(
    found: &Audit,
    links: &BTreeSet<Link>,
    verdicts: &Verdicts,
    now: &BTreeMap<String, String>,
    tree: &Tree,
) -> Result<BTreeSet<Link>, Vec<String>> {
    let mut problems = verdicts.problems.clone();
    let ids: BTreeSet<String> = all_statements(now).iter().map(Statement::id).collect();
    for recheck in &found.recheck {
        let statement = &recheck.statements[0];
        match verdicts.by_id.get(&statement.id()).map(|verdict| verdict.kind) {
            None => problems.push(format!(
                "{} {}:{} was listed for a recheck and has no verdict",
                statement.id(),
                statement.doc,
                statement.line
            )),
            Some(Kind::Wrong | Kind::Gone) => problems.push(format!(
                "{} {}:{} is still in the documents; correct it first, then give its new ID a verdict and this one `gone`",
                statement.id(),
                statement.doc,
                statement.line
            )),
            Some(_) => {}
        }
    }
    for lost in &found.unmatched {
        if !verdicts.by_id.contains_key(&lost.id) {
            problems.push(format!(
                "{} is no longer in the documents; write `{} gone <why>`, and give a reworded one's new ID a verdict",
                lost.id, lost.id
            ));
        }
    }
    let is_document = |path: &str| now.contains_key(path);
    let (added, wrong) = verdicts.links(&ids, tree, &is_document);
    problems.extend(wrong);
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut kept: BTreeSet<Link> = links
        .iter()
        .filter(|link| ids.contains(&link.id) && !verdicts.by_id.contains_key(&link.id))
        .cloned()
        .collect();
    for (from, to) in &found.moved {
        if kept.remove(from) {
            kept.insert(to.clone());
        }
    }
    kept.extend(added);
    Ok(kept)
}

fn shown(statement: &Statement) -> String {
    format!("{}:{} {}", statement.doc, statement.line, statement.text)
}

impl Audit {
    /// Whether nothing waits for a reader. New statements do not count: the check cannot know that one repeats another.
    pub fn is_settled(&self) -> bool {
        self.recheck.is_empty() && self.unmatched.is_empty()
    }

    pub fn text(&self, before: Option<&str>) -> String {
        let mut out = String::new();
        let links = self.links.unwrap_or(0);
        let _ = writeln!(
            out,
            "audit: {} to recheck, {} with a link that matches nothing, {} new or edited (statements={}, code_lines={}, links={links}, unlinked={})",
            self.recheck.len(),
            self.unmatched.len(),
            self.fresh.len(),
            self.statements,
            self.code_lines,
            self.unlinked
        );
        if !self.recheck.is_empty() {
            out.push_str("\nRecheck: the code that proved these changed, so read both again\n");
            for recheck in &self.recheck {
                let _ = writeln!(
                    out,
                    "    {} {}",
                    recheck.statements[0].id(),
                    shown(&recheck.statements[0])
                );
                for copy in &recheck.statements[1..] {
                    let _ = writeln!(out, "        also at {}:{}", copy.doc, copy.line);
                }
                for why in &recheck.why {
                    let _ = writeln!(out, "        {why}");
                }
            }
        }
        if !self.unmatched.is_empty() {
            out.push_str("\nLink without a statement: reworded or taken out\n");
            for lost in &self.unmatched {
                let said = lost.said.as_ref().map_or_else(
                    || "(what it said is not in the versions read)".to_string(),
                    shown,
                );
                let _ = writeln!(out, "    {} {said}", lost.id);
                if let Some(now) = &lost.now {
                    let _ = writeln!(out, "        now perhaps {} {}", now.id(), shown(now));
                }
                let _ = writeln!(out, "        proved by {}", lost.places.join(", "));
            }
        }
        if !self.fresh.is_empty() {
            out.push_str(
                "\nNew or edited: check each against the code and the statements beside it\n",
            );
            for fresh in &self.fresh {
                let link = if fresh.linked { "" } else { " (no link)" };
                let _ = writeln!(
                    out,
                    "    {} {}{link}",
                    fresh.statement.id(),
                    shown(&fresh.statement)
                );
                for (other, why) in &fresh.others {
                    let _ = writeln!(out, "        {why}: {}", shown(other));
                }
            }
        }
        if !self.moved.is_empty() {
            let _ = writeln!(
                out,
                "\nProofs that moved with their file, unchanged: {}",
                self.moved.len()
            );
        }
        if !self.is_settled() {
            let _ = writeln!(
                out,
                "\nTo finish: write a verdict for each recheck and lost link, run `audit --save --verdicts <FILE>`, and commit {LINKS_FILE} with the change"
            );
        } else if !self.moved.is_empty() {
            let _ = writeln!(
                out,
                "\nTo finish: run `audit --save` to record the new places, and commit {LINKS_FILE} with the change"
            );
        }
        out.push_str("\nNot checked:");
        if self.links.is_none() {
            out.push_str(" whether any statement is still true, because this repository has no links to its code. `init` makes them.");
        } else {
            let _ = write!(
                out,
                " the {} statements with no link, such as rules and facts from outside the repository, and code that nobody linked to a statement.",
                self.unlinked
            );
        }
        if !self.unaudited.is_empty() {
            let docs: Vec<String> = self
                .unaudited
                .iter()
                .take(COMMON)
                .map(|(doc, count)| format!("{doc} ({count})"))
                .collect();
            let more = self.unaudited.len() - docs.len();
            let _ = write!(
                out,
                " Nor {} statements in {} documents that nobody has audited yet: {}{}. `init` goes on with them.",
                self.unaudited.values().sum::<usize>(),
                self.unaudited.len(),
                docs.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            );
        }
        match before {
            Some(before) => {
                let _ = writeln!(out, " New statements are those not in {before}.");
            }
            None => {
                out.push_str(" There is no earlier version, so new statements are not listed.\n")
            }
        }
        out
    }

    /// The fields of a JSON object, without its braces.
    pub fn json(&self, before: Option<&str>) -> String {
        let one = |s: &Statement| {
            format!(
                "\"id\":{},\"path\":{},\"line\":{},\"text\":{}",
                json_escape(&s.id()),
                json_escape(&s.doc),
                s.line,
                json_escape(&s.text)
            )
        };
        let strings = |all: &[String]| {
            let all: Vec<String> = all.iter().map(|text| json_escape(text)).collect();
            all.join(",")
        };
        let recheck: Vec<String> = self
            .recheck
            .iter()
            .map(|r| {
                let also: Vec<String> = r.statements[1..]
                    .iter()
                    .map(|s| format!("{}:{}", s.doc, s.line))
                    .collect();
                format!(
                    "{{{},\"also_at\":[{}],\"why\":[{}]}}",
                    one(&r.statements[0]),
                    strings(&also),
                    strings(&r.why)
                )
            })
            .collect();
        let object = |s: &Option<Statement>| match s {
            Some(s) => format!("{{{}}}", one(s)),
            None => "null".to_string(),
        };
        let unmatched: Vec<String> = self
            .unmatched
            .iter()
            .map(|lost| {
                format!(
                    "{{\"id\":{},\"said\":{},\"now\":{},\"proved_by\":[{}]}}",
                    json_escape(&lost.id),
                    object(&lost.said),
                    object(&lost.now),
                    strings(&lost.places)
                )
            })
            .collect();
        let fresh: Vec<String> = self
            .fresh
            .iter()
            .map(|fresh| {
                let others: Vec<String> = fresh
                    .others
                    .iter()
                    .map(|(other, why)| format!("{{{},\"why\":{}}}", one(other), json_escape(why)))
                    .collect();
                format!(
                    "{{{},\"linked\":{},\"same_subject\":[{}]}}",
                    one(&fresh.statement),
                    fresh.linked,
                    others.join(",")
                )
            })
            .collect();
        let unaudited: Vec<String> = self
            .unaudited
            .iter()
            .map(|(doc, count)| format!("{}:{count}", json_escape(doc)))
            .collect();
        format!(
            "\"before\":{},\"links\":{},\"statements\":{},\"code_lines\":{},\"unlinked\":{},\"not_audited\":{{{}}},\"moved\":{},\"recheck\":[{}],\"unmatched\":[{}],\"new\":[{}]",
            before.map_or("null".to_string(), json_escape),
            self.links
                .map_or("null".to_string(), |links| links.to_string()),
            self.statements,
            self.code_lines,
            self.unlinked,
            unaudited.join(","),
            self.moved.len(),
            recheck.join(","),
            unmatched.join(","),
            fresh.join(",")
        )
    }
}
