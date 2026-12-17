//! Defects seen on real repositories, each reduced to a small Git checkout and run through the binary.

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
            "jit-run35-{}-{}",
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

    fn symlink(&self, link: &str, target: &str) {
        let link = self.0.join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// Commit what is staged, then stage every later change.
    fn commit(&self) {
        self.git(&["commit", "-q", "-m", "before"]);
    }

    fn stage(&self) {
        self.git(&["add", "-A", "--force"]);
    }

    fn preserve(&self, ledger: &str) -> (bool, String) {
        let path = self.0.join(".ledger.txt");
        fs::write(&path, ledger).unwrap();
        let out = self.run(&[
            "preserve",
            "--before",
            "HEAD",
            "--ledger",
            path.to_str().unwrap(),
        ]);
        (out.status.success(), text(&out))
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

fn startup(extra: &str) -> String {
    format!("# A\n\n| Question | Read |\n| --- | --- |\n| How do I x? | [X](x.md) |\n{extra}")
}

#[test]
fn footnotes_are_not_link_references() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            &startup(
                "\nSetup works on Linux[^restore] and `[^code]` stays text.\n\n[^restore]: On Linux X11 the window needs focus.\n[^2]: See the manual.\n",
            ),
        ),
        (
            "x.md",
            "# X\n\nNote[^a] here.\n\n[^a]: A footnote with `[link](missing.md)` in code.\n",
        ),
    ]);
    let out = repo.validate();
    assert!(out.contains("validate: PASS"), "{out}");
    assert!(out.contains("active_dead_links=0"), "{out}");
}

#[test]
fn real_reference_links_still_resolve_next_to_footnotes() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            &startup("\nSee [the guide][g] and a note[^n].\n\n[g]: missing.md\n[^n]: a note\n"),
        ),
        ("x.md", "# X\n"),
    ]);
    let out = repo.validate();
    assert!(out.contains("validate: FAIL"), "{out}");
    assert!(out.contains("missing.md"), "{out}");
    assert!(!out.contains("restore"), "{out}");
}

fn notes(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.starts_with("Note:")).collect()
}

#[test]
fn a_table_of_documents_that_is_not_read_as_routes_prints_one_note() {
    let tables = [
        "| Guide | What you'll learn |\n| --- | --- |\n| [X](x.md) | Things |\n| [Y](y.md) | More |\n",
        "| Topic | Notes |\n| --- | --- |\n| Things | `y.md` |\n| More | `x.md` |\n",
        "| 问题 | 阅读 |\n| --- | --- |\n| 如何 | [Y](y.md) |\n",
        "| Start here | Why |\n| --- | --- |\n| [Y](y.md) | First |\n",
        "| Your task | Read in order | Evidence |\n| --- | --- | --- |\n| Ship | [Y](y.md) | A test |\n",
    ];
    for table in tables {
        let repo = Repo::new(&[
            ("AGENTS.md", &format!("# A\n\n[X](x.md)\n\n{table}\n")),
            ("x.md", "# X\n"),
            ("y.md", "# Y\n"),
        ]);
        let out = repo.validate();
        let found = notes(&out);
        assert_eq!(found.len(), 1, "{table}\n{out}");
        assert!(found[0].contains("AGENTS.md:5:"), "{}", found[0]);
        assert!(
            found[0].contains(table.lines().next().unwrap().trim()),
            "{}",
            found[0]
        );
    }
}

#[test]
fn tables_that_route_or_hold_no_documents_stay_quiet() {
    let quiet = [
        "| Question | Read |\n| --- | --- |\n| Why? | [Y](y.md) |\n",
        "| Flag | Meaning |\n| --- | --- |\n| `-v` | Verbose |\n| `y` | Not a document |\n",
        "| Guide | Notes |\n| --- | --- |\n| [Source](src/lib.rs) | Code, not a document |\n",
    ];
    for table in quiet {
        let repo = Repo::new(&[
            ("AGENTS.md", &format!("# A\n\n[X](x.md)\n\n{table}\n")),
            ("x.md", "# X\n"),
            ("y.md", "# Y\n"),
            ("src/lib.rs", "// code\n"),
        ]);
        let out = repo.validate();
        assert!(
            notes(&out)
                .iter()
                .all(|n| !n.contains("not read as routes")),
            "{table}\n{out}"
        );
    }
    // A guide that is not a startup file or hub may hold any table.
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\n[X](x.md)\n"),
        (
            "x.md",
            "# X\n\n| Guide | Notes |\n| --- | --- |\n| [Y](y.md) | A |\n",
        ),
        ("y.md", "# Y\n"),
    ]);
    let out = repo.validate();
    assert!(
        notes(&out)
            .iter()
            .all(|n| !n.contains("not read as routes")),
        "{out}"
    );
}

fn field(report: &str, name: &str) -> usize {
    let at = report
        .find(&format!("{name}="))
        .unwrap_or_else(|| panic!("{name} in {report}"));
    report[at + name.len() + 1..]
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn a_file_replaced_by_a_symlink_to_a_kept_file_is_kept() {
    let rules = "# Rules\n\nNever push on Friday.\n\nRun `make check` first.\n";
    let repo = Repo::new(&[("AGENTS.md", rules), ("CLAUDE.md", rules)]);
    repo.commit();
    fs::remove_file(repo.0.join("CLAUDE.md")).unwrap();
    repo.symlink("CLAUDE.md", "AGENTS.md");
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(ok, "{out}");
    assert!(out.contains("preserve: PASS"), "{out}");
    assert_eq!(field(&out, "unaccounted"), 0, "{out}");

    // A second file that held different rules is not covered by the link.
    let repo = Repo::new(&[
        ("AGENTS.md", rules),
        (
            "CLAUDE.md",
            "# Rules\n\nNever push on Friday.\n\nOnly Claude reads this.\n",
        ),
    ]);
    repo.commit();
    fs::remove_file(repo.0.join("CLAUDE.md")).unwrap();
    repo.symlink("CLAUDE.md", "AGENTS.md");
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(!ok && out.contains("Only Claude reads this"), "{out}");
    assert!(!out.contains("Never push on Friday.\n"), "{out}");
}

#[test]
fn a_symlinked_client_file_is_one_document_with_its_target() {
    let rules = "# A\n\n| Question | Read |\n| --- | --- |\n| How? | [G](docs/g.md) |\n";
    let repo = Repo::new(&[
        ("AGENTS.md", rules),
        ("docs/g.md", "# G\n\n[Other](other.md)\n"),
        ("docs/other.md", "# O\n\n[G](g.md)\n"),
    ]);
    repo.symlink("CLAUDE.md", "AGENTS.md");
    repo.symlink("CONTRIBUTING.md", "docs/g.md");
    repo.git(&["add", "-A", "--force"]);
    let out = repo.validate();
    assert!(out.contains("validate: PASS (docs=3/3,"), "{out}");
    assert!(
        out.contains("startup_bytes=") && out.contains("orphans=0"),
        "{out}"
    );
    assert!(
        out.contains("Note: CLAUDE.md is a symlink to AGENTS.md"),
        "{out}"
    );
    assert!(
        out.contains("Note: CONTRIBUTING.md is a symlink to docs/g.md"),
        "{out}"
    );
}

#[test]
fn a_symlink_that_is_the_root_stands_for_its_target() {
    let repo = Repo::new(&[
        (
            "CLAUDE.md",
            "# A\n\n| Question | Read |\n| --- | --- |\n| How? | [G](g.md) |\n",
        ),
        ("g.md", "# G\n"),
    ]);
    repo.symlink("AGENTS.md", "CLAUDE.md");
    repo.git(&["add", "-A", "--force"]);
    let out = repo.validate();
    assert!(out.contains("validate: PASS (docs=2/2,"), "{out}");
    // An oversized pair is one finding.
    let big = format!(
        "# A\n\n| Question | Read |\n| --- | --- |\n| How? | [G](g.md) |\n\n{}\n",
        "word ".repeat(6000)
    );
    let repo = Repo::new(&[("CLAUDE.md", &big), ("g.md", "# G\n")]);
    repo.symlink("AGENTS.md", "CLAUDE.md");
    repo.git(&["add", "-A", "--force"]);
    let out = repo.validate();
    assert_eq!(out.matches("Instruction file exceeds").count(), 1, "{out}");
}

#[test]
fn preserve_reads_reflowed_commands_and_path_links_as_the_same_statement() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nStart it with `docker run -it img` now.\n\nSee `docs/a.md` first.\n",
        ),
        ("docs/a.md", "# A\n"),
    ]);
    repo.commit();
    repo.write(
        "AGENTS.md",
        "# A\n\nStart it now.\n\nSee [docs/a.md](docs/a.md) first.\n",
    );
    repo.write(
        "docs/run.md",
        "# Run\n\n```\ndocker run \\\n  -it img\n```\n\nUse `docker run \\\n  -it img` here.\n",
    );
    repo.stage();
    // The reworded line needs a ledger line; the code span that became a link does not.
    let (ok, out) = repo.preserve("");
    assert!(!ok, "{out}");
    assert_eq!(field(&out, "unaccounted"), 1, "{out}");
    assert_eq!(field(&out, "relinked"), 1, "{out}");
    assert!(out.contains("`(no link)` -> `docs/a.md`"), "{out}");
    let id = out
        .lines()
        .find(|l| l.contains("Start it with"))
        .and_then(|l| l.split_whitespace().next())
        .unwrap()
        .to_string();
    let (ok, out) = repo.preserve(&format!("{id} moved docs/run.md\n"));
    assert!(ok, "{out}");
    // The reflowed command still has to keep every word.
    repo.write(
        "docs/run.md",
        "# Run\n\nUse `docker run \\\n  -d img` here.\n",
    );
    repo.stage();
    let (ok, out) = repo.preserve(&format!("{id} moved docs/run.md\n"));
    assert!(!ok && out.contains("lacks `docker run -it img`"), "{out}");
}

#[test]
fn a_code_span_linked_to_another_file_is_listed_for_review() {
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n\nSee `docs/a.md` first.\n"),
        ("docs/a.md", "# A\n"),
        ("docs/b.md", "# B\n"),
    ]);
    repo.commit();
    repo.write("AGENTS.md", "# A\n\nSee [docs/a.md](docs/b.md) first.\n");
    repo.stage();
    let (_, out) = repo.preserve("");
    assert!(out.contains("`(no link)` -> `docs/b.md`"), "{out}");
}

#[test]
fn a_repeated_statement_is_printed_once_with_its_copies() {
    let repo = Repo::new(&[
        ("a.md", "# A\n\nAlways run the formatter.\n"),
        ("b.md", "# B\n\nAlways run the formatter.\n"),
        ("c.md", "# C\n\nAlways run the formatter.\n"),
        ("AGENTS.md", "# R\n"),
    ]);
    repo.commit();
    for file in ["a.md", "b.md", "c.md"] {
        repo.write(file, "# Gone\n");
    }
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(!ok, "{out}");
    assert_eq!(out.matches("Always run the formatter.").count(), 1, "{out}");
    assert!(out.contains("[3 copies: a.md:3, b.md:3, c.md:3]"), "{out}");
    assert_eq!(field(&out, "unaccounted"), 3, "{out}");
}

#[test]
fn a_duplicate_removed_while_a_copy_stands_elsewhere_is_counted_not_listed() {
    let repo = Repo::new(&[
        ("a.md", "# A\n\nAlways run the formatter.\n"),
        ("b.md", "# B\n\nAlways run the formatter.\n"),
        ("AGENTS.md", "# R\n"),
    ]);
    repo.commit();
    repo.write("a.md", "# A\n");
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(ok, "{out}");
    assert_eq!(field(&out, "deduped"), 1, "{out}");
    assert!(!out.contains("Always run the formatter."), "{out}");
}

#[test]
fn a_duplicate_removed_from_startup_still_reports_leaving_startup() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nAlways run the formatter.\n\nNever force push.\n",
        ),
        ("guide.md", "# G\n\nAlways run the formatter.\n"),
        ("stray.md", "# S\n\nNever force push.\n"),
    ]);
    repo.commit();
    repo.write(
        "AGENTS.md",
        "# A\n\n| Question | Read |\n| --- | --- |\n| Format? | [G](guide.md) |\n",
    );
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(ok, "{out}");
    assert_eq!(field(&out, "deduped"), 2, "{out}");
    assert_eq!(field(&out, "left_startup_routed"), 1, "{out}");
    assert_eq!(field(&out, "left_startup"), 1, "{out}");
    assert!(
        out.contains("AGENTS.md:5 -> stray.md Never force push."),
        "{out}"
    );
    assert!(!out.contains("AGENTS.md:3"), "{out}");

    // Removing the duplicate copy from AGENTS.md while a pre-existing symlink CLAUDE.md -> AGENTS.md
    // points to it still catches the dropped copy instead of double-counting the symlink.
    let sym = Repo::new(&[("AGENTS.md", "# A\n\nRule once.\n\nRule once.\n")]);
    sym.symlink("CLAUDE.md", "AGENTS.md");
    sym.stage();
    sym.commit();
    sym.write("AGENTS.md", "# A\n\nRule once.\n");
    sym.stage();
    let (ok, out) = sym.preserve("");
    assert!(!ok, "{out}");
    assert_eq!(field(&out, "unaccounted"), 1, "{out}");
}

#[test]
fn left_startup_counts_routed_rules_and_lists_the_rest() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nRule routed.\n\nRule stranded.\n\nRule nested.\n\nRule kept.\n",
        ),
        ("guide.md", "# G\n"),
        ("stray.md", "# S\n"),
        ("server/AGENTS.md", "# S\n\nServer rule.\n"),
    ]);
    repo.commit();
    repo.write(
        "AGENTS.md",
        "# A\n\n| Question | Read |\n| --- | --- |\n| How? | [G](guide.md) |\n\nRule kept.\n",
    );
    repo.write("guide.md", "# G\n\nRule routed.\n");
    repo.write("stray.md", "# S\n\nRule stranded.\n");
    repo.write("server/AGENTS.md", "# S\n\nServer rule.\n\nRule nested.\n");
    repo.stage();
    let (_, out) = repo.preserve("");
    assert_eq!(field(&out, "left_startup_routed"), 1, "{out}");
    assert_eq!(field(&out, "left_startup"), 2, "{out}");
    assert!(out.contains("stray.md:3 Rule stranded."), "{out}");
    assert!(
        out.contains("server/AGENTS.md:5 Rule nested."),
        "a rule moved into a nested file has left root startup: {out}"
    );
    assert!(!out.contains("Rule routed."), "{out}");
    assert!(!out.contains("Rule kept."), "{out}");
    // Moving a rule from a nested file up to the root, or leaving it in place, is not leaving startup.
    let repo = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        ("server/AGENTS.md", "# S\n\nServer rule.\n\nOther rule.\n"),
    ]);
    repo.commit();
    repo.write("AGENTS.md", "# A\n\nServer rule.\n");
    repo.write("server/AGENTS.md", "# S\n\nOther rule.\n");
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(ok && field(&out, "left_startup") == 0, "{out}");
    assert_eq!(field(&out, "left_startup_routed"), 0, "{out}");
}

#[test]
fn a_startup_file_that_links_into_a_default_excluded_folder_says_so() {
    let files = [
        (
            "AGENTS.md",
            "# A\n\nSee [git](.claude/docs/git.md) and [pr](.claude/docs/pr.md), and [g](g.md).\n",
        ),
        ("g.md", "# G\n\nSee [git](.claude/docs/git.md).\n"),
        (".claude/docs/git.md", "# Git\n"),
        (".claude/docs/pr.md", "# PR\n"),
    ];
    let out = Repo::new(&files).validate();
    let found = notes(&out);
    assert_eq!(found.len(), 1, "{out}");
    assert!(
        found[0].contains("AGENTS.md links to 2 documents under `.claude/`"),
        "{out}"
    );
    // Two links to the same excluded document count once.
    let same_doc = [
        (
            "AGENTS.md",
            "# A\n\nSee [one](.claude/docs/git.md#a) and [two](.claude/docs/git.md#b).\n",
        ),
        (".claude/docs/git.md", "# Git\n\n## A\n\n## B\n"),
    ];
    let out = Repo::new(&same_doc).validate();
    assert!(
        notes(&out)
            .iter()
            .any(|n| n.contains("AGENTS.md links to 1 document under `.claude/`")),
        "{out}"
    );
    // A hub counts as well as the startup file; an ordinary guide does not.
    let mut hub = files.to_vec();
    hub[1].1 = "<!-- jit-role: hub -->\n# G\n\nSee [git](.claude/docs/git.md).\n";
    let out = Repo::new(&hub).validate();
    assert_eq!(notes(&out).len(), 2, "{out}");
    // An opt-in includes the folder.
    let mut opted_in = files.to_vec();
    opted_in.push((
        ".jit-doc-tree.toml",
        "exclude_prefixes = [\"!.claude/docs/**\"]\n",
    ));
    let out = Repo::new(&opted_in).validate();
    assert!(
        notes(&out)
            .iter()
            .all(|n| !n.contains("left out by default")),
        "{out}"
    );
}

#[test]
fn cursor_rule_files_are_counted_in_a_note() {
    let out = Repo::new(&[
        ("AGENTS.md", "# A\n"),
        (".cursor/rules/a.mdc", "---\n---\nRule.\n"),
        (".cursor/rules/b.mdc", "Rule.\n"),
        (".cursorrules", "Rule.\n"),
        ("sub/.cursorrules", "Rule.\n"),
    ])
    .validate();
    assert!(
        out.contains("Note: 4 Cursor rule files are not checked by validate (2 .mdc,"),
        "{out}"
    );
    assert!(out.contains("2 .cursorrules"), "{out}");
    let out = Repo::new(&[("AGENTS.md", "# A\n")]).validate();
    assert!(!out.contains("Cursor rule"), "{out}");
}

#[test]
fn intentionally_unrouted_documents_are_their_own_count() {
    let repo = Repo::new(&[
        ("AGENTS.md", &startup("")),
        ("x.md", "# X\n"),
        ("a/README.md", "<!-- jit-unrouted -->\n# Folder\n"),
        ("b/README.md", "<!-- jit-unrouted -->\n# Folder\n"),
        // Unrouted but linked: it is reachable, so it is counted among the documents.
        ("c/README.md", "<!-- jit-unrouted -->\n# Folder\n"),
        ("d.md", "# Lost\n"),
    ]);
    repo.write("AGENTS.md", &startup("\nSee [c](c/README.md).\n"));
    repo.git(&["add", "-A", "--force"]);
    let out = repo.validate();
    assert!(
        out.contains("docs=3/4, strict_jit=2, orphans=1, unrouted=2,"),
        "{out}"
    );
    let json = text(&repo.run(&["validate", "--json"]));
    assert!(json.contains("\"unrouted_docs\": 2"), "{json}");
    // No unrouted document, no extra field.
    let clean = Repo::new(&[("AGENTS.md", &startup("")), ("x.md", "# X\n")]).validate();
    assert!(!clean.contains("unrouted"), "{clean}");
}

fn inventory(repo: &Repo, extra: &[&str]) -> String {
    let mut args = vec!["inventory"];
    args.extend_from_slice(extra);
    text(&repo.run(&args))
}

#[test]
fn inventory_lists_only_names_that_say_something_and_says_what_it_left_out() {
    let repo = Repo::new(&[
        (
            "AGENTS.md",
            "# A\n\nSet `AUTH_TOKEN` first. Work on `main` with `git`.\n",
        ),
        (
            "g.md",
            "# G\n\nSet `AUTH_TOKEN` first. Never rebase `main`, use `git` and `--force`.\n",
        ),
        ("a.md", "# A\n\nRotate `deploy-key` monthly.\n"),
        ("b.md", "# B\n\nNever share `deploy-key`.\n"),
        ("c.md", "# C\n\nPass `shared-flag` always.\n"),
        ("d.md", "# D\n\nPass `shared-flag` always.\n"),
        ("e.md", "# E\n\nOnly `--force` here.\n"),
    ]);
    let out = inventory(&repo, &[]);
    let names = out.split("named in more than one document").nth(1).unwrap();
    assert!(names.contains("`AUTH_TOKEN` (AGENTS.md, g.md)"), "{names}");
    assert!(names.contains("`deploy-key` (a.md, b.md)"), "{names}");
    assert!(names.contains("`--force`"), "{names}");
    assert!(
        !names.contains("`main`") && !names.contains("`git`"),
        "{names}"
    );
    assert!(!names.contains("`shared-flag`"), "{names}");
    assert!(
        names.contains("left out: 2 names with no meaning alone")
            && names.contains("1 stated identically outside instruction files")
            && names.contains("--all-names"),
        "{names}"
    );
    let all = inventory(&repo, &["--all-names"]);
    for name in ["`main`", "`git`", "`shared-flag`", "`AUTH_TOKEN`"] {
        assert!(all.contains(name), "{name}: {all}");
    }
    assert!(!all.contains("left out:"), "{all}");
}

#[test]
fn inventory_and_preserve_see_rules_in_comments_and_headings_but_not_markers() {
    let root = "<!-- jit-role: hub -->\n# A\n\n<!-- table of contents -->\n\n## Never push to main\n\n## Setup\n\n<!--\nPlease ensure the tests pass\nbefore opening a PR.\n-->\n";
    let repo = Repo::new(&[("AGENTS.md", root)]);
    let out = inventory(&repo, &[]);
    assert!(out.contains("Never push to main"), "{out}");
    assert!(
        out.contains("Please ensure the tests pass before opening a PR."),
        "{out}"
    );
    for quiet in ["jit-role", "table of contents", "Setup"] {
        assert!(
            out.lines()
                .filter(|l| l.starts_with("    "))
                .all(|l| !l.contains(quiet)),
            "{quiet}: {out}"
        );
    }
    repo.commit();
    repo.write("AGENTS.md", "<!-- jit-role: hub -->\n# A\n\n## Setup\n");
    repo.stage();
    let (ok, out) = repo.preserve("");
    assert!(!ok && field(&out, "unaccounted") == 2, "{out}");
    assert!(
        out.contains("Never push to main") && out.contains("Please ensure"),
        "{out}"
    );
}
