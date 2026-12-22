//! What enforces a repository's rules besides the agent's memory: agent hooks, permission rules, Git hooks and CI.
//!
//! Finds hooks that cannot run, and the firm rules whose files, commands or settings no check mentions. A mention is a
//! lead, not proof that the check enforces the rule.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::agents::{Client, without_json_comments};
use crate::content::{Statement, statements};
use crate::json_min::{JsonValue, parse_json};
use crate::shell::scripts;

/// Project files that configure agent hooks. `.agents/hooks.json` holds hooks at its top level; in the others they are
/// under `hooks`, beside unrelated settings that can also have a `command`.
const HOOK_FILES: [(&str, &str); 6] = [
    ("claude", ".claude/settings.json"),
    ("claude", ".claude/settings.local.json"),
    ("codex", ".codex/hooks.json"),
    ("gemini", ".gemini/settings.json"),
    ("antigravity", ".agents/hooks.json"),
    ("cursor", ".cursor/hooks.json"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub file: String,
    pub event: String,
    pub command: String,
    /// Where the command starts, relative to the repository root.
    folder: String,
}

#[derive(Debug, Default)]
pub struct Checks {
    pub hooks: Vec<Hook>,
    /// How many permission rules refuse or ask.
    pub permissions: usize,
    /// How many Git hook and CI files there are.
    pub gates: usize,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
    /// The Claude Code settings file that turns every hook off.
    disabled_by: Option<String>,
    /// The text of everything above, lowercase.
    corpus: String,
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

fn collect_hooks(value: &JsonValue, file: &str, event: &str, out: &mut Vec<Hook>) {
    match value {
        JsonValue::Arr(items) => {
            for item in items {
                collect_hooks(item, file, event, out);
            }
        }
        JsonValue::Obj(fields) => {
            // Copilot names the shell instead: `bash` or `powershell`.
            let command = ["command", "bash"]
                .iter()
                .find_map(|key| fields.get(*key)?.as_str());
            if let Some(command) = command {
                let mut line = command.to_string();
                for argument in fields
                    .get("args")
                    .and_then(JsonValue::as_arr)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(JsonValue::as_str)
                {
                    line.push_str(&format!(" '{argument}'"));
                }
                out.push(Hook {
                    file: file.to_string(),
                    event: event.to_string(),
                    command: line,
                    folder: fields
                        .get("cwd")
                        .and_then(JsonValue::as_str)
                        .unwrap_or_default()
                        .to_string(),
                });
                return;
            }
            for (key, inner) in fields {
                let event = if key == "hooks" { event } else { key };
                collect_hooks(inner, file, event, out);
            }
        }
        _ => {}
    }
}

impl Checks {
    fn remember(&mut self, text: &str) {
        self.corpus.push_str(&text.to_lowercase());
        self.corpus.push('\n');
    }

    fn read_hook_file(&mut self, repo: &Path, file: &str, ignored: &dyn Fn(&str) -> bool) {
        let Ok(text) = fs::read_to_string(repo.join(file)) else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        let lenient = file.starts_with(".gemini/");
        let parsed = if lenient {
            parse_json(&without_json_comments(&text))
        } else {
            parse_json(&text)
        };
        let json = match parsed {
            Ok(json) => json,
            Err(why) => {
                self.problems.push(format!(
                    "{file} is not valid JSON, so its hooks and permission rules do not load ({why})"
                ));
                return;
            }
        };
        if json.get("disableAllHooks") == Some(&JsonValue::Bool(true)) {
            self.disabled_by = Some(file.to_string());
        }
        for list in ["deny", "ask"] {
            let rules = json
                .get("permissions")
                .and_then(|permissions| permissions.get(list)?.as_arr())
                .unwrap_or_default();
            for rule in rules.iter().filter_map(JsonValue::as_str) {
                self.permissions += 1;
                self.remember(rule);
            }
        }
        let tree = match json.get("hooks") {
            Some(hooks) => hooks,
            None if file == ".agents/hooks.json" => &json,
            None => return,
        };
        let mut hooks = Vec::new();
        collect_hooks(tree, file, "", &mut hooks);
        for hook in hooks {
            self.inspect(repo, &hook, ignored);
            self.hooks.push(hook);
        }
    }

    /// Report a script that a hook runs and that is missing or cannot run.
    fn inspect(&mut self, repo: &Path, hook: &Hook, ignored: &dyn Fn(&str) -> bool) {
        self.remember(&hook.command);
        for script in scripts(&hook.command, &hook.folder) {
            let path = &script.path;
            let full = repo.join(path);
            let place = format!("{} runs {path} on {}", hook.file, hook.event);
            if !full.exists() {
                if script.optional {
                    continue;
                }
                if ignored(path) {
                    self.notes.push(format!(
                        "{place}; that file is ignored by Git and is not built here"
                    ));
                } else {
                    self.problems
                        .push(format!("{place}, and that file does not exist"));
                }
            } else if script.directly && !is_executable(&full) {
                self.problems.push(format!(
                    "{place}, and that file is not executable (`chmod +x {path}`)"
                ));
            }
            if let Ok(text) = fs::read_to_string(&full) {
                self.remember(&text);
            }
        }
    }

    /// Whether any check mentions `name` as a whole: `rm` is not in `confirm`.
    fn mentions(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let joins = |edge: Option<char>, beside: Option<char>| {
            edge.is_some_and(char::is_alphanumeric) && beside.is_some_and(char::is_alphanumeric)
        };
        self.corpus.match_indices(&name).any(|(at, _)| {
            let before = self.corpus[..at].chars().next_back();
            let after = self.corpus[at + name.len()..].chars().next();
            !joins(name.chars().next(), before) && !joins(name.chars().next_back(), after)
        })
    }
}

fn is_gate(path: &str) -> bool {
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let yaml = path.ends_with(".yml") || path.ends_with(".yaml");
    matches!(folder, ".githooks" | ".husky" | "githooks") && !path.ends_with(".md")
        || folder == ".github/workflows" && yaml
        || folder == ".codex/rules" && path.ends_with(".rules")
        || matches!(
            path,
            ".gitlab-ci.yml"
                | ".circleci/config.yml"
                | "azure-pipelines.yml"
                | "Jenkinsfile"
                | ".pre-commit-config.yaml"
                | "lefthook.yml"
                | "lefthook.yaml"
                | ".lefthook.yml"
                | ".lefthook.yaml"
        )
}

/// Read the checks of the agents that `includes` accepts, then the Git hooks and CI that bind all of them. `tracked`
/// lists the repository's files; `ignored` says whether Git ignores a path.
pub fn read_checks(
    repo: &Path,
    includes: &dyn Fn(&str) -> bool,
    tracked: &BTreeSet<String>,
    ignored: &dyn Fn(&str) -> bool,
) -> Checks {
    let mut checks = Checks::default();
    for (_, file) in HOOK_FILES.iter().filter(|(agent, _)| includes(agent)) {
        checks.read_hook_file(repo, file, ignored);
    }
    if let Some(file) = &checks.disabled_by
        && checks
            .hooks
            .iter()
            .any(|hook| hook.file.starts_with(".claude/"))
    {
        checks.problems.push(format!(
            "{file} sets disableAllHooks, so Claude Code runs none of these hooks"
        ));
    }
    if includes("copilot") {
        for file in tracked
            .iter()
            .filter(|path| path.starts_with(".github/hooks/") && path.ends_with(".json"))
        {
            checks.read_hook_file(repo, file, ignored);
        }
    }
    if includes("codex")
        && fs::read_to_string(repo.join(".codex/config.toml"))
            .is_ok_and(|text| text.lines().any(|line| line.trim().starts_with("[[hooks")))
    {
        checks
            .notes
            .push(".codex/config.toml has hooks, which this command does not read".to_string());
    }
    if includes("gemini")
        && tracked
            .iter()
            .any(|path| path.starts_with(".gemini/policies/"))
    {
        checks.problems.push(
            ".gemini/policies has rules, and Gemini CLI does not read policies from a project"
                .to_string(),
        );
    }
    for path in tracked.iter().filter(|path| is_gate(path)) {
        if let Ok(text) = fs::read_to_string(repo.join(path)) {
            checks.remember(&text);
            // A gate often only calls a script, and the script names what it checks.
            for word in text.split(|c: char| c.is_whitespace() || "\"'`=;&|()".contains(c)) {
                let script = word.strip_prefix("./").unwrap_or(word);
                if script.contains('/')
                    && tracked.contains(script)
                    && let Ok(text) = fs::read_to_string(repo.join(script))
                {
                    checks.remember(&text);
                }
            }
            checks.gates += 1;
        }
    }
    checks
}

/// The firm rules in the loaded files, sorted by what a check says about them.
#[derive(Debug, Default)]
pub struct Rules {
    /// A check mentions something the rule names.
    pub mentioned: Vec<Statement>,
    /// The rule names a file, command or setting, and no check mentions it.
    pub unmentioned: Vec<Statement>,
    /// The rule names nothing that a script could look for.
    pub judgment: Vec<Statement>,
}

fn is_firm(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .any(|word| {
            matches!(
                word,
                "never" | "must" | "mustn't" | "always" | "don't" | "forbidden" | "prohibited"
            )
        })
        || ["do not", "not allowed"]
            .iter()
            .any(|phrase| lower.contains(phrase))
}

/// What a rule names in code spans, without the punctuation of a folder or a pattern: `dist/**` is `dist/`.
fn names(text: &str) -> Vec<&str> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(|span| span.trim().trim_end_matches('*'))
        .filter(|span| span.chars().filter(|c| c.is_alphanumeric()).count() > 1)
        .collect()
}

/// The same text with a frontmatter block blanked, so that line numbers stay.
fn without_frontmatter(text: &str) -> String {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return text.to_string();
    }
    let Some(end) = lines.position(|line| line.trim() == "---") else {
        return text.to_string();
    };
    let body = text.lines().skip(end + 2).collect::<Vec<_>>().join("\n");
    "\n".repeat(end + 2) + &body
}

pub fn read_rules(clients: &[Client], checks: &Checks) -> Rules {
    let mut rules = Rules::default();
    let mut seen = BTreeSet::new();
    for file in clients.iter().flat_map(|client| &client.loaded) {
        for statement in statements(&file.path, &without_frontmatter(&file.text)) {
            // Several clients can load one file, and a copy or a symlink says the same again.
            if statement.code || !is_firm(&statement.text) || !seen.insert(statement.id()) {
                continue;
            }
            let names = names(&statement.text);
            if names.is_empty() {
                rules.judgment.push(statement);
            } else if names.iter().any(|name| checks.mentions(name)) {
                rules.mentioned.push(statement);
            } else {
                rules.unmentioned.push(statement);
            }
        }
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_inside_another_word_is_not_a_mention() {
        let checks = Checks {
            corpus: "name: company confirm\nrun: check dist/ --no-verify\n".to_string(),
            ..Checks::default()
        };
        for (name, expected) in [
            ("any", false),
            ("rm", false),
            ("company", true),
            ("dist/", true),
            ("--no-verify", true),
        ] {
            assert_eq!(checks.mentions(name), expected, "{name}");
        }
    }

    #[test]
    fn frontmatter_is_blanked_in_place() {
        assert_eq!(without_frontmatter("---\na: b\n---\nText"), "\n\n\nText");
        assert_eq!(without_frontmatter("# A\n---\n"), "# A\n---\n");
    }

    #[test]
    fn firm_rules_differ_from_advice() {
        assert!(is_firm("Never edit `dist/`."));
        assert!(is_firm("Do not push."));
        assert!(is_firm("Don’t push."));
        assert!(!is_firm("Prefer small commits."));
    }
}
