//! `fix` routes from the real owner: where it writes, in what format, and what it declines to write. Each fixture is a
//! small Git checkout written for the test.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use jit_doc_tree::analyze_repo_with_options;
use jit_doc_tree::fix::{
    DRAFT_LINK_COMMENT, DRAFT_MARKER, FixOptions, FixOutcome, Owner, drafted_lines, drafted_rows,
    owners_for, plan_fixes_with, render_outcome, run_fix, run_fix_with,
};

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "jit-fix-owner-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir);
        for (path, text) in files {
            repo.write(path, text);
        }
        for args in [
            &["init", "--quiet"][..],
            &["add", "--intent-to-add", "--force", "."][..],
        ] {
            let out = Command::new("git")
                .current_dir(&repo.0)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        repo
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.0.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn exists(&self, path: &str) -> bool {
        self.0.join(path).exists()
    }

    fn fix(&self, apply: bool) -> FixOutcome {
        run_fix(&self.0, "AGENTS.md", None, &[], None, apply).unwrap()
    }

    fn batch(&self) -> FixOutcome {
        let options = FixOptions {
            folder_indexes: true,
            ..FixOptions::default()
        };
        run_fix_with(&self.0, "AGENTS.md", None, &[], None, true, &options).unwrap()
    }

    fn orphans(&self) -> usize {
        analyze_repo_with_options(&self.0, "AGENTS.md", None, &[], None)
            .unwrap()
            .reduced
            .metrics
            .orphan_docs
    }
}

/// The router (or the document edited in place) for each target in a plan.
fn routed(outcome: &FixOutcome) -> Vec<(&str, &str)> {
    outcome
        .plan
        .iter()
        .map(|row| (row.target.as_str(), row.router.as_str()))
        .collect()
}

// ---- 1. the owner ----

#[test]
fn a_code_span_that_names_the_orphan_becomes_a_link_in_place() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\nShipping steps live in `deploy.md` and the rollback in `ops/rollback.md`.\n",
        ),
        ("docs/deploy.md", "# Deploy\n"),
        ("docs/ops/rollback.md", "# Rollback\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(
        routed(&outcome),
        [
            ("docs/deploy.md", "docs/README.md"),
            ("docs/ops/rollback.md", "docs/README.md")
        ]
    );
    assert_eq!(
        repo.read("docs/README.md"),
        format!(
            "# Docs\n\nShipping steps live in [`deploy.md`](deploy.md){DRAFT_LINK_COMMENT} and the rollback in [`ops/rollback.md`](ops/rollback.md){DRAFT_LINK_COMMENT}.\n"
        )
    );
    assert_eq!(drafted_lines(&repo.read("docs/README.md")), [3]);
    assert_eq!(repo.read("AGENTS.md"), "# A\n\n[Docs](docs/README.md)\n");
    assert_eq!(repo.orphans(), 0);
}

#[test]
fn a_mention_outside_the_lines_a_reader_sees_is_linked_only_after_the_index_is_routed_whole() {
    let body = "Filler line.\n".repeat(12);
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Docs](docs/README.md#intro)\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        (
            "docs/README.md",
            &format!("# Docs\n\n## Intro\n\nShort.\n\n## Later\n\n{body}Details in `deploy.md`.\n"),
        ),
        ("docs/deploy.md", "# Deploy\n"),
    ]);
    let plan = plan_fixes_with(&repo.0, &analyze(&repo), &FixOptions::default());
    let routes: Vec<(&str, &str)> = plan
        .rows
        .iter()
        .map(|row| (row.target.as_str(), row.router.as_str()))
        .collect();
    assert_eq!(
        routes,
        [
            ("docs/README.md", "AGENTS.md"),
            ("docs/deploy.md", "docs/README.md")
        ],
        "the link is written only with a whole-file route to its index"
    );
}

fn analyze(repo: &Repo) -> jit_doc_tree::AnalysisBundle {
    analyze_repo_with_options(&repo.0, "AGENTS.md", None, &[], None).unwrap()
}

#[test]
fn the_declared_router_wins_over_the_nearest_index() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| Handbook | [Api handbook](docs/handbook/api.md) |\n| Api code | [Api rules](services/api/AGENTS.md) |\n",
        ),
        (
            ".jit-doc-tree.toml",
            "[[subsystem]]\nname = \"API\"\nprefix = \"services/api/\"\nrouter = \"docs/handbook/api.md\"\n",
        ),
        (
            "docs/handbook/api.md",
            "# Api handbook\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("services/api/AGENTS.md", "# Api rules\n"),
        ("services/api/webhooks.md", "# Webhooks\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(
        routed(&outcome),
        [("services/api/webhooks.md", "docs/handbook/api.md")]
    );
    assert!(
        repo.read("docs/handbook/api.md")
            .contains("(../../services/api/webhooks.md)")
    );
}

#[test]
fn nested_hubs_take_their_own_orphans_and_the_startup_file_is_untouched() {
    let root = "# A\n\n| Task | Read |\n| --- | --- |\n| Docs | [Docs](docs/README.md) |\n| Ops | [Ops](docs/ops/README.md) |\n| Api | [Api rules](services/api/AGENTS.md) |\n| Deploy | [Deploy skill](skills/deploy/SKILL.md) |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", root),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| How do I set up? | [Setup](guides/setup.md) |\n",
        ),
        ("docs/guides/setup.md", "# Setup\n"),
        ("docs/guides/upgrade.md", "# Upgrade\n"),
        ("docs/ops/README.md", "# Ops\n\n- [Backups](backups.md)\n"),
        ("docs/ops/backups.md", "# Backups\n"),
        ("docs/ops/restore.md", "# Restore\n"),
        (
            "services/api/AGENTS.md",
            "# Api rules\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("services/api/webhooks.md", "# Webhooks\n"),
        (
            "skills/deploy/SKILL.md",
            "# Deploy\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("skills/deploy/references/rollback.md", "# Rollback\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let mut rows = routed(&outcome);
    rows.sort();
    assert_eq!(
        rows,
        [
            ("docs/guides/upgrade.md", "docs/README.md"),
            ("docs/ops/restore.md", "docs/ops/README.md"),
            ("services/api/webhooks.md", "services/api/AGENTS.md"),
            (
                "skills/deploy/references/rollback.md",
                "skills/deploy/SKILL.md"
            ),
        ]
    );
    assert_eq!(
        repo.read("AGENTS.md"),
        root,
        "nothing moved out of the startup file"
    );
    assert_eq!(repo.orphans(), 0);
    assert!(!repo.exists("DOC-INDEX.md") && !repo.exists("docs/DOC-INDEX.md"));
}

#[test]
fn an_index_that_is_itself_an_orphan_gets_one_route_and_its_children_none() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| Setup | [Setup](setup.md) |\n",
        ),
        ("docs/setup.md", "# Setup\n"),
        (
            "docs/cluster/README.md",
            "# Cluster\n\n- [Nodes](nodes.md)\n- [Network](network.md)\n",
        ),
        ("docs/cluster/nodes.md", "# Nodes\n"),
        ("docs/cluster/network.md", "# Network\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(
        routed(&outcome),
        [("docs/cluster/README.md", "docs/README.md")]
    );
    assert_eq!(repo.orphans(), 0);
}

#[test]
fn an_orphan_with_no_owning_index_is_listed_and_nothing_is_written() {
    let mut files = vec![("AGENTS.md".to_string(), "# A\n".to_string())];
    for n in 0..12 {
        files.push((format!("tools/t{n}.md"), format!("# Tool {n}\n")));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let repo = Repo::new(&borrowed);
    let outcome = repo.fix(true);
    assert!(outcome.plan.is_empty() && !outcome.applied);
    let groups: Vec<(&str, usize)> = outcome
        .needs_route
        .iter()
        .map(|g| (g.folder.as_str(), g.documents.len()))
        .collect();
    assert_eq!(groups, [("tools", 12)]);
    let shown = render_outcome(&outcome).stdout;
    assert!(
        shown.contains("needs a domain route: tools (12 documents)"),
        "{shown}"
    );
    assert_eq!(repo.read("AGENTS.md"), "# A\n");
    assert!(!repo.exists("DOC-INDEX.md") && !repo.exists("tools/DOC-INDEX.md"));
}

#[test]
fn the_suggested_router_is_the_router_fix_writes() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", "# Docs\n\nSee `named.md`.\n"),
        ("docs/named.md", "# Named\n"),
        ("services/api/AGENTS.md", "# Api\n"),
        ("services/api/hooks.md", "# Hooks\n"),
        ("loose/file.md", "# Loose\n"),
    ]);
    let bundle = analyze(&repo);
    let orphans: Vec<&str> = bundle
        .reduced
        .orphan_plan
        .iter()
        .map(|o| o.orphan.as_str())
        .collect();
    let owners = owners_for(&bundle.repo, &bundle.compiled, &orphans);
    let plan = plan_fixes_with(&repo.0, &bundle, &FixOptions::default());
    for row in &plan.rows {
        assert_eq!(
            owners[&row.target].file(),
            Some(row.router.as_str()),
            "{row:?}"
        );
    }
    // The startup file does not route into `loose/`, so it does not own the folder.
    assert_eq!(owners["loose/file.md"], Owner::Unowned);
    assert_eq!(
        owners["docs/named.md"],
        Owner::Mention {
            doc: "docs/README.md".into(),
            line: 3
        }
    );
}

// ---- 2. no folder mirror by default ----

#[test]
fn folder_indexes_exist_only_behind_the_flag_and_never_beside_an_existing_index() {
    let mut files = vec![
        (
            "AGENTS.md".to_string(),
            "# A\n\n[Owned](owned/README.md)\n".to_string(),
        ),
        (
            ".jit-doc-tree.toml".to_string(),
            "read_only_files = [\"owned/README.md\"]\n".to_string(),
        ),
        (
            "owned/README.md".to_string(),
            "# Owned\n\n- [A](a0.md)\n".to_string(),
        ),
    ];
    for n in 0..14 {
        files.push((
            format!("notes/guide-{n}.md"),
            format!("# Notes guide number {n}\n"),
        ));
        files.push((
            format!("owned/a{n}.md"),
            format!("# Owned guide number {n}\n"),
        ));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let preview = Repo::new(&borrowed);
    let before = preview.read("AGENTS.md");
    let outcome = preview.fix(true);
    assert!(!outcome.applied && outcome.plan.is_empty());
    assert_eq!(preview.read("AGENTS.md"), before);
    assert!(!preview.exists("notes/DOC-INDEX.md"));

    let batch = Repo::new(&borrowed);
    let outcome = batch.batch();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert!(
        batch.exists("notes/DOC-INDEX.md"),
        "the batch flag builds the mirror"
    );
    assert!(
        !batch.exists("owned/DOC-INDEX.md"),
        "never beside the folder's own index"
    );
}

// ---- 3. drafted rows are marked and counted ----

#[test]
fn a_drafted_question_carries_the_marker_and_is_counted_until_rewritten() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| Start | [Start](start.md) |\n",
        ),
        ("docs/start.md", "# Start\n"),
        ("docs/lost.md", "# Lost Guide\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied);
    let text = repo.read("docs/README.md");
    assert!(
        text.contains("| DRAFT(jit): | [Lost Guide](lost.md) |"),
        "{text}"
    );
    assert_eq!(drafted_lines(&text), [6]);
    let config = jit_doc_tree::parser::load_config(&repo.0, None).unwrap();
    assert_eq!(
        drafted_rows(&repo.0, None, &config).unwrap(),
        [("docs/README.md".to_string(), 6)]
    );
    let summary = render_outcome(&outcome).stdout;
    assert!(summary.contains("review 1 drafted route"), "{summary}");
    repo.write(
        "docs/README.md",
        &text.replace("| DRAFT(jit): |", "| Where did the lost guide go? |"),
    );
    assert!(drafted_rows(&repo.0, None, &config).unwrap().is_empty());
}

#[test]
fn the_marker_in_code_or_prose_is_not_a_drafted_row() {
    let text = format!(
        "# T\n\nWrite `{DRAFT_MARKER}x` first.\n\n```\n| {DRAFT_MARKER}q | [a](a.md) |\n```\n\n<!--\n| {DRAFT_MARKER}q | [a](a.md) |\n-->\n"
    );
    assert!(drafted_lines(&text).is_empty());
}

#[test]
fn a_question_copied_from_an_existing_route_is_not_marked_as_a_draft() {
    let filler = "Long explanation of the deployment process.\n".repeat(40);
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Question | Read first |\n| --- | --- |\n| How do I ship? | [Big](docs/big.md) |\n",
        ),
        (
            "docs/big.md",
            &format!(
                "# Big\n\n{filler}\n| Question | Read first |\n| --- | --- |\n| How do I restore a backup? | [Restore](restore.md) |\n"
            ),
        ),
        ("docs/restore.md", "# Restore\n"),
    ]);
    let outcome = run_fix_with(
        &repo.0,
        "AGENTS.md",
        Some(50),
        &[],
        None,
        false,
        &with_bypasses(),
    )
    .unwrap();
    let row = outcome
        .plan
        .iter()
        .find(|row| row.target == "docs/restore.md")
        .unwrap_or_else(|| panic!("{:?}", outcome.plan));
    assert_eq!(row.question, "How do I restore a backup?");
    assert!(!row.draft);
    let described = row.describe();
    assert!(
        !described.contains(&format!("{DRAFT_MARKER}{}", row.question)),
        "{described}"
    );
    let applied = run_fix_with(
        &repo.0,
        "AGENTS.md",
        Some(50),
        &[],
        None,
        true,
        &with_bypasses(),
    )
    .unwrap();
    assert!(applied.applied, "{:?}", applied.rollback_reason);
    let startup = repo.read("AGENTS.md");
    assert!(
        startup.contains(&format!("[Restore](docs/restore.md){DRAFT_LINK_COMMENT}")),
        "{startup}"
    );
    assert!(!drafted_lines(&startup).is_empty());
}

// ---- 4. the destination's format ----

#[test]
fn a_list_index_gets_a_list_entry_in_its_own_style() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n- [Setup](setup.md) - Install and configure\n- [Usage](usage.md) - Everyday commands\n\nMore prose.\n",
        ),
        ("docs/setup.md", "# Setup\n"),
        ("docs/usage.md", "# Usage\n"),
        (
            "docs/lost.md",
            "# Lost Guide\n\nHow to recover lost work.\n",
        ),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let text = repo.read("docs/README.md");
    assert!(
        !text.contains("| Question"),
        "no table in a list index: {text}"
    );
    assert!(
        text.contains(&format!(
            "- [Lost Guide](lost.md) - {DRAFT_MARKER}How to recover lost work."
        )),
        "{text}"
    );
    assert!(text.ends_with("More prose.\n"), "{text}");
}

#[test]
fn a_bare_link_list_gets_a_bare_link() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n- [Setup](setup.md)\n- [Usage](usage.md)\n",
        ),
        ("docs/setup.md", "# Setup\n"),
        ("docs/usage.md", "# Usage\n"),
        ("docs/lost.md", "# Lost Guide\n"),
    ]);
    repo.fix(true);
    assert!(
        repo.read("docs/README.md").ends_with(&format!(
            "- [Usage](usage.md)\n- [Lost Guide](lost.md){DRAFT_LINK_COMMENT}\n"
        )),
        "{}",
        repo.read("docs/README.md")
    );
}

#[test]
fn a_folder_table_resolves_its_own_readme_and_keeps_review_visible() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Manual](docs/README.md)\n"),
        ("README.md", "# Product\n\nA public overview.\n"),
        (
            "docs/README.md",
            "# Manual\n\n| Folder | Contents |\n|---|---|\n| `elaborator/` | `README.md` indexes the chapters. |\n",
        ),
        (
            "docs/elaborator/README.md",
            "# Elaborator\n\nRead [the chapter](chapter.md).\n",
        ),
        ("docs/elaborator/chapter.md", "# Chapter\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(
        routed(&outcome),
        [("docs/elaborator/README.md", "docs/README.md")]
    );
    let text = repo.read("docs/README.md");
    assert!(
        text.contains(&format!(
            "[`elaborator/`](elaborator/README.md){DRAFT_LINK_COMMENT}"
        )),
        "{text}"
    );
    assert!(text.contains("`README.md` indexes the chapters"), "{text}");
    assert_eq!(drafted_lines(&text), [5]);
}

#[test]
fn a_shared_spelling_with_two_viable_paths_is_only_a_hint() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Manual](docs/README.md)\n"),
        ("docs/README.md", "# Manual\n\nSee `ops/repair.md`.\n"),
        ("docs/ops/repair.md", "# Docs repair\n"),
        ("ops/repair.md", "# Operations repair\n"),
    ]);
    let bundle = analyze(&repo);
    let hints = &bundle.repo.unresolved_code_mentions;
    assert_eq!(hints.len(), 1, "{hints:?}");
    assert_eq!(hints[0].candidates, ["docs/ops/repair.md", "ops/repair.md"]);
    assert!(
        repo.fix(false)
            .plan
            .iter()
            .all(|row| matches!(row.placement, jit_doc_tree::fix::Placement::Entry))
    );
}

#[test]
fn notes_and_preset_lists_are_not_router_containers() {
    let original = "# Index\n\nNote that:\n\n- [A](a.md) describes a caveat\n- [B](b.md) describes another caveat\n\n## Choosing a preset\n\n- [C](c.md) - optimized preset\n";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Index](docs/index.md)\n"),
        ("docs/index.md", original),
        ("docs/a.md", "# A\n"),
        ("docs/b.md", "# B\n"),
        ("docs/c.md", "# C\n"),
        ("docs/lost.md", "# Lost\n"),
    ]);
    let outcome = repo.fix(true);
    assert_eq!(repo.read("docs/index.md"), original);
    let out = render_outcome(&outcome).stdout;
    assert!(out.contains("needs a row: `docs/index.md`"), "{out}");
    assert!(out.contains("[Lost](lost.md)"), "{out}");
}

#[test]
fn one_link_opens_a_read_only_index_and_needs_no_leaf_drafts() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Manual](docs/README.md)\n"),
        (
            ".jit-doc-tree.toml",
            "read_only_files = [\"docs/codes/README.md\"]\n",
        ),
        (
            "docs/README.md",
            "# Manual\n\nError codes are in `codes/README.md`.\n",
        ),
        (
            "docs/codes/README.md",
            "# Codes\n\n- [Wrong type](wrong-type.md)\n- [Unbound](unbound.md)\n",
        ),
        ("docs/codes/wrong-type.md", "# Wrong type\n"),
        ("docs/codes/unbound.md", "# Unbound\n"),
    ]);
    let plan = repo.fix(false);
    assert_eq!(routed(&plan), [("docs/codes/README.md", "docs/README.md")]);
    assert!(plan.needs_route.is_empty(), "{:?}", plan.needs_route);
    let shown = render_outcome(&plan).stdout;
    assert!(
        shown.contains("docs/codes/unbound.md, docs/codes/wrong-type.md"),
        "{shown}"
    );
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(repo.orphans(), 0);
}

#[test]
fn entry_point_policy_repairs_through_a_local_index_without_editing_startup() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (".jit-doc-tree.toml", "coverage = \"entry-points\"\n"),
        ("docs/README.md", "# Manual\n\n- [Setup](setup.md)\n"),
        ("docs/setup.md", "# Setup\n"),
        ("docs/lost.md", "# Lost\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(routed(&outcome), [("docs/lost.md", "docs/README.md")]);
    assert_eq!(repo.read("AGENTS.md"), "# A\n");
    assert!(
        jit_doc_tree::entries::coverage(&analyze(&repo).repo)
            .uncovered
            .is_empty()
    );
}

#[test]
fn an_aligned_table_stays_aligned_with_every_column_filled() {
    let table = "\
| Question          | Read first         | Notes        |
| ----------------- | ------------------ | ------------ |
| How do I set up?  | [Setup](setup.md)  | First run    |
| How do I use it?  | [Usage](usage.md)  | Daily        |
";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", &format!("# Docs\n\n{table}")),
        ("docs/setup.md", "# Setup\n"),
        ("docs/usage.md", "# Usage\n"),
        (
            "docs/lost.md",
            "# Lost Guide\n\nHow to recover lost work.\n",
        ),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let text = repo.read("docs/README.md");
    let lines: Vec<&str> = text.lines().skip(2).collect();
    assert_eq!(lines.len(), 5, "{text}");
    let width = lines[0].chars().count();
    assert!(lines.iter().all(|l| l.chars().count() == width), "{text}");
    let added = lines[4];
    assert!(
        added.starts_with("| DRAFT(jit): ")
            && added.contains("[Lost Guide](lost.md)")
            && added.contains(&format!("{DRAFT_MARKER}How to recover lost work.")),
        "every column filled: {added}"
    );
    assert!(
        lines[2].contains("| How do I set up?"),
        "existing rows keep their text: {text}"
    );
}

#[test]
fn the_row_goes_to_the_table_whose_rows_share_its_folder() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n## Api\n\n| Question | Read first |\n| --- | --- |\n| Auth? | [Auth](api/auth.md) |\n\n## Ops\n\n| Question | Read first |\n| --- | --- |\n| Backups? | [Backups](ops/backups.md) |\n",
        ),
        ("docs/api/auth.md", "# Auth\n"),
        ("docs/ops/backups.md", "# Backups\n"),
        ("docs/ops/restore.md", "# Restore\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let text = repo.read("docs/README.md");
    let api = text.split("## Ops").next().unwrap();
    assert!(
        !api.contains("restore.md"),
        "the Api table is untouched: {text}"
    );
    assert!(
        text.contains(
            "| Backups? | [Backups](ops/backups.md) |\n| DRAFT(jit): | [Restore](ops/restore.md) |"
        ),
        "{text}"
    );
}

#[test]
fn an_unrelated_table_is_never_appended_to() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| Auth? | [Auth](api/auth.md) |\n\n| Question | Read first |\n| --- | --- |\n| Backups? | [Backups](ops/backups.md) |\n\nSee also the [misc intro](misc/intro.md).\n",
        ),
        ("docs/api/auth.md", "# Auth\n"),
        ("docs/ops/backups.md", "# Backups\n"),
        ("docs/misc/intro.md", "# Misc intro\n"),
        ("docs/misc/other.md", "# Other\n"),
    ]);
    let outcome = repo.fix(true);
    let text = repo.read("docs/README.md");
    assert!(!text.contains("other.md"), "{text}");
    let out = render_outcome(&outcome).stdout;
    assert!(
        out.contains("needs a row: `docs/README.md`") && out.contains("[Other](misc/other.md)"),
        "{out}"
    );
}

#[test]
fn labels_that_collide_in_one_router_name_their_paths() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| Start | [Start](start.md) |\n| Parts | [A intro](a/intro.md) |\n| More parts | [B intro](b/intro.md) |\n",
        ),
        ("docs/start.md", "# Start\n"),
        ("docs/a/intro.md", "# A intro\n"),
        ("docs/b/intro.md", "# B intro\n"),
        ("docs/a/architecture.md", "# Architecture\n"),
        ("docs/b/architecture.md", "# Architecture\n"),
    ]);
    repo.fix(true);
    let text = repo.read("docs/README.md");
    assert!(
        text.contains("[Architecture (a/architecture)](a/architecture.md)"),
        "{text}"
    );
    assert!(
        text.contains("[Architecture (b/architecture)](b/architecture.md)"),
        "{text}"
    );
}

// ---- 5. a file over its limit is not added to ----

#[test]
fn a_startup_file_over_its_limit_gets_nothing_and_the_run_says_so() {
    let padding = "Rule text that fills the startup file.\n".repeat(700);
    let startup = format!("# A\n\n[Seen](docs/seen.md)\n\n{padding}");
    assert!(startup.len() > 24_000);
    let repo = Repo::new(&[
        ("AGENTS.md", &startup),
        ("docs/seen.md", "# Seen\n"),
        ("docs/lost.md", "# Lost\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.plan.is_empty() && !outcome.applied);
    assert_eq!(repo.read("AGENTS.md"), startup);
    let shown = render_outcome(&outcome).stdout;
    assert!(
        shown.contains("`AGENTS.md` is") && shown.contains("over its 24000-byte limit"),
        "{shown}"
    );
}

#[test]
fn rows_in_an_index_that_could_not_be_linked_do_not_roll_back_the_rest() {
    let padding = "Rule text that fills the startup file.\n".repeat(700);
    let startup = format!("# A\n\n- [Guides](guides/README.md)\n\n{padding}");
    let repo = Repo::new(&[
        ("AGENTS.md", &startup),
        ("guides/README.md", "# Guides\n\n- [One](one.md)\n"),
        ("guides/one.md", "# One\n"),
        ("guides/two.md", "# Two\n"),
        // The full startup file cannot take a route to this index, so its own orphan has to wait.
        ("tools/README.md", "# Tools\n"),
        ("tools/lint.md", "# Lint\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(routed(&outcome), [("guides/two.md", "guides/README.md")]);
    assert_eq!(repo.read("tools/README.md"), "# Tools\n");
    let notes = outcome.notes.join("\n");
    assert!(
        notes.contains("`tools/README.md` is not reached in full")
            && notes.contains("link it first"),
        "{notes}"
    );
}

#[test]
fn only_unseen_rows_means_nothing_to_write_rather_than_a_rollback() {
    let padding = "Rule text that fills the startup file.\n".repeat(700);
    let startup = format!("# A\n\n{padding}");
    let repo = Repo::new(&[
        ("AGENTS.md", &startup),
        ("tools/README.md", "# Tools\n"),
        ("tools/lint.md", "# Lint\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.plan.is_empty() && outcome.rollback_reason.is_none());
}

// ---- 6. stubs and public READMEs stay out of startup files ----

#[test]
fn redirect_stubs_and_public_readmes_are_not_routed_into_the_startup_file() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[Seen](docs/seen.md)\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        (
            "README.md",
            "# Product\n\nA fast widget library. Install it from the registry.\n",
        ),
        ("docs/seen.md", "# Seen\n"),
        ("docs/AGENT_INSTRUCTIONS.md", "# Moved\n\nSee AGENTS.md.\n"),
        ("docs/real.md", "# Real guide\n\nHow the release works.\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(routed(&outcome), [("docs/real.md", "AGENTS.md")]);
    let startup = repo.read("AGENTS.md");
    assert!(
        !startup.contains("README.md") && !startup.contains("AGENT_INSTRUCTIONS.md"),
        "{startup}"
    );
    let notes = outcome.notes.join("\n");
    assert!(
        notes.contains("README.md") && notes.contains("AGENT_INSTRUCTIONS.md"),
        "{notes}"
    );
}

#[test]
fn a_stub_may_be_routed_from_a_guide_that_is_not_a_startup_file() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", "# Docs\n\n- [Setup](setup.md)\n"),
        ("docs/setup.md", "# Setup\n"),
        (
            "docs/old.md",
            "# Old\n\nMoved to setup.md; see [Setup](setup.md).\n",
        ),
    ]);
    let outcome = repo.fix(false);
    assert_eq!(routed(&outcome), [("docs/old.md", "docs/README.md")]);
}

// ---- 7. published folders ----

#[test]
fn no_index_is_created_in_a_sphinx_or_docs_checked_folder() {
    #[allow(clippy::type_complexity)]
    let cases: [(&str, &[(&str, &str)], &str); 3] = [
        ("conf.py", &[("docs/conf.py", "project = 'x'\n")], "docs"),
        (
            "readthedocs",
            &[(
                ".readthedocs.yaml",
                "version: 2\nsphinx:\n  configuration: doc/source/conf.py\n",
            )],
            "doc/source/guides",
        ),
        (
            "docs check",
            &[
                (
                    "package.json",
                    "{\"scripts\": {\"docs:check\": \"node scripts/check-docs.mjs handbook\"}}\n",
                ),
                ("handbook/.keep", ""),
            ],
            "handbook",
        ),
    ];
    for (case, extra, folder) in cases {
        let mut files: Vec<(String, String)> = vec![("AGENTS.md".into(), "# A\n".into())];
        for n in 0..14 {
            files.push((
                format!("{folder}/guide-{n}.md"),
                format!("# Guide number {n} here\n"),
            ));
        }
        files.extend(extra.iter().map(|(a, b)| (a.to_string(), b.to_string())));
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let repo = Repo::new(&borrowed);
        let outcome = repo.batch();
        assert!(outcome.applied, "{case}: {:?}", outcome.rollback_reason);
        assert!(
            !repo.exists(&format!("{folder}/DOC-INDEX.md")),
            "{case}: created a page in a published folder"
        );
    }
}

// ---- round two: ownership is an index's job ----

fn with_bypasses() -> FixOptions {
    FixOptions {
        fat_hub_bypasses: true,
        ..FixOptions::default()
    }
}

#[test]
fn a_passing_mention_in_an_ordinary_guide_is_not_ownership() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| Notes? | [Notes](notes.md) |\n",
        ),
        (
            "docs/notes.md",
            "# Notes\n\nWe rejected the plan in `deploy.md`.\n",
        ),
        (
            "ops/README.md",
            "# Ops\n\nSee `docs/deploy.md` for shipping.\n",
        ),
        ("docs/deploy.md", "# Deploy\n"),
    ]);
    let notes = repo.read("docs/notes.md");
    let outcome = repo.fix(false);
    assert_eq!(routed(&outcome), [("docs/deploy.md", "docs/README.md")]);
    assert_eq!(repo.read("docs/notes.md"), notes);
}

#[test]
fn a_folders_own_readme_is_its_index_even_before_it_lists_anything() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| Setup? | [Setup](setup.md) |\n",
        ),
        ("docs/setup.md", "# Setup\n"),
        (
            "docs/cua/README.md",
            "# Cua\n\nThe cua driver docs.\n\n| Question | Read first |\n| --- | --- |\n",
        ),
        ("docs/cua/install.md", "# Install\n"),
        ("docs/cua/usage.md", "# Usage\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let mut rows = routed(&outcome);
    rows.sort();
    assert_eq!(
        rows,
        [
            ("docs/cua/README.md", "docs/README.md"),
            ("docs/cua/install.md", "docs/cua/README.md"),
            ("docs/cua/usage.md", "docs/cua/README.md"),
        ]
    );
    assert_eq!(repo.orphans(), 0);
}

#[test]
fn one_link_into_a_folder_does_not_make_the_startup_file_its_owner() {
    let mut files = vec![
        (
            "AGENTS.md".to_string(),
            "# A\n\n| Task | Read |\n| --- | --- |\n| Setup | [Setup](docs/setup.md) |\n"
                .to_string(),
        ),
        ("docs/setup.md".to_string(), "# Setup\n".to_string()),
    ];
    for n in 0..14 {
        files.push((
            format!("docs/guide-{n}.md"),
            format!("# Guide number {n}\n"),
        ));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let repo = Repo::new(&borrowed);
    let outcome = repo.fix(true);
    assert!(outcome.plan.is_empty(), "{:?}", outcome.plan);
    assert_eq!(outcome.needs_route.len(), 1);
    assert_eq!(outcome.needs_route[0].folder, "docs");
    assert_eq!(outcome.needs_route[0].documents.len(), 14);
}

#[test]
fn a_folder_the_startup_file_routes_into_keeps_a_row_when_a_row_is_cheaper_than_an_index() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| Setup | [Setup](docs/setup.md) |\n",
        ),
        ("docs/setup.md", "# Setup\n"),
        ("docs/extra.md", "# Extra\n"),
    ]);
    let outcome = repo.fix(false);
    assert_eq!(routed(&outcome), [("docs/extra.md", "AGENTS.md")]);
}

#[test]
fn fat_hub_bypass_rows_are_drafted_only_behind_the_flag() {
    let filler = "Long explanation of the deployment process.\n".repeat(40);
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| Docs | [Docs](docs/README.md) |\n",
        ),
        (
            "docs/README.md",
            "# Docs\n\n| Question | Read first |\n| --- | --- |\n| How do I ship? | [Big](big.md) |\n",
        ),
        (
            "docs/big.md",
            &format!("# Big Guide\n\n{filler}\nSee [Child](child.md).\n"),
        ),
        ("docs/child.md", "# Child Guide\n"),
    ]);
    let default = run_fix(&repo.0, "AGENTS.md", Some(50), &[], None, false).unwrap();
    assert!(default.plan.is_empty(), "{:?}", default.plan);
    let note = default.notes.join("\n");
    assert!(
        note.contains("docs/big.md") && note.contains("docs/child.md") && note.contains("tokens"),
        "{note}"
    );
    let flagged = run_fix_with(
        &repo.0,
        "AGENTS.md",
        Some(50),
        &[],
        None,
        false,
        &with_bypasses(),
    )
    .unwrap();
    assert_eq!(routed(&flagged), [("docs/child.md", "docs/README.md")]);
}

#[test]
fn the_suggestion_skips_a_generated_file_and_a_bypass_names_the_childrens_index() {
    let filler = "Long explanation of the deployment process.\n".repeat(40);
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        (
            "docs/README.md",
            "<!-- Generated by build. Do not edit. -->\n# Docs\n\n- [Big](big.md)\n",
        ),
        (
            "docs/big.md",
            &format!("# Big\n\n{filler}\nSee [Child](child.md).\n"),
        ),
        ("docs/child.md", "# Child\n"),
        ("docs/lost.md", "# Lost\n"),
    ]);
    let bundle = analyze_repo_with_options(&repo.0, "AGENTS.md", Some(50), &[], None).unwrap();
    let orphans = ["docs/lost.md"];
    let owners = owners_for(&bundle.repo, &bundle.compiled, &orphans);
    assert_ne!(owners["docs/lost.md"].file(), Some("docs/README.md"));
    // The documents behind the fat hub are not routed through the generated index either.
    let bypass = &bundle.reduced.fat_hub_bypasses;
    assert!(
        bypass
            .iter()
            .all(|b| b.recommended_router != "docs/README.md"),
        "{bypass:?}"
    );
}

#[test]
fn the_command_line_builds_folder_indexes_only_when_asked() {
    let mut files = vec![("AGENTS.md".to_string(), "# A\n".to_string())];
    for n in 0..14 {
        files.push((
            format!("notes/guide-{n}.md"),
            format!("# Notes guide number {n}\n"),
        ));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let run = |repo: &Repo, extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(["fix", "--apply", "--repo"])
            .arg(&repo.0)
            .args(extra)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let plain = Repo::new(&borrowed);
    let shown = run(&plain, &[]);
    assert!(
        shown.contains("needs a domain route: notes (14 documents)"),
        "{shown}"
    );
    assert!(!plain.exists("notes/DOC-INDEX.md") && !plain.exists("DOC-INDEX.md"));
    let batch = Repo::new(&borrowed);
    let shown = run(&batch, &["--folder-indexes"]);
    assert!(shown.contains("applied"), "{shown}");
    assert!(batch.exists("notes/DOC-INDEX.md"), "{shown}");
    assert_eq!(batch.orphans(), 0);
}

#[test]
fn an_index_read_only_in_part_gets_one_whole_route_and_then_takes_its_orphans() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| Intro | [Docs intro](docs/README.md#intro) |\n",
        ),
        (
            "docs/README.md",
            "# Docs\n\n## Intro\n\nShort.\n\n## Later\n\n| Question | Read first |\n| --- | --- |\n| Setup? | [Setup](setup.md) |\n",
        ),
        ("docs/setup.md", "# Setup\n"),
        ("docs/deploy.md", "# Deploy\n"),
    ]);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let mut rows = routed(&outcome);
    rows.sort();
    assert_eq!(
        rows,
        [
            ("docs/README.md", "AGENTS.md"),
            ("docs/deploy.md", "docs/README.md")
        ]
    );
    assert_eq!(repo.orphans(), 0);
}

#[test]
fn an_index_above_a_folder_does_not_take_all_of_its_documents() {
    let mut files = vec![
        (
            "AGENTS.md".to_string(),
            "# A\n\n[Lib](lib/README.md)\n".to_string(),
        ),
        (
            "lib/README.md".to_string(),
            "# Lib\n\n- [Intro](intro.md)\n".to_string(),
        ),
        ("lib/intro.md".to_string(), "# Intro\n".to_string()),
    ];
    for n in 0..14 {
        files.push((
            format!("lib/docs/plan-{n}.md"),
            format!("# Plan number {n}\n"),
        ));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let repo = Repo::new(&borrowed);
    let outcome = repo.fix(false);
    assert!(outcome.plan.is_empty(), "{:?}", outcome.plan);
    let groups: Vec<(&str, usize)> = outcome
        .needs_route
        .iter()
        .map(|g| (g.folder.as_str(), g.documents.len()))
        .collect();
    assert_eq!(groups, [("lib/docs", 14)]);
}

#[test]
fn an_orphan_index_is_routed_once_and_takes_its_folder() {
    let mut files = vec![
        (
            "AGENTS.md".to_string(),
            "# A\n\n| Question | Read first |\n| --- | --- |\n".to_string(),
        ),
        ("doc/INDEX.md".to_string(), {
            let mut text = "# Index\n\n".to_string();
            for n in 0..14 {
                text.push_str(&format!("- [Guide {n}](guide-{n}.md)\n"));
            }
            text
        }),
    ];
    for n in 0..14 {
        files.push((format!("doc/guide-{n}.md"), format!("# Guide number {n}\n")));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let repo = Repo::new(&borrowed);
    let outcome = repo.fix(true);
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(routed(&outcome), [("doc/INDEX.md", "AGENTS.md")]);
    assert_eq!(repo.orphans(), 0);
}

#[test]
fn a_skill_file_at_the_repository_root_does_not_own_every_folder() {
    let skill = "# The shipped end-user skill\n";
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[Skill](SKILL.md)\n"),
        ("SKILL.md", skill),
        ("assets/logo/notes.md", "# Logo provenance\n"),
    ]);
    repo.fix(true);
    assert_eq!(repo.read("SKILL.md"), skill);
}
