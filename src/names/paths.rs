//! File paths that guides name and the repository no longer has.
//!
//! A path is missing when no file of today stands there, looked for from the guide's folder, from each folder above it,
//! and at the end of any longer path. It is gone when Git deleted a file at one of the first of these.

use super::{folder_of, git, output, text_of};
use crate::git_tree::IgnoreFiles;
use crate::tokens::{inline_code_spans, markdown_lines};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How many paths one Git command is asked about.
const AT_ONCE: usize = 500;

/// The paths that stand alone in code spans, with their lines: `src/a.ts`, `src/a.ts:12`, `src/server/`. A line that says
/// something was deleted or moved names the old place on purpose.
pub(super) fn named_paths(text: &str) -> BTreeSet<(usize, String)> {
    let mut found = BTreeSet::new();
    for (index, line) in markdown_lines(text).iter().enumerate() {
        if tells_of_a_change(&line.text) {
            continue;
        }
        for (start, end) in inline_code_spans(&line.text) {
            let span = line.text[start..end].trim_matches('`').trim();
            if let Some(path) = path_in(span) {
                found.insert((index + 1, path.to_string()));
            }
        }
    }
    found
}

fn tells_of_a_change(line: &str) -> bool {
    let line = line.to_lowercase();
    let words = line.split(|c: char| !c.is_alphanumeric());
    line.contains("no longer")
        || words.into_iter().any(|word| {
            matches!(
                word,
                "deleted"
                    | "removed"
                    | "moved"
                    | "renamed"
                    | "replaced"
                    | "retired"
                    | "superseded"
                    | "formerly"
                    | "previously"
            )
        })
}

/// The path in a code span, without a line number or an anchor. Commands, patterns, addresses and paths outside the
/// repository are none.
fn path_in(span: &str) -> Option<&str> {
    let path = span.split('#').next()?;
    let path = match path.split_once(':') {
        Some((path, line)) if line.starts_with(|c: char| c.is_ascii_digit()) => path,
        Some(_) => return None,
        None => path,
    };
    let plain = |c: char| c.is_alphanumeric() || "_-./@+()[]$".contains(c);
    let inside = path.strip_prefix("./").unwrap_or(path);
    if !path.chars().all(plain) || inside.starts_with(['/', '$']) || inside.contains("//") {
        return None;
    }
    let (folders, name) = path.rsplit_once('/')?;
    // Without an ending or a last `/`, it may as well be a branch or a package.
    let is_file = name.rsplit_once('.').is_some_and(|(_, ending)| {
        ending.len() <= 10
            && ending.starts_with(|c: char| c.is_ascii_alphabetic())
            && ending.chars().all(|c| c.is_ascii_alphanumeric())
    });
    let real = folders
        .split('/')
        .any(|folder| !matches!(folder, "." | ".." | "..."));
    ((is_file || name.is_empty()) && (real || is_file) && !folders.split('/').any(|f| f == "..."))
        .then_some(path)
}

/// `docs/a` and `../b.md` as `docs/b.md`. `None` when that leaves the repository.
fn joined(folder: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Where `path` can lead when a guide in `folder` names it, the nearest place first.
fn places(folder: &str, path: &str) -> Vec<String> {
    let mut found: Vec<String> = joined(folder, path).into_iter().collect();
    let mut above = folder;
    // `./scripts/x.sh` in a guide is mostly a command, run from the top.
    while (!path.starts_with('.') || path.starts_with("./")) && !above.is_empty() {
        above = folder_of(above);
        found.extend(joined(above, path));
    }
    // `.github/x.yml` starts with a dot too, and is written from the top.
    if path.starts_with('.') && !path.starts_with("./") && !path.starts_with("../") {
        found.extend(joined("", path));
    }
    found.dedup();
    found
}

/// The files of one state of the repository.
pub(super) struct Files {
    paths: BTreeSet<String>,
}

impl Files {
    pub fn new(paths: impl Iterator<Item = String>) -> Self {
        Self {
            paths: paths.collect(),
        }
    }

    /// Whether a file is at `place`, or below it.
    fn has(&self, place: &str) -> bool {
        let below = format!("{place}/");
        self.paths.contains(place)
            || self
                .paths
                .range(below.clone()..)
                .next()
                .is_some_and(|path| path.starts_with(&below))
    }

    /// Whether some longer path ends with this one, as one written from the folder of another package does.
    fn ends_with(&self, path: &str) -> bool {
        let is_folder = path.ends_with('/');
        let end = path.trim_start_matches("./").trim_start_matches("../");
        let end = format!("/{}", end.trim_end_matches('/'));
        self.paths
            .iter()
            .any(|known| known.ends_with(&end) || is_folder && known.contains(&format!("{end}/")))
    }

    /// Files of today with the same name, those with the most of the path in common first.
    fn alike(&self, place: &str) -> Vec<String> {
        let name = place.rsplit('/').next().unwrap_or(place);
        let folders: BTreeSet<&str> = folder_of(place).split('/').collect();
        let mut found: Vec<(usize, &String)> = self
            .paths
            .iter()
            .filter(|path| path.rsplit('/').next() == Some(name))
            .map(|path| {
                let common = folder_of(path)
                    .split('/')
                    .filter(|part| folders.contains(part));
                (common.count(), path)
            })
            .collect();
        found.sort_by_key(|(common, path)| (std::cmp::Reverse(*common), path.len(), *path));
        // An `index.ts` with no folder in common is another file.
        let near = found.into_iter().filter(|(common, _)| *common > 0);
        near.take(3).map(|(_, path)| path.clone()).collect()
    }
}

/// A path on a line of a guide that no file of today answers.
pub(super) struct Lost {
    pub path: String,
    pub guide: String,
    pub line: usize,
    /// From the top of the repository, the nearest first.
    places: Vec<String>,
}

/// Those of `named`, each with its guide, its guide's place from the top and its line, that lead nowhere. What Git
/// ignores is on some machines and not on others.
pub(super) fn lost(
    named: Vec<(String, String, String, usize)>,
    today: &Files,
    ignored: &IgnoreFiles,
) -> Vec<Lost> {
    named
        .into_iter()
        .filter_map(|(path, guide, from_top, line)| {
            let places = places(folder_of(&from_top), &path);
            let there = places.is_empty()
                || places
                    .iter()
                    .any(|place| today.has(place) || ignored.is_ignored(place))
                || today.ends_with(&path);
            (!there).then_some(Lost {
                path,
                guide,
                line,
                places,
            })
        })
        .collect()
}

/// For each lost path, whether Git once had it, and where it may be now. `last` holds the files of the last commit, one of
/// which may be deleted and not committed yet.
pub(super) fn once_there(
    top: &Path,
    rev: Option<&str>,
    lost: &[Lost],
    last: &Files,
    today: &Files,
) -> Option<Vec<(bool, Vec<String>)>> {
    let wanted: BTreeSet<&str> = lost
        .iter()
        .flat_map(|lost| lost.places.iter().map(String::as_str))
        .collect();
    let wanted: Vec<&str> = wanted.into_iter().collect();
    let mut deleted = BTreeSet::new();
    for some in wanted.chunks(AT_ONCE) {
        let log = output(
            git(top)
                .args([
                    "--literal-pathspecs",
                    "log",
                    "--format=",
                    "--name-only",
                    "-z",
                ])
                .args([
                    "--no-renames",
                    "--diff-filter=D",
                    rev.unwrap_or("HEAD"),
                    "--",
                ])
                .args(some),
        )
        .ok()?;
        let paths = log.split(['\0', '\n']).filter(|path| !path.is_empty());
        deleted.extend(paths.map(str::to_string));
    }
    let deleted = Files { paths: deleted };
    let mut moved: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    Some(
        lost.iter()
            .map(|lost| {
                let mut places = lost.places.iter();
                let Some(place) = places.find(|place| deleted.has(place) || last.has(place)) else {
                    return (false, Vec::new());
                };
                let near = moved.entry(place).or_insert_with(|| {
                    let alike = today.alike(place);
                    if alike.is_empty() {
                        moved_to(top, rev, place, today).into_iter().collect()
                    } else {
                        alike
                    }
                });
                (true, near.clone())
            })
            .collect(),
    )
}

/// Where the commit that last deleted `place` put its contents, when that file is still there.
fn moved_to(top: &Path, rev: Option<&str>, place: &str, today: &Files) -> Option<String> {
    let commit = output(
        git(top)
            .args([
                "--literal-pathspecs",
                "log",
                "-1",
                "--format=%H",
                "--no-renames",
            ])
            .args(["--diff-filter=D", rev.unwrap_or("HEAD"), "--", place]),
    )
    .ok()?;
    let out = git(top)
        .args(["show", "--format=", "--name-status", "--find-renames", "-z"])
        .args(["--no-ext-diff", "--diff-filter=R", commit.trim(), "--"])
        .output()
        .ok()?;
    let text = text_of(
        &out.stdout
            .iter()
            .map(|b| if *b == 0 { b'\n' } else { *b })
            .collect::<Vec<_>>(),
    )?;
    // `R096`, the old path and the new one, each on a line of its own.
    let parts: Vec<&str> = text.lines().filter(|part| !part.is_empty()).collect();
    parts
        .chunks_exact(3)
        .find(|entry| entry[1] == place && today.has(entry[2]))
        .map(|entry| entry[2].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_path_into_the_repository_counts() {
        let found: Vec<String> = named_paths(
            "`src/a.ts`, `src/b.ts:12-20`, `docs/c.md#part`, `src/server/`, `./d.py`, `app/[id]/(x)/page.tsx`\n`npm run src/x.ts`, `src/*.ts`, `src/<name>.ts`, `/etc/x.conf`, `~/x.md`, `$HOME/x.md`, `https://x.test/a.md`, `origin/main`, `a.ts`, `.../x.ts`, `../`\n`old/e.ts` was moved.\n`old/f.ts` is no longer here.\n```\n`src/fenced.ts`\n```\n",
        )
        .into_iter()
        .map(|(_, path)| path)
        .collect();
        assert_eq!(
            found,
            [
                "./d.py",
                "app/[id]/(x)/page.tsx",
                "docs/c.md",
                "src/a.ts",
                "src/b.ts",
                "src/server/"
            ]
        );
    }

    #[test]
    fn a_path_is_looked_for_from_the_guide_upwards() {
        assert_eq!(places("a/b", "c.md"), ["a/b/c.md", "a/c.md", "c.md"]);
        assert_eq!(places("a/b", "../c/d.md"), ["a/c/d.md"]);
        assert_eq!(places("a", "./s/x.sh"), ["a/s/x.sh", "s/x.sh"]);
        assert_eq!(
            places("a", ".github/x.yml"),
            ["a/.github/x.yml", ".github/x.yml"]
        );
        assert!(places("a", "../../c/d.md").is_empty());
    }
}
