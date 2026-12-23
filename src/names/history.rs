//! Whether the code had a name when a line of a guide was written.
//!
//! The code of today is already known not to have it, so only the versions of files that differ from today's are read, and
//! each of those once however many commits share it.

use super::parallel;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// A name on a line of a guide.
pub(super) struct Line<'a> {
    pub name: &'a str,
    pub file: &'a str,
    pub line: usize,
}

/// For each line, whether the code had the name at the commit that last changed it. `None` without the history to
/// tell: no commits yet, or a shallow clone.
pub(super) fn once_had(
    root: &Path,
    lines: &[Line],
    is_code: impl Fn(&str) -> bool + Sync,
    words: impl for<'a> Fn(&'a str) -> Vec<&'a str> + Sync,
) -> Option<Vec<bool>> {
    if git(root, &["rev-parse", "--is-shallow-repository"], None)
        .ok()?
        .trim()
        != "false"
    {
        return None;
    }
    // Without everything the history points at, a name that went looks like one that never was. A partial clone fetches the
    // rest when asked, by a program its settings name.
    let partial = r"^(extensions\.partialclone|remote\..*\.promisor)$";
    if git(root, &["config", "--get-regexp", partial], None).is_ok() {
        return None;
    }
    // A file changed or deleted since the last commit has a version in it that is not today's.
    let filters = without_filters(root);
    // In a submodule Git would start another Git, which reads that repository's settings.
    let compare = [
        "diff-index",
        "--ignore-submodules=all",
        "--name-only",
        "-z",
        "HEAD",
    ];
    let changed = output(unfiltered(root, &filters).args(compare), None).ok()?;
    let changed: HashSet<&str> = changed.split('\0').collect();
    let (today, paths): (HashSet<String>, HashSet<String>) = versions(root, "HEAD")
        .ok()?
        .into_iter()
        .filter(|(_, path)| !changed.contains(path.as_str()))
        .unzip();

    let mut by_file: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for line in lines {
        by_file.entry(line.file).or_default().insert(line.line);
    }
    let by_file: Vec<(&str, BTreeSet<usize>)> = by_file.into_iter().collect();
    let written: HashMap<(&str, usize), String> = parallel(&by_file, |(file, wanted)| {
        // A guide that is not committed yet was written against the last commit.
        let blamed = blame(root, &filters, file, wanted).unwrap_or_default();
        wanted
            .iter()
            .map(|line| {
                let commit = blamed
                    .get(line)
                    .cloned()
                    .unwrap_or_else(|| "HEAD".to_string());
                ((*file, *line), commit)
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
    // Each commit's other versions of files, and the words in the path of each file it had.
    let then: HashMap<&String, Vec<(String, String)>> = parallel(&commits, |commit| {
        let mut versions = versions(root, commit).unwrap_or_default();
        // A file that moved has the contents of today's, and an old name in its path.
        versions
            .retain(|(id, path)| !(today.contains(id) && paths.contains(path)) && is_code(path));
        (*commit, versions)
    })
    .into_iter()
    .collect();
    let old: Vec<&str> = then
        .values()
        .flatten()
        .map(|(id, _)| id.as_str())
        .filter(|id| !today.contains(*id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let names: HashSet<&str> = lines.iter().map(|line| line.name).collect();
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let parts: Vec<&[&str]> = old.chunks(old.len().div_ceil(threads).max(1)).collect();
    let holds: HashMap<String, HashSet<String>> = parallel(&parts, |ids| {
        let mut found = Vec::new();
        // A version that cannot be read leaves its names in the uncertain list, where they start.
        let _ = read_versions(root, ids, |id, text| {
            let held: HashSet<String> = words(text)
                .into_iter()
                .filter(|word| names.contains(word))
                .map(str::to_string)
                .collect();
            if !held.is_empty() {
                found.push((id.to_string(), held));
            }
        });
        found
    })
    .into_iter()
    .flatten()
    .collect();

    Some(
        lines
            .iter()
            .map(|line| {
                let commit = written.get(&(line.file, line.line));
                commit
                    .and_then(|commit| then.get(commit))
                    .is_some_and(|versions| {
                        versions.iter().any(|(id, path)| {
                            holds.get(id).is_some_and(|held| held.contains(line.name))
                                || words(path).contains(&line.name)
                        })
                    })
            })
            .collect(),
    )
}

/// The object and path of every file in a commit.
fn versions(root: &Path, commit: &str) -> Result<Vec<(String, String)>, String> {
    let listed = git(root, &["ls-tree", "-r", "-z", "--full-tree", commit], None)?;
    // `100644 blob <id>\t<path>`
    let entry = |entry: &str| {
        let (head, path) = entry.split_once('\t')?;
        let mut head = head.split(' ').skip(1);
        (head.next()? == "blob").then_some(())?;
        Some((head.next()?.to_string(), path.to_string()))
    };
    Ok(listed.split('\0').filter_map(entry).collect())
}

/// Settings that empty every text filter. Git runs a file on disk through its filter before it compares it, and a filter is
/// a program the repository's own settings can name.
fn without_filters(root: &Path) -> Vec<(String, String)> {
    let named = ["config", "--name-only", "-z", "--get-regexp", r"^filter\."];
    // Git fails when there are none.
    let named = git(root, &named, None).unwrap_or_default();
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
fn unfiltered(root: &Path, filters: &[(String, String)]) -> Command {
    let mut command = git_command(root);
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
    root: &Path,
    filters: &[(String, String)],
    file: &str,
    lines: &BTreeSet<usize>,
) -> Result<HashMap<usize, String>, String> {
    let ranges: Vec<String> = lines
        .iter()
        .map(|line| format!("-L{line},{line}"))
        .collect();
    // The list of commits to ignore may name a file this copy does not have, and a text filter may start a program.
    let mut arguments = vec![
        "-c",
        "blame.ignoreRevsFile=",
        "blame",
        "--no-textconv",
        "-w",
        "--line-porcelain",
    ];
    arguments.extend(ranges.iter().map(String::as_str));
    arguments.extend(["--", file]);
    let out = output(unfiltered(root, filters).args(arguments), None)?;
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

/// Read objects one after another, and pass each that is text to `work`.
fn read_versions(
    root: &Path,
    ids: &[&str],
    mut work: impl FnMut(&str, &str),
) -> std::io::Result<()> {
    let mut child = git_command(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (mut stdin, stdout) = (
        child.stdin.take().expect("piped"),
        child.stdout.take().expect("piped"),
    );
    let asked = ids.join("\n") + "\n";
    let writer = std::thread::spawn(move || stdin.write_all(asked.as_bytes()));
    let mut out = BufReader::new(stdout);
    let (mut head, mut body) = (String::new(), Vec::new());
    for id in ids {
        head.clear();
        out.read_line(&mut head)?;
        // `<id> blob <size>`, or `<id> missing` in a partial clone.
        let Some(size) = head
            .trim_end()
            .split(' ')
            .nth(2)
            .and_then(|size| size.parse::<usize>().ok())
        else {
            continue;
        };
        body.resize(size + 1, 0);
        out.read_exact(&mut body)?;
        if let Some(text) = any_text(&body[..size]) {
            work(id, &text);
        }
    }
    let _ = writer.join();
    child.wait()?;
    Ok(())
}

/// Text in any encoding that keeps ASCII, or `None` for binary data.
pub(super) fn any_text(bytes: &[u8]) -> Option<String> {
    (!bytes.contains(&0)).then(|| String::from_utf8_lossy(bytes).into_owned())
}

/// Git, without the programs a repository's own settings can have it start: a file watcher, or a transport that fetches
/// what a partial clone left out.
pub(super) fn git_command(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .args(["-c", "core.fsmonitor=false"])
        .env("GIT_ALLOW_PROTOCOL", "none");
    command
}

pub(super) fn git(
    folder: &Path,
    arguments: &[&str],
    input: Option<&str>,
) -> Result<String, String> {
    output(git_command(folder).args(arguments), input)
}

/// What a Git command prints, or what it says went wrong.
pub(super) fn output(command: &mut Command, input: Option<&str>) -> Result<String, String> {
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    let writer = input.map(|input| {
        let (mut stdin, input) = (child.stdin.take().expect("piped"), input.to_string());
        // Written from its own thread: git answers while it reads, and both pipes can fill.
        std::thread::spawn(move || stdin.write_all(input.as_bytes()))
    });
    let out = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
