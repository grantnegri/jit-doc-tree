//! Defects seen on real repositories, each reduced to a small Git checkout and run through the binary.

use std::fs;
use std::path::{Path, PathBuf};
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
            "jit-findings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir_all(&repo.0).unwrap();
        repo.git(&["init", "-q"]);
        for (path, text) in files {
            repo.write(path, text);
        }
        repo.git(&["add", "-A", "--force"]);
        repo
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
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

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(args)
            .arg("--repo")
            .arg(&self.0)
            .output()
            .unwrap()
    }

    fn validate(&self) -> String {
        text(&self.run(&["validate"]))
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn exists(repo: &Repo, path: &str) -> bool {
    Path::new(&repo.0).join(path).exists()
}

/// Documents large enough, in number and title, that an index page is cheaper than one row each.
fn many(folder: &str) -> Vec<(String, String)> {
    (0..40)
        .map(|n| {
            (
                format!("{folder}/topic-{n}.md"),
                format!("# How the number {n} subsystem handles retries and timeouts\n\nText.\n"),
            )
        })
        .collect()
}

fn with_many(files: &[(&str, &str)], folder: &str) -> Repo {
    let many = many(folder);
    let mut all = files.to_vec();
    all.extend(many.iter().map(|(p, t)| (p.as_str(), t.as_str())));
    Repo::new(&all)
}

#[test]
fn a_repository_map_is_not_a_route_table() {
    let map = "# A\n\n| Path | Purpose |\n| --- | --- |\n| [src](docs/src.md) | Source |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", map),
        ("docs/src.md", "# S\n"),
        ("docs/orphan.md", "# O\n"),
    ]);
    assert!(
        repo.validate().contains("strict_jit=1,"),
        "{}",
        repo.validate()
    );
    let out = text(&repo.run(&["fix", "--apply"]));
    assert_eq!(repo.read("AGENTS.md"), map, "the map is untouched");
    assert!(out.contains("needs a row: `AGENTS.md`"), "{out}");
}

#[test]
fn natural_question_headers_route_and_unknown_ones_are_reported() {
    for header in [
        "| File | Read when... |",
        "| Your change touches | Read |",
        "| When changing | Rule and required reading |",
    ] {
        let row = if header.starts_with("| File") {
            "| [G](g.md) | Releasing |"
        } else {
            "| Releasing | [G](g.md) |"
        };
        let root = format!("# A\n\n{header}\n| --- | --- |\n{row}\n");
        let out = Repo::new(&[("AGENTS.md", &root), ("g.md", "# G\n")]).validate();
        assert!(out.contains("strict_jit=2,"), "{header}: {out}");
    }
    let out = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Situation | Read |\n| --- | --- |\n| x | [G](g.md) |\n",
        ),
        ("g.md", "# G\n"),
    ])
    .validate();
    assert!(
        out.contains("Note: AGENTS.md:3: the table `| Situation | Read |`"),
        "{out}"
    );
}

#[test]
fn an_unclosed_comment_in_prose_hides_nothing() {
    let guide = "# G\n\n- a field inside '<!--…\n- next\n\n<a id=\"af-007\"></a>\n\n## Later\n\nInside '<!-- x -->'.\n";
    let root = "# A\n\n[G](g.md#af-007) and [L](g.md#later)\n";
    let out = Repo::new(&[("AGENTS.md", root), ("g.md", guide)]).validate();
    assert!(out.contains("active_dead_anchors=0,"), "{out}");
    let hidden = "# G\n\n<!-- hidden\n\n<a id=\"af-007\"></a>\n\n-->\n\n## Later\n";
    let out = Repo::new(&[("AGENTS.md", root), ("g.md", hidden)]).validate();
    assert!(
        out.contains("active_dead_anchors=1,"),
        "a block comment still hides: {out}"
    );
}

#[test]
fn emphasis_slugs_match_github_and_case_differences_are_notes() {
    let out = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n[a](g.md#emphasis-here) [b](g.md#snake_case_name) [c](g.md#Mixed-Case)\n",
        ),
        (
            "g.md",
            "# G\n\n## _Emphasis_ here\n\n## snake_case_name\n\n## Mixed Case\n",
        ),
    ])
    .validate();
    assert!(out.contains("active_dead_anchors=0,"), "{out}");
    assert!(out.contains("`g.md#Mixed-Case` matches"), "{out}");
    assert_eq!(out.matches("Note:").count(), 1, "{out}");
}

#[test]
fn folder_globs_match_and_dead_patterns_are_reported() {
    let out = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("x/fixtures/a.md", "# F\n"),
        ("a/one/b/c.md", "# F\n"),
        (
            ".jit-doc-tree.toml",
            "exclude_prefixes = [\"**/fixtures/\", \"a/*/b/\", \"gone/\"]\n",
        ),
    ])
    .validate();
    assert!(out.contains("docs=1/1,"), "{out}");
    assert!(
        out.contains("exclude_prefixes: `gone/` matches no tracked file"),
        "{out}"
    );
    assert_eq!(out.matches("Note:").count(), 1, "{out}");
}

#[test]
fn imports_resolve_parents_and_escapes_are_dead_links() {
    let out = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (
            "pkg/sub/CLAUDE.md",
            "# C\n\nFollow @../shared.md, ask @someone.md, and see @../../../AGENTS.md first.\n",
        ),
        ("pkg/shared.md", "# S\n"),
        ("QWEN.md", "# Q\n"),
    ])
    .validate();
    assert!(
        out.contains("orphans=0,"),
        "imports and QWEN.md are loaded: {out}"
    );
    assert!(out.contains("active_dead_links=1,"), "{out}");
    assert!(
        out.contains("pkg/sub/CLAUDE.md:3 `@../../../AGENTS.md`"),
        "{out}"
    );
}

#[test]
fn an_orphan_named_in_code_says_where() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\nSee `docs/map.md`.\n"),
        ("docs/map.md", "# M\n"),
    ]);
    let out = repo.run(&["validate"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("docs/map.md -> suggest `AGENTS.md` (named in code at AGENTS.md:3"),
        "{stdout}"
    );
    let json = repo.run(&["validate", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout);
    assert!(
        stdout.trim_end().ends_with('}'),
        "JSON stays alone on stdout: {stdout}"
    );
}

/// `fix --apply` in the folder-mirror batch mode, which the command line reaches through its explicit flag.
fn batch_fix(repo: &Repo) -> String {
    let options = jit_doc_tree::fix::FixOptions {
        folder_indexes: true,
        ..Default::default()
    };
    let outcome =
        jit_doc_tree::fix::run_fix_with(&repo.0, "AGENTS.md", None, &[], None, true, &options)
            .unwrap();
    jit_doc_tree::fix::render_outcome(&outcome).stdout
}

#[test]
#[allow(clippy::type_complexity)]
fn fix_creates_an_index_only_where_it_may() {
    let root = ("AGENTS.md", "# A\n");
    let plain = with_many(&[root], "notes");
    batch_fix(&plain);
    assert!(
        exists(&plain, "notes/DOC-INDEX.md"),
        "the fixture does want an index"
    );

    let refused: [(&str, &[(&str, &str)], &str); 4] = [
        ("ignored", &[(".gitignore", "notes/\n")], "notes"),
        (
            "mintlify",
            &[("docs/docs.json", "{\"navigation\": {}}\n")],
            "docs/notes",
        ),
        ("fumadocs", &[("notes/meta.json", "{}\n")], "notes"),
        (
            "read only",
            &[(".jit-doc-tree.toml", "read_only_files = [\"notes/\"]\n")],
            "notes",
        ),
    ];
    for (case, extra, folder) in refused {
        let mut files = vec![root];
        files.extend(extra);
        let repo = with_many(&files, folder);
        let out = batch_fix(&repo);
        assert!(out.contains("applied"), "{case}: {out}");
        assert!(
            !exists(&repo, &format!("{folder}/DOC-INDEX.md")),
            "{case}: {out}"
        );
        assert!(
            repo.validate().contains("orphans=0,"),
            "{case}: still routed"
        );
    }
}

#[test]
fn fix_leaves_generated_files_and_tool_blocks_alone() {
    let block = "<!-- BEGIN:tool-rules -->\n\n| Task | Read |\n| --- | --- |\n| t | [T](t.md) |\n";
    let generated = "<!-- Generated by build. Do not edit. -->\n# Dev\n\n[D](d.md)\n";
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            &format!(
                "# A\n\n[Dev](docs/README.md)\n\n| Question | Read first |\n| --- | --- |\n\n{block}"
            ),
        ),
        ("t.md", "# T\n"),
        ("docs/README.md", generated),
        ("docs/d.md", "# D\n"),
        ("docs/orphan.md", "# O\n"),
    ]);
    let out = text(&repo.run(&["fix", "--apply"]));
    assert!(out.contains("applied"), "{out}");
    assert_eq!(repo.read("docs/README.md"), generated);
    let root = repo.read("AGENTS.md");
    assert!(
        root.ends_with(block),
        "the unclosed block keeps its text and place: {root}"
    );
    assert!(
        root.contains("(docs/orphan.md)"),
        "the row goes to the root: {root}"
    );
}

#[test]
fn a_bypass_is_not_drafted_for_unrouted_or_already_cheap_documents() {
    let padding = "word ".repeat(9000);
    let fat = format!("# Fat\n\n{padding}\n\n[a](a.md) [b](b.md) [c](c.md)\n");
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| everything | [Fat](fat.md) |\n| branches | [Small](small.md) |\n",
        ),
        ("fat.md", &fat),
        ("small.md", "# Small\n\nAlso [b](b.md).\n"),
        ("a.md", "# A\n"),
        ("b.md", "# B\n"),
        ("c.md", "# C\n"),
        (".jit-doc-tree.toml", "unrouted_files = [\"c.md\"]\n"),
    ]);
    let out = text(&repo.run(&["fix", "--fat-hub-bypasses"]));
    assert!(
        out.contains("a.md") && out.contains("1 routes drafted"),
        "{out}"
    );
}

#[test]
fn preserve_checks_opted_in_files_and_reports_relinks_and_startup_losses() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nNever push to main.\n\nRead [the guide](old.md#a) first.\n",
        ),
        ("old.md", "# O\n\n## A\n"),
        ("new.md", "# N\n\n## B\n"),
        (".claude/docs/git.md", "# Git\n\nUse rebase here.\n"),
    ]);
    repo.git(&["commit", "-qm", "before"]);
    repo.write(
        "AGENTS.md",
        "# A\n\nRead [the guide](new.md#b) first.\n\n[rules](rules.md)\n",
    );
    repo.write("rules.md", "# R\n\nNever push to main.\n");
    repo.write(".claude/docs/git.md", "# Git\n\nUse merge here.\n");
    repo.write(
        ".jit-doc-tree.toml",
        "exclude_prefixes = [\"!.claude/docs/**\"]\n",
    );
    repo.git(&["add", "-A", "--force"]);
    let out = text(&repo.run(&["preserve", "--before", "HEAD"]));
    // The rule moved to a guide that the startup file links to, so it is counted and not listed.
    assert!(
        out.contains(
            "unaccounted=1, relinked=1, deduped=0, left_startup_routed=1, left_startup=0)"
        ),
        "{out}"
    );
    assert!(out.contains("`old.md#a` -> `new.md#b`"), "{out}");
    assert!(out.contains("Left startup, still routed: 1"), "{out}");
    assert!(!out.contains("rules.md:3 Never push to main."), "{out}");
}

#[test]
fn a_partial_config_reports_no_built_in_exclusion_and_skips_excluded_mdx() {
    let out = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("c.md", "# C\n"),
        ("third_party/x.mdx", "# X\n"),
        ("crates/vendor/y.mdx", "# Y\n"),
        (
            ".jit-doc-tree.toml",
            "unrouted_files = [\"c.md\"]\nexclude_prefixes = [\"third_party/\"]\n",
        ),
    ])
    .validate();
    assert!(!out.contains("crates/vendor"), "{out}");
    assert!(!out.contains(".mdx files are not analyzed"), "{out}");
    let out = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("c.md", "# C\n"),
        (".jit-doc-tree.toml", "unrouted_files = [\"c.md\"]\n"),
    ])
    .validate();
    assert!(!out.contains("matches no tracked file"), "{out}");
}

#[test]
fn fix_ignores_tool_delimiters_in_fences_and_prose() {
    let fenced = "# A\n\n[Seen](docs/seen.md)\n\nExample:\n\n```html\n<!-- BEGIN:tool -->\n```\n\n| Question | Read first |\n| --- | --- |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", fenced),
        ("docs/seen.md", "# Seen\n"),
        ("docs/orphan.md", "# O\n"),
    ]);
    let out = text(&repo.run(&["fix", "--apply"]));
    assert!(
        out.contains("applied") && !out.contains("rolled back"),
        "{out}"
    );
    assert!(repo.read("AGENTS.md").contains("(docs/orphan.md)"), "{out}");
    assert!(repo.validate().contains("orphans=0,"), "{out}");

    let prose = "# A\n\n<!-- Begin routing table -->\n\n| Task | Read |\n| --- | --- |\n| t | [T](docs/t.md) |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", prose),
        ("docs/t.md", "# T\n"),
        ("docs/orphan.md", "# O\n"),
    ]);
    repo.run(&["fix", "--apply"]);
    let fixed = repo.read("AGENTS.md");
    assert!(fixed.contains("(docs/orphan.md)"), "{fixed}");
    assert!(!fixed.contains("## More routes"), "{fixed}");
}

#[test]
fn comments_inside_quotes_and_list_items_hide_their_links() {
    let root = "# A\n\n> <!--\n> [Dead](dead.md)\n> -->\n\n- <!--\n\n  [Dead](dead2.md)\n  -->\n";
    let out = Repo::new(&[("AGENTS.md", root)]).validate();
    assert!(out.contains("active_dead_links=0,"), "{out}");
}

#[test]
fn a_case_only_anchor_routes_the_section_it_names() {
    let out = Repo::new(&[
        ("AGENTS.md", "# A\n\n[c](g.md#Mixed-Case)\n"),
        (
            "g.md",
            "# G\n\n## Mixed Case\n\n[child](child.md)\n\n## Other\n",
        ),
        ("child.md", "# C\n"),
    ])
    .validate();
    assert!(out.contains("`g.md#Mixed-Case` matches"), "{out}");
    assert!(out.contains("orphans=0,"), "{out}");
}

#[test]
fn preserve_does_not_report_a_startup_rule_linked_in_place() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\nNever push to main.\n"),
        ("push.md", "# P\n"),
    ]);
    repo.git(&["commit", "-qm", "before"]);
    repo.write("AGENTS.md", "# A\n\nNever [push](push.md) to main.\n");
    repo.git(&["add", "-A", "--force"]);
    let out = text(&repo.run(&["preserve", "--before", "HEAD"]));
    assert!(out.contains("left_startup=0)"), "{out}");
    assert!(!out.contains("Left startup"), "{out}");
}

#[test]
fn a_cheap_route_must_be_readable_through_the_scope_that_reaches_it() {
    let padding = "word ".repeat(9000);
    let fat = format!("# Fat\n\n{padding}\n\n[a](a.md) [b](b.md)\n");
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\n| Task | Read |\n| --- | --- |\n| everything | [Fat](fat.md) |\n| intro | [Small](small.md#intro) |\n",
        ),
        ("fat.md", &fat),
        (
            "small.md",
            "# Small\n\n## Intro\n\nHello.\n\n## Other\n\nAlso [b](b.md).\n",
        ),
        ("a.md", "# A\n"),
        ("b.md", "# B\n"),
    ]);
    let out = text(&repo.run(&["fix", "--fat-hub-bypasses"]));
    assert!(out.contains("2 routes drafted"), "{out}");
}

/// Agents pipe long output into `head`.
#[cfg(unix)]
#[test]
fn a_reader_that_stops_early_is_not_an_error() {
    let repo = Repo::new(&[("AGENTS.md", "# Root\n")]);
    for command in [
        "--help", "validate", "compile", "graph", "report", "fix", "agents",
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .arg(command)
            .arg("--repo")
            .arg(&repo.0)
            .stdout(writer)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{command}: {}", text(&out));
    }
}
