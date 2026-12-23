//! Whether the code had a name when a line of a guide was written.
//!
//! The code of today is already known not to have it, so only the versions of files that differ from today's are read, and
//! each of those once however many commits share it.

use super::{git, is_code, output, parallel, text_of, words};
use crate::git_tree::stream_blobs;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

/// A name on a line of a guide, with the guide's path from the top of the repository.
pub(super) struct Line<'a> {
    pub name: &'a str,
    pub file: String,
    pub line: usize,
}

/// Whether the clone has the full history. In a shallow one, a name that went looks like one that never was. A partial one
/// fetches the rest when asked, by a program its settings name.
pub(super) fn is_whole(top: &Path) -> bool {
    let partial = r"^(extensions\.partialclone|remote\..*\.promisor)$";
    output(git(top).args(["rev-parse", "--is-shallow-repository"]))
        .is_ok_and(|answer| answer.trim() == "false")
        && output(git(top).args(["config", "--get-regexp", partial])).is_err()
}

/// For each line, whether the code had the name at the commit that last changed it. `None` without the history to
/// tell: no commits yet, or a shallow or partial clone.
pub(super) fn once_had(top: &Path, rev: Option<&str>, lines: &[Line]) -> Option<Vec<bool>> {
    if !is_whole(top) {
        return None;
    }
    let filters = without_filters(top);
    let changed = match rev {
        Some(_) => String::new(),
        // A file changed or deleted since the last commit has a version in it that is not today's. In a submodule Git would
        // start another Git, which reads that repository's settings.
        None => output(unfiltered(top, &filters).args([
            "diff-index",
            "--ignore-submodules=all",
            "--name-only",
            "-z",
            "HEAD",
        ]))
        .ok()?,
    };
    let changed: HashSet<&str> = changed.split('\0').collect();
    let (today, paths): (HashSet<String>, HashSet<String>) = versions(top, rev.unwrap_or("HEAD"))
        .ok()?
        .into_iter()
        .filter(|(_, path)| !changed.contains(path.as_str()))
        .unzip();

    let mut by_file: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for line in lines {
        by_file.entry(&line.file).or_default().insert(line.line);
    }
    let by_file: Vec<(&str, BTreeSet<usize>)> = by_file.into_iter().collect();
    let written: HashMap<(&str, usize), String> = parallel(&by_file, |(file, wanted)| {
        // A line that is not committed yet was written against the last commit.
        let blamed = blame(top, rev, &filters, file, wanted).unwrap_or_default();
        wanted
            .iter()
            .map(|line| {
                let commit = blamed.get(line).map_or(rev.unwrap_or("HEAD"), |id| id);
                ((*file, *line), commit.to_string())
            })
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect();

    let commits: Vec<&String> = written
        .values()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // Each commit's versions of code files that differ from today's, by content or by path.
    let then: HashMap<&String, Vec<(String, String)>> = parallel(&commits, |commit| {
        let mut versions = versions(top, commit)?;
        // A file that moved has the contents of today's, and an old name in its path.
        versions
            .retain(|(id, path)| !(today.contains(id) && paths.contains(path)) && is_code(path));
        Ok::<_, String>((*commit, versions))
    })
    .into_iter()
    .collect::<Result<_, _>>()
    .ok()?;
    let old: Vec<String> = then
        .values()
        .flatten()
        .map(|(id, _)| id)
        .filter(|id| !today.contains(*id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .cloned()
        .collect();

    let names: HashSet<&str> = lines.iter().map(|line| line.name).collect();
    let holds: HashMap<String, HashSet<String>> = read_objects(top, &old, |id, text| {
        let held: HashSet<String> = words(text)
            .filter(|word| names.contains(word))
            .map(str::to_string)
            .collect();
        (!held.is_empty()).then(|| (id.to_string(), held))
    })
    .ok()?
    .into_iter()
    .flatten()
    .collect();

    Some(
        lines
            .iter()
            .map(|line| {
                then[&written[&(line.file.as_str(), line.line)]]
                    .iter()
                    .any(|(id, path)| {
                        holds.get(id).is_some_and(|held| held.contains(line.name))
                            || words(path).any(|word| word == line.name)
                    })
            })
            .collect(),
    )
}

/// The object and path of every file in a commit.
pub(super) fn versions(top: &Path, commit: &str) -> Result<Vec<(String, String)>, String> {
    let listed = output(git(top).args(["ls-tree", "-r", "-z", "--full-tree", commit]))?;
    // `100644 blob <id>\t<path>`
    let entry = |entry: &str| {
        let (head, path) = entry.split_once('\t')?;
        let id = head.split_once(" blob ")?.1;
        Some((id.to_string(), path.to_string()))
    };
    Ok(listed.split('\0').filter_map(entry).collect())
}

/// What `work` makes of every object that is text, read on every core.
pub(super) fn read_objects<R: Send>(
    top: &Path,
    ids: &[String],
    work: impl Fn(&str, &str) -> R + Sync,
) -> Result<Vec<R>, String> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let parts: Vec<&[String]> = ids.chunks(ids.len().div_ceil(threads).max(1)).collect();
    let done = parallel(&parts, |ids| {
        let mut found = Vec::new();
        stream_blobs(git(top), ids, |id, bytes| {
            if let Some(text) = text_of(&bytes) {
                found.push(work(id, &text));
            }
        })?;
        Ok(found)
    });
    let done: Result<Vec<Vec<R>>, String> = done.into_iter().collect();
    Ok(done?.into_iter().flatten().collect())
}

/// Settings that empty every text filter. Git runs a file on disk through its filter before it compares it, and a filter is
/// a program the repository's own settings can name.
fn without_filters(top: &Path) -> Vec<(String, String)> {
    let named = ["config", "--name-only", "-z", "--get-regexp", r"^filter\."];
    // Git fails when there are none.
    let named = output(git(top).args(named)).unwrap_or_default();
    let emptied = named.split('\0').filter_map(|key| {
        let value = match key.rsplit('.').next()? {
            "clean" | "smudge" | "process" => "",
            "required" => "false",
            _ => return None,
        };
        Some((key.to_string(), value.to_string()))
    });
    emptied.collect()
}

/// Git for a command that reads files on disk.
fn unfiltered(top: &Path, filters: &[(String, String)]) -> Command {
    let mut command = git(top);
    // Whoever started us may pass settings the same way, such as `safe.directory`. Ours go after them.
    let given = std::env::var("GIT_CONFIG_COUNT").ok();
    let given: usize = given.and_then(|count| count.parse().ok()).unwrap_or(0);
    command.env("GIT_CONFIG_COUNT", (given + filters.len()).to_string());
    for (at, (key, value)) in (given..).zip(filters) {
        command.env(format!("GIT_CONFIG_KEY_{at}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{at}"), value);
    }
    command
}

/// The commit that last changed each of these lines. Lines not committed yet are left out.
fn blame(
    top: &Path,
    rev: Option<&str>,
    filters: &[(String, String)],
    file: &str,
    lines: &BTreeSet<usize>,
) -> Result<HashMap<usize, String>, String> {
    // The list of commits to ignore may name a file this copy does not have, and a text filter may start a program.
    let out = output(
        unfiltered(top, filters)
            .args(["-c", "blame.ignoreRevsFile=", "blame"])
            .args(["--no-textconv", "-w", "--line-porcelain"])
            .args(lines.iter().map(|line| format!("-L{line},{line}")))
            .args(rev)
            .args(["--", file]),
    )?;
    // Each line starts with `<commit> <line then> <line now>`, and its own text is indented by a tab.
    let entry = |line: &str| {
        let mut parts = line.split(' ');
        let commit = parts
            .next()
            .filter(|id| id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let now = parts.nth(1)?.parse().ok()?;
        (!commit.bytes().all(|b| b == b'0')).then(|| (now, commit.to_string()))
    };
    Ok(out.lines().filter_map(entry).collect())
}
