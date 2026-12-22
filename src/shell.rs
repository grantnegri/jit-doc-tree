//! Which repository files a hook's shell command runs. Reads the common forms: a path as the command, a path given to
//! an interpreter, `cd`, `VAR=value` prefixes, `if … then`, `bash -c "…"` and package runners. A file the command only
//! reads, writes or names is not one it runs, and a form this does not know yields nothing.

use std::path::{Component, Path, PathBuf};

/// A repository file that a command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub path: String,
    /// Run by its own name, so it must be executable.
    pub directly: bool,
    /// The command tests for the file first, so it may be missing.
    pub optional: bool,
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// Ends one simple command: `;`, `&`, `|`, a line break or a parenthesis.
    Break,
    /// The next word is a file to read or write.
    Redirect,
}

/// Variables that hold the repository root while a hook runs.
const ROOT_VARIABLES: [&str; 3] = [
    "CLAUDE_PROJECT_DIR",
    "GEMINI_PROJECT_DIR",
    "CURSOR_PROJECT_DIR",
];
const GIT_ROOT: &str = "$(git rev-parse --show-toplevel)";
const INTERPRETERS: [&str; 15] = [
    "sh", "bash", "zsh", "dash", "node", "python", "python3", "ruby", "perl", "php", "tsx",
    "ts-node", "source", ".", "pwsh",
];
/// Words before a command that do not change which file it runs.
const PREFIXES: [&str; 14] = [
    "if", "then", "elif", "else", "while", "until", "do", "!", "{", "exec", "command", "time",
    "env", "nohup",
];
const SCRIPT_ENDINGS: [&str; 12] = [
    "sh", "bash", "zsh", "py", "js", "mjs", "cjs", "ts", "mts", "rb", "pl", "php",
];

fn tokens(command: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    let end = |word: &mut Option<String>, out: &mut Vec<Token>| {
        if let Some(word) = word.take() {
            out.push(Token::Word(word));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                while let Some(inner) = chars.next() {
                    if inner == c {
                        break;
                    }
                    if inner == '\\' && c == '"' && matches!(chars.peek(), Some('"' | '\\')) {
                        word.extend(chars.next());
                    } else {
                        word.push(inner);
                    }
                }
            }
            '\\' => {
                if let Some(next) = chars.next()
                    && next != '\n'
                {
                    word.get_or_insert_default().push(next);
                }
            }
            '$' if chars.peek() == Some(&'(') => {
                let word = word.get_or_insert_default();
                word.push(c);
                let mut depth = 0;
                for inner in chars.by_ref() {
                    word.push(inner);
                    match inner {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                }
            }
            ';' | '|' | '\n' | '(' | ')' => {
                end(&mut word, &mut out);
                out.push(Token::Break);
            }
            '&' if chars.peek() == Some(&'>') => end(&mut word, &mut out),
            '&' => {
                end(&mut word, &mut out);
                out.push(Token::Break);
            }
            '>' | '<' => {
                // The number in `2>` names a stream.
                if word
                    .as_ref()
                    .is_some_and(|word| word.chars().all(|c| c.is_ascii_digit()))
                {
                    word = None;
                }
                end(&mut word, &mut out);
                while matches!(chars.peek(), Some('>' | '<' | '&' | '|')) {
                    chars.next();
                }
                out.push(Token::Redirect);
            }
            c if c.is_whitespace() => end(&mut word, &mut out),
            c => word.get_or_insert_default().push(c),
        }
    }
    end(&mut word, &mut out);
    out
}

/// The simple commands of a line, without the files they redirect to.
fn commands(line: &str) -> Vec<Vec<String>> {
    let mut out = vec![Vec::new()];
    let mut redirected = false;
    for token in tokens(line) {
        match token {
            Token::Break => {
                redirected = false;
                out.push(Vec::new());
            }
            Token::Redirect => redirected = true,
            Token::Word(_) if redirected => redirected = false,
            Token::Word(word) => {
                if let Some(command) = out.last_mut() {
                    command.push(word);
                }
            }
        }
    }
    out.retain(|command| !command.is_empty());
    out
}

/// What follows the repository root in `$CLAUDE_PROJECT_DIR/x`, `${CLAUDE_PROJECT_DIR:-.}/x` and the like.
fn after_root(word: &str) -> Option<&str> {
    let rest = if let Some(rest) = word.strip_prefix(GIT_ROOT) {
        rest
    } else if let Some(braced) = word.strip_prefix("${") {
        let (inside, rest) = braced.split_once('}')?;
        let name = inside.split(':').next().unwrap_or(inside);
        ROOT_VARIABLES.contains(&name).then_some(rest)?
    } else {
        ROOT_VARIABLES
            .iter()
            .find_map(|name| word.strip_prefix('$')?.strip_prefix(name))?
    };
    (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_start_matches('/'))
}

/// The folder a command starts in, relative to the repository root; `None` when it cannot be known.
type Here = Option<PathBuf>;

/// The repository path that a word names, seen from `here`.
fn repository_path(word: &str, here: &Here) -> Option<String> {
    let (base, rest) = match after_root(word) {
        Some(rest) => (PathBuf::new(), rest),
        None => (here.clone()?, word),
    };
    let unusual = |c: char| c.is_whitespace() || "$*?{}()<>=`\\:~".contains(c);
    if rest.is_empty() || rest.starts_with(['/', '-']) || rest.contains(unusual) {
        return None;
    }
    let mut out = PathBuf::new();
    for part in base.join(rest).components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir if out.pop() => {}
            _ => return None,
        }
    }
    Some(out.to_string_lossy().replace('\\', "/"))
}

fn has_script_ending(word: &str) -> bool {
    Path::new(word).extension().is_some_and(|ending| {
        SCRIPT_ENDINGS
            .iter()
            .any(|known| ending.eq_ignore_ascii_case(known))
    })
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

fn read_command(words: &[String], here: &mut Here, out: &mut Vec<Script>) {
    let skipped = words
        .iter()
        .take_while(|word| PREFIXES.contains(&word.as_str()) || is_assignment(word))
        .count();
    let Some((program, arguments)) = words[skipped..].split_first() else {
        return;
    };
    let mut add = |word: &str, here: &Here, directly: bool| {
        if let Some(path) = repository_path(word, here) {
            out.push(Script {
                path,
                directly,
                optional: false,
            });
        }
    };
    let name = program.rsplit('/').next().unwrap_or(program);
    match name {
        "cd" => {
            *here = match arguments.first().map(String::as_str) {
                Some(word) if after_root(word) == Some("") => Some(PathBuf::new()),
                Some(word) => repository_path(word, here).map(PathBuf::from),
                None => None,
            };
        }
        "npx" | "bunx" | "pnpx" | "uvx" | "uv" | "poetry" | "pipenv" | "bun" | "deno" | "pnpm" => {
            let at = arguments.iter().position(|word| {
                !matches!(word.as_str(), "run" | "exec") && !word.starts_with('-')
            });
            let Some(at) = at else { return };
            // Any other word is a package, such as `@scope/tool`, or a task.
            if INTERPRETERS.contains(&arguments[at].as_str()) {
                read_command(&arguments[at..], here, out);
            } else if has_script_ending(&arguments[at]) {
                add(&arguments[at], here, false);
            }
        }
        _ if INTERPRETERS.contains(&name) => {
            let mut after_option = false;
            for (at, word) in arguments.iter().enumerate() {
                if word.starts_with(['-', '+']) && word.len() > 1 {
                    let short = word.starts_with('-') && !word.starts_with("--");
                    if short && word.contains('c') && name.ends_with("sh") {
                        if let Some(line) = arguments.get(at + 1) {
                            read_line(line, here, out);
                        }
                        return;
                    }
                    // `-c`, `-e`, `-p` and `-m` give the program itself, not a file.
                    if matches!(
                        word.as_str(),
                        "-c" | "-e" | "-p" | "-m" | "--eval" | "--print"
                    ) {
                        return;
                    }
                    after_option = true;
                } else if has_script_ending(word) || !after_option && word.contains('/') {
                    add(word, here, false);
                    return;
                } else if after_option && !word.contains('/') {
                    after_option = false; // the value of an option, such as `pipefail`
                } else {
                    return; // a value such as `tsx/esm`, or no script at all
                }
            }
        }
        _ if program.contains('/') => add(program, here, true),
        _ => {}
    }
}

fn read_line(line: &str, here: &mut Here, out: &mut Vec<Script>) {
    for words in commands(line) {
        read_command(&words, here, out);
    }
}

/// The repository files that `line` runs when it starts in `folder`.
pub fn scripts(line: &str, folder: &str) -> Vec<Script> {
    let folder = if folder.is_empty() { "." } else { folder };
    let mut here = repository_path(folder, &Some(PathBuf::new())).map(PathBuf::from);
    let start = here.clone();
    let mut out = Vec::new();
    read_line(line, &mut here, &mut out);
    for words in commands(line) {
        for pair in words.windows(2) {
            let Some(path) = repository_path(&pair[1], &start) else {
                continue;
            };
            match pair[0].as_str() {
                // Nothing runs unless the file is there and executable.
                "-x" => out.retain(|script| script.path != path),
                "-f" | "-e" | "-r" | "-s" => {
                    for script in out.iter_mut().filter(|script| script.path == path) {
                        script.optional = true;
                    }
                }
                _ => {}
            }
        }
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(line: &str) -> Vec<String> {
        scripts(line, "")
            .into_iter()
            .map(|script| {
                let directly = if script.directly { "!" } else { "" };
                let optional = if script.optional { "?" } else { "" };
                format!("{directly}{optional}{}", script.path)
            })
            .collect()
    }

    #[test]
    fn files_a_command_runs() {
        for (line, expected) in [
            ("\"$CLAUDE_PROJECT_DIR\"/a/b.sh x", "!a/b.sh"),
            ("\"${CLAUDE_PROJECT_DIR:-.}/a/b.sh\"", "!a/b.sh"),
            ("bash $(git rev-parse --show-toplevel)/a/b.sh", "a/b.sh"),
            ("bash \"$(git rev-parse --show-toplevel)/a/b.sh\"", "a/b.sh"),
            ("cd \"$CLAUDE_PROJECT_DIR\" && ./a/b.sh", "!a/b.sh"),
            ("cd a && node b.js", "a/b.js"),
            ("FOO=1 ./a/b.sh", "!a/b.sh"),
            ("exec ./a/b.sh", "!a/b.sh"),
            ("if true; then ./a/b.sh; fi", "!a/b.sh"),
            (".claude/hooks/guard", "!.claude/hooks/guard"),
            ("bash -c \"node ./a/b.js\"", "a/b.js"),
            ("bash -euo pipefail a/b.sh", "a/b.sh"),
            ("npx -y tsx a/b.ts", "a/b.ts"),
            ("uv run a/b.py", "a/b.py"),
            ("bun a/b.ts", "a/b.ts"),
            ("cd . && ./a/b.sh", "!a/b.sh"),
            ("node --import tsx a/b.ts", "a/b.ts"),
            ("python3 -u a/b.py --out x/y.py", "a/b.py"),
            ("cat | ./a/b.sh 2>/dev/null || true", "!a/b.sh"),
            ("[ -f a/b.sh ] && a/b.sh", "!?a/b.sh"),
            ("test -e a/b.sh && bash a/b.sh", "?a/b.sh"),
        ] {
            assert_eq!(runs(line), [expected], "{line}");
        }
    }

    #[test]
    fn files_a_command_only_names() {
        for line in [
            "jq -r .tool_input.command >> \"$CLAUDE_PROJECT_DIR\"/.claude/bash.log",
            "mkdir -p \"$CLAUDE_PROJECT_DIR/.claude/logs\"",
            "touch \"$CLAUDE_PROJECT_DIR/.claude/stamp\"",
            "npx esbuild src/a.ts --outfile dist/a.js",
            "cp a/b.sh a/c.sh",
            "npx @biomejs/biome check --write",
            "npx -y @scope/tool a/b.ts",
            "pnpm --filter @scope/app lint",
            "node --import tsx/esm a/b.ts",
            "echo Run ./a/b.sh later",
            "[ -x \"$CLAUDE_PROJECT_DIR/a/b.sh\" ] && \"$CLAUDE_PROJECT_DIR/a/b.sh\"",
            "cd \"$ELSEWHERE\" && ./a/b.sh",
            "python3 -m tool a/b.py",
            "node -e 'require(\"./a/b.js\")'",
            "/usr/bin/a.sh",
            "~/a/b.sh",
            "prettier --check src/**/*.ts",
        ] {
            assert!(runs(line).is_empty(), "{line}: {:?}", runs(line));
        }
    }

    #[test]
    fn a_folder_given_beside_the_command_is_where_it_starts() {
        assert_eq!(scripts("./bin/b.sh", "scripts")[0].path, "scripts/bin/b.sh");
    }
}
