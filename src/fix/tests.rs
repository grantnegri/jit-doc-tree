use super::target::doc_label_and_question;
use super::*;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture(files: &[(&str, &str)]) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("jit-doc-tree-fix-{nanos}-{}", files.len()));
    fs::create_dir_all(&dir).unwrap();
    for (path, content) in files {
        let full = dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
    }
    for args in [
        &["init", "--quiet"][..],
        &["add", "--intent-to-add", "."][..],
    ] {
        let out = Command::new("git")
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    dir
}

const ROOT: &str = "# Root\n\n| Task | Read |\n|---|---|\n| Docs | [Index](docs/index.md) |\n";

fn batch() -> FixOptions {
    FixOptions {
        folder_indexes: true,
        fat_hub_bypasses: true,
        ..FixOptions::default()
    }
}

fn bypasses() -> FixOptions {
    FixOptions {
        fat_hub_bypasses: true,
        ..FixOptions::default()
    }
}

fn row(router: &str, target: &str, question: &str, label: &str) -> RouteInsertion {
    RouteInsertion {
        router: router.into(),
        target: target.into(),
        anchor: None,
        question: question.into(),
        label: label.into(),
        reason: "orphan".into(),
        draft: false,
        summary: None,
        about: String::new(),
        placement: Placement::Entry,
        written: None,
    }
}

#[test]
fn many_orphans_become_a_tree_and_not_a_list_in_the_startup_file() {
    let mut files = vec![("AGENTS.md".to_string(), "# Root\n".to_string())];
    for folder in ["packages/alpha one", "packages/beta", "tools"] {
        for n in 0..12 {
            files.push((
                format!("{folder}/guide ({n}).md"),
                format!("# How does part {n} of {folder} work?\n"),
            ));
        }
    }
    for n in 0..9 {
        files.push((
            format!("notes{n}/single.md"),
            format!("# Note number {n}\n"),
        ));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = fixture(&borrowed);
    let outcome = run_fix_with(&dir, "AGENTS.md", None, &[], None, true, &batch()).unwrap();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let read = |path: &str| fs::read_to_string(dir.join(path)).unwrap();
    assert_eq!(
        read("AGENTS.md").matches("](").count(),
        1,
        "{}",
        read("AGENTS.md")
    );
    let root = read(INDEX_NAME);
    assert!(
        root.contains("](packages/DOC-INDEX.md)")
            && root.contains("](notes3/single.md)")
            && !read("AGENTS.md").contains("Anything not listed here"),
        "{root}"
    );
    let index = read("packages/alpha one/DOC-INDEX.md");
    assert!(index.contains("](guide%20%283%29.md)"), "{index}");
    let after = analyze_repo_with_options(&dir, "AGENTS.md", None, &[], None).unwrap();
    let metrics = &after.reduced.metrics;
    assert_eq!((metrics.orphan_docs, metrics.active_dead_links), (0, 0));
    let again = run_fix_with(&dir, "AGENTS.md", None, &[], None, true, &batch()).unwrap();
    assert!(again.plan.is_empty(), "{:?}", again.plan);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn bypasses_a_fat_hub_idempotently() {
    let filler = "Long explanation of the deployment process.\n".repeat(40);
    let dir = fixture(&[
        ("AGENTS.md", ROOT),
        (
            "docs/index.md",
            "# Index\n\n| Question | Read first |\n| --- | --- |\n| How do I ship? | [Big](big.md) |\n",
        ),
        (
            "docs/big.md",
            &format!("# Big Guide\n\n{filler}\nSee [Child](child.md).\n"),
        ),
        ("docs/child.md", "# Child Guide\n\nDetails.\n"),
    ]);
    let before = analyze_repo_with_options(&dir, "AGENTS.md", Some(50), &[], None).unwrap();
    assert_eq!(before.reduced.fat_hub_bypasses.len(), 1);
    let outcome = run_fix_with(&dir, "AGENTS.md", Some(50), &[], None, true, &bypasses()).unwrap();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert_eq!(outcome.plan.len(), 1);
    let index = fs::read_to_string(dir.join("docs/index.md")).unwrap();
    assert!(index.contains("[Child Guide](child.md)"), "{index}");
    let after = analyze_repo_with_options(&dir, "AGENTS.md", Some(50), &[], None).unwrap();
    assert!(after.reduced.fat_hub_bypasses.is_empty());
    assert!(plan_fixes_with(&dir, &after, &bypasses()).rows.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn moves_many_startup_section_bypasses_into_a_visible_index() {
    let mut guide = "# Large guide\n\n".to_string();
    guide.push_str(&"Long background before the numbered repair procedures.\n".repeat(40));
    let mut files = vec![(
        "AGENTS.md".to_string(),
        "# Start\n\n[Guide](large.md)\n".to_string(),
    )];
    for part in 0..30 {
        guide.push_str(&format!("\n[Procedure {part}](task-{part}.md#restore)\n"));
        files.push((
            format!("task-{part}.md"),
            "# Task\n\n## Restore\n\nRun the repair.\n".to_string(),
        ));
    }
    files.push(("large.md".to_string(), guide));
    let borrowed: Vec<_> = files
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_str()))
        .collect();
    let dir = fixture(&borrowed);
    let run = || run_fix_with(&dir, "AGENTS.md", Some(50), &[], None, true, &batch()).unwrap();
    let outcome = run();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let startup = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
    assert!(
        startup.contains("](DOC-INDEX.md)") && !startup.contains("](task-"),
        "{startup}"
    );
    let index = fs::read_to_string(dir.join(INDEX_NAME)).unwrap();
    assert_eq!(index.matches("](task-").count(), 30, "{index}");
    let again = run();
    assert!(!again.applied, "{:?}", again.plan);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn wires_an_orphan_into_its_router() {
    let dir = fixture(&[
        ("AGENTS.md", ROOT),
        (
            "docs/index.md",
            "# Index\n\n| Question | Read first |\n| --- | --- |\n| Start | [Start](start.md) |\n",
        ),
        ("docs/start.md", "# Start\n"),
        ("docs/lost.md", "# Lost Guide\n"),
    ]);
    let outcome = run_fix(&dir, "AGENTS.md", None, &[], None, true).unwrap();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    let index = fs::read_to_string(dir.join("docs/index.md")).unwrap();
    assert!(
        index.contains("| DRAFT(jit): | [Lost Guide](lost.md) |"),
        "{index}"
    );
    let after = analyze_repo_with_options(&dir, "AGENTS.md", None, &[], None).unwrap();
    assert_eq!(after.reduced.metrics.orphan_docs, 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn appends_a_table_when_the_router_has_none() {
    let mut inserted = row("docs/index.md", "docs/sub/a.md", "What is A?", "A");
    inserted.anchor = Some("part".into());
    let text = insert_rows("# Router\n\nProse only.\n", "docs/index.md", &[&inserted]);
    assert!(text.contains("## More routes"));
    assert!(
        text.contains(&format!(
            "| What is A? | [A](sub/a.md#part){DRAFT_LINK_COMMENT} |"
        )),
        "{text}"
    );
}

#[test]
fn respects_declared_subsystem_router_without_creating_sibling_doc_index() {
    let dir = fixture(&[
        ("AGENTS.md", "# Root\n"),
        (
            ".jit-doc-tree.toml",
            "[[subsystem]]\nname = \"API\"\nprefix = \"docs/api/\"\nrouter = \"docs/api/index.md\"\n",
        ),
        ("docs/api/index.md", "# API Index\n"),
        ("docs/api/auth.md", "# Auth\n"),
        ("docs/api/tokens.md", "# Tokens\n"),
        ("docs/api/webhooks.md", "# Webhooks\n"),
        ("docs/api/errors.md", "# Errors\n"),
        ("docs/api/limits.md", "# Limits\n"),
        ("docs/api/paging.md", "# Paging\n"),
    ]);
    let outcome = run_fix_with(&dir, "AGENTS.md", None, &[], None, true, &batch()).unwrap();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert!(!dir.join("docs/api/DOC-INDEX.md").exists());
    let root = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
    assert!(root.contains("docs/api/index.md"), "{root}");
    let api_index = fs::read_to_string(dir.join("docs/api/index.md")).unwrap();
    assert!(api_index.contains("auth.md"), "{api_index}");
    assert!(api_index.contains("paging.md"), "{api_index}");
    let after = analyze_repo_with_options(&dir, "AGENTS.md", None, &[], None).unwrap();
    assert_eq!(after.reduced.metrics.orphan_docs, 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn never_creates_doc_index_inside_scanned_folders_or_catch_all_questions() {
    let mut files = vec![("AGENTS.md".to_string(), "# Root\n".to_string())];
    for folder in ["skills", "agents"] {
        for n in 0..10 {
            files.push((
                format!("{folder}/item-{n}.md"),
                format!("# Item {n} in {folder}\n"),
            ));
        }
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = fixture(&borrowed);
    let outcome = run_fix_with(&dir, "AGENTS.md", None, &[], None, true, &batch()).unwrap();
    assert!(outcome.applied, "{:?}", outcome.rollback_reason);
    assert!(!dir.join("skills/DOC-INDEX.md").exists());
    assert!(!dir.join("agents/DOC-INDEX.md").exists());
    assert!(
        !outcome
            .plan
            .iter()
            .any(|row| row.question.contains("Anything not listed here")),
        "{:?}",
        outcome.plan
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fat_hub_bypass_rows_are_not_labeled_orphan_and_insert_rows_skips_non_route_tables() {
    let filler = "Background details about the subsystem.\n".repeat(40);
    let dir = fixture(&[
        ("AGENTS.md", "# Root\n\n[Big](big.md)\n"),
        ("big.md", &format!("# Big\n\n{filler}\n[Child](child.md)\n")),
        ("child.md", "---\ntitle: Child Title\n---\n\nDetails.\n"),
        (
            "sub/README.md",
            "Subdirectory overview for authentication tokens.\n",
        ),
    ]);
    let bundle = analyze_repo_with_options(&dir, "AGENTS.md", Some(50), &[], None).unwrap();
    let plan = plan_fixes_with(&dir, &bundle, &bypasses());
    let plan: Vec<_> = plan.rows.into_iter().chain(plan.unplaced).collect();
    let child_row = plan.iter().find(|r| r.target == "child.md").unwrap();
    assert!(
        child_row.reason.starts_with("fat hub "),
        "expected fat hub reason, got {:?}",
        child_row
    );
    assert_ne!(child_row.label, "child");

    let (label, question) = doc_label_and_question(&dir, "sub/README.md");
    assert_eq!(label, "sub: README");
    // An opening that says what a page is does not say when to read it.
    assert_eq!(question, "");

    let rendered = insert_rows(
        "# Hub\n\n| Topic | Owner |\n| --- | --- |\n| Auth | Alice |\n\nProse.\n",
        "AGENTS.md",
        &[child_row],
    );
    assert!(rendered.contains("## More routes"), "{rendered}");
    assert!(
        !rendered.contains("| Topic | Owner |\n| --- | --- |\n| Auth | Alice |\n| Child"),
        "{rendered}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn relative_paths_climb_out_of_nested_routers() {
    assert_eq!(relative_path("docs/index.md", "docs/a.md"), "a.md");
    assert_eq!(relative_path("docs/index.md", "src/b.md"), "../src/b.md");
    assert_eq!(relative_path("AGENTS.md", "docs/c.md"), "docs/c.md");
    assert_eq!(relative_path("a/b/index.md", "a/c/d.md"), "../c/d.md");
}

#[test]
fn a_rollback_names_the_measure_that_rose_or_the_edit_that_did_nothing() {
    let files = [
        ("AGENTS.md", "# A\n\n[Docs](docs/README.md)\n"),
        ("docs/README.md", "# Docs\n\n- [S](s.md)\n"),
        ("docs/s.md", "# S\n"),
        ("docs/lost.md", "# Lost\n"),
    ];
    let dir = fixture(&files);
    let before = analyze_repo_with_options(&dir, "AGENTS.md", None, &[], None).unwrap();
    let plan = plan_fixes(&dir, &before);
    assert_eq!(plan.len(), 1);
    // The same tree again: the planned edit changed nothing, and the message says which edit and why.
    let reason = regression(&before, &before, &plan, &[]).unwrap();
    assert!(
        reason.contains("no edit had an effect")
            && reason.contains("`docs/README.md`")
            && reason.contains("`docs/lost.md`")
            && reason.contains("not read as a link"),
        "{reason}"
    );
    let mut more = files.to_vec();
    more.push(("docs/other.md", "# Other\n"));
    let worse_dir = fixture(&more);
    let worse = analyze_repo_with_options(&worse_dir, "AGENTS.md", None, &[], None).unwrap();
    assert_eq!(
        regression(&before, &worse, &plan, &[]).as_deref(),
        Some("orphans rose from 1 to 2")
    );
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&worse_dir);
}

#[test]
fn link_in_place_skips_spans_that_already_link_and_lines_without_the_name() {
    let text = "# T\n\nSee [`a.md`](other.md) and `a.md` and `b.md`.\n";
    let linked = link_in_place(text, 3, "a.md", "docs/a.md").unwrap();
    assert!(
        linked.contains(&format!(
            "[`a.md`](other.md) and [`a.md`](docs/a.md){DRAFT_LINK_COMMENT} and `b.md`"
        )),
        "{linked}"
    );
    assert!(link_in_place(text, 3, "c.md", "c.md").is_none());
    assert!(link_in_place(text, 9, "a.md", "a.md").is_none());
    assert!(
        link_in_place("a `x.md`\r\n", 1, "x.md", "x.md")
            .unwrap()
            .ends_with(&format!("](x.md){DRAFT_LINK_COMMENT}\r\n"))
    );
}

#[test]
fn entries_keep_the_files_line_endings_and_cells_with_pipes_stay_whole() {
    let original =
        "# Hub\r\n\r\n| Question | Read first |\r\n| --- | --- |\r\n| `a | b` | [A](a.md) |\r\n";
    let text = insert_rows(
        original,
        "index.md",
        &[&row("index.md", "c.md", "What is C?", "C")],
    );
    assert!(
        text.ends_with(&format!(
            "| What is C? | [C](c.md){DRAFT_LINK_COMMENT} |\r\n"
        )),
        "{text:?}"
    );
    assert!(!text.replace("\r\n", "").contains('\n'), "{text:?}");
}

#[test]
fn a_wide_character_counts_two_columns_when_a_table_is_realigned() {
    let original =
        "| Question | Read first |\n| -------- | ---------- |\n| 日本語   | [A](a.md)  |\n";
    let text = insert_rows(
        original,
        "index.md",
        &[&row("index.md", "b.md", "Why?", "B")],
    );
    let widths: Vec<usize> = text
        .lines()
        .map(|l| {
            l.chars()
                .map(|c| if c.len_utf8() == 3 { 2 } else { 1 })
                .sum()
        })
        .collect();
    assert!(widths.windows(2).all(|w| w[0] == w[1]), "{text}");
}
