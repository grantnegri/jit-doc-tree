//! `names`: code names that the guides use and the code no longer has, run through the binary on small Git repositories.

use std::fs;
use std::path::PathBuf;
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
        let name = format!(
            "jit-names-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let repo = Repo(std::env::temp_dir().join(name));
        fs::create_dir_all(&repo.0).unwrap();
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit(files);
        repo
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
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

    /// The exit status and everything `names` printed.
    fn names(&self, arguments: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .arg("names")
            .args(arguments)
            .arg("--repo")
            .arg(&self.0)
            .output()
            .unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.code().unwrap(), String::from_utf8(text).unwrap())
    }
}

#[test]
fn history_tells_a_name_that_went_from_one_that_was_never_here() {
    let guide = "Call `parse_config` first, then `external_tool`. See `still_here`.\n";
    let repo = Repo::new(&[
        ("README.md", guide),
        ("a.py", "def parse_config(): pass\ndef still_here(): pass\n"),
    ]);
    repo.commit(&[(
        "a.py",
        "def parse_config_file(): pass\ndef still_here(): pass\n",
    )]);
    let (status, text) = repo.names(&[]);
    assert_eq!(status, 0);
    assert!(
        text.contains(
            "Checked 3 code names in 1 guide: 1 gone from the code, 1 not in it when the line was written"
        ),
        "{text}"
    );
    let (gone, never) = text
        .split_once("Not in the code when the line was written")
        .unwrap();
    assert!(
        gone.contains("README.md:1  parse_config  the code has parse_config_file"),
        "{text}"
    );
    assert!(
        never.contains("external_tool") && !text.contains("still_here"),
        "{text}"
    );

    // A shallow copy cannot tell them apart, and says so.
    let copy = Repo(repo.0.with_extension("shallow"));
    let from = format!("file://{}", repo.0.display());
    repo.git(&[
        "clone",
        "-q",
        "--depth",
        "1",
        &from,
        copy.0.to_str().unwrap(),
    ]);
    let (_, text) = copy.names(&[]);
    assert!(
        text.contains(
            "Checked 3 code names in 1 guide: 2 not in the code. Without the full Git history"
        ),
        "{text}"
    );
}

#[test]
fn a_name_is_looked_for_in_everything_but_the_guides() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "`made_by_tool`, `from_vendor`, `old_letters`, `only_a_rule`, `only_a_note`\n",
        ),
        ("src/a.gen.py", "made_by_tool = 1\n"),
        ("vendor/lib.py", "from_vendor = 1\n"),
        (".gitattributes", "*.gen.py linguist-generated\n"),
        (".cursor/rules/style.mdc", "only_a_rule\n"),
        ("notes/one.txt", "only_a_note\n"),
    ]);
    fs::write(repo.0.join("old.py"), b"# caf\xe9\nold_letters = 1\n").unwrap();
    let (_, text) = repo.names(&["--docs", "notes/*.txt"]);
    assert!(
        text.contains("only_a_rule") && text.contains("only_a_note"),
        "{text}"
    );
    for there in ["made_by_tool", "from_vendor", "old_letters"] {
        assert!(!text.contains(there), "{text}");
    }
}

#[test]
fn a_file_that_moved_takes_its_old_name_with_it() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Run `old_thing`.\n"),
        ("old_thing.py", "x = 1\n"),
    ]);
    repo.git(&["mv", "old_thing.py", "new_thing.py"]);
    let gone = "Checked 1 code name in 1 guide: 1 gone";
    let (_, text) = repo.names(&[]);
    assert!(text.contains(gone), "{text}");
    repo.commit(&[]);
    let (_, text) = repo.names(&[]);
    assert!(text.contains(gone), "{text}");
}

#[test]
fn a_rename_not_committed_yet_is_still_a_name_that_went() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Call `parse_config`.\n"),
        ("a.py", "def parse_config(): pass\n"),
    ]);
    // Settings that name a missing file stop `git blame` by itself.
    repo.git(&["config", "blame.ignoreRevsFile", ".missing"]);
    fs::write(repo.0.join("a.py"), "def read_config(): pass\n").unwrap();
    let (_, text) = repo.names(&[]);
    assert!(
        text.contains("Checked 1 code name in 1 guide: 1 gone"),
        "{text}"
    );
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
    let inner = repo.0.join("inner");
    fs::create_dir_all(&inner).unwrap();
    let inner = Repo(inner);
    inner.git(&["init", "-q", "-b", "main"]);
    inner.commit(&[(".gitattributes", "* filter=inner\n"), ("a.txt", "a\n")]);
    repo.commit(&[]);
    let ran = repo.0.join(".git/ran");
    let program = format!("touch '{}'; cat", ran.display());
    for key in [
        "filter.x.clean",
        "filter.x.process",
        "diff.x.textconv",
        "core.fsmonitor",
    ] {
        repo.git(&["config", key, &program]);
    }
    repo.git(&["config", "filter.x.required", "true"]);
    inner.git(&["config", "filter.inner.clean", &program]);
    fs::write(inner.0.join("a.txt"), "b\n").unwrap();
    fs::write(repo.0.join("AGENTS.md"), "Call `parse_config` now.\n").unwrap();
    fs::write(repo.0.join("a.py"), "def read_config(): pass\n").unwrap();
    let (_, text) = repo.names(&[]);
    assert!(text.contains("1 gone from the code"), "{text}");
    assert!(!ran.exists());
}

/// Containers and CI pass `safe.directory` this way, and Git reads nothing without it.
#[test]
fn git_settings_from_the_environment_still_count() {
    let repo = Repo::new(&[
        ("AGENTS.md", "Call `parse_config`.\n"),
        ("a.py", "def parse_config(): pass\n"),
    ]);
    repo.commit(&[("a.py", "def read_config(): pass\n")]);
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
fn guides_are_the_files_this_repository_loads_and_keeps() {
    let repo = Repo::new(&[
        ("handbook.md", "`in_startup`\n"),
        ("docs/plan.md", "`in_a_plan`\n"),
        ("theirs/README.md", "`in_excluded`\n"),
        ("vendor/lib/README.md", "`in_vendored`\n"),
        (".claude/rules/style.md", "`in_claude` `in_script`\n"),
        (".claude/run.sh", "in_script=1\n"),
        (
            ".jit-doc-tree.toml",
            "startup_files = [\"handbook.md\"]\nexclude_prefixes = [\"theirs/\"]\n",
        ),
    ]);
    let (_, text) = repo.names(&[]);
    assert!(text.contains("Checked 1 code name in 1 guide"), "{text}");
    assert!(text.contains("in_startup"), "{text}");
    assert!(
        text.contains("left out 1 guide in a folder that is out of scope by default, such as .claude/rules/style.md"),
        "{text}"
    );
    // Asking for a file by name reads it wherever it is.
    let (_, text) = repo.names(&["--docs", ".claude/", "--docs", "docs/*.md"]);
    assert!(
        text.contains("in_claude") && text.contains("in_a_plan"),
        "{text}"
    );
    assert!(
        !text.contains("Note:") && !text.contains("in_script"),
        "{text}"
    );
}

#[test]
fn a_folder_is_checked_against_the_repository_that_holds_it() {
    let repo = Repo::new(&[
        ("README.md", "`root_only`\n"),
        ("web/README.md", "`old_page` and `shared_name`\n"),
        ("web/page.py", "def old_page(): pass\n"),
        ("lib/shared.py", "def shared_name(): pass\n"),
    ]);
    repo.commit(&[("web/page.py", "def new_page(): pass\n")]);
    let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
        .args(["names", "--json", "--repo"])
        .arg(repo.0.join("web"))
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains(r#"{"name":"old_page","file":"README.md","line":1,"gone":true,"near":[]}"#),
        "{text}"
    );
    assert!(
        !text.contains("shared_name") && !text.contains("root_only"),
        "{text}"
    );
}

#[test]
fn a_long_list_of_names_that_were_never_here_is_cut_short() {
    let guide: String = (0..12).map(|n| format!("`other_tool_{n}`\n")).collect();
    let repo = Repo::new(&[("README.md", &guide)]);
    let (_, text) = repo.names(&[]);
    assert!(
        text.contains("and 2 more; `--all-names` lists them"),
        "{text}"
    );
    let (_, text) = repo.names(&["--all-names"]);
    assert!(
        text.contains("other_tool_11") && !text.contains("more;"),
        "{text}"
    );
}

#[test]
fn a_wrong_use_says_why() {
    let repo = Repo::new(&[("README.md", "")]);
    let (_, text) = repo.names(&[]);
    assert!(text.contains("the code has them all"), "{text}");
    let (status, text) = repo.names(&["--rev", "HEAD"]);
    assert_eq!(status, 2);
    assert!(text.contains("reads the working tree"), "{text}");
    let bare = Repo(repo.0.with_extension("bare"));
    fs::create_dir_all(&bare.0).unwrap();
    let (status, text) = bare.names(&[]);
    assert_eq!(status, 2);
    assert!(text.contains("not a git repository"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_linked_guide_is_read_once_and_a_file_name_cannot_steer_the_terminal() {
    let repo = Repo::new(&[
        ("\u{1b}[2J/README.md", "`gone_name`\n"),
        ("a.py", "gone_name = 1\n"),
    ]);
    std::os::unix::fs::symlink("\u{1b}[2J/README.md", repo.0.join("AGENTS.md")).unwrap();
    repo.commit(&[("a.py", "x = 1\n")]);
    let (_, text) = repo.names(&[]);
    assert_eq!(text.matches("gone_name").count(), 1, "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
}
