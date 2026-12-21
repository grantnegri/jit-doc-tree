//! Which documents a repository's own code reads. A test that parses a table or compares a line can fail on a link
//! written into it, so `fix` leaves the text of such a document as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

const CODE: [&str; 11] = [
    ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".py", ".rs", ".go", ".rb", ".sh",
];

/// How the languages above spell reading a file.
const READS: [&str; 13] = [
    "readFile",
    "readTextFile",
    "readText",
    "read_to_string",
    "read_text",
    "readlines",
    "include_str!",
    "Bun.file",
    "open(",
    "read(",
    "File.read",
    "cat ",
    "grep ",
];

/// The string literals on `line`, without their quotes.
fn literals(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line;
    std::iter::from_fn(move || {
        let open = rest.find(['"', '\'', '`'])?;
        let quote = rest[open..].chars().next()?;
        let body = &rest[open + 1..];
        let close = body.find(quote)?;
        rest = &body[close + 1..];
        Some(&body[..close])
    })
}

/// The identifiers on `line` outside its string literals.
fn identifiers(line: &str) -> Vec<&str> {
    let mut code = line;
    let mut out = Vec::new();
    loop {
        let (before, after) = code.split_at(code.find(['"', '\'', '`']).unwrap_or(code.len()));
        out.extend(
            before
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|word| word.starts_with(|c: char| c.is_alphabetic() || c == '_')),
        );
        let mut rest = after.chars();
        let Some(quote) = rest.next() else {
            return out;
        };
        let body = rest.as_str();
        code = body.find(quote).map_or("", |close| &body[close + 1..]);
    }
}

/// The text assigned to `name` somewhere in `text`, as in `const MODES = join(ROOT, 'modes')`.
fn assigned<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (left, right) = line.split_once('=')?;
        let left = left.split(':').next()?.trim_end();
        let before = left.strip_suffix(name)?;
        (!before.ends_with(|c: char| c.is_alphanumeric() || c == '_') && !right.starts_with('='))
            .then_some(right)
    })
}

/// Whether the call that starts `tail` opens `doc`, going by the path pieces among its arguments.
fn opens(text: &str, tail: &str, doc: &str) -> bool {
    let names = identifiers(tail);
    let pieces = |line| {
        literals(line)
            .flat_map(|literal: &'_ str| literal.split('/'))
            .filter(|piece| !matches!(*piece, "" | "." | "utf-8" | "utf8" | "r"))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let mut segments: Vec<String> = Vec::new();
    let mut at = 0;
    for literal in literals(tail) {
        // A directory held in a variable comes before the literal that follows the variable.
        let offset = literal.as_ptr() as usize - tail.as_ptr() as usize;
        let gap = &tail[at..offset.saturating_sub(1)];
        for name in identifiers(gap) {
            match assigned(text, name) {
                Some(value) => segments.extend(pieces(value)),
                // `join(modes, dir, "README.md")` reads a file one level further down.
                None if !segments.is_empty() && gap.contains(&format!("{name},")) => {
                    segments.push("?".to_string())
                }
                None => {}
            }
        }
        at = offset + literal.len() + 1;
        segments.extend(pieces(&tail[offset - 1..at]));
    }
    let want: Vec<&str> = doc.split('/').collect();
    if want.len() == 1 {
        // A bare file name also names the copy a test writes in a scratch folder: take it only from the root.
        return segments == want && (names.len() == 1 || names_repo_root(&names));
    }
    segments.windows(want.len()).any(|window| window == want)
}

/// Where the first read call on `line` starts.
fn read_call(line: &str) -> Option<usize> {
    READS.iter().filter_map(|read| line.find(read)).min()
}

fn names_repo_root(names: &[&str]) -> bool {
    names.iter().any(|name| {
        let name = name.to_ascii_lowercase();
        name.contains("root") || name.contains("repo")
    })
}

/// Whether some line reads a file of the repository whose name it holds in a variable, as `(ROOT / path).read_text()`
/// does for each path of a list.
fn reads_listed_paths(text: &str) -> bool {
    text.lines().any(|line| {
        read_call(line).is_some()
            && literals(line).all(|literal| matches!(literal, "" | "utf-8" | "utf8" | "r"))
            && names_repo_root(&identifiers(line))
    })
}

/// The first line of `text` that shows it reads `doc`.
fn reading_line(text: &str, doc: &str) -> Option<usize> {
    let name = doc.rsplit('/').next().unwrap_or(doc);
    if !text.contains(name) || !READS.iter().any(|read| text.contains(read)) {
        return None;
    }
    let listed = reads_listed_paths(text);
    text.lines()
        .position(|line| {
            let call = read_call(line);
            // A nested document's whole path says which file is meant, in the call or in a list the file reads through.
            let named = doc.contains('/')
                && (call.is_some() || listed)
                && literals(line).any(|literal| {
                    literal.strip_suffix(doc).is_some_and(|prefix| {
                        prefix.trim_matches(['.', '/']).is_empty()
                            || prefix.starts_with("${") && prefix.ends_with("}/")
                    })
                });
            named || line.contains(name) && call.is_some_and(|at| opens(text, &line[at..], doc))
        })
        .map(|index| index + 1)
}

/// For each of `docs` that tracked code reads, the file and line that show it. Without Git, nothing is known.
pub(super) fn read_by_code(
    repo_root: &Path,
    docs: &BTreeSet<&str>,
) -> BTreeMap<String, (String, usize)> {
    let mut found = BTreeMap::new();
    if docs.is_empty() {
        return found;
    }
    let Ok(listed) = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["ls-files", "-z"])
        .output()
    else {
        return found;
    };
    for file in String::from_utf8_lossy(&listed.stdout).split('\0') {
        if !CODE.iter().any(|extension| file.ends_with(extension)) {
            continue;
        }
        let Ok(text) = fs::read_to_string(repo_root.join(file)) else {
            continue;
        };
        for doc in docs {
            if !found.contains_key(*doc)
                && let Some(line) = reading_line(&text, doc)
            {
                found.insert((*doc).to_string(), (file.to_string(), line));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::reading_line;

    #[test]
    fn a_read_is_told_from_a_mention_and_from_a_scratch_copy() {
        let catalog = "const MODES = join(ROOT, 'modes');\nconst README = readFileSync(join(MODES, 'README.md'), 'utf-8');\n";
        assert_eq!(reading_line(catalog, "modes/README.md"), Some(2));
        assert_eq!(reading_line(catalog, "docs/README.md"), None);
        let nested =
            "const MODES = join(ROOT, 'modes');\nreadFileSync(join(MODES, dir, 'README.md'));\n";
        assert_eq!(reading_line(nested, "modes/README.md"), None);
        let listed =
            "CASES = [(\"skills/pdf/SKILL.md\", 1)]\ntext = (REPO_ROOT / case).read_text()\n";
        assert_eq!(reading_line(listed, "skills/pdf/SKILL.md"), Some(1));
        assert_eq!(reading_line(listed, "optional/skills/pdf/SKILL.md"), None);
        let root = "let text = fs::read_to_string(root.join(\"AGENTS.md\"));\n";
        assert_eq!(reading_line(root, "AGENTS.md"), Some(1));
        let scratch = "content, err := os.ReadFile(filepath.Join(dir, \"AGENTS.md\"))\n";
        assert_eq!(reading_line(scratch, "AGENTS.md"), None);
        // A list of paths that nothing reads, in a file that reads something else.
        let data = "assert_docs('skills/pdf/SKILL.md')\nout = readFileSync(output, 'utf8')\n";
        assert_eq!(reading_line(data, "skills/pdf/SKILL.md"), None);
        // A comment or a message that names a document does not read it.
        let comment = "// see docs/guide.md\nconst x = readFileSync('data.json');\nfail(`run docs/guide.md first`);\n";
        assert_eq!(reading_line(comment, "docs/guide.md"), None);
    }
}
