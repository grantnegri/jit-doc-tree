//! `init`: how far a one-time audit and reorganization has come. The run keeps plain files in a working folder, and what
//! is done is read from them and from the repository, so it can stop and go on at any point.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::content::{Statement, all_statements};
use crate::proof::{Kind, Link, Proof, Tree, Verdicts, links_for};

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

/// Whether each statement of `docs` has a verdict. `problems` are those of the verdicts and their evidence.
pub fn verdict_stage(
    name: &'static str,
    docs: &BTreeMap<String, String>,
    verdicts: &Verdicts,
    is_sealed: &dyn Fn(&str) -> bool,
    mut problems: Vec<String>,
) -> Stage {
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    let mut waiting: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let all = all_statements(docs);
    let mut ids = BTreeSet::new();
    for statement in &all {
        if !ids.insert(statement.id()) {
            continue;
        }
        let kind = verdicts
            .kind(statement)
            .or_else(|| is_sealed(&statement.doc).then_some(Kind::Record));
        match kind {
            Some(Kind::Gone) => problems.push(format!(
                "{} {}:{} is `gone` and still there",
                statement.id(),
                statement.doc,
                statement.line
            )),
            Some(kind) => *counts.entry(kind).or_default() += 1,
            None => waiting
                .entry(&statement.doc)
                .or_default()
                .push(statement.id()),
        }
    }
    let left: usize = waiting.values().map(Vec::len).sum();
    let counts: Vec<String> = counts
        .iter()
        .map(|(kind, count)| format!("{}={count}", kind.name()))
        .collect();
    let code: BTreeSet<String> = all.iter().filter(|s| s.code).map(Statement::id).collect();
    let says = format!(
        "{} of {} statements have a verdict, {} of them lines in code blocks{}",
        ids.len() - left,
        ids.len(),
        code.len(),
        if counts.is_empty() {
            String::new()
        } else {
            format!(" ({})", counts.join(", "))
        }
    );
    let mut details = some(&problems);
    let waiting: Vec<String> = waiting
        .iter()
        .map(|(doc, ids)| format!("{doc}: {} without a verdict, from {}", ids.len(), ids[0]))
        .collect();
    details.extend(some(&waiting));
    let begun = !verdicts.by_id.is_empty() || !verdicts.records.is_empty();
    let done = left == 0 && problems.is_empty();
    Stage::new(name, (begun || done).then_some(done), says, details)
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
    for statement in all_statements(docs) {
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
            "{} wrong statements still stand:",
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

pub fn links_stage(saved: Option<&[Link]>, wanted: &BTreeSet<Link>) -> Stage {
    let (done, says) = match saved {
        None => (
            None,
            "not saved; `init --save` does it once the verdicts are complete".to_string(),
        ),
        Some(saved) => {
            let saved: BTreeSet<Link> = saved.iter().cloned().collect();
            let differ = saved.symmetric_difference(wanted).count();
            (
                Some(differ == 0),
                if differ == 0 {
                    format!("{} saved", saved.len())
                } else {
                    format!(
                        "{} saved, {differ} differ from the verdicts; save them again",
                        saved.len()
                    )
                },
            )
        }
    };
    Stage::new("links", done, says, Vec::new())
}

pub fn render(stages: &[Stage]) -> String {
    let done = stages
        .iter()
        .filter(|stage| stage.done == Some(true))
        .count();
    let mut out = format!("init: {done} of {} stages done\n", stages.len());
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
    out
}
