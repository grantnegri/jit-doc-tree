//! `names`: code names in the guides that the code no longer has, run through the binary on small Git repositories.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use jit_doc_tree::json_min::{JsonValue, parse_json};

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
            "jit-names-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir_all(&repo.0).unwrap();
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit(files);
        repo
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            self.write(path, text);
        }
        self.git(&["add", "-A"]);
        self.git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "change",
        ]);
    }

    fn git(&self, arguments: &[&str]) {
        let done = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .arg("-C")
            .arg(&self.0)
            .args(arguments)
            .status()
            .unwrap();
        assert!(done.success(), "git {arguments:?}");
    }

    fn shallow_copy(&self) -> Repo {
        let copy = Repo(self.0.with_extension("shallow"));
        let from = format!("file://{}", self.0.display());
        let to = copy.0.to_str().unwrap();
        self.git(&["clone", "-q", "--depth", "1", &from, to]);
        copy
    }

    /// The exit status, what went to stdout and what went to stderr.
    fn run(&self, arguments: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(arguments)
            .arg("--repo")
            .arg(&self.0)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// Every missing name as `path:line name gone`.
    fn missing(&self, arguments: &[&str]) -> Vec<String> {
        let (status, out, err) = self.run(&[&["names", "--json"], arguments].concat());
        assert_eq!(status, 0, "{err}");
        let found = parse_json(&out).unwrap();
        let missing = found.get("missing").and_then(JsonValue::as_arr).unwrap();
        missing
            .iter()
            .map(|missing| {
                let text = |key| missing.get(key).and_then(JsonValue::as_str).unwrap();
                let shown = match missing.get("gone") {
                    Some(JsonValue::Bool(true)) => "gone",
                    Some(JsonValue::Bool(false)) => "never",
                    _ => "unknown",
                };
                let Some(JsonValue::Num(line)) = missing.get("line") else {
                    panic!("{out}");
                };
                format!("{}:{line} {} {shown}", text("path"), text("name"))
            })
            .collect()
    }
}

/// `parse_config` became `parse_config_file` after the guide was written; `external_tool` was never here.
fn renamed() -> Repo {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "Call `parse_config` first, then `external_tool`. See `still_here`.\n",
        ),
        ("a.py", "def parse_config(): pass\ndef still_here(): pass\n"),
    ]);
    repo.commit(&[(
        "a.py",
        "def parse_config_file(): pass\ndef still_here(): pass\n",
    )]);
    repo
}

#[test]
fn history_tells_a_name_that_went_from_one_that_was_never_here() {
    let repo = renamed();
    let (status, text, _) = repo.run(&["names"]);
    assert_eq!(status, 0);
    assert!(
        text.starts_with(
            "names: 3 code names in 1 guide: 1 gone from the code, 1 not in it when written\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("AGENTS.md:1 `parse_config` (the code has `parse_config_file`)"),
        "{text}"
    );
    assert!(
        !text.contains("external_tool") && !text.contains("still_here"),
        "{text}"
    );
    let (_, text, _) = repo.run(&["names", "--all-names"]);
    assert!(text.contains("AGENTS.md:1 `external_tool`"), "{text}");

    let (_, json, _) = repo.run(&["names", "--json"]);
    assert_eq!(
        json,
        "{\n  \"guides\": 1,\n  \"checked\": 3,\n  \"paths\": 0,\n  \"history\": true,\n  \"missing\": [{\"name\":\"parse_config\",\"kind\":\"name\",\"path\":\"AGENTS.md\",\"line\":1,\"gone\":true,\"near\":[\"parse_config_file\"]},{\"name\":\"external_tool\",\"kind\":\"name\",\"path\":\"AGENTS.md\",\"line\":1,\"gone\":false,\"near\":[]}]\n}\n"
    );
}

#[test]
fn a_shallow_copy_says_it_cannot_tell() {
    let repo = renamed();
    let copy = repo.shallow_copy();
    assert_eq!(
        copy.missing(&[]),
        [
            "AGENTS.md:1 external_tool unknown",
            "AGENTS.md:1 parse_config unknown"
        ]
    );
    let (_, text, _) = copy.run(&["names"]);
    assert!(
        text.contains("2 not in the code") && text.contains("full Git history"),
        "{text}"
    );
}

#[test]
fn validate_checks_names_only_where_the_repository_asks() {
    let repo = renamed();
    let plain = ["validate"];
    let json = ["validate", "--json"];
    let (status, text, _) = repo.run(&plain);
    assert_eq!(status, 0, "{text}");
    assert!(!text.to_lowercase().contains("name"), "{text}");
    assert!(!repo.run(&json).1.contains("gone_names"));

    repo.commit(&[(".jit-doc-tree.toml", "validate_names = true\n")]);
    for rev in [&[][..], &["--rev", "HEAD"]] {
        let (status, text, _) = repo.run(&[&plain, rev].concat());
        assert_eq!(status, 1, "{text}");
        assert!(
            text.contains("gone_names=1")
                && text.contains("Gone name: AGENTS.md:1 `parse_config` (the code has"),
            "{text}"
        );
        // A name that was never here does not fail the check.
        assert!(!text.contains("external_tool"), "{text}");
    }
    let (status, text, err) = repo.run(&json);
    let found = parse_json(&text).unwrap();
    let gone = found.get("gone_names").and_then(JsonValue::as_arr).unwrap();
    assert_eq!((status, gone.len()), (1, 1), "{text}");
    assert!(err.contains("Gone name:"), "{err}");

    // Without the history the gate cannot tell, and does not pass.
    let (status, text, _) = repo.shallow_copy().run(&plain);
    assert_eq!(status, 1, "{text}");
    assert!(
        text.contains("gone_names=unknown") && text.contains("fetch-depth: 0"),
        "{text}"
    );

    repo.commit(&[(
        "AGENTS.md",
        "Call `parse_config_file` first, then `external_tool`.\n",
    )]);
    let (status, text, _) = repo.run(&plain);
    assert_eq!(status, 0, "{text}");
}

#[test]
fn records_samples_and_copies_from_elsewhere_are_not_checked() {
    let text = "Call `old_name`.\n";
    let repo = Repo::new(&[
        ("AGENTS.md", text),
        ("web/README.md", text),
        ("CHANGELOG.md", text),
        ("docs/plan.md", text),
        ("docs/evidence/README.md", text),
        ("docs/audit/README.md", text),
        (
            "docs/run/README.md",
            "<!-- jit-role: evidence -->\nCall `old_name`.\n",
        ),
        ("tests/fixtures/AGENTS.md", text),
        ("tests/fixtures/sample/README.md", text),
        ("vendor/lib/README.md", text),
        ("left/README.md", text),
        (
            ".jit-doc-tree.toml",
            "exclude_prefixes = [\"left/\"]\nsealed_prefixes = [\"docs/audit/\"]\n",
        ),
        ("a.py", "old_name = 1\n"),
    ]);
    repo.commit(&[("a.py", "new_name = 1\n")]);
    let usual = ["AGENTS.md:1 old_name gone", "web/README.md:1 old_name gone"];
    assert_eq!(repo.missing(&[]), usual);
    assert_eq!(repo.missing(&["--rev", "HEAD"]), usual);
    assert_eq!(
        repo.missing(&["--docs", "docs/plan.md"]),
        [
            "AGENTS.md:1 old_name gone",
            "docs/plan.md:1 old_name gone",
            "web/README.md:1 old_name gone"
        ]
    );
    let (_, _, note) = repo.run(&["names", "--docs", "notes/"]);
    assert!(
        note.contains("--docs `notes/` matches no document"),
        "{note}"
    );
    repo.commit(&[(
        ".jit-doc-tree.toml",
        "exclude_prefixes = [\"left/\"]\nname_check_files = [\"docs/*.md\", \"!web/\"]\n",
    )]);
    assert_eq!(
        repo.missing(&[]),
        [
            "AGENTS.md:1 old_name gone",
            "docs/audit/README.md:1 old_name gone",
            "docs/plan.md:1 old_name gone"
        ]
    );
}

#[test]
fn a_name_is_looked_for_in_everything_but_the_documents() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "`from_vendor`, `old_letters`, `only_a_rule`, `only_a_note`, `in_a_path`\n",
        ),
        ("vendor/lib.py", "from_vendor = 1\n"),
        (".cursor/rules/style.mdc", "only_a_rule\n"),
        ("docs/notes.md", "only_a_note\n"),
        ("src/in_a_path.py", ""),
    ]);
    fs::write(repo.0.join("old.py"), b"# caf\xe9\nold_letters = 1\n").unwrap();
    let names = [
        "AGENTS.md:1 only_a_note never",
        "AGENTS.md:1 only_a_rule never",
    ];
    // `old.py` is not committed yet.
    assert_eq!(repo.missing(&[]), names);
    repo.commit(&[]);
    assert_eq!(repo.missing(&["--rev", "HEAD"]), names);
}

#[test]
fn guides_in_the_client_folder_and_of_a_fixture_folder_are_checked() {
    let text = "Call `old_name`.\n";
    let repo = Repo::new(&[
        (".claude/skills/add/SKILL.md", text),
        (".claude/plans/old.md", text),
        ("tests/__mocks__/README.md", text),
        ("a.py", "old_name = 1\n"),
    ]);
    repo.commit(&[("a.py", "")]);
    for rev in [&[][..], &["--rev", "HEAD"]] {
        assert_eq!(
            repo.missing(rev),
            [
                ".claude/skills/add/SKILL.md:1 old_name gone",
                "tests/__mocks__/README.md:1 old_name gone"
            ]
        );
    }
    repo.commit(&[(
        ".jit-doc-tree.toml",
        "exclude_prefixes = [\".claude/\", \"tests/\"]\n",
    )]);
    assert!(repo.missing(&[]).is_empty());
}

#[test]
fn a_tool_of_the_agent_is_never_gone() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "Ask with `AskUserQuestion`, and never call `old_name`.\n",
        ),
        ("prompt.py", "p = 'AskUserQuestion'\nold_name = 1\n"),
    ]);
    repo.commit(&[("prompt.py", "")]);
    assert_eq!(
        repo.missing(&[]),
        [
            "AGENTS.md:1 old_name gone",
            "AGENTS.md:1 AskUserQuestion never"
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_guide_and_its_link_are_one_document() {
    let repo = Repo::new(&[
        ("docs/agents.md", "Call `old_name`.\n"),
        ("a.py", "old_name = 1\n"),
    ]);
    std::os::unix::fs::symlink("docs/agents.md", repo.0.join("AGENTS.md")).unwrap();
    std::os::unix::fs::symlink("AGENTS.md", repo.0.join("CLAUDE.md")).unwrap();
    repo.commit(&[("a.py", "")]);
    for rev in [&[][..], &["--rev", "HEAD"]] {
        assert_eq!(repo.missing(rev), ["docs/agents.md:1 old_name gone"]);
    }
}

#[test]
fn a_folder_of_a_repository_is_checked_against_all_of_it() {
    let repo = Repo::new(&[
        ("web/AGENTS.md", "Call `shared_name` and `old_name`.\n"),
        ("lib/a.py", "shared_name = 1\nold_name = 1\n"),
    ]);
    repo.commit(&[("lib/a.py", "shared_name = 1\n")]);
    let web = Repo(repo.0.join("web"));
    assert_eq!(web.missing(&[]), ["AGENTS.md:1 old_name gone"]);
    assert_eq!(
        web.missing(&["--rev", "HEAD"]),
        ["web/AGENTS.md:1 old_name gone"]
    );
}

#[test]
fn a_revision_is_read_without_the_working_tree() {
    let repo = renamed();
    repo.write("AGENTS.md", "Nothing.\n");
    repo.write("a.py", "parse_config = 1\n");
    assert!(repo.missing(&[]).is_empty());
    let (gone, never) = ("parse_config gone", "external_tool never");
    let at_head = repo.missing(&["--rev", "HEAD"]);
    assert_eq!(
        at_head,
        [
            format!("AGENTS.md:1 {gone}"),
            format!("AGENTS.md:1 {never}")
        ]
    );
    let bare = Repo(repo.0.with_extension("bare"));
    let (from, to) = (repo.0.to_str().unwrap(), bare.0.to_str().unwrap());
    repo.git(&["clone", "-q", "--bare", from, to]);
    assert_eq!(bare.missing(&["--rev", "HEAD"]), at_head);
    assert_eq!(
        repo.missing(&["--rev", "HEAD~1"]),
        [format!("AGENTS.md:1 {never}")]
    );
}

#[test]
fn a_file_that_moved_takes_its_old_name_with_it() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Run `old_thing`.\n"),
        ("old_thing.py", "x = 1\n"),
    ]);
    repo.git(&["mv", "old_thing.py", "new_thing.py"]);
    assert_eq!(repo.missing(&[]), ["AGENTS.md:1 old_thing gone"]);
    repo.commit(&[]);
    assert_eq!(repo.missing(&[]), ["AGENTS.md:1 old_thing gone"]);
}

#[test]
fn a_rename_not_committed_yet_is_still_a_name_that_went() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Call `parse_config`.\n"),
        ("a.py", "def parse_config(): pass\n"),
    ]);
    // Settings that name a missing file stop `git blame` by itself.
    repo.git(&["config", "blame.ignoreRevsFile", ".missing"]);
    repo.write("a.py", "def read_config(): pass\n");
    assert_eq!(repo.missing(&[]), ["AGENTS.md:1 parse_config gone"]);
}

#[test]
fn a_line_touched_later_borrows_the_answer_from_an_older_one() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Call `old_name`.\n"),
        ("a.py", "old_name = 1\n"),
    ]);
    repo.commit(&[("a.py", "")]);
    repo.commit(&[("README.md", "See `old_name`.\n")]);
    assert_eq!(
        repo.missing(&[]),
        ["AGENTS.md:1 old_name gone", "README.md:1 old_name gone"]
    );
}

#[test]
fn it_needs_a_git_repository() {
    let folder = Repo(std::env::temp_dir().join(format!("jit-names-none-{}", std::process::id())));
    fs::create_dir_all(&folder.0).unwrap();
    folder.write("AGENTS.md", "Call `old_name`.\n");
    let (status, _, err) = folder.run(&["names"]);
    assert_eq!(status, 2);
    assert!(err.contains("needs a Git repository"), "{err}");
}

/// A repository can come with its own `.git`, whose settings name programs.
#[cfg(unix)]
#[test]
fn a_repository_cannot_have_git_start_its_programs() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Call `parse_config`.\n"),
        ("a.py", "def parse_config(): pass\n"),
        (".gitattributes", "* filter=x diff=x\n"),
    ]);
    // A repository inside this one has settings of its own.
    let inner = Repo(repo.0.join("inner"));
    fs::create_dir_all(&inner.0).unwrap();
    inner.git(&["init", "-q", "-b", "main"]);
    inner.commit(&[(".gitattributes", "* filter=inner\n"), ("a.txt", "a\n")]);
    repo.commit(&[]);
    let ran = repo.0.join(".git/ran");
    let program = format!("touch '{}'; cat", ran.display());
    for key in ["filter.x.clean", "filter.x.process", "diff.x.textconv"] {
        repo.git(&["config", key, &program]);
    }
    repo.git(&["config", "filter.x.required", "true"]);
    repo.git(&["config", "core.fsmonitor", &program]);
    inner.git(&["config", "filter.inner.clean", &program]);
    inner.write("a.txt", "b\n");
    repo.write("AGENTS.md", "Call `parse_config` now.\n");
    repo.write("a.py", "def read_config(): pass\n");
    assert_eq!(repo.missing(&[]), ["AGENTS.md:1 parse_config gone"]);
    assert!(!ran.exists());
}

/// Containers and CI pass `safe.directory` this way, and Git reads nothing without it.
#[test]
fn git_settings_from_the_environment_still_count() {
    let repo = renamed();
    let output = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
        .arg("names")
        .current_dir(&repo.0)
        .env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "safe.directory")
        .env("GIT_CONFIG_VALUE_0", "*")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("1 gone from the code"), "{text}");
}

#[test]
fn a_path_that_git_once_had_is_gone_unless_the_line_says_so() {
    let repo = Repo::new(&[
        (
            "docs/AGENTS.md",
            "See `src/list.ts:12`, `guide/start.md` and `src/old/`.\nAlso `src/kept.ts`, `never/was.ts` and `app/main.ts`.\n`src/list.ts` was removed.\nBuilds land in `out/a.js`.\n",
        ),
        ("src/list.ts", "one\ntwo\nthree\n"),
        ("src/old/a.ts", ""),
        ("src/kept.ts", ""),
        ("docs/guide/start.md", "# Start\n"),
        // Written from the folder of its package.
        ("packages/x/app/main.ts", ""),
        ("out/a.js", ""),
    ]);
    repo.git(&["rm", "-q", "-r", "src/old", "docs/guide", "out"]);
    repo.git(&["mv", "src/list.ts", "src/rows.ts"]);
    repo.commit(&[(".gitignore", "out/\n")]);
    let expected = [
        "docs/AGENTS.md:1 guide/start.md gone",
        "docs/AGENTS.md:1 src/list.ts gone",
        "docs/AGENTS.md:1 src/old/ gone",
        "docs/AGENTS.md:2 never/was.ts never",
    ];
    assert_eq!(repo.missing(&[]), expected);
    assert_eq!(repo.missing(&["--rev", "HEAD"]), expected);
    let (_, text, _) = repo.run(&["names"]);
    assert!(
        text.contains("0 code names and 7 paths in 1 guide"),
        "{text}"
    );
    assert!(
        text.contains("Files and folders that are gone (Git once had them):")
            && text.contains("`src/list.ts` (it may now be `src/rows.ts`)"),
        "{text}"
    );
    assert!(
        repo.run(&["names", "--json"])
            .1
            .contains("\"kind\":\"path\"")
    );
    assert_eq!(
        repo.shallow_copy().missing(&[])[1],
        "docs/AGENTS.md:1 src/list.ts unknown"
    );
}
