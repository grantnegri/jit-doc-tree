use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use jit_doc_tree::json_min::{JsonValue, parse_json};
use jit_doc_tree::{analyze_repo, analyze_repo_at_rev, render};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("jit-doc-tree-{label}-{pid}-{nanos}-{seq}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let full = root.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).expect("mkdir parent");
    }
    fs::write(&full, content).expect("write file");
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_git_repo(repo: &Path) {
    git(repo, &["init", "--quiet"]);
    git(repo, &["config", "user.name", "Test User"]);
    git(repo, &["config", "user.email", "test@example.com"]);
}

fn commit_all(repo: &Path, msg: &str) -> String {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "--quiet", "-m", msg]);
    git(repo, &["rev-parse", "HEAD"])
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
        .args(args)
        .output()
        .expect("spawn jit-doc-tree")
}

#[test]
fn entry_reports_preserve_read_scopes_and_keep_shared_documents_once() {
    let tmp = TempDir::new("scoped-entries");
    let repo = &tmp.path;
    init_git_repo(repo);
    for (file, text) in [
        ("AGENTS.md", "# Start\n\n[Build](rattle/README.md#build)\n"),
        ("README.md", "# Repo\n\n[Rattle](rattle/README.md)\n"),
        (
            "rattle/README.md",
            "# Rattle\n\n## Build\n\n[Build steps](build.md)\n\n## Background\n\n[Related work](related.md)\n",
        ),
        ("rattle/build.md", "# Build steps\n"),
        (
            "rattle/related.md",
            "# Related work\n\n[Rattle](README.md)\n",
        ),
        (
            "rattle/AGENTS.md",
            "# Local instructions\n\n[Checks](checks.md)\n",
        ),
        ("rattle/checks.md", "# Checks\n"),
        (
            "skills/build/SKILL.md",
            "---\nname: build\ndescription: Build the project\n---\n# Skill\n\n[Checks](../../rattle/checks.md)\n",
        ),
        ("reference.md", "# Reference\n\n[Glossary](glossary.md)\n"),
        ("glossary.md", "# Glossary\n"),
        ("unconnected.md", "# Unconnected\n"),
        ("local.md", "<!-- jit-unrouted -->\n# Local\n"),
        (".jit-doc-tree.toml", "entry_points = [\"reference.md\"]\n"),
    ] {
        write_file(repo, file, text);
    }
    let rev = commit_all(repo, "Scope the baseline build link");
    let bundle = analyze_repo_at_rev(repo, &rev, "AGENTS.md", None).unwrap();
    let coverage = jit_doc_tree::entries::coverage(&bundle.repo);
    assert_eq!(coverage.startup.len(), 3);
    assert_eq!(coverage.other_entry, 7);
    assert_eq!(coverage.intentionally_local, 1);
    assert_eq!(coverage.uncovered, ["unconnected.md"]);
    assert_eq!(
        coverage.memberships["rattle/related.md"],
        ["README.md", "rattle/README.md"]
    );
    assert_eq!(
        coverage.memberships["rattle/checks.md"],
        ["rattle/AGENTS.md", "skills/build/SKILL.md"]
    );
    assert!(!coverage.startup.contains_key("rattle/checks.md"));
    let path = &coverage
        .entries
        .iter()
        .find(|entry| entry.path == "README.md")
        .unwrap()
        .routes(&bundle.repo)["rattle/related.md"];
    assert_eq!(path.hops[0].read_mode.as_str(), "full");
    assert_eq!(
        coverage.startup["rattle/build.md"].hops[0]
            .read_mode
            .as_str(),
        "section#build"
    );
    assert!(path.read_tokens > 0);

    let json = parse_json(&render::render_json(
        &bundle.repo,
        &bundle.compiled,
        &bundle.reduced,
    ))
    .unwrap();
    let entries = json.get("entry_points").unwrap();
    assert_eq!(
        entries
            .get("startup_documents")
            .unwrap()
            .as_arr()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        entries
            .get("reference_cycles")
            .unwrap()
            .as_arr()
            .unwrap()
            .len(),
        1
    );
    let report = render::render_markdown(&bundle.repo, &bundle.compiled, &bundle.reduced);
    assert!(report.contains("7 from another entry"));
    assert!(report.contains("No known route"));
}

#[test]
fn entry_policy_uses_alternate_routes_and_keeps_link_integrity_checks() {
    let tmp = TempDir::new("entry-coverage-policy");
    let repo = &tmp.path;
    init_git_repo(repo);
    write_file(repo, "AGENTS.md", "# Start\n");
    write_file(repo, "docs/README.md", "# Docs\n\n[Guide](guide.md)\n");
    write_file(repo, "docs/guide.md", "# Guide\n");
    let baseline = commit_all(repo, "Owned alternate entry");
    let validate = |rev: &str| {
        run_cli(&[
            "validate",
            "--repo",
            repo.to_str().unwrap(),
            "--rev",
            rev,
            "--json",
        ])
    };
    assert_eq!(validate(&baseline).status.code(), Some(1));

    write_file(repo, ".jit-doc-tree.toml", "coverage = \"entry-points\"\n");
    let ready = commit_all(repo, "Accept folder entry points");
    let output = validate(&ready);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = parse_json(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    assert_eq!(
        json.get("coverage_policy").and_then(JsonValue::as_str),
        Some("entry-points")
    );

    write_file(repo, "docs/guide.md", "# Guide\n\n[Broken](missing.md)\n");
    write_file(repo, "unconnected.md", "# Lonely\n");
    write_file(
        repo,
        ".jit-doc-tree.toml",
        "coverage = \"entry-points\"\nentry_points = [\"absent.md\"]\n",
    );
    let broken = commit_all(repo, "Break integrity and coverage");
    let output = validate(&broken);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    for finding in [
        "No known route: unconnected.md",
        "Active dead link:",
        "Declared entry is outside the inventory: absent.md",
    ] {
        assert!(stderr.contains(finding), "{stderr}");
    }
}

#[test]
fn scoped_read_exposes_the_answer_only_after_the_route_is_repaired() {
    const COMMAND: &str = "deployctl rollback --previous";
    const ROUTER: &str = "# Start\n\n| Task | Read first |\n| --- | --- |\n| Deploy | [Deploy procedure](ops.md#deploy) |\n";
    const ROLLBACK_ROUTE: &str = "| Roll back | [Rollback procedure](ops.md#rollback) |\n";
    const GUIDE: &str = "# Ops\n\n## Deploy\n\nRun `deployctl apply`.\n\n## Rollback\n\nRead the [rollback command](rollback.md).\n";
    let repo = TempDir::new("scoped-read-example");
    init_git_repo(&repo.path);
    write_file(&repo.path, "AGENTS.md", ROUTER);
    write_file(&repo.path, "ops.md", GUIDE);
    write_file(
        &repo.path,
        "rollback.md",
        &format!("# Rollback command\n\n`{COMMAND}`\n"),
    );
    write_file(&repo.path, "src/.keep", "");
    let before = commit_all(&repo.path, "Route to the deploy section");

    let compile = |revision: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"));
        command.current_dir(repo.path.join("src")).arg("compile");
        if let Some(revision) = revision {
            command.args(["--rev", revision]);
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let graph = parse_json(&String::from_utf8(result.stdout).unwrap()).unwrap();
        graph
            .get("nodes")
            .unwrap()
            .as_arr()
            .unwrap()
            .iter()
            .find(|node| node.get("path").and_then(JsonValue::as_str) == Some("rollback.md"))
            .expect("rendered rollback node")
            .clone()
    };
    assert_eq!(
        compile(None).get("reachable"),
        Some(&JsonValue::Bool(false))
    );
    assert_eq!(
        compile(Some(&before)).get("reachable"),
        Some(&JsonValue::Bool(false))
    );

    write_file(
        &repo.path,
        "AGENTS.md",
        &format!("{ROUTER}{ROLLBACK_ROUTE}"),
    );
    let after = commit_all(&repo.path, "Route rollback to the owning section");
    let node = compile(Some(&after));
    assert_eq!(node.get("reachable"), Some(&JsonValue::Bool(true)));
    let hops = node.get("hops").unwrap().as_arr().unwrap();
    assert_eq!(hops.len(), 2);
    assert_eq!(
        hops[0].get("to").and_then(JsonValue::as_str),
        Some("ops.md")
    );
    assert_eq!(
        hops[0].get("mode").and_then(JsonValue::as_str),
        Some("section#rollback")
    );
    assert_eq!(
        hops[1].get("to").and_then(JsonValue::as_str),
        Some("rollback.md")
    );

    // Read the declared fixture ranges independently of the analyzer's Markdown tokenizer.
    let guide = fs::read_to_string(repo.path.join("ops.md")).unwrap();
    let (_title, sections) = guide.split_once("## Deploy").unwrap();
    let (deploy_text, rollback_text) = sections.split_once("## Rollback").unwrap();
    let deploy_slice = format!("## Deploy{deploy_text}");
    let rollback_slice = format!("## Rollback{rollback_text}");
    let answer = fs::read_to_string(repo.path.join("rollback.md")).unwrap();
    assert!(!deploy_slice.contains("rollback.md"));
    assert!(rollback_slice.contains("(rollback.md)"));
    assert!(answer.contains(COMMAND));
    println!(
        "Before, {} bytes delivered\nAGENTS.md\n{ROUTER}ops.md#deploy\n{deploy_slice}",
        ROUTER.len() + deploy_slice.len()
    );
    println!(
        "After, {} bytes delivered\nAGENTS.md\n{ROUTER}{ROLLBACK_ROUTE}ops.md#rollback\n{rollback_slice}rollback.md\n{answer}",
        ROUTER.len() + ROLLBACK_ROUTE.len() + rollback_slice.len() + answer.len()
    );
}

#[test]
fn rev_validates_committed_tree_when_worktree_deletes_files_or_breaks_anchors_and_in_bare_clone() {
    let tmp = TempDir::new("rev-clean-vs-dirty");
    let repo = tmp.path.join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_git_repo(&repo);

    write_file(&repo, ".gitignore", "/.local/\n");
    write_file(
        &repo,
        ".jit-doc-tree.toml",
        concat!(
            "[[manifest]]\n",
            "path = \"staff/directory.json\"\n",
            "source_doc = \"staff/docs/README.md\"\n",
            "name_field = \"name\"\n",
            "group_field = \"department\"\n",
            "guard_key = \"staff.role\"\n",
            "template_target = \"staff/docs/memory/{id}.md\"\n",
            "targets_field = \"authorities\"\n",
            "validate_targets = false\n\n",
            "[[manifest]]\n",
            "path = \"research/docs/findings.json\"\n",
            "source_doc = \"research/docs/README.md\"\n",
            "topic_field = \"topic\"\n",
            "topic_default = \"research\"\n",
            "topic_guard_key = \"finding.topic\"\n",
            "guard_key = \"finding.id\"\n",
            "question_field = \"question\"\n",
            "targets_field = \"evidence\"\n",
            "target_prefix = \"research/\"\n",
            "validate_targets = true\n",
        ),
    );
    write_file(&repo, ".local/work/receipt.json", "{\"ok\":true}\n");
    write_file(&repo, "scripts/check.py", "print('ok')\n");
    write_file(&repo, "src/engine.ts", "export const ok = true;\n");
    write_file(&repo, "crates/core/src/lib.rs", "pub fn ok() {}\n");
    write_file(
        &repo,
        "AGENTS.md",
        concat!(
            "# Root\n\n",
            "Code targets: [py](scripts/check.py), [ts](src/engine.ts), [rs](crates/core/src/lib.rs), and [src dir](src/).\n\n",
            "| Task | Read |\n",
            "|---|---|\n",
            "| Docs | [Index](docs/index.md#routes) |\n",
            "| Staff | [Staff](staff/docs/README.md) |\n",
            "| Research | [Research](research/docs/README.md) |\n",
        ),
    );
    write_file(
        &repo,
        "docs/index.md",
        concat!(
            "# Index\n\n",
            "## Routes\n\n",
            "| Task | Read |\n",
            "|---|---|\n",
            "| Guide | [Guide](guide.md#usage) |\n",
        ),
    );
    write_file(
        &repo,
        "docs/guide.md",
        concat!(
            "# Guide\n\n",
            "<!-- jit: target=\"../crates/core/src/lib.rs\" -->\n\n",
            "## Usage\n\n",
            "Local receipt: [receipt](../.local/work/receipt.json).\n",
        ),
    );
    write_file(&repo, "staff/docs/README.md", "# Staff\n");
    write_file(
        &repo,
        "staff/docs/memory/engineering_lead.md",
        "# Lead memory\n",
    );
    write_file(
        &repo,
        "staff/directory.json",
        r#"[{"id":"engineering_lead","name":"Alex","department":"Engineering","authorities":["docs/guide.md"]}]"#,
    );
    write_file(&repo, "research/docs/README.md", "# Research\n");
    write_file(
        &repo,
        "research/docs/study.md",
        "# Study\n\n## Findings\n\nVerified.\n",
    );
    write_file(
        &repo,
        "research/docs/findings.json",
        r#"[{"id":"f1","topic":"sim","question":"Does it hold?","evidence":["docs/study.md#findings"]}]"#,
    );

    let good_sha = commit_all(&repo, "valid doc tree");

    write_file(
        &repo,
        ".agents/skills/ws-helper/SKILL.md",
        "---\nname: ws-helper\ndescription: \"Workspace helper skill.\"\n---\n\n# Helper\n\nRuns [script](scripts/run.sh).\n",
    );
    write_file(
        &repo,
        ".agents/skills/ws-helper/scripts/run.sh",
        "#!/bin/sh\n",
    );
    let skills_sha = commit_all(&repo, "add workspace skill");

    // Checkout good_sha first to compare clean disk vs `--rev` without skills.
    git(&repo, &["checkout", "--quiet", &good_sha]);
    write_file(&repo, ".local/work/receipt.json", "{\"ok\":true}\n");

    let repo_str = repo.to_str().unwrap();
    let baseline_disk = run_cli(&["validate", "--repo", repo_str, "--root", "AGENTS.md"]);
    assert!(
        baseline_disk.status.success(),
        "disk validate failed: {}",
        String::from_utf8_lossy(&baseline_disk.stderr)
    );
    let baseline_rev = run_cli(&[
        "validate",
        "--repo",
        repo_str,
        "--rev",
        &good_sha,
        "--root",
        "AGENTS.md",
    ]);
    assert!(
        baseline_rev.status.success(),
        "rev validate failed: {}",
        String::from_utf8_lossy(&baseline_rev.stderr)
    );
    assert_eq!(baseline_disk.stdout, baseline_rev.stdout);

    // Checkout skills_sha and verify `--skills-dir` parity between disk and `--rev`.
    git(&repo, &["checkout", "--quiet", &skills_sha]);
    let ws_skills_dir = repo.join(".agents/skills");
    let ws_skills_str = ws_skills_dir.to_str().unwrap();
    let baseline_skills_disk = run_cli(&[
        "validate",
        "--repo",
        repo_str,
        "--root",
        "AGENTS.md",
        "--skills-dir",
        ws_skills_str,
    ]);
    let baseline_skills_rev = run_cli(&[
        "validate",
        "--repo",
        repo_str,
        "--rev",
        &skills_sha,
        "--root",
        "AGENTS.md",
        "--skills-dir",
        ws_skills_str,
    ]);
    assert!(
        baseline_skills_disk.status.success(),
        "skills disk failed: {}",
        String::from_utf8_lossy(&baseline_skills_disk.stderr)
    );
    assert!(
        baseline_skills_rev.status.success(),
        "skills rev failed: {}",
        String::from_utf8_lossy(&baseline_skills_rev.stderr)
    );
    assert_eq!(baseline_skills_disk.stdout, baseline_skills_rev.stdout);

    // Mutate and delete working-tree files, break anchors, and stage an untracked orphan in the index.
    git(&repo, &["checkout", "--quiet", &good_sha]);
    fs::remove_file(repo.join("scripts/check.py")).unwrap();
    fs::remove_dir_all(repo.join("src")).unwrap();
    fs::remove_dir_all(repo.join("crates")).unwrap();
    fs::remove_dir_all(repo.join(".local")).unwrap();
    fs::remove_file(repo.join("staff/directory.json")).unwrap();
    fs::remove_file(repo.join("research/docs/findings.json")).unwrap();
    fs::remove_file(repo.join(".jit-doc-tree.toml")).unwrap();
    write_file(
        &repo,
        "docs/guide.md",
        "# Guide\n\n## Renamed Anchor\n\nBroken [target](nope.md).\n",
    );
    write_file(&repo, "docs/staged_orphan.md", "# Staged orphan\n");
    git(&repo, &["add", "docs/staged_orphan.md"]);

    // Disk mode must now fail on the broken working tree and staged orphan.
    let dirty_disk = run_cli(&["validate", "--repo", repo_str, "--root", "AGENTS.md"]);
    assert_eq!(dirty_disk.status.code(), Some(1));

    // `--rev` must ignore every working-tree deletion, broken edit, and staged index file.
    for rev_spec in [good_sha.as_str(), "HEAD"] {
        let rev_out = run_cli(&[
            "validate",
            "--repo",
            repo_str,
            "--rev",
            rev_spec,
            "--root",
            "AGENTS.md",
        ]);
        assert!(
            rev_out.status.success(),
            "--rev {rev_spec} failed on dirty worktree: {}",
            String::from_utf8_lossy(&rev_out.stderr)
        );
        assert_eq!(rev_out.stdout, baseline_disk.stdout);
    }

    // `--rev skills_sha` with `--skills-dir` still reads `.agents/skills` from the committed revision
    // even though `.agents` does not exist on disk at `good_sha`!
    assert!(!ws_skills_dir.exists());
    let dirty_skills_rev = run_cli(&[
        "validate",
        "--repo",
        repo_str,
        "--rev",
        &skills_sha,
        "--root",
        "AGENTS.md",
        "--skills-dir",
        ws_skills_str,
    ]);
    assert!(
        dirty_skills_rev.status.success(),
        "--rev --skills-dir failed when .agents absent on disk: {}",
        String::from_utf8_lossy(&dirty_skills_rev.stderr)
    );
    assert_eq!(dirty_skills_rev.stdout, baseline_skills_rev.stdout);

    // Bare clone (zero working tree on disk) must also validate identically at `--rev`.
    let bare = tmp.path.join("bare.git");
    let clone_status = Command::new("git")
        .args([
            "clone",
            "--quiet",
            "--bare",
            repo_str,
            bare.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(clone_status.success());
    let bare_out = run_cli(&[
        "validate",
        "--repo",
        bare.to_str().unwrap(),
        "--rev",
        &good_sha,
        "--root",
        "AGENTS.md",
    ]);
    assert!(
        bare_out.status.success(),
        "bare --rev failed: {}",
        String::from_utf8_lossy(&bare_out.stderr)
    );
    assert_eq!(bare_out.stdout, baseline_disk.stdout);
}

#[test]
fn rev_catches_broken_commit_even_when_working_tree_fixes_it_on_disk() {
    let tmp = TempDir::new("rev-broken-commit");
    let repo = tmp.path.clone();
    init_git_repo(&repo);

    write_file(
        &repo,
        ".jit-doc-tree.toml",
        concat!(
            "[[manifest]]\n",
            "path = \"research/docs/findings.json\"\n",
            "source_doc = \"research/docs/README.md\"\n",
            "targets_field = \"evidence\"\n",
            "target_prefix = \"research/\"\n",
            "validate_targets = true\n",
        ),
    );
    write_file(
        &repo,
        "AGENTS.md",
        concat!(
            "# Root\n\n",
            "Code: [missing rs](src/missing.rs) and [missing py](scripts/missing.py).\n\n",
            "| Task | Read |\n",
            "|---|---|\n",
            "| Broken doc | [Missing](docs/missing.md) |\n",
            "| Broken anchor | [Guide](docs/guide.md#absent-section) |\n",
            "| Research | [Research](research/docs/README.md) |\n",
        ),
    );
    write_file(&repo, "docs/guide.md", "# Guide\n\n## Present\n\nText.\n");
    write_file(&repo, "research/docs/README.md", "# Research\n");
    write_file(
        &repo,
        "research/docs/findings.json",
        r#"[{"id":"bad","topic":"sim","question":"Broken?","evidence":["docs/missing_evidence.md","docs/guide.md#also-missing"]}]"#,
    );

    let broken_sha = commit_all(&repo, "broken links and anchors");

    // Fix everything in the working tree (and stage new `.md` files so `git ls-files` sees them on disk).
    write_file(&repo, "src/missing.rs", "pub fn fixed() {}\n");
    write_file(&repo, "scripts/missing.py", "FIXED = True\n");
    write_file(&repo, "docs/missing.md", "# Fixed Doc\n");
    write_file(
        &repo,
        "docs/guide.md",
        "# Guide\n\n## Present\n\n## Absent Section\n\nFixed.\n",
    );
    write_file(
        &repo,
        "research/docs/findings.json",
        r#"[{"id":"bad","topic":"sim","question":"Fixed","evidence":[]}]"#,
    );
    git(&repo, &["add", "--intent-to-add", "."]);

    let repo_str = repo.to_str().unwrap();
    let disk_fixed = run_cli(&["validate", "--repo", repo_str, "--root", "AGENTS.md"]);
    assert!(
        disk_fixed.status.success(),
        "expected fixed working tree to pass disk validate, got: {}{}",
        String::from_utf8_lossy(&disk_fixed.stdout),
        String::from_utf8_lossy(&disk_fixed.stderr)
    );

    let rev_broken = run_cli(&[
        "validate",
        "--repo",
        repo_str,
        "--rev",
        &broken_sha,
        "--root",
        "AGENTS.md",
    ]);
    assert_eq!(rev_broken.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&rev_broken.stdout);
    assert!(stdout.starts_with("validate: FAIL"), "stdout={stdout}");
    assert!(stdout.contains("src/missing.rs"), "stdout={stdout}");
    assert!(stdout.contains("scripts/missing.py"), "stdout={stdout}");
    assert!(stdout.contains("docs/missing.md"), "stdout={stdout}");
    assert!(
        stdout.contains("docs/guide.md#absent-section"),
        "stdout={stdout}"
    );
    assert!(
        stdout.contains("research/docs/missing_evidence.md"),
        "stdout={stdout}"
    );
}

#[test]
fn vendored_markdown_and_tracked_symlinks_behave_identically_between_disk_and_rev() {
    let tmp = TempDir::new("rev-vendor-symlinks");
    let repo = tmp.path.clone();
    init_git_repo(&repo);

    // Vendored crate Markdown with broken links inside `crates/vendor/` (must be excluded from doc nodes,
    // while explicit links from active docs to existing vendored files succeed).
    write_file(
        &repo,
        "crates/vendor/third_party/README.md",
        "# Vendored\n\nBroken [upstream link](nope/upstream.md) ignored because vendored.\n",
    );
    write_file(
        &repo,
        "crates/vendor/third_party/src/lib.rs",
        "pub struct Dep;\n",
    );

    // Real targets for tracked file symlink and tracked directory symlink.
    write_file(&repo, "staff/tools/cli.py", "#!/usr/bin/env python3\n");
    write_file(
        &repo,
        "research/docs/evidence/study-a/README.md",
        "# Study A\n\n## Summary\n\nEvidence details.\n",
    );
    write_file(
        &repo,
        "research/docs/evidence/study-a/guard.json",
        "{\"ok\":true}\n",
    );

    // Create tracked relative symlinks (`120000` in Git):
    // 1. Root file symlink `repo-cli -> staff/tools/cli.py`
    symlink("staff/tools/cli.py", repo.join("repo-cli")).unwrap();
    // 2. Directory symlink `app/docs/evidence/study-a -> ../../../research/docs/evidence/study-a`
    fs::create_dir_all(repo.join("app/docs/evidence")).unwrap();
    symlink(
        "../../../research/docs/evidence/study-a",
        repo.join("app/docs/evidence/study-a"),
    )
    .unwrap();

    write_file(
        &repo,
        "AGENTS.md",
        concat!(
            "# Root\n\n",
            "Links: [cli](repo-cli), [vendor readme](crates/vendor/third_party/README.md), [vendor code](crates/vendor/third_party/src/lib.rs).\n\n",
            "| Task | Read |\n",
            "|---|---|\n",
            "| App | [App](app/docs/README.md) |\n",
        ),
    );
    write_file(
        &repo,
        "app/docs/README.md",
        concat!(
            "# App\n\n",
            "| Task | Read |\n",
            "|---|---|\n",
            "| Study via symlink | [Study](evidence/study-a/README.md#summary) |\n\n",
            "Guard file via symlink: [guard](evidence/study-a/guard.json) and [symlink dir](evidence/study-a).\n",
        ),
    );

    let sha1 = commit_all(&repo, "vendored crates and tracked symlinks");

    let disk_bundle = analyze_repo(&repo, "AGENTS.md", None).expect("disk analyze");
    let rev_bundle = analyze_repo_at_rev(&repo, &sha1, "AGENTS.md", None).expect("rev analyze");
    assert_eq!(disk_bundle.reduced.metrics.total_docs, 3);
    assert_eq!(disk_bundle.reduced.metrics.orphan_docs, 0);
    assert_eq!(disk_bundle.reduced.metrics.active_dead_links, 0);
    assert_eq!(disk_bundle.reduced.metrics.active_dead_anchors, 0);

    let disk_json = render::render_json(
        &disk_bundle.repo,
        &disk_bundle.compiled,
        &disk_bundle.reduced,
    );
    let rev_json = render::render_json(&rev_bundle.repo, &rev_bundle.compiled, &rev_bundle.reduced);
    assert_eq!(disk_json, rev_json);

    // Also add a dangling symlink and a missing vendored file link in a second commit; both modes must flag both identically.
    symlink("scripts/does_not_exist.py", repo.join("dangling_tool")).unwrap();
    write_file(
        &repo,
        "AGENTS.md",
        concat!(
            "# Root\n\n",
            "Broken: [dangling](dangling_tool) and [missing vendor](crates/vendor/third_party/MISSING.rs).\n\n",
            "| Task | Read |\n",
            "|---|---|\n",
            "| App | [App](app/docs/README.md) |\n",
        ),
    );
    let sha2 = commit_all(&repo, "dangling symlink and missing vendor file");

    let disk_bad = analyze_repo(&repo, "AGENTS.md", None).unwrap();
    let rev_bad = analyze_repo_at_rev(&repo, &sha2, "AGENTS.md", None).unwrap();
    assert_eq!(disk_bad.repo.dead_links.len(), 2);
    assert_eq!(disk_bad.repo.dead_links, rev_bad.repo.dead_links);

    // Even with `sha2` checked out, `--rev sha1` still passes cleanly!
    let rev_sha1_still_clean = analyze_repo_at_rev(&repo, &sha1, "AGENTS.md", None).unwrap();
    assert!(rev_sha1_still_clean.repo.dead_links.is_empty());
}

#[test]
fn rev_rejects_leading_dash_option_injection_empty_and_invalid_revisions() {
    let tmp = TempDir::new("rev-reject-bad");
    let repo = tmp.path.clone();
    init_git_repo(&repo);
    write_file(&repo, "AGENTS.md", "# Root\n");
    let _sha = commit_all(&repo, "init");
    let repo_str = repo.to_str().unwrap();

    for bad_rev in [
        "-n",
        "--help",
        "--all",
        "--output=/tmp/evil",
        "",
        "nonexistent-ref-12345",
        "HEAD:AGENTS.md", // blob SHA, not a commit/tree
    ] {
        let out = run_cli(&[
            "validate",
            "--repo",
            repo_str,
            "--rev",
            bad_rev,
            "--root",
            "AGENTS.md",
        ]);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for bad --rev `{bad_rev}`, got {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(analyze_repo_at_rev(&repo, bad_rev, "AGENTS.md", None).is_err());
    }

    let eq_injection = run_cli(&[
        "validate",
        "--repo",
        repo_str,
        "--rev=--upload-pack=evil",
        "--root",
        "AGENTS.md",
    ]);
    assert_eq!(eq_injection.status.code(), Some(2));
}

#[test]
fn preserve_reports_newly_excluded_files_and_catches_deletions_behind_exclude_prefixes() {
    let tmp = TempDir::new("preserve-before-config");
    let repo = tmp.path.clone();
    init_git_repo(&repo);
    write_file(&repo, "AGENTS.md", "# Start\n");
    write_file(
        &repo,
        "i18n/zh/guide.md",
        "# Chinese guide\n\nKeep translation rule.\n",
    );
    write_file(
        &repo,
        "legacy/old.md",
        "# Legacy\n\nOld deployment step 9.\n",
    );
    let before = commit_all(&repo, "before");

    // Step 1 adds exclude_prefixes for untouched `i18n/` and untouched `legacy/`: both still exist,
    // so `preserve` passes while reporting how many present docs were excluded.
    write_file(
        &repo,
        ".jit-doc-tree.toml",
        "exclude_prefixes = [\"i18n/\", \"legacy/\"]\n",
    );
    let repo_str = repo.to_str().unwrap();
    let pass_out = run_cli(&["preserve", "--repo", repo_str, "--before", &before]);
    let pass_stdout = String::from_utf8_lossy(&pass_out.stdout);
    assert!(
        pass_out.status.success(),
        "expected preserve PASS when excluded files remain on disk, got:\n{pass_stdout}\n{}",
        String::from_utf8_lossy(&pass_out.stderr)
    );
    assert!(
        pass_stdout
            .contains("2 files still present (their statements were not checked), 0 deleted"),
        "{pass_stdout}"
    );

    // Deleting `legacy/old.md` after adding it to `exclude_prefixes` must still be caught by `preserve`.
    fs::remove_file(repo.join("legacy/old.md")).unwrap();
    let fail_out = run_cli(&["preserve", "--repo", repo_str, "--before", &before]);
    let fail_stdout = String::from_utf8_lossy(&fail_out.stdout);
    assert_eq!(fail_out.status.code(), Some(1), "{fail_stdout}");
    assert!(
        fail_stdout.contains("Old deployment step 9"),
        "{fail_stdout}"
    );
    assert!(
        fail_stdout.contains("1 files still present (their statements were not checked), 1 deleted files (checked above)"),
        "{fail_stdout}"
    );
    assert!(
        fail_stdout.contains("deleted under exclude_prefixes: legacy/old.md"),
        "{fail_stdout}"
    );
}
