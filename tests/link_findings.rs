//! Links, code fences, conflict markers and retired pages, each reduced to a small Git checkout and run through the
//! binary.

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
        let repo = Repo(std::env::temp_dir().join(format!(
            "jit-links-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir_all(&repo.0).unwrap();
        repo.git(&["init", "-q"]);
        for (path, text) in files {
            repo.write(path, text);
        }
        repo.git(&["add", "-A", "--force"]);
        repo.git(&["commit", "-q", "-m", "before"]);
        repo
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false", "-C"])
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }

    fn run(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(args)
            .arg("--repo")
            .arg(&self.0)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }
}

#[test]
fn a_link_whose_label_wraps_is_a_route_and_can_be_dead() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nSee the [setup\nguide](docs/a.md) and the [lost\npage](docs/none.md).\n\n> Also [the\n> other][b].\n\n- Not a link: [ ] open\n- [x](docs/a.md)\n\n[b]: docs/b.md\n",
        ),
        ("docs/a.md", "# A\n"),
        ("docs/b.md", "# B\n"),
    ]);
    for rev in [&["validate"][..], &["validate", "--rev", "HEAD"]] {
        let out = repo.run(rev);
        assert!(out.contains("orphans=0"), "{out}");
        assert!(out.contains("active_dead_links=1"), "{out}");
        assert!(
            out.contains("Active dead link: AGENTS.md:4 `docs/none.md`"),
            "{out}"
        );
    }
}

#[test]
fn a_target_with_an_unquoted_space_is_no_link() {
    let text = "# A\n\nThe lambda [=](const int x) doubles it. See [B](b.md \"The B page\").\n";
    let repo = Repo::new(&[("AGENTS.md", text), ("b.md", "# B\n")]);
    let out = repo.run(&["validate"]);
    assert!(out.contains("validate: PASS"), "{out}");
    // The sentence moves to another folder, where a real relative link would name another file.
    repo.write(
        "AGENTS.md",
        "# A\n\n[B](b.md \"The B page\") [C](docs/c.md)\n",
    );
    let lambda = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[C](docs/c.md)\n\nThe lambda [=](const int x) doubles it.\n",
        ),
        ("docs/c.md", "# C\n"),
    ]);
    lambda.write("AGENTS.md", "# A\n\n[C](docs/c.md)\n");
    lambda.write(
        "docs/c.md",
        "# C\n\nThe lambda [=](const int x) doubles it.\n",
    );
    let out = lambda.run(&["preserve"]);
    assert!(out.contains("preserve: PASS"), "{out}");
    assert!(out.contains("relinked=0"), "{out}");
}

#[test]
fn a_shorter_fence_does_not_close_a_longer_one() {
    let repo = Repo::new(&[(
        "AGENTS.md",
        "# A\n\n````md\n```sh\nmake old\n```\nNever read [this](none.md).\n````\n\nAlways run the tests.\n",
    )]);
    let out = repo.run(&["inventory"]);
    // The inner fence is a line of the block, and the text after it is still code.
    assert!(out.contains(" :4 ```sh"), "{out}");
    assert!(out.contains(" :7 Never read [this](none.md)."), "{out}");
    assert!(out.contains(" :10 Always run the tests."), "{out}");
}

#[test]
fn a_reference_without_a_definition_is_a_dead_link() {
    let page = "# A\n\nRead [mac notes][mac], [B][b] and [the\nold notes][gone]. A row is m[a b][c d].\n\n[b]:\n  b.md\n";
    let repo = Repo::new(&[("AGENTS.md", page), ("b.md", "# B\n")]);
    let out = repo.run(&["validate"]);
    assert!(out.contains("active_dead_links=2"), "{out}");
    assert!(out.contains("AGENTS.md:3 `[mac notes][mac]`"), "{out}");
    assert!(out.contains("AGENTS.md:3 `[the old notes][gone]`"), "{out}");
    assert!(out.contains("orphans=0"), "{out}");
    // MkDocs plugins answer such references from the code.
    let site = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nUse [`Agent.run` now][running-agents].\n",
        ),
        ("mkdocs.yml", "plugins:\n  - mkdocstrings\n"),
    ]);
    for rev in [&["validate"][..], &["validate", "--rev", "HEAD"]] {
        let out = site.run(rev);
        assert!(out.contains("active_dead_links=0"), "{out}");
    }
}

#[test]
fn validate_and_preserve_count_the_open_conflicts() {
    let marker = "<!-- jit-open-conflict: card 1 — two ports -->\n";
    let repo = Repo::new(&[(
        "AGENTS.md",
        &format!(
            "# A\n\n{marker}Use port 80.\n\nWrite `<!-- jit-open-conflict: x -->` so.\n\n```\n{marker}```\n"
        ),
    )]);
    let out = repo.run(&["validate"]);
    assert!(out.contains("validate: PASS"), "{out}");
    assert!(out.contains("open_conflicts=1"), "{out}");
    assert!(out.contains("Open conflict: AGENTS.md:3"), "{out}");
    assert!(
        repo.run(&["validate", "--json"])
            .contains("\"open_conflicts\": 1")
    );
    let out = repo.run(&["preserve"]);
    assert!(
        out.contains("Open conflicts: 1") && out.contains("    AGENTS.md:3"),
        "{out}"
    );
}

#[test]
fn a_link_without_the_extension_into_an_excluded_folder_is_not_dead() {
    let repo = Repo::new(&[
        (".jit-doc-tree.toml", "exclude_prefixes = [\"site/\"]\n"),
        (
            "AGENTS.md",
            "# A\n\n[Intro](site/intro), [same](site/intro.md#top) and [lost](site/lost).\n",
        ),
        ("site/intro.md", "# Intro\n"),
    ]);
    for rev in [&["validate"][..], &["validate", "--rev", "HEAD"]] {
        let out = repo.run(rev);
        assert!(out.contains("active_dead_links=1"), "{out}");
        assert!(out.contains("`site/lost`"), "{out}");
    }
}

#[test]
fn fix_drafts_no_row_for_a_page_that_says_it_is_archived_or_replaced() {
    let index = "# Docs\n\n| Task | Read |\n| --- | --- |\n| Do A | [A](a.md) |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", index),
        ("docs/a.md", "# A\n"),
        ("docs/new.md", "# New\n\nHow to deploy.\n"),
        (
            "docs/old.md",
            "# Old\n\n> **Archived.** Kept for the record.\n\nHow it was.\n",
        ),
        (
            "docs/first.md",
            "# First\n\nThis guide has been replaced by [A](a.md).\n\nMore.\n",
        ),
    ]);
    let out = repo.run(&["fix", "--apply"]);
    let written = fs::read_to_string(repo.0.join("docs/README.md")).unwrap();
    assert!(written.contains("new.md"), "{out}\n{written}");
    assert!(
        !written.contains("old.md") && !written.contains("first.md"),
        "{written}"
    );
    assert!(
        out.contains("2 documents not drafted, because each is a page whose opening says it is archived or replaced"),
        "{out}"
    );
}

#[test]
fn a_folder_whose_readme_says_it_is_archived_needs_no_route() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            "docs/review/README.md",
            "# Docs to review (archival)\n\nFiles here are not the source of truth.\n",
        ),
        ("docs/review/old/plan.md", "# Plan\n"),
        ("docs/live/README.md", "# Live\n\n[Run](run.md)\n"),
        ("docs/live/run.md", "# Run\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("2 documents not drafted, because each is a page in a folder whose README says it holds archived pages"),
        "{out}"
    );
    assert!(
        out.contains("needs a route to its own index: docs/live"),
        "{out}"
    );
}

#[test]
fn only_an_index_that_is_reached_is_suggested() {
    // Each is linked by the other alone, so neither leads a reader to the other.
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("ex/one/notes.md", "# One\n\n[Two](../two/notes.md)\n"),
        ("ex/two/notes.md", "# Two\n\n[One](../one/notes.md)\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("existing index"), "{out}");
    for page in ["ex/one/notes.md", "ex/two/notes.md"] {
        assert!(out.contains(page), "{page}: {out}");
    }
}

#[test]
fn two_groups_that_list_each_other_do_not_both_disappear() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("ex/one/a.md", "# A\n\n[C](../two/c.md) [D](../two/d.md)\n"),
        ("ex/one/b.md", "# B\n"),
        ("ex/two/c.md", "# C\n\n[A](../one/a.md) [B](../one/b.md)\n"),
        ("ex/two/d.md", "# D\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("needs a domain route: ex/two (2 documents)"),
        "{out}"
    );
    assert!(
        out.contains("names each of them: ex/one/ in ex/two/c.md"),
        "{out}"
    );
}

#[test]
fn an_import_of_a_file_that_git_ignores_is_not_dead() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n@CLAUDE.local.md\n\n@gone.md\n"),
        (".gitignore", "*.local.md\n"),
    ]);
    let out = repo.run(&["validate"]);
    assert!(
        out.contains("active_dead_links=1") && out.contains("`@gone.md`"),
        "{out}"
    );
}

#[test]
fn a_folder_with_instructions_is_linked_to_them_before_its_readme() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n- See `docs/` for the rest.\n"),
        ("docs/AGENTS.md", "# How to work on the docs\n"),
        ("docs/README.md", "# Docs\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("link `docs/` to docs/AGENTS.md in place"),
        "{out}"
    );
    repo.run(&["fix", "--apply"]);
    let page = fs::read_to_string(repo.0.join("AGENTS.md")).unwrap();
    assert!(page.contains("[`docs/`](docs/AGENTS.md)"), "{page}");
}

#[test]
fn fix_asks_for_no_route_to_vendored_pages_packages_and_prompts() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("vendor/lib/README.md", "# Lib\n"),
        ("vendor/lib/docs/use.md", "# Use\n"),
        ("packages/client/package.json", "{}\n"),
        ("packages/client/README.md", "# Client\n"),
        ("packages/client/examples/README.md", "# Examples\n"),
        ("bot/main.py", "text = (HERE / 'reply.md').read_text()\n"),
        ("bot/reply.md", "Answer in one line.\n"),
        ("bot/prompts/plan.md", "Plan first.\n"),
        // A page beside code that nothing loads, and plans that lie beside one script.
        ("bot/design.md", "# Design\n"),
        ("plans/run.py", "\n"),
        ("plans/one.md", "# One\n"),
        ("plans/two.md", "# Two\n"),
        ("plans/three.md", "# Three\n"),
        ("plans/four.md", "# Four\n"),
        ("plans/prompts/step.md", "# Step\n"),
    ]);
    let out = repo.run(&["fix"]);
    for note in [
        "2 documents not drafted, because each is a page of vendored code: vendor/lib/README.md, vendor/lib/docs/use.md",
        "2 documents not listed, because each belongs to a package with a README of its own: packages/client/README.md",
        "2 documents not drafted, because each is a prompt or other text that the code loads: bot/prompts/plan.md, bot/reply.md",
    ] {
        assert!(out.contains(note), "{note}\n{out}");
    }
    let asked: String = out
        .lines()
        .filter(|line| line.starts_with("needs"))
        .collect();
    for page in ["bot/design.md", "plans/one.md", "plans/prompts/step.md"] {
        assert!(asked.contains(page), "{page}\n{out}");
    }
    assert!(
        !asked.contains("vendor") && !asked.contains("client"),
        "{out}"
    );
}

#[test]
fn fix_says_where_a_page_at_the_top_is_named_in_plain_text() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nRead PLAN.md first. Not SUBPLAN.md or old/NOTES.md.\n",
        ),
        ("PLAN.md", "# Plan\n"),
        ("NOTES.md", "# Notes\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("1 document is named in plain text only: PLAN.md at AGENTS.md:3;"),
        "{out}"
    );
    assert!(
        out.contains("no page that readers reach names these, and nothing was added to `AGENTS.md` for NOTES.md;"),
        "{out}"
    );
}
