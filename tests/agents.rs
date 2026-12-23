//! `agents`: what each client loads, which hooks cannot run and which rules no check mentions, run through the binary on
//! small Git checkouts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let repo = Repo(std::env::temp_dir().join(format!(
            "jit-agents-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        for (path, text) in files {
            let path = repo.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        repo.git(&["init", "-q"]);
        repo.git(&["add", "-A", "--force"]);
        repo
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// The exit code and the output of `agents`.
    fn agents(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .arg("agents")
            .args(args)
            .arg("--repo")
            .arg(&self.0)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text)
    }
}

/// The rows of one client in the first table.
fn rows<'a>(out: &'a str, client: &str) -> Vec<&'a str> {
    let mut inside = false;
    out.lines()
        .take_while(|line| !line.starts_with("Checks:"))
        .filter(|line| {
            if !line.starts_with(' ') {
                inside = line.starts_with(client);
            }
            inside && !line.trim().is_empty()
        })
        .collect()
}

#[test]
fn claude_skips_agents_md_beside_claude_md_until_one_imports_it() {
    let apart = Repo::new(&[
        ("AGENTS.md", "# A\n\nUse tabs.\n"),
        ("CLAUDE.md", "# C\n\nRead AGENTS.md.\n"),
    ]);
    let (code, out) = apart.agents(&["--agent", "claude"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("AGENTS.md is not loaded: Claude Code skips it when there is a CLAUDE.md"),
        "{out}"
    );

    for claude in ["@AGENTS.md\n", "# Mine\n\nUse tabs.\n\nRun the tests.\n"] {
        let joined = Repo::new(&[("AGENTS.md", "# A\n\nUse tabs.\n"), ("CLAUDE.md", claude)]);
        let (code, out) = joined.agents(&["--agent", "claude"]);
        assert_eq!(
            code, 0,
            "an import, or a file that says the same, is enough: {out}"
        );
    }

    let alone = Repo::new(&[("AGENTS.md", "# A\n")]);
    let (_, out) = alone.agents(&[]);
    assert!(rows(&out, "Claude Code")[0].contains("AGENTS.md"), "{out}");
}

#[test]
fn codex_cuts_at_its_limit_and_shares_it_with_nested_files() {
    let long = format!(
        "# A\n\n{}\n## Releases\n\n{}",
        "x\n".repeat(16_000),
        "y\n".repeat(2_000)
    );
    let repo = Repo::new(&[("AGENTS.md", &long), ("web/AGENTS.md", "# Web\n")]);
    let (code, out) = repo.agents(&["--agent", "codex", "--dir", "web"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("under \"## Releases\": Codex reads 32768 bytes"),
        "{out}"
    );
    assert!(out.contains("web/AGENTS.md is not loaded"), "{out}");

    let raised = Repo::new(&[
        ("AGENTS.md", &long),
        (".codex/config.toml", "project_doc_max_bytes = 65_536\n"),
    ]);
    let (code, out) = raised.agents(&["--agent", "codex"]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn gemini_reads_only_the_names_in_its_settings() {
    let (code, out) = Repo::new(&[("AGENTS.md", "# A\n")]).agents(&["--agent", "gemini"]);
    assert_eq!(code, 0, "not using Gemini is not a problem: {out}");
    assert!(rows(&out, "Gemini CLI")[0].contains("nothing"), "{out}");

    let named = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            ".gemini/settings.json",
            "{ // ours\n \"context\": { \"fileName\": [\"AGENTS.md\"] } }",
        ),
    ]);
    let (_, out) = named.agents(&["--agent", "gemini"]);
    assert!(rows(&out, "Gemini CLI")[0].contains("AGENTS.md"), "{out}");
}

#[test]
fn an_antigravity_rule_without_a_trigger_is_reported() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            ".agents/rules/on.md",
            "---\ntrigger: always_on\n---\nUse tabs.\n",
        ),
        (".agents/rules/off.md", "Use tabs.\n"),
    ]);
    let (code, out) = repo.agents(&["--agent", "antigravity"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains(".agents/rules/off.md is not loaded"), "{out}");
    assert!(!out.contains(".agents/rules/on.md is not loaded"), "{out}");
}

fn claude_settings(command: &str) -> String {
    format!(
        "{{\"hooks\": {{\"PreToolUse\": [{{\"matcher\": \"Bash\", \"hooks\": [{{\"type\": \"command\", \"command\": {command:?}}}]}}]}}}}"
    )
}

#[test]
fn a_hook_whose_script_is_missing_is_a_problem() {
    let missing = "and that file does not exist";
    for (command, expected) in [
        ("\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/gone.sh", true),
        ("python3 scripts/gone.py --fast", true),
        ("[ -f scripts/gone.sh ] && scripts/gone.sh", false),
        ("cd web && node scripts/gone.js", true),
        ("npx prettier --check src/**/*.ts", false),
        ("bash scripts/here.sh", false),
    ] {
        let repo = Repo::new(&[
            ("AGENTS.md", "# A\n"),
            ("scripts/here.sh", "exit 0\n"),
            (".claude/settings.json", &claude_settings(command)),
        ]);
        let (code, out) = repo.agents(&["--agent", "claude"]);
        assert_eq!(out.contains(missing), expected, "{command}: {out}");
        assert_eq!(code, i32::from(expected), "{command}: {out}");
    }
}

#[cfg(unix)]
#[test]
fn a_hook_that_runs_a_file_without_permission_is_a_problem() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("scripts/guard.sh", "exit 2\n"),
        (
            ".claude/settings.json",
            &claude_settings("$CLAUDE_PROJECT_DIR/scripts/guard.sh"),
        ),
    ]);
    let (_, out) = repo.agents(&[]);
    assert!(out.contains("is not executable"), "{out}");
    let script = Path::new(&repo.0).join("scripts/guard.sh");
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    let (_, out) = repo.agents(&[]);
    assert!(!out.contains("is not executable"), "{out}");
}

#[test]
fn settings_that_do_not_parse_are_a_problem_and_empty_ones_are_not() {
    for (text, expected) in [("{ \"hooks\": ", 1), ("", 0)] {
        let repo = Repo::new(&[("AGENTS.md", "# A\n"), (".claude/settings.json", text)]);
        let (code, out) = repo.agents(&["--agent", "claude"]);
        assert_eq!(code, expected, "{text:?}: {out}");
    }
}

#[test]
fn a_rule_is_listed_when_nothing_mentions_what_it_names() {
    let rules =
        "# A\n\n- Never edit `dist/**`.\n- Never commit `.env`.\n- Never guess.\n- Prefer `rg`.\n";
    let repo = Repo::new(&[
        ("AGENTS.md", rules),
        ("scripts/guard.sh", "grep -q dist/ && exit 2\n"),
        (
            ".claude/settings.json",
            &claude_settings("bash scripts/guard.sh"),
        ),
    ]);
    let (code, out) = repo.agents(&[]);
    assert_eq!(code, 0, "an unchecked rule is a lead, not a failure: {out}");
    assert!(out.contains("in those files: 3"), "{out}");
    assert!(out.contains("AGENTS.md:4  Never commit `.env`."), "{out}");
    assert!(
        !out.contains("AGENTS.md:3"),
        "the hook's script names dist/: {out}"
    );
    let (_, every) = repo.agents(&["--all-rules"]);
    assert!(
        every.contains("AGENTS.md:3") && every.contains("AGENTS.md:5"),
        "{every}"
    );
}

#[test]
fn unknown_agents_and_folders_are_usage_errors() {
    let repo = Repo::new(&[("AGENTS.md", "# A\n")]);
    for args in [["--agent", "clippy"], ["--dir", "gone"], ["--dir", ".."]] {
        let (code, out) = repo.agents(&args);
        assert_eq!(code, 2, "{args:?}: {out}");
    }
}

#[test]
fn a_hook_of_another_agent_is_left_out_with_a_filter() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (".claude/settings.json", &claude_settings("bash gone/a.sh")),
    ]);
    assert_eq!(repo.agents(&["--agent", "codex"]).0, 0);
    assert_eq!(repo.agents(&["--agent", "claude"]).0, 1);
}

#[test]
fn a_personal_import_is_a_note() {
    let repo = Repo::new(&[("CLAUDE.md", "# A\n\nSee @~/.claude/mine.md\n")]);
    let (code, out) = repo.agents(&["--agent", "claude"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("from outside the repository"), "{out}");
}

#[test]
fn imports_are_followed_by_the_shortest_route_and_cycles_end() {
    let chain = |last: &'static str| {
        [
            ("a.md", "@b.md\n"),
            ("b.md", "@c.md\n"),
            ("c.md", "@d.md\n"),
            ("d.md", last),
            ("e.md", "Last.\n"),
        ]
    };
    for (root, last, expected) in [
        ("@a.md\n", "@CLAUDE.md\n", 0),
        ("@a.md and @d.md\n", "@e.md\n", 0),
        ("@a.md\n", "@e.md\n", 1),
    ] {
        let mut files = vec![("CLAUDE.md", root)];
        files.extend(chain(last));
        let (code, out) = Repo::new(&files).agents(&["--agent", "claude"]);
        assert_eq!(code, expected, "{root}{last}: {out}");
        assert_eq!(
            out.contains("too many imports deep"),
            expected == 1,
            "{out}"
        );
    }
}

/// Doing what the message says must end the problem.
#[test]
fn the_advice_for_a_skipped_file_works() {
    for (own, dir, advice, path, line) in [
        (
            "CLAUDE.md",
            ".",
            "put the line `@AGENTS.md` in CLAUDE.md",
            "CLAUDE.md",
            "@AGENTS.md",
        ),
        (
            ".claude/CLAUDE.md",
            ".",
            "put the line `@../AGENTS.md` in .claude/CLAUDE.md",
            ".claude/CLAUDE.md",
            "@../AGENTS.md",
        ),
        (
            "CLAUDE.local.md",
            ".",
            "create CLAUDE.md with the line `@AGENTS.md`",
            "CLAUDE.md",
            "@AGENTS.md",
        ),
        (
            "CLAUDE.md",
            "web",
            "create web/CLAUDE.md with the line `@AGENTS.md`",
            "web/CLAUDE.md",
            "@AGENTS.md",
        ),
    ] {
        let rules = if dir == "web" {
            "web/AGENTS.md"
        } else {
            "AGENTS.md"
        };
        let repo = Repo::new(&[(own, "# Mine\n"), (rules, "# A\n\nUse tabs.\n")]);
        let args = ["--agent", "claude", "--dir", dir];
        let (code, out) = repo.agents(&args);
        assert_eq!(code, 1, "{own}: {out}");
        assert!(out.contains(advice), "{own}: {out}");
        fs::write(repo.0.join(path), format!("{line}\n")).unwrap();
        let (code, out) = repo.agents(&args);
        assert_eq!(code, 0, "{own}, after the advice: {out}");
    }
}

#[cfg(unix)]
#[test]
fn a_home_reached_through_a_symlink_is_still_the_home() {
    let home = Repo::new(&[
        (".claude/CLAUDE.md", "# Personal\n"),
        ("code/AGENTS.md", "# A\n\nUse tabs.\n"),
        ("code/web/x.txt", "x\n"),
    ]);
    let link = home.0.with_extension("link");
    std::os::unix::fs::symlink(&home.0, &link).unwrap();
    // The temporary folder can be inside a real home or project whose own CLAUDE.md loads too, so look for this file only.
    let personal = fs::canonicalize(&home.0).unwrap().join(".claude/CLAUDE.md");
    let outputs = [link.clone(), link.join("code")].map(|home| {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(["agents", "--agent", "claude", "--repo"])
            .arg(link.join("code"))
            .arg("--dir")
            .arg(link.join("code/web"))
            .env("HOME", home)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    });
    fs::remove_file(&link).unwrap();
    let [at_home, elsewhere] = outputs;
    let personal = personal.to_str().unwrap();
    assert!(!rows(&at_home, "Claude Code").is_empty(), "{at_home}");
    assert!(!at_home.contains(personal), "{at_home}");
    assert!(elsewhere.contains(personal), "{elsewhere}");
}

#[test]
fn codex_settings_can_span_lines() {
    for names in ["[\n  \"CLAUDE.md\", # ours\n]", "['CLAUDE.md']"] {
        let config = format!("project_doc_fallback_filenames = {names}\n");
        let repo = Repo::new(&[("CLAUDE.md", "# A\n"), (".codex/config.toml", &config)]);
        let (_, out) = repo.agents(&["--agent", "codex"]);
        assert!(
            rows(&out, "Codex")[0].contains("CLAUDE.md"),
            "{names}: {out}"
        );
    }
}

#[test]
fn a_local_setting_turns_off_the_shared_hooks() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("s/ok.sh", "exit 0\n"),
        (".claude/settings.json", &claude_settings("bash s/ok.sh")),
        (".claude/settings.local.json", "{\"disableAllHooks\": true}"),
    ]);
    let (code, out) = repo.agents(&[]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("settings.local.json sets disableAllHooks"),
        "{out}"
    );
}

#[test]
fn a_copilot_hook_starts_in_its_own_folder() {
    let hook = "{\"version\": 1, \"hooks\": {\"preToolUse\": [{\"type\": \"command\", \"bash\": \"bash ./bin/b.sh\", \"cwd\": \"scripts\"}]}}";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("scripts/bin/b.sh", "exit 0\n"),
        (".github/hooks/h.json", hook),
    ]);
    let (code, out) = repo.agents(&[]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_copy_and_frontmatter_add_no_rules() {
    let rule = "# A\n\nNever edit `dist/`.\n";
    let repo = Repo::new(&[
        ("AGENTS.md", rule),
        ("CLAUDE.md", rule),
        ("GEMINI.md", rule),
        (
            ".agents/rules/a.md",
            "---\ntrigger: always_on\n---\nPrefer tabs.\n",
        ),
    ]);
    let (_, out) = repo.agents(&[]);
    assert!(out.contains("in those files: 1"), "{out}");
}

#[test]
fn an_imported_file_is_not_also_listed_as_left_out() {
    let repo = Repo::new(&[
        ("CLAUDE.md", "@web/AGENTS.md\n"),
        ("web/AGENTS.md", "# W\n"),
    ]);
    let (_, out) = repo.agents(&["--agent", "claude"]);
    assert!(!out.contains("Files in subfolders"), "{out}");
}

#[test]
fn a_folder_outside_git_says_what_it_could_not_check() {
    let repo = Repo::new(&[("AGENTS.md", "# A\n")]);
    fs::remove_dir_all(repo.0.join(".git")).unwrap();
    let (code, out) = repo.agents(&[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Git tracks no files here"), "{out}");
    assert!(!out.contains("fatal:"), "{out}");
}
