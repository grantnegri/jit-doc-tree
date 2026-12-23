//! Defects seen in a targeted run on ten repositories, each reduced to a small Git checkout and run through the binary.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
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
            "jit-run10-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir_all(&repo.0).unwrap();
        repo.git(&["init", "-q"]);
        for (path, text) in files {
            let path = repo.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        repo.git(&["add", "-A", "--force"]);
        repo
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false", "-C"])
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    fn run(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(args)
            .arg("--repo")
            .arg(&self.0)
            .output()
            .unwrap();
        text(&out)
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

// ---- entry points ----

#[test]
fn a_folder_readme_that_lists_nothing_in_its_folder_is_not_an_entry() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            "test/README.md",
            "# Test\n\nSee the [hub](../hub/all.md).\n",
        ),
        ("lone/README.md", "# Lone\n"),
        ("hub/all.md", "# All\n"),
        ("docs/README.md", "# Docs\n\n- [One](one.md)\n"),
        ("docs/one.md", "# One\n"),
    ]);
    let out = repo.run(&["validate"]);
    assert!(
        out.contains("2 from another entry, 0 intentionally local, 3 with no known route"),
        "{out}"
    );
}

#[test]
fn validate_says_which_other_entries_its_docs_count_includes() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("sub/AGENTS.md", "# Sub\n\n[Guide](guide.md)\n"),
        ("sub/guide.md", "# Guide\n"),
    ]);
    let out = repo.run(&["validate"]);
    assert!(out.contains("docs=3/3"), "{out}");
    assert!(
        out.contains("2 of those from another entry count in `docs=`"),
        "{out}"
    );
}

#[test]
fn an_unguarded_route_does_not_claim_to_be_loaded_at_startup() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("README.md", "# R\n\n- [One](docs/one.md)\n"),
        ("docs/one.md", "# One\n"),
    ]);
    let json = repo.0.join("report.json");
    repo.run(&["report", "--out-json", json.to_str().unwrap()]);
    assert!(
        !repo
            .read("report.json")
            .contains("Always loaded at startup")
    );
}

#[test]
fn a_mention_of_an_excluded_file_is_not_unresolved_and_a_suffix_match_is_offered() {
    let repo = Repo::new(&[
        (
            ".jit-doc-tree.toml",
            "exclude_prefixes = [\"CHANGELOG.md\"]\n",
        ),
        ("AGENTS.md", "# A\n\n[Skill](skills/a/SKILL.md)\n"),
        ("CHANGELOG.md", "# Changes\n"),
        (
            "skills/a/SKILL.md",
            "# S\n\nRecords go in `CHANGELOG.md`, and see `docs/primer.md`.\n",
        ),
        ("antt/docs/primer.md", "# Primer\n"),
    ]);
    let json = repo.0.join("report.json");
    repo.run(&["report", "--out-json", json.to_str().unwrap()]);
    let report = repo.read("report.json");
    assert!(
        !report.contains("\"reference\": \"CHANGELOG.md\""),
        "{report}"
    );
    assert!(
        report.contains(
            "\"reference\": \"docs/primer.md\", \"candidates\": [\"antt/docs/primer.md\"]"
        ),
        "{report}"
    );
}

#[test]
fn a_github_skill_is_loaded_by_the_client() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            ".github/skills/pr/SKILL.md",
            "---\nname: pr\ndescription: review\n---\n# PR\n",
        ),
    ]);
    let out = repo.run(&["validate"]);
    assert!(out.contains("validate: PASS"), "{out}");
}

// ---- owners ----

#[test]
fn a_leaf_readme_is_not_routed_from_the_startup_file() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("packages/one/README.md", "# One\n"),
        ("packages/two/README.md", "# Two\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("AGENTS.md: |"), "{out}");
    assert!(
        out.contains("packages/one/README.md, packages/two/README.md"),
        "{out}"
    );
}

#[test]
fn a_table_cell_that_names_a_folder_in_one_word_is_linked() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Examples](examples/README.md)\n"),
        (
            "examples/README.md",
            "# Examples\n\n| Folder | What |\n| --- | --- |\n| `doom` | a game |\n\nRun `doom` to play.\n",
        ),
        ("examples/doom/README.md", "# Doom\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("examples/README.md:5: DRAFT(jit): link `doom` to doom/README.md in place"),
        "{out}"
    );
}

#[test]
fn a_nested_instruction_file_takes_its_folders_readme() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            "site/AGENTS.md",
            "# Site\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("site/package.json", "{}\n"),
        (
            "site/README.md",
            "# Site readme\n\n[Contributing](CONTRIBUTING.md)\n",
        ),
        ("site/CONTRIBUTING.md", "# Contributing\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("site/AGENTS.md: |"), "{out}");
    assert!(!out.contains("public README"), "{out}");
}

#[test]
fn a_hub_that_names_a_folder_owns_it() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Eng](eng/AGENTS.md)\n"),
        (
            "eng/AGENTS.md",
            "# Eng\n\nDecisions live in `adr/`.\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("eng/adr/0001.md", "# Use it\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("eng/AGENTS.md: |"), "{out}");
    assert!(!out.contains("needs a domain route"), "{out}");
}

#[test]
fn a_group_that_another_listed_page_links_is_counted_behind_it() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            "docs/slow.md",
            "# Slow\n\n- [A](slow/a.md)\n- [B](slow/b.md)\n",
        ),
        ("docs/slow/a.md", "# A\n"),
        ("docs/slow/b.md", "# B\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains(
            "2 documents not listed, because another page names each of them: docs/slow/ in docs/slow.md"
        ),
        "{out}"
    );
    // The page itself is still asked about, so the two behind it are not lost.
    assert!(
        out.contains("needs a domain route: docs (1 document)"),
        "{out}"
    );
}

#[test]
fn a_folder_index_reached_only_through_prose_is_reported() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Modules](MODULES.md)\n"),
        ("MODULES.md", "# M\n\nRead the [handbook](dev/README.md).\n"),
        ("dev/README.md", "# Handbook\n\n[Guide](guide.md)\n"),
        ("dev/guide.md", "# Guide\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("no route names these folder indexes"), "{out}");
    assert!(out.contains("dev/README.md"), "{out}");
}

#[test]
fn a_hub_in_a_folder_startup_routes_into_gets_its_own_startup_row() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| Modules? | [Modules](dev/modules.md) |\n",
        ),
        (
            "dev/modules.md",
            "# Modules\n\nRead the [handbook](README.md).\n",
        ),
        ("dev/README.md", "# Handbook\n\n[Guide](guide.md)\n"),
        ("dev/guide.md", "# Guide\n"),
    ]);
    let out = repo.run(&["fix", "--apply"]);
    assert!(out.contains("applied 1 routes"), "{out}");
    assert!(repo.read("AGENTS.md").contains("](dev/README.md)"));
    let again = repo.run(&["fix"]);
    assert!(again.contains("nothing to repair"), "{again}");
}

#[test]
fn a_declared_hub_reached_only_through_prose_gets_a_startup_row() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Modules](MODULES.md)\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("MODULES.md", "# M\n\nRead the [handbook](dev/README.md).\n"),
        (
            "dev/README.md",
            "# Handbook\n\n<!-- jit-role: hub -->\n\n[Guide](guide.md)\n",
        ),
        ("dev/guide.md", "# Guide\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("](dev/README.md) |"), "{out}");
}

#[test]
fn a_pointer_elsewhere_does_not_title_a_question() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Seen](guides/seen.md)\n"),
        ("guides/seen.md", "# Seen\n"),
        (
            "guides/api.md",
            "# :ledger: Looking for the docs?\n\nYou find them [on the website](https://docs.example.com/api).\n\n## Generating\n\nAdd a config file for each new module.\n",
        ),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("Looking for the docs"), "{out}");
    assert!(
        out.contains("Add a config file for each new module."),
        "{out}"
    );
}

#[test]
fn a_top_folder_document_nothing_names_is_listed_and_not_added_to_startup() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Setup](SETUP.md)\n\nDeploys follow `DEPLOY.md`.\n",
        ),
        ("SETUP.md", "# Setup\n"),
        ("DEPLOY.md", "# Deploy\n"),
        ("CHANGELOG.md", "# Changes\n"),
        ("SECURITY.md", "# Security\n\n[Setup](SETUP.md)\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("AGENTS.md: |"), "{out}");
    assert!(out.contains("link `DEPLOY.md` to DEPLOY.md"), "{out}");
    assert!(
        out.contains("nothing was added to `AGENTS.md` for CHANGELOG.md, SECURITY.md"),
        "{out}"
    );
}

// ---- where a row is written ----

#[test]
fn a_filled_table_of_build_targets_is_not_written_to() {
    let table =
        "| Target | Directory | Built on |\n| --- | --- | --- |\n| `mac` | `src/mac` | AppKit |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[App](app/README.md)\n"),
        ("app/README.md", &format!("# App\n\n{table}")),
        ("app/lost.md", "# Lost\n"),
    ]);
    let out = repo.run(&["fix", "--apply"]);
    let text = repo.read("app/README.md");
    assert!(text.contains(table), "{text}");
    assert!(out.contains("needs a row: `app/README.md`"), "{out}");
}

#[test]
fn a_files_only_route_table_takes_rows_from_other_folders() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task     | Read                 |\n| -------- | -------------------- |\n| Release? | [Release](docs/r.md) |\n\n[Ops](ops/s.md)\n",
        ),
        ("docs/r.md", "# R\n"),
        ("ops/s.md", "# S\n"),
        ("ops/flows.md", "# Flows\n"),
    ]);
    repo.run(&["fix", "--apply"]);
    let text = repo.read("AGENTS.md");
    assert!(!text.contains("More routes"), "{text}");
    assert!(text.contains("[Flows](ops/flows.md)"), "{text}");
}

#[test]
fn a_contents_list_takes_new_entries() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", "# Docs\n\n## Contents\n\n- [A](a.md)\n"),
        ("docs/a.md", "# A\n"),
        ("docs/b.md", "# B\n"),
    ]);
    repo.run(&["fix", "--apply"]);
    let text = repo.read("docs/README.md");
    assert!(!text.contains("More routes"), "{text}");
    assert!(text.contains("](b.md)"), "{text}");
}

#[test]
fn a_new_section_beside_aligned_tables_is_aligned() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task     | Read                 |\n| -------- | -------------------- |\n| Release? | [Release](docs/r.md) |\n\n| Task  | Read              |\n| ----- | ----------------- |\n| Ship? | [Ship](ops/s.md) |\n\n[Tools](tools/t.md)\n",
        ),
        ("docs/r.md", "# R\n"),
        ("ops/s.md", "# S\n"),
        ("tools/t.md", "# T\n"),
        ("tools/flows.md", "# Flows\n"),
    ]);
    repo.run(&["fix", "--apply", "--folder-indexes"]);
    let text = repo.read("AGENTS.md");
    let section: Vec<&str> = text
        .split("## More routes")
        .nth(1)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with('|'))
        .collect();
    assert!(
        section.iter().all(|line| line.len() == section[0].len()),
        "{text}"
    );
}

// ---- in-place conversions ----

#[test]
fn a_file_span_is_preferred_to_a_folder_span_and_validate_cites_the_same_line() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Sub](sub/AGENTS.md)\n"),
        (
            "sub/AGENTS.md",
            "# Sub\n\n- Read `guide/index.md` first.\n- Notes under `guide/` are old.\n",
        ),
        ("sub/guide/index.md", "# Guide\n"),
    ]);
    let fix = repo.run(&["fix"]);
    assert!(fix.contains("sub/AGENTS.md:3:"), "{fix}");
    let validate = repo.run(&["validate"]);
    assert!(
        validate.contains("named in code at sub/AGENTS.md:3"),
        "{validate}"
    );
}

#[test]
fn a_folder_named_in_prose_is_a_scope_not_a_link() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nThe code in `workers/` is under another licence.\n",
        ),
        ("workers/README.md", "# Workers\n\n[One](one.md)\n"),
        ("workers/one.md", "# One\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("link `workers/`"), "{out}");
}

#[test]
fn a_linked_column_is_linked_to_its_end() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Docs](docs/README.md)\n[Seen](docs/seen.md)\n",
        ),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read |\n| --- | --- |\n| Lost? | `lost.md` |\n| Seen? | `seen.md` |\n",
        ),
        ("docs/lost.md", "# Lost\n"),
        ("docs/seen.md", "# Seen\n"),
    ]);
    repo.run(&["fix", "--apply"]);
    let text = repo.read("docs/README.md");
    assert!(text.contains("[`lost.md`](lost.md)"), "{text}");
    assert!(text.contains("[`seen.md`](seen.md)"), "{text}");
}

#[test]
fn a_refused_conversion_names_the_line_to_edit_by_hand() {
    let long = "x".repeat(25_000);
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Sub](sub/AGENTS.md)\n"),
        (
            "sub/AGENTS.md",
            &format!("# Sub\n\nRead `guide.md`.\n\n{long}\n"),
        ),
        ("sub/guide.md", "# Guide\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("sub/AGENTS.md:3 `guide.md`"), "{out}");
}

// ---- drafted questions ----

#[test]
fn a_question_is_not_taken_from_a_list_item_or_a_later_heading() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Seen](guides/seen.md)\n"),
        ("guides/seen.md", "# Seen\n"),
        (
            "guides/template.md",
            "## Related\n\n- fixes #issue-number\n",
        ),
        (
            "guides/docker.md",
            "## Images\n\nBuild the images with the script.\n\n# License\n",
        ),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("fixes #issue-number"), "{out}");
    assert!(!out.contains("License"), "{out}");
    assert!(out.contains("Build the images"), "{out}");
}

// ---- where a row belongs ----

#[test]
fn the_front_page_readme_takes_no_loose_file_and_names_it() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Readme](README.md)\n"),
        ("README.md", "# Product\n"),
        ("SECURITY.md", "# Security\n"),
        ("TODO.md", "# Todo\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("DRAFT"), "{out}");
    assert!(out.contains("SECURITY.md, TODO.md"), "{out}");
}

#[test]
fn a_nested_folders_readme_is_listed_by_the_folder_above_it_not_by_startup() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Libs](libs/README.md)\n"),
        (
            "libs/README.md",
            "# Libs\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        (
            "libs/vm/README.md",
            "# VM\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("libs/vm/linux/README.md", "# Linux image\n"),
        ("tools/deep/one/README.md", "# One\n"),
        ("tools/deep/one/notes.md", "# Notes\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("libs/README.md: | DRAFT(jit): | [VM](vm/README.md) |"),
        "{out}"
    );
    assert!(
        out.contains("libs/vm/README.md: | DRAFT(jit): | [Linux image](linux/README.md) |"),
        "{out}"
    );
    assert!(!out.contains("AGENTS.md: |"), "{out}");
    assert!(out.contains("tools/deep/one/README.md"), "{out}");
}

#[test]
fn records_named_for_their_date_are_listed_not_drafted() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Snapshots](snapshots/README.md)\n"),
        ("snapshots/README.md", "# Snapshots\n"),
        ("snapshots/2026-11-03.md", "# Snapshot\n"),
        ("snapshots/tier-audit-2026-11-10.md", "# Audit\n"),
        ("snapshots/method.md", "# Method\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("](method.md)"), "{out}");
    assert!(!out.contains("](2026-11-03.md)"), "{out}");
    assert!(
        out.contains("snapshots/2026-11-03.md, snapshots/tier-audit-2026-11-10.md"),
        "{out}"
    );
}

#[test]
fn lone_documents_in_sibling_folders_are_one_group_that_names_them() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("examples/plugins/one/README.md", "# One\n"),
        ("examples/plugins/two/README.md", "# Two\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("needs a domain route: examples/plugins (2 documents)"),
        "{out}"
    );
    assert!(
        out.contains("examples/plugins/one/README.md, examples/plugins/two/README.md"),
        "{out}"
    );
}

#[test]
fn a_withheld_route_names_its_document() {
    let long = "x".repeat(25_000);
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Sub](sub/AGENTS.md)\n"),
        ("sub/AGENTS.md", &format!("# Sub\n\n{long}\n")),
        ("sub/guide/README.md", "# Guide\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("1 route was not added"), "{out}");
    assert!(out.contains("add by hand: sub/guide/README.md"), "{out}");
}

// ---- conversions and tables ----

/// The text of `file` after `fix --apply` on a repository of `files`.
fn applied(files: &[(&str, &str)], file: &str) -> String {
    let repo = Repo::new(files);
    repo.run(&["fix", "--apply"]);
    repo.read(file)
}

#[test]
fn bold_text_an_example_name_and_a_scope_label_are_not_converted() {
    let agents = "# A\n\n**One exception** reads `documents/`.\n\n- Send a proposal as just a `PLAN.md` file.\n- `web/` or cloud work: [web/AGENTS.md](web/AGENTS.md).\n";
    let repo = Repo::new(&[
        ("AGENTS.md", agents),
        ("documents/README.md", "# Documents\n"),
        ("PLAN.md", "# Plan\n"),
        ("web/AGENTS.md", "# Web\n"),
        ("web/README.md", "# Web app\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("in place"), "{out}");
}

#[test]
fn every_item_of_a_list_and_every_span_of_a_cell_is_linked_once() {
    let text = applied(
        &[
            (
                "AGENTS.md",
                "# A\n\n[Rules](rules/README.md)\n[Two](rules/two.md)\n",
            ),
            (
                "rules/README.md",
                "# Rules\n\nCurrent rules:\n\n- `one.md`\n- `two.md`\n\n| Kind | What |\n| --- | --- |\n| `three.md`, `four.md` | Both |\n| `five/` or `five` | Once |\n",
            ),
            ("rules/one.md", "# One\n"),
            ("rules/two.md", "# Two\n"),
            ("rules/three.md", "# Three\n"),
            ("rules/four.md", "# Four\n"),
            ("rules/five/README.md", "# Five\n"),
        ],
        "rules/README.md",
    );
    for linked in ["(one.md)", "(two.md)", "(three.md)", "(four.md)"] {
        assert!(text.contains(linked), "{linked}: {text}");
    }
    assert_eq!(text.matches("(five/README.md)").count(), 1, "{text}");
}

#[test]
fn a_padded_table_stays_padded_after_a_link_in_place() {
    let text = applied(
        &[
            ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
            (
                "docs/README.md",
                "# Docs\n\n| Path       | Purpose |\n| ---------- | ------- |\n| `guide.md` | Guide   |\n",
            ),
            ("docs/guide.md", "# Guide\n"),
        ],
        "docs/README.md",
    );
    let widths: Vec<usize> = text
        .lines()
        .filter(|line| line.starts_with('|'))
        .map(str::len)
        .collect();
    assert!(widths.windows(2).all(|pair| pair[0] == pair[1]), "{text}");
}

#[test]
fn a_row_joins_the_table_or_list_that_already_lists_its_folder() {
    let table = applied(
        &[
            ("AGENTS.md", "# A\n\n[Eng](eng/AGENTS.md)\n"),
            (
                "eng/AGENTS.md",
                "# Eng\n\n## What lives where\n\n| Path | Contents |\n|---|---|\n| `one.md` | One. |\n",
            ),
            ("eng/one.md", "# One\n"),
            ("eng/two.md", "# Two\n\nThe second guide.\n"),
        ],
        "eng/AGENTS.md",
    );
    assert!(!table.contains("More routes"), "{table}");
    assert!(
        table.contains("| [`two.md`](two.md) | DRAFT(jit): The second guide. |"),
        "{table}"
    );
    let list = applied(
        &[
            ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
            (
                "docs/README.md",
                "# Docs\n\n## Contents\n\n- [One](one.md): the first, with [more](two.md).\n- [Two](two.md): the second.\n",
            ),
            ("docs/one.md", "# One\n"),
            ("docs/two.md", "# Two\n"),
            ("docs/three.md", "# Three\n\nThe third.\n"),
        ],
        "docs/README.md",
    );
    assert!(!list.contains("More routes"), "{list}");
    assert!(
        list.contains("- [Three](three.md): DRAFT(jit): The third."),
        "{list}"
    );
}

#[test]
fn a_new_section_beside_compact_tables_is_compact() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Ab | Cd |\n|----|----|\n\n| Task | Read |\n| --- | --- |\n| Ship? | [Ship](ops/s.md) |\n\n| Task | Read |\n| --- | --- |\n| Go? | [Go](ops/g.md) |\n\n[Tools](tools/t.md)\n",
        ),
        ("ops/s.md", "# S\n"),
        ("ops/g.md", "# G\n"),
        ("tools/t.md", "# T\n"),
        ("tools/flows.md", "# Flows\n"),
    ]);
    repo.run(&["fix", "--apply", "--folder-indexes"]);
    let text = repo.read("AGENTS.md");
    assert!(
        text.contains("| Question | Read first |\n| --- | --- |"),
        "{text}"
    );
}

// ---- questions, readers and hints ----

/// The drafted line of `out` that links `target`.
fn drafted_row<'a>(out: &'a str, target: &str) -> &'a str {
    out.lines()
        .find(|line| line.contains(&format!("]({target})")))
        .unwrap_or_else(|| panic!("no row for {target}: {out}"))
}

#[test]
fn a_question_is_only_what_a_page_says_about_when_to_read_it() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Guides](guides/README.md)\n"),
        (
            "guides/README.md",
            "# Guides\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        (
            "guides/release.md",
            "---\ndescription: Covers tags. Use when cutting a release.\n---\n\n# Release\n",
        ),
        (
            "guides/cache.md",
            "# Cache\n\nThe layers, e.g. L1 and L2. Read this before changing\nthe cache, e.g. Redis keys. Then more.\n",
        ),
        (
            "guides/state.md",
            "# State\n\n**When to read**: Before writing a capability.\n",
        ),
        (
            "guides/docker.md",
            "# Docker\n\nImages.\n\n## When to use\n\nThe host cannot install a browser.\n",
        ),
        (
            "guides/shape.md",
            "---\nname: shape\ndescription: Shape a page. Use after a review.\n---\n",
        ),
        (
            "guides/site.md",
            "---\ntitle: Site\ndescription: The public site.\n---\n\nRead this first.\n",
        ),
        (
            "guides/hosting.md",
            "# 🌍 Self-Hosting\n\nRuns on your own machine,\nwith one binary. More.\n\n## Install\n\n## Upgrade\n",
        ),
    ]);
    let out = repo.run(&["fix"]);
    for (target, question) in [
        ("release.md", "Use when cutting a release."),
        (
            "cache.md",
            "Read this before changing the cache, e.g. Redis keys.",
        ),
        ("state.md", "Before writing a capability."),
        ("docker.md", "The host cannot install a browser."),
        ("shape.md", "Use after a review."),
    ] {
        let row = drafted_row(&out, target);
        assert!(
            row.contains(&format!("| DRAFT(jit): {question} |")),
            "{row}"
        );
    }
    // A title, a description of what a page is and a bare "read this first" leave the question to the author, who
    // is shown the page.
    for target in ["site.md", "hosting.md"] {
        let row = drafted_row(&out, target);
        assert!(row.contains("| DRAFT(jit): |"), "{row}");
    }
    assert!(out.contains("[Self-Hosting](hosting.md)"), "{out}");
    assert!(!out.contains("title:"), "{out}");
    assert!(
        out.contains("says: Runs on your own machine, with one binary."),
        "{out}"
    );
    assert!(out.contains("sections: Install; Upgrade"), "{out}");
    assert!(out.contains("says: The public site."), "{out}");
}

#[test]
fn an_empty_question_is_still_a_draft_in_a_list() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n- How do I start?: [Start](start.md)\n",
        ),
        ("docs/start.md", "# Start\n"),
        ("docs/lost.md", "# Lost\n"),
    ]);
    repo.run(&["fix", "--apply"]);
    let applied = repo.read("docs/README.md");
    assert!(
        applied.contains("- DRAFT(jit): [Lost](lost.md)"),
        "{applied}"
    );
    let out = repo.run(&["validate"]);
    assert!(out.contains("drafted_rows=1"), "{out}");
}

#[test]
fn a_package_readme_that_lists_its_documents_is_an_index_and_a_bare_one_is_public() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("proof/MODULE.bazel", "\n"),
        ("proof/README.md", "# Proof\n\n[Layout](docs.md)\n"),
        ("proof/docs.md", "# Layout\n"),
        ("kit/Package.swift", "\n"),
        ("kit/README.md", "# Kit\n"),
        ("kit/notes.md", "# Notes\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("](proof/README.md)"), "{out}");
    assert!(!out.contains("](kit/README.md)"), "{out}");
}

#[test]
fn a_readme_above_an_unindexed_folder_does_not_take_its_pages() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Lib](lib/README.md)\n"),
        ("lib/README.md", "# Lib\n"),
        ("lib/a/b/README.md", "# B\n"),
        ("lib/a/b/notes.md", "# Notes\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("lib/README.md: |"), "{out}");
    assert!(out.contains("lib/a/b/README.md"), "{out}");
}

#[test]
fn files_a_client_loads_need_no_route() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("CODEX.md", "@AGENTS.md\n<!-- Codex -->\n"),
        (".github/copilot-instructions.md", "# Copilot\n"),
    ]);
    let out = repo.run(&["validate"]);
    assert!(out.contains("validate: PASS"), "{out}");
}

#[test]
fn a_revision_reads_the_folders_its_configuration_opts_back_in() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](.claude/skills/docs/SKILL.md)\n"),
        (
            ".claude/skills/docs/SKILL.md",
            "---\nname: docs\ndescription: Write docs.\n---\n",
        ),
        (
            ".jit-doc-tree.toml",
            "exclude_prefixes = [\"!.claude/skills/**\"]\n",
        ),
    ]);
    repo.git(&["commit", "-q", "-m", "scope"]);
    let out = repo.run(&["validate", "--rev", "HEAD"]);
    assert!(out.contains("validate: PASS"), "{out}");
}

#[test]
fn a_group_stands_in_the_page_that_names_its_files_not_in_one_that_names_its_folder() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Layout](layout.md)\n[Log](log.md)\n"),
        (
            "layout.md",
            "# Layout\n\nRead `slow/a.md` and `slow/b.md`.\n",
        ),
        ("log.md", "# Log\n\nMoved `proof/docs/`.\n"),
        ("proof/docs/slow/a.md", "# A\n"),
        ("proof/docs/slow/b.md", "# B\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("names each of them: proof/docs/slow/ in layout.md"),
        "{out}"
    );
}

#[test]
fn neither_a_quoted_notice_nor_a_one_off_mention_is_offered() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Audit](audit.md)\n[Guides](guides/README.md)\n",
        ),
        ("README.md", "# Product\n"),
        ("CHANGELOG.md", "# Changelog\n"),
        ("audit.md", "# Audit\n\nChecked `tools/one/README.md`.\n"),
        ("guides/README.md", "# Guides\n"),
        (
            "guides/old.md",
            "> [!WARNING]\n> Deprecated.\n\nHow to build the old core.\n",
        ),
        ("tools/one/README.md", "# One\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("says: How to build the old core."), "{out}");
    assert!(!out.contains("check audit.md"), "{out}");
    assert!(!out.contains("check README.md"), "{out}");
}

#[test]
fn a_link_in_a_file_that_waits_for_a_listed_row_is_still_written() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("guides/README.md", "# Guides\n\nSigning is in `sign.md`.\n"),
        ("guides/sign.md", "# Sign\n"),
    ]);
    let out = repo.run(&["fix", "--apply"]);
    assert!(out.contains("needs a row: `AGENTS.md`"), "{out}");
    assert!(!out.contains("rolled back"), "{out}");
    let guides = repo.read("guides/README.md");
    assert!(guides.contains("](sign.md)"), "{out}\n{guides}");
}

#[test]
fn anchors_into_pages_the_site_checks_are_left_to_the_site() {
    let files = [
        ("AGENTS.md", "# A\n\n[Docs](docs/a.md)\n[Guide](guide.md)\n"),
        (
            "docs/a.md",
            "# A\n\n[B](b.md#one-%E2%80%94-two)\n[Self](#nowhere)\n",
        ),
        ("docs/b.md", "# B\n\n## One, two\n"),
        ("guide.md", "# Guide\n\n[Gone](#gone)\n"),
    ];
    let repo = Repo::new(&files);
    let out = repo.run(&["validate"]);
    assert!(out.contains("active_dead_anchors=3"), "{out}");
    let mut declared = files.to_vec();
    declared.push((
        ".jit-doc-tree.toml",
        "site_checked_anchors = [\"docs/**\"]\n",
    ));
    let repo = Repo::new(&declared);
    let out = repo.run(&["validate"]);
    assert!(out.contains("active_dead_anchors=1"), "{out}");
    assert!(out.contains("Note: 2 anchors were not found"), "{out}");
}

#[test]
fn a_startup_file_takes_only_the_rows_that_fit_its_limit() {
    // About 100 bytes of room: one link and its marker fit, six do not.
    let names = ["a.md", "b.md", "c.md", "d.md", "e.md", "f.md"];
    let mentions: String = names.map(|name| format!("Read `{name}`.\n")).concat();
    let filler = "x".repeat(23_900 - mentions.len() - 6);
    let agents = format!("# A\n\n{filler}\n{mentions}");
    let mut files = vec![("AGENTS.md", agents.as_str())];
    files.extend(names.map(|name| (name, "# Page\n")));
    let repo = Repo::new(&files);
    let out = repo.run(&["fix", "--apply"]);
    assert!(!out.contains("rolled back"), "{out}");
    let written = repo.read("AGENTS.md");
    assert!(
        written.len() <= 24_000 && written.contains("](a.md)"),
        "{out}"
    );
    assert!(out.contains("every route would not fit"), "{out}");
}

#[test]
fn a_vitepress_home_page_is_left_out_and_the_rest_is_written() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Home](docs/index.md)\n[Guides](guides/README.md)\n",
        ),
        (
            "docs/index.md",
            "---\nlayout: home\n---\n\nSee `page.md`.\n",
        ),
        ("docs/page.md", "# Page\n"),
        ("guides/README.md", "# Guides\n\nSigning is in `sign.md`.\n"),
        ("guides/sign.md", "# Sign\n"),
    ]);
    let out = repo.run(&["fix", "--apply"]);
    assert!(out.contains("VitePress home page"), "{out}");
    assert!(
        repo.read("guides/README.md").contains("](sign.md)"),
        "{out}"
    );
}

#[test]
fn a_document_that_a_test_reads_keeps_its_text() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Modes](modes/README.md)\n"),
        ("modes/README.md", "# Modes\n\nSee `scan.md`.\n"),
        ("modes/scan.md", "# Scan\n"),
        (
            "tests/catalog.test.mjs",
            "const MODES = join(ROOT, 'modes');\nconst text = readFileSync(join(MODES, 'README.md'), 'utf8');\n",
        ),
    ]);
    let out = repo.run(&["fix", "--apply"]);
    assert!(
        out.contains("code reads it (tests/catalog.test.mjs:2)")
            && out.contains("`scan.md` at line 3"),
        "{out}"
    );
    assert_eq!(repo.read("modes/README.md"), "# Modes\n\nSee `scan.md`.\n");
}

#[test]
fn neither_a_bare_shared_name_nor_a_folder_named_elsewhere_is_a_hint() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Theory](theory.md)\n[Skill](skills/arch/SKILL.md)\n",
        ),
        (
            "theory.md",
            "# Theory\n\nThe `README.md` of each lists its cases.\n",
        ),
        (
            "skills/arch/SKILL.md",
            "---\nname: arch\ndescription: Layout.\n---\n\nPackages live in `tools/`.\n",
        ),
        ("tools/one/README.md", "# One\n"),
        ("tools/two/README.md", "# Two\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("tools/one/README.md"), "{out}");
    assert!(!out.contains("check theory.md"), "{out}");
    assert!(!out.contains("check skills/arch/SKILL.md"), "{out}");
}

#[test]
fn translations_copies_fixtures_and_legal_texts_are_named_not_drafted() {
    let table = "# Docs\n\n| Question | Read first |\n| --- | --- |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", table),
        ("docs/guide.md", "# Guide\n"),
        ("docs/ja/guide.md", "# ガイド\n"),
        ("docs/again.md", "# Again\n\nThe same text.\n"),
        ("docs/twice/again.md", "# Again\n\nThe same text.\n"),
        ("docs/fixtures/input.md", "# Input\n"),
        ("docs/LICENSE.md", "# License\n"),
        ("docs/2.4.0.md", "# Release\n"),
    ]);
    let out = repo.run(&["fix"]);
    for drafted in ["](guide.md)", "](again.md)"] {
        assert!(out.contains(drafted), "{drafted}: {out}");
    }
    for (kind, path) in [
        ("translation", "docs/ja/guide.md"),
        ("copy of another document", "docs/twice/again.md"),
        ("test fixture", "docs/fixtures/input.md"),
        ("legal text", "docs/LICENSE.md"),
        ("record named for its date or release", "docs/2.4.0.md"),
    ] {
        assert!(
            out.contains(&format!("is a {kind}: {path};")),
            "{kind}: {out}"
        );
    }
}

#[test]
fn a_listed_page_is_described_by_its_prose_not_its_menu() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", "# Docs\n\nProse only.\n"),
        (
            "docs/guide.md",
            "# Guide\n\nEnglish | [Deutsch](guide.html)\n\n&nbsp;\n\nRuns the nightly build.\n",
        ),
    ]);
    let out = repo.run(&["fix"]);
    assert!(out.contains("says: Runs the nightly build."), "{out}");
}

// ---- groups that need no route, and what a run says ----

const TABLE: &str = "| Question | Read first |\n| --- | --- |\n";

#[test]
fn templates_and_evidence_are_counted_not_routed() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (".github/PULL_REQUEST_TEMPLATE.md", "# What\n"),
        (".github/ISSUE_TEMPLATE/bug.md", "# Bug\n"),
        ("docs/qa-evidence/login/README.md", "# Login\n"),
        ("docs/runs/login-20260910/RESULT.md", "# Result\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(!out.contains("needs a"), "{out}");
    assert!(
        out.contains("2 documents not drafted, because each is a template for issues"),
        "{out}"
    );
    assert!(
        out.contains("1 document not drafted, because each is a piece of evidence"),
        "{out}"
    );
    assert!(out.contains("each is a record named"), "{out}");
}

#[test]
fn a_readme_that_describes_its_own_folder_needs_no_route() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("docker/README.md", "# Image\n"),
        ("docker/Dockerfile", "FROM scratch\n"),
        ("topic/README.md", "# A topic\n"),
        ("tool/README.md", "# Tool\n"),
        ("tool/main.py", ""),
        ("tool/notes/deep.md", "# Deep\n"),
    ]);
    // By position the startup file takes a top folder's index, so put these where it does not.
    for folder in ["docker", "topic", "tool"] {
        fs::create_dir_all(repo.0.join("parts")).unwrap();
        fs::rename(repo.0.join(folder), repo.0.join("parts").join(folder)).unwrap();
    }
    repo.git(&["add", "-A"]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("1 document not listed, because each is the README of a folder with no other document: parts/docker/README.md;"),
        "{out}"
    );
    // A folder that holds only documents is one to route, and one with documents below its README goes through it.
    assert!(
        out.contains("needs a domain route: parts/topic (1 document)"),
        "{out}"
    );
    assert!(
        out.contains("needs a route to its own index: parts/tool (2 documents); link parts/tool/README.md from its owner"),
        "{out}"
    );
}

#[test]
fn a_folder_that_a_reached_document_names_is_counted() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nSearch [past fixes](docs/solutions/) first. [Map](map.md)\n",
        ),
        (
            "map.md",
            "# Map\n\nPlans sit in `docs/plans/` and more in `other/`.\n",
        ),
        ("lost.md", "# Lost\n\nSee `docs/lost/`.\n"),
        ("docs/solutions/ui/one.md", "# One\n"),
        ("docs/solutions/ui/two.md", "# Two\n"),
        ("docs/plans/three.md", "# Three\n"),
        ("docs/lost/four.md", "# Four\n"),
        ("other/five.md", "# Five\n"),
    ]);
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("3 documents not listed, because a reached document already names the folder that holds them: docs/plans/ in map.md, docs/solutions/ in AGENTS.md"),
        "{out}"
    );
    for asked in ["docs/lost/four.md", "other/five.md"] {
        assert!(out.contains(asked), "{asked}: {out}");
    }
}

#[test]
fn header_lines_do_not_describe_a_page() {
    for (opening, said) in [
        ("Status: Draft.", ""),
        ("Status: Draft.\n\nRuns the build.", "Runs the build."),
        (
            "Audit basis: 2026-08-27T19:39:39Z. Main includes the following\ntool log: one, two.",
            "-",
        ),
        ("Covered here:\n\n- one\n- two", "-"),
        (
            "Covers three things: one, two and three.",
            "Covers three things: one, two and three.",
        ),
        (
            "**Owner:** Platform\n**Last checked:** 2026-01-02\nRuns the build.",
            "Runs the build.",
        ),
        (
            "Scope: every file under the source folder.",
            "Scope: every file under the source folder.",
        ),
        (
            "Note: this page says how the build and its\ncaches work together.",
            "Note: this page says how the build and its caches work together.",
        ),
    ] {
        let repo = Repo::new(&[
            ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
            (
                "docs/README.md",
                "# Docs\n\n## Contents\n\n- [One](one.md): the first.\n",
            ),
            ("docs/one.md", "# One\n"),
            ("docs/page.md", &format!("# Page\n\n{opening}\n")),
        ]);
        let out = repo.run(&["fix"]);
        // A sentence that only leads to a list or a log says nothing, and the author fills it in.
        let expected = match said {
            "" => "Page",
            "-" => "",
            said => said,
        };
        assert!(
            out.contains(&format!(
                "- [Page](page.md): DRAFT(jit): {expected}  (orphan)"
            )),
            "{opening}: {out}"
        );
    }
}

#[test]
fn the_preview_is_the_line_that_apply_writes() {
    let padded = "| Question | Read first     |\n| -------- | -------------- |\n| One?     | [One](one.md)  |\n";
    for table in [
        TABLE,
        padded,
        "## Contents\n\n- [One](one.md): the first.\n",
        "## Contents\n\n* [One](one.md)\n",
        "| File | About |\n| --- | --- |\n| `one.md` | The first |\n",
    ] {
        let repo = Repo::new(&[
            (
                "AGENTS.md",
                "# A\n\n[Docs](docs/README.md)\n[One](docs/one.md)\n",
            ),
            ("docs/README.md", &format!("# Docs\n\n{table}")),
            ("docs/one.md", "# One\n"),
            ("docs/two.md", "# Two | half\n\nThe second guide.\n"),
            ("docs/three.md", "# Three\n\nThe third and longer guide.\n"),
        ]);
        let out = repo.run(&["fix"]);
        repo.run(&["fix", "--apply"]);
        let written = repo.read("docs/README.md");
        for target in ["two.md", "three.md"] {
            let line = written
                .lines()
                .find(|line| line.contains(&format!("]({target})")))
                .unwrap_or_else(|| panic!("{written}"));
            assert!(
                out.contains(&format!("docs/README.md: {line}  (orphan)\n")),
                "{line}\n{out}"
            );
        }
    }
}

#[test]
fn a_folder_named_as_a_place_is_not_linked() {
    let agents = |item: &str| {
        let repo = Repo::new(&[
            ("AGENTS.md", &format!("# A\n\n{item}\n")),
            ("media/shots/README.md", "# Shots\n"),
        ]);
        repo.run(&["fix"]).contains("link `media/shots/`")
    };
    for place in [
        "- Store screenshots in `media/shots/` and name them by page.",
        "1. Copy the files to `media/shots/`.",
        "| Task | Steps |\n| --- | --- |\n| Add | Save it under `media/shots/` |",
    ] {
        assert!(!agents(place), "{place}");
    }
    for pointer in [
        "- `media/shots/`: the screenshots",
        "- **`media/shots/`** holds the screenshots",
        "- Screenshots: `media/shots/`",
        "- For screenshots, see `media/shots/`",
        "| Area | Folder |\n| --- | --- |\n| Shots | `media/shots/` |",
    ] {
        assert!(agents(pointer), "{pointer}");
    }
}

#[test]
fn a_route_to_a_document_with_gone_names_says_so() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", &format!("# Docs\n\n{TABLE}")),
        ("docs/use.md", "# Use\n\nCall `old_name` and `kept_name`.\n"),
        ("docs/changelog.md", "# Log\n\nRemoved `old_name`.\n"),
        ("a.py", "old_name = kept_name = 1\n"),
    ]);
    let commit = |message| {
        repo.git(&["add", "-A"]);
        repo.git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            message,
        ]);
    };
    commit("one");
    assert!(!repo.run(&["fix"]).contains("gone from the code"));
    fs::write(repo.0.join("a.py"), "kept_name = 1\n").unwrap();
    commit("two");
    let out = repo.run(&["fix"]);
    assert!(
        out.contains("`docs/use.md` gets a route above and uses names that are gone from the code: `old_name` at line 3;"),
        "{out}"
    );
    assert!(!out.contains("`docs/changelog.md` gets"), "{out}");
}
