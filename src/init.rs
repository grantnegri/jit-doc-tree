//! `init`: how far a one-time audit and reorganization has come. The run keeps plain files in a working folder, and what
//! is done is read from them and from the repository, so it can stop and go on at any point.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::config::matches_scope_pattern;
use crate::content::{Statement, all_statements, statements};
use crate::proof::{Kind, Link, Proof, Saved, Tree, Verdicts, links_for};

/// How many documents or problems to list. An author's choice.
const SHOWN: usize = 12;

/// One step of the run.
pub struct Stage {
    pub name: &'static str,
    /// `None` until it has begun.
    pub done: Option<bool>,
    pub says: String,
    pub details: Vec<String>,
}

impl Stage {
    fn new(name: &'static str, done: Option<bool>, says: String, details: Vec<String>) -> Self {
        Self {
            name,
            done,
            says,
            details,
        }
    }
}

fn some(all: &[String]) -> Vec<String> {
    let mut shown: Vec<String> = all.iter().take(SHOWN).cloned().collect();
    if all.len() > SHOWN {
        shown.push(format!("and {} more", all.len() - SHOWN));
    }
    shown
}

/// Which statements this step of the run judges. A large repository is audited in steps, a few documents at a time.
#[derive(Default)]
pub struct Scope {
    /// The documents at the start that this step leaves for later.
    later: BTreeSet<String>,
    /// The statements at the start that this step judges, that an earlier step judged, and that wait for a later one.
    judged_now: BTreeSet<String>,
    judged_before: BTreeSet<String>,
    left: BTreeSet<String>,
    problems: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    Now,
    Before,
    Later,
}

impl Scope {
    /// `scope.txt` holds a path, folder or pattern a line; without it, every document is in this step. `earlier.txt`
    /// lists the documents that an earlier step judged.
    pub fn read(folder: &Path, old: &BTreeMap<String, String>) -> Self {
        let lines = |text: String| -> Vec<String> {
            let lines = text.lines().map(str::trim);
            lines
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_string)
                .collect()
        };
        let patterns = lines(read(folder, "scope.txt"));
        let earlier: BTreeSet<String> = lines(read(folder, "earlier.txt")).into_iter().collect();
        let mut scope = Self::default();
        for pattern in &patterns {
            if !old.keys().any(|doc| matches_scope_pattern(doc, pattern)) {
                let problem = format!("scope.txt: `{pattern}` matches no document at the start");
                scope.problems.push(problem);
            }
        }
        for (doc, text) in old {
            let named = patterns
                .iter()
                .any(|pattern| matches_scope_pattern(doc, pattern));
            let ids = statements(doc, text).into_iter().map(|s| s.id());
            if named || patterns.is_empty() && !earlier.contains(doc) {
                scope.judged_now.extend(ids);
            } else if earlier.contains(doc) {
                scope.judged_before.extend(ids);
            } else {
                scope.later.insert(doc.clone());
                scope.left.extend(ids);
            }
        }
        scope
    }

    /// When a statement without a verdict is judged. One that moved out of a document that waits still waits, and so
    /// does what somebody else adds to such a document.
    fn turn(&self, statement: &Statement) -> Turn {
        let id = statement.id();
        if self.later.contains(&statement.doc) {
            Turn::Later
        } else if self.judged_now.contains(&id) {
            Turn::Now
        } else if self.judged_before.contains(&id) {
            Turn::Before
        } else if self.left.contains(&id) {
            Turn::Later
        } else {
            Turn::Now
        }
    }
}

/// Whether each statement of `docs` that is in this step has a verdict, and how many statements without one each
/// document has that waits for a later step. `problems` are those of the verdicts and their evidence.
pub fn verdict_stage(
    name: &'static str,
    docs: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    is_sealed: &dyn Fn(&str) -> bool,
    scope: &Scope,
    mut problems: Vec<String>,
) -> (Stage, BTreeMap<String, usize>) {
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    let mut waiting: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut later: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let (mut seen, mut before, mut code) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let all = all_statements(docs);
    for statement in &all {
        let id = statement.id();
        let kind = verdicts
            .kind(statement)
            .or_else(|| is_sealed(&statement.doc).then_some(Kind::Record));
        if kind.is_none() {
            match scope.turn(statement) {
                Turn::Now => {}
                Turn::Before => {
                    before.insert(id);
                    continue;
                }
                Turn::Later => {
                    later.entry(statement.doc.clone()).or_default().insert(id);
                    continue;
                }
            }
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        if statement.code {
            code.insert(id.clone());
        }
        match kind {
            Some(Kind::Gone) => problems.push(format!(
                "{id} {}:{} is `gone` and still there",
                statement.doc, statement.line
            )),
            Some(kind) => *counts.entry(kind).or_default() += 1,
            None => waiting.entry(&statement.doc).or_default().push(id),
        }
    }
    let left: usize = waiting.values().map(Vec::len).sum();
    let counts: Vec<String> = counts
        .iter()
        .map(|(kind, count)| format!("{}={count}", kind.name()))
        .collect();
    let mut says = format!(
        "{} of {} statements have a verdict, {} of them lines in code blocks",
        seen.len() - left,
        seen.len(),
        code.len(),
    );
    if !counts.is_empty() {
        let _ = write!(says, " ({})", counts.join(", "));
    }
    if !before.is_empty() {
        let _ = write!(says, "; {} judged in an earlier step", before.len());
    }
    let mut details = some(&problems);
    let waiting: Vec<String> = waiting
        .iter()
        .map(|(doc, ids)| format!("{doc}: {} without a verdict, from {}", ids.len(), ids[0]))
        .collect();
    details.extend(some(&waiting));
    let begun = !verdicts.by_id.is_empty() || !verdicts.records.is_empty();
    let done = left == 0 && problems.is_empty();
    let later = later.into_iter().map(|(doc, ids)| (doc, ids.len()));
    (
        Stage::new(name, (begun || done).then_some(done), says, details),
        later.collect(),
    )
}

/// Verdicts for IDs that no document has, at the start or now: most are mistyped.
pub fn unknown(
    old: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
    verdicts: &Verdicts,
) -> Vec<String> {
    let known: BTreeSet<String> = ids(old).into_iter().chain(ids(now)).collect();
    verdicts
        .by_id
        .iter()
        .filter(|(id, verdict)| verdict.kind != Kind::Gone && !known.contains(*id))
        .map(|(id, verdict)| {
            format!(
                "{}: no statement has the ID {id}, at the start or now; the verdict counts for nothing",
                verdict.from
            )
        })
        .collect()
}

/// The statements that wait for a verdict in this step, in `count` lists of about the same length. A document stays in
/// one list unless it is longer than that, and no statement is in two.
pub fn parts(
    old: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    is_sealed: &dyn Fn(&str) -> bool,
    scope: &Scope,
    count: usize,
) -> Vec<String> {
    let all = all_statements(old);
    let mut copies: BTreeMap<String, Vec<&Statement>> = BTreeMap::new();
    let mut waiting: Vec<&Statement> = Vec::new();
    for statement in &all {
        let judged = verdicts.kind(statement).is_some() || is_sealed(&statement.doc);
        if judged || scope.turn(statement) != Turn::Now {
            continue;
        }
        let copies = copies.entry(statement.id()).or_default();
        if copies.is_empty() {
            waiting.push(statement);
        }
        copies.push(statement);
    }
    let target = waiting.len().div_ceil(count.max(1)).max(1);
    let mut lists: Vec<Vec<&Statement>> = Vec::new();
    for doc in waiting.chunk_by(|a, b| a.doc == b.doc) {
        let fits = lists.last().is_some_and(|list| {
            // Half a document over is nearer to the aim than half under.
            list.len() < target && 2 * (list.len() + doc.len()) <= 3 * target
        });
        if fits || lists.len() == count && doc.len() <= target {
            lists.last_mut().expect("there is one").extend(doc);
        } else {
            for some in doc.chunks(target) {
                lists.push(some.to_vec());
            }
        }
    }
    let total = lists.len();
    let mut out = Vec::new();
    for (at, list) in lists.iter().enumerate() {
        let mut text = format!(
            "# Part {} of {total}: {} statements. Write the verdicts in verdicts/{name}.txt, then run `init` with `--part {name}`.\n",
            at + 1,
            list.len(),
            name = part_name(at)
        );
        let mut place = ("", "");
        for statement in list {
            if place.0 != statement.doc {
                let _ = writeln!(text, "\n{}", statement.doc);
            }
            if place != (&statement.doc, &statement.heading) && !statement.heading.is_empty() {
                let _ = writeln!(text, "  # {}", statement.heading);
            }
            place = (&statement.doc, &statement.heading);
            let id = statement.id();
            let _ = writeln!(text, "    {id} :{} {}", statement.line, statement.text);
            for copy in &copies[&id][1..] {
                let _ = write!(text, "        also {}:{}", copy.doc, copy.line);
                // The ID leaves out where a link leads.
                if copy.text != statement.text {
                    let _ = write!(text, " {}", copy.text);
                }
                text.push('\n');
            }
        }
        out.push(text);
    }
    out
}

pub fn part_name(at: usize) -> String {
    format!("part-{:02}", at + 1)
}

/// What one part still lacks, by its list and the verdicts so far. `name` is also the name of its verdict file.
pub fn part_report(
    name: &str,
    list: &str,
    old: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    tree: &Tree,
) -> (String, bool) {
    let ids: BTreeSet<String> = list
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|id| id.len() == 10 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string)
        .collect();
    let own = format!("{name}.txt:");
    let mut problems: Vec<String> = verdicts
        .problems
        .iter()
        .filter(|problem| problem.starts_with(&own))
        .cloned()
        .collect();
    for (id, verdict) in &verdicts.by_id {
        if verdict.from.starts_with(&own) && !ids.contains(id) {
            problems.push(format!("{}: {id} is not in this part", verdict.from));
        }
    }
    problems.extend(verdicts.links(&ids, tree, &|path| old.contains_key(path)).1);
    let mut seen = BTreeSet::new();
    let left: Vec<String> = all_statements(old)
        .iter()
        .filter(|statement| verdicts.kind(statement).is_none())
        .filter(|statement| ids.contains(&statement.id()) && seen.insert(statement.id()))
        .map(|s| format!("{} {}:{} {}", s.id(), s.doc, s.line, s.text))
        .collect();
    let mut out = format!(
        "{name}: {} of {} statements have a verdict\n",
        ids.len() - left.len(),
        ids.len()
    );
    for (title, lines) in [("Problems", &problems), ("Without a verdict", &left)] {
        if !lines.is_empty() {
            let _ = writeln!(out, "\n{title}");
        }
        for line in lines {
            let _ = writeln!(out, "    {line}");
        }
    }
    (out, problems.is_empty() && left.is_empty())
}

fn ids(docs: &BTreeMap<String, String>) -> BTreeSet<String> {
    all_statements(docs).iter().map(Statement::id).collect()
}

/// The links that the statements at the start have, and what is wrong with the evidence for them.
pub fn links_before(
    old: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    tree: &Tree,
) -> (BTreeSet<Link>, Vec<String>) {
    verdicts.links(&ids(old), tree, &|path| old.contains_key(path))
}

/// The links of the documents as they are now. What proved a statement at the start must still prove it, wherever its
/// lines have gone since; only a new statement is looked up in the files of today.
pub fn links_after(
    old: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    links_before: &BTreeSet<Link>,
    tree: &Tree,
) -> (BTreeSet<Link>, Vec<String>) {
    let (before, after) = (ids(old), ids(now));
    let fresh: BTreeSet<String> = after.difference(&before).cloned().collect();
    let (mut links, mut problems) = verdicts.links(&fresh, tree, &|path| now.contains_key(path));
    for link in links_before.iter().filter(|link| after.contains(&link.id)) {
        match link.proof(tree) {
            Proof::Same => {
                links.insert(link.clone());
            }
            Proof::Moved(to) => {
                links.insert(to);
            }
            Proof::Changed(_) | Proof::Gone => problems.push(format!(
                "{}: {} changed during the run; read it again and correct the verdict",
                link.id,
                link.place()
            )),
        }
    }
    (links, problems)
}

/// The statements judged true or wrong, each beside the lines that were named for it, so that someone else can see
/// whether they settle it. `skip` holds the IDs shown before.
pub fn review(
    docs: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    tree: &Tree,
    skip: &BTreeSet<String>,
) -> String {
    let mut out = String::new();
    let mut seen = skip.clone();
    let mut doc = String::new();
    let all = all_statements(docs);
    let mut copies: BTreeMap<String, Vec<&Statement>> = BTreeMap::new();
    for statement in &all {
        copies.entry(statement.id()).or_default().push(statement);
    }
    for statement in &all {
        let id = statement.id();
        let Some(verdict) = verdicts.by_id.get(&id) else {
            continue;
        };
        if !matches!(verdict.kind, Kind::True | Kind::Wrong) || !seen.insert(id.clone()) {
            continue;
        }
        if doc != statement.doc {
            let _ = writeln!(out, "\n{}", statement.doc);
            doc.clone_from(&statement.doc);
        }
        let kind = verdict.kind.name();
        let _ = writeln!(
            out,
            "    {id} {kind} :{} {}",
            statement.line, statement.text
        );
        // The ID leaves out where a link leads, and the verdict counts for each.
        for copy in copies[&id]
            .iter()
            .filter(|copy| copy.text != statement.text)
        {
            let _ = writeln!(out, "        also {}:{} {}", copy.doc, copy.line, copy.text);
        }
        let (evidence, note) = match verdict.why.split_once(" -- ") {
            Some((evidence, note)) => (evidence, Some(note)),
            None => (verdict.why.as_str(), None),
        };
        match links_for(&id, evidence, tree, &|path| docs.contains_key(path)) {
            Ok(links) if !links.is_empty() => {
                for link in links {
                    let _ = writeln!(out, "        {}", link.place());
                    for line in link.excerpt(tree) {
                        let _ = writeln!(out, "            {line}");
                    }
                }
            }
            // An address, or a reason in words.
            _ => {
                let _ = writeln!(out, "        {evidence}");
            }
        }
        if let Some(note) = note {
            let _ = writeln!(out, "        note: {note}");
        }
    }
    out
}

/// The links of the statements that an earlier step judged and this one did not. What became stale since is left for
/// `audit` to list.
pub fn links_earlier(
    saved: &Saved,
    now: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    tree: &Tree,
) -> BTreeSet<Link> {
    let now = ids(now);
    let links = saved.links.iter();
    links
        .filter(|link| now.contains(&link.id) && !verdicts.by_id.contains_key(&link.id))
        .map(|link| match link.proof(tree) {
            Proof::Moved(to) => to,
            _ => link.clone(),
        })
        .collect()
}

/// The ledger, with a line for each wrong statement that has none: the verdict says why it went.
pub fn with_corrections(ledger: &str, verdicts: &Verdicts) -> String {
    let mut out = ledger.trim_end().to_string();
    for (id, verdict) in &verdicts.by_id {
        if verdict.kind == Kind::Wrong && !ledger.contains(id.as_str()) {
            let _ = write!(out, "\n{id} corrected {}", verdict.why);
        }
    }
    out.push('\n');
    out
}

/// The first word of each line that is neither blank nor a note.
fn tasks(text: &str) -> BTreeSet<&str> {
    text.lines()
        .filter(|line| !line.starts_with([' ', '\t', '#']))
        .filter_map(|line| line.split_whitespace().next())
        .collect()
}

fn read(folder: &Path, name: &str) -> String {
    fs::read_to_string(folder.join(name)).unwrap_or_default()
}

/// Whether there are tasks to design from, and others kept aside.
pub fn task_stage(folder: &Path) -> Stage {
    let (open, held) = (read(folder, "tasks.txt"), read(folder, "held.txt"));
    let (open, held) = (tasks(&open), tasks(&held));
    let both: Vec<String> = open
        .intersection(&held)
        .map(|id| format!("{id} is in tasks.txt and in held.txt"))
        .collect();
    let begun = !open.is_empty() || !held.is_empty();
    Stage::new(
        "tasks",
        begun.then_some(!open.is_empty() && !held.is_empty() && both.is_empty()),
        format!(
            "{} to design from (tasks.txt), {} kept aside (held.txt)",
            open.len(),
            held.len()
        ),
        both,
    )
}

/// Wrong statements that still stand, by the verdict for each.
pub fn still_wrong(docs: &BTreeMap<String, String>, verdicts: &Verdicts) -> Vec<String> {
    all_statements(docs)
        .iter()
        .filter(|statement| verdicts.kind(statement) == Some(Kind::Wrong))
        .map(|s: &Statement| format!("{} {}:{} {}", s.id(), s.doc, s.line, s.text))
        .collect()
}

/// `begun` once the documents changed, or once it is settled that they need no change.
pub fn text_stage(begun: bool, preserved: bool, report: &str, still_wrong: &[String]) -> Stage {
    let summary = report.lines().next().unwrap_or("").to_string();
    let mut details = Vec::new();
    if !preserved {
        details.push(
            "for the list, run `preserve` with --before, --ledger and --verdicts".to_string(),
        );
    }
    if !still_wrong.is_empty() {
        details.push(format!(
            "{} wrong statements still stand (where only a link led to the wrong place, correct it and change the verdict, since the ID stays the same):",
            still_wrong.len()
        ));
        details.extend(some(still_wrong));
    }
    Stage::new(
        "text",
        begun.then_some(preserved && still_wrong.is_empty()),
        summary,
        details,
    )
}

/// What fresh agents did with the held tasks: `<task> old|new right|wrong <files opened> <tokens>` a line.
pub fn trial_stage(folder: &Path) -> Stage {
    #[derive(Default)]
    struct Side {
        tasks: BTreeSet<String>,
        runs: usize,
        right: usize,
        files: usize,
        tokens: usize,
    }
    let held = read(folder, "held.txt");
    let held = tasks(&held);
    let results = read(folder, "results.txt");
    let mut sides = [Side::default(), Side::default()];
    let mut problems = Vec::new();
    for (index, line) in results.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let read = match words[..] {
            [
                task,
                side @ ("old" | "new"),
                answer @ ("right" | "wrong"),
                files,
                tokens,
                ..,
            ] => files
                .parse::<usize>()
                .ok()
                .zip(tokens.parse::<usize>().ok())
                .map(|(files, tokens)| (task, side, answer, files, tokens)),
            _ => None,
        };
        let Some((task, side, answer, files, tokens)) = read else {
            problems.push(format!(
                "results.txt:{} is not `<task> old|new right|wrong <files> <tokens>`",
                index + 1
            ));
            continue;
        };
        if !held.contains(task) {
            problems.push(format!(
                "results.txt:{}: {task} is not in held.txt, so the design may have been made for it",
                index + 1
            ));
            continue;
        }
        let side = &mut sides[usize::from(side == "new")];
        side.tasks.insert(task.to_string());
        side.runs += 1;
        side.right += usize::from(answer == "right");
        side.files += files;
        side.tokens += tokens;
    }
    let begun = !results.trim().is_empty();
    for (side, name) in sides.iter().zip(["old", "new"]) {
        let left: Vec<&str> = held
            .iter()
            .copied()
            .filter(|task| !side.tasks.contains(*task))
            .collect();
        if begun && !left.is_empty() {
            problems.push(format!("not run on the {name} docs: {}", left.join(", ")));
        }
    }
    let each = |side: &Side| {
        let runs = side.runs.max(1);
        format!(
            "{} of {} right, {:.1} files, {} tokens",
            side.right,
            side.runs,
            side.files as f64 / runs as f64,
            side.tokens / runs
        )
    };
    let [old, new] = &sides;
    let says = if begun {
        format!("old docs: {}; new docs: {}", each(old), each(new))
    } else {
        format!(
            "{} held tasks to run on the old docs and the new ones",
            held.len()
        )
    };
    let mut details = some(&problems);
    // Shares of right answers, compared without dividing.
    if new.right * old.runs < old.right * new.runs {
        details.push(
            "the new docs do worse: find out why, and test again with tasks not used before".into(),
        );
    }
    Stage::new(
        "trial",
        begun.then_some(problems.is_empty() && !held.is_empty()),
        says,
        details,
    )
}

pub fn links_stage(saved: Option<&Saved>, wanted: &Saved) -> Stage {
    let (done, says) = match saved {
        None => (
            None,
            "not saved; `init --save` does it once the verdicts are complete".to_string(),
        ),
        Some(saved) => {
            let differ = saved.links.symmetric_difference(&wanted.links).count()
                + saved
                    .unaudited
                    .symmetric_difference(&wanted.unaudited)
                    .count();
            let count = saved.links.len();
            (
                Some(differ == 0),
                if differ == 0 {
                    format!("{count} saved")
                } else {
                    format!("{count} saved, {differ} lines differ from the verdicts; save again")
                },
            )
        }
    };
    Stage::new("links", done, says, Vec::new())
}

/// `later` counts the statements without a verdict in each document that waits for a later step.
pub fn render(stages: &[Stage], scope: &Scope, later: &BTreeMap<String, usize>) -> String {
    let done = stages
        .iter()
        .filter(|stage| stage.done == Some(true))
        .count();
    let step = if later.is_empty() {
        ""
    } else {
        " in this step"
    };
    let mut out = format!("init: {done} of {} stages done{step}\n", stages.len());
    for problem in &scope.problems {
        let _ = writeln!(out, "    {problem}");
    }
    for stage in stages {
        let state = match stage.done {
            Some(true) => "done",
            Some(false) => "open",
            None => "not begun",
        };
        let _ = writeln!(out, "    {:<9} {state:<9}  {}", stage.name, stage.says);
        for detail in &stage.details {
            let _ = writeln!(out, "        {detail}");
        }
    }
    if !later.is_empty() {
        let _ = writeln!(
            out,
            "\nNot audited yet: {} statements in {} documents outside scope.txt. They stay in the tree and `validate` covers them",
            later.values().sum::<usize>(),
            later.len()
        );
        let later: Vec<String> = later
            .iter()
            .map(|(doc, count)| format!("{doc}: {count}"))
            .collect();
        for line in some(&later) {
            let _ = writeln!(out, "    {line}");
        }
    }
    out
}
