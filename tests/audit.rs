//! `init` and `audit`: every statement judged once, linked to its proof, and looked at again only when either changes.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use jit_doc_tree::json_min::{JsonValue, parse_json};

struct Repo {
    root: PathBuf,
    work: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.work);
    }
}

const CODE: &str = "pub const TIMEOUT: u32 = 30;\n\npub fn connect() {\n    dial(TIMEOUT);\n}\n";
const GUIDE: &str = "# App\n\nConnections time out after 30 seconds. Run `make check` before you push.\n\nNever push to main.\n\n- [Net](docs/net.md): how it connects\n";

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "jit-audit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let repo = Repo {
            root: std::env::temp_dir().join(&name),
            work: std::env::temp_dir().join(format!("{name}-work")),
        };
        fs::create_dir_all(&repo.root).unwrap();
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write("AGENTS.md", GUIDE);
        repo.write("docs/net.md", "# Net\n\n`connect` dials once.\n");
        repo.write("src/net.rs", CODE);
        repo.write("Makefile", "test:\n\tcargo test\n");
        repo.commit();
        repo
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn note(&self, name: &str, text: &str) {
        fs::write(self.work.join(name), text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn change(&self, path: &str, from: &str, to: &str) {
        let text = self.read(path);
        assert!(text.contains(from), "{path}: {from}");
        self.write(path, &text.replace(from, to));
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false", "-C"])
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {err}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "x"]);
    }

    /// The exit code and stdout with stderr after it.
    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_jit-doc-tree"))
            .args(args)
            .arg("--repo")
            .arg(&self.root)
            .output()
            .unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let all = text(&out.stdout) + &text(&out.stderr);
        (out.status.code().unwrap(), all)
    }

    fn init(&self, more: &[&str]) -> (i32, String) {
        let work = self.work.to_str().unwrap();
        self.run(&[&["init", "--work", work], more].concat())
    }

    /// The ID of the statement that holds `part`.
    fn id(&self, part: &str) -> String {
        let (_, all) = self.run(&["inventory"]);
        let line = all.lines().find(|line| line.contains(part)).unwrap();
        line.split_whitespace().next().unwrap().to_string()
    }

    /// The verdicts of an agent that read the code, and the correction they call for.
    fn judged(&self) {
        assert_eq!(self.init(&[]).0, 0);
        self.judged_again("");
    }

    fn judged_again(&self, more: &str) {
        let verdicts = format!(
            "{} true src/net.rs:1\n{} wrong Makefile:1 -- the target is test\n{} rule the owner's\n{} no-claim\n{} true src/net.rs:3-5\n",
            self.id("time out"),
            self.id("make check"),
            self.id("Never push"),
            self.id("](docs/net.md)"),
            self.id("dials once"),
        );
        self.note("verdicts/a.txt", &(verdicts + more));
        self.change("AGENTS.md", "make check", "make test");
        let fixed = format!("{} true Makefile:1-2\n", self.id("make test"));
        self.note("verdicts/b.txt", &fixed);
    }

    fn set_up(&self) {
        self.judged();
        let (code, out) = self.init(&["--save"]);
        assert_eq!(code, 0, "{out}");
        self.commit();
    }
}

fn has(out: &str, parts: &[&str]) {
    for part in parts {
        assert!(out.contains(part), "{part}\n---\n{out}");
    }
}

#[test]
fn init_says_what_is_left_and_saves_only_when_all_is_judged() {
    let repo = Repo::new();
    has(&repo.run(&["init"]).1, &["not begun", "--work"]);
    let (code, out) = repo.init(&[]);
    assert_eq!(code, 0, "{out}");
    has(&out, &["init: begun at", "5 statements in 2 documents"]);
    let list = fs::read_to_string(repo.work.join("statements.txt")).unwrap();
    assert!(list.contains("Never push to main."));

    has(
        &repo.init(&[]).1,
        &["0 of 6 stages done", "AGENTS.md: 4 without a verdict"],
    );
    repo.note(
        "verdicts/a.txt",
        &format!(
            "{} true src/net.rs:90\n{} wrong Makefile:1\n",
            repo.id("time out"),
            repo.id("make check")
        ),
    );
    let (code, out) = repo.init(&["--save"]);
    assert_eq!(code, 1, "{out}");
    has(
        &out,
        &[
            "outside the file, which has 5 lines",
            "1 wrong statements still stand",
            "Not saved: before, text, after still open",
        ],
    );
    assert!(!repo.root.join(".jit-doc-tree.links").exists());

    repo.judged();
    let (code, out) = repo.init(&["--save"]);
    assert_eq!(code, 0, "{out}");
    has(
        &out,
        &[
            "true=3, rule=1, no-claim=1",
            "corrected=1",
            "links     done       3 saved",
            "tasks     not begun",
        ],
    );
}

#[test]
fn init_does_not_start_over_or_work_inside_the_repository() {
    let repo = Repo::new();
    let inside = repo.root.join("work");
    let (code, out) = repo.run(&["init", "--work", inside.to_str().unwrap()]);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("inside the repository") && !inside.exists(),
        "{out}"
    );
    repo.write("AGENTS.md", "# Changed\n");
    has(&repo.init(&[]).1, &["uncommitted changes"]);
    repo.write("AGENTS.md", GUIDE);

    repo.set_up();
    has(
        &repo.run(&["init"]).1,
        &["set up already, with 3 links", "run `audit`"],
    );
    fs::remove_dir_all(&repo.work).unwrap();
    let (code, out) = repo.init(&[]);
    assert_eq!(code, 1, "{out}");
    assert!(!repo.work.exists());
    has(&repo.init(&["--again"]).1, &["init: begun at"]);
}

#[test]
fn a_trial_compares_the_old_docs_with_the_new_on_tasks_the_design_never_saw() {
    let repo = Repo::new();
    repo.init(&[]);
    repo.note("tasks.txt", "# from issues\nt1 how long\n  answer: 30 s\n");
    repo.note(
        "held.txt",
        "t2 how to test\n  answer: make test\nt3 where\n",
    );
    repo.note(
        "results.txt",
        "t2 old right 3 900\nt2 new wrong 1 300\nt1 new right 1 1\nt3 old right 5 1100\nt3 new\n",
    );
    has(
        &repo.init(&[]).1,
        &[
            "1 to design from (tasks.txt), 2 kept aside",
            "old docs: 2 of 2 right, 4.0 files, 1000 tokens; new docs: 0 of 1 right",
            "t1 is not in held.txt",
            "results.txt:5 is not",
            "not run on the new docs: t3",
            "the new docs do worse",
        ],
    );
}

#[test]
fn proof_that_only_moves_raises_nothing() {
    let repo = Repo::new();
    repo.set_up();
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 0, "{out}");
    has(
        &out,
        &["audit: 0 to recheck", "unlinked=2", "validate: PASS"],
    );

    repo.write(
        "src/net.rs",
        &format!("// net\n\n{}", CODE.replace("    ", "\t")),
    );
    repo.git(&["mv", "src/net.rs", "src/network.rs"]);
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 0, "{out}");
    has(&out, &["Proofs that moved with their file, unchanged: 2"]);
    assert_eq!(repo.run(&["audit", "--save"]).0, 0);
    let links = repo.read(".jit-doc-tree.links");
    assert!(links.contains(" 3-3 src/network.rs") && !links.contains("src/net.rs"));

    // A statement that moves to another guide takes its link along.
    repo.change("AGENTS.md", "Connections time out after 30 seconds. ", "");
    repo.write(
        "docs/net.md",
        "# Net\n\n`connect` dials once.\n\nConnections time out after 30 seconds.\n",
    );
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 0, "{out}");
    has(
        &out,
        &["0 to recheck, 0 with a link that matches nothing, 0 new"],
    );
}

#[test]
fn a_change_lists_what_to_read_again_and_no_link_is_lost_unseen() {
    let repo = Repo::new();
    repo.set_up();
    repo.change("src/net.rs", "= 30", "= 60");
    repo.write(
        "docs/net.md",
        "# Net\n\n`connect` dials one time. Connections time out after 45 seconds.\n",
    );
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 1, "{out}");
    has(
        &out,
        &[
            "AGENTS.md:3 Connections time out after 30 seconds.\n        src/net.rs:1 changed",
            "docs/net.md:3 `connect` dials once.\n        now perhaps",
            "after 45 seconds. (no link)\n        in much the same words: AGENTS.md:3",
        ],
    );
    let (_, json) = repo.run(&["audit", "--json"]);
    let json = parse_json(
        json.split_once("\nEntry-point")
            .map_or(json.as_str(), |(j, _)| j),
    );
    let json = json.unwrap();
    let count = |key| json.get(key).and_then(JsonValue::as_arr).unwrap().len();
    assert_eq!(
        (count("recheck"), count("unmatched"), count("new")),
        (1, 1, 2)
    );
    assert!(json.get("validate").and_then(|v| v.get("ok")).is_some());

    let (code, out) = repo.run(&["audit", "--save"]);
    assert_eq!(code, 1, "{out}");
    has(
        &out,
        &["not saved", "was listed for a recheck", "gone <why>"],
    );

    let (stale, reworded) = (repo.id("30 seconds"), "docs/net.md:3 `connect` dials once.");
    let (_, out) = repo.run(&["audit"]);
    let line = out.lines().find(|line| line.contains(reworded)).unwrap();
    let old = line.split_whitespace().next().unwrap();
    fs::write(
        repo.work.join("now.txt"),
        format!(
            "{old} gone reworded\n{} true src/net.rs:3-5\n{stale} wrong src/net.rs:1\n",
            repo.id("one time")
        ),
    )
    .unwrap();
    let file = repo.work.join("now.txt");
    let save = ["audit", "--save", "--verdicts", file.to_str().unwrap()];
    // A wrong statement has to be corrected, not only marked.
    has(
        &repo.run(&save).1,
        &["not saved", "is still in the documents"],
    );
    repo.change("AGENTS.md", "30 seconds", "60 seconds");
    repo.change("docs/net.md", "45 seconds", "60 seconds");
    let text = fs::read_to_string(&file).unwrap();
    let text = text.replace("wrong src/net.rs:1", "gone corrected");
    fs::write(
        &file,
        format!("{text}{} true src/net.rs:1\n", repo.id("60 seconds")),
    )
    .unwrap();
    let (code, out) = repo.run(&save);
    assert_eq!(code, 0, "{out}");
    has(&out, &["0 to recheck", "word for word the same", "links=3"]);
}

#[test]
fn audit_reads_a_revision_and_works_without_links() {
    let repo = Repo::new();
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 0, "{out}");
    has(
        &out,
        &["no links to its code. `init` makes them", "validate: PASS"],
    );
    assert_eq!(repo.run(&["audit", "--save"]).0, 2);

    repo.set_up();
    repo.git(&["switch", "-q", "-c", "work"]);
    repo.change("src/net.rs", "= 30", "= 60");
    repo.commit();
    repo.write(
        "docs/net.md",
        "# Net\n\n`connect` dials once. It never retries.\n",
    );
    repo.commit();
    repo.write("src/net.rs", CODE);
    let (code, out) = repo.run(&["audit", "--rev", "HEAD"]);
    assert_eq!(code, 1, "{out}");
    has(
        &out,
        &["1 to recheck", "1 new or edited", "It never retries."],
    );
    // The working tree has the old value back.
    has(&repo.run(&["audit"]).1, &["0 to recheck"]);
}

#[test]
fn a_name_in_the_wrong_case_can_be_corrected_and_is_seen() {
    let repo = Repo::new();
    let tube = "# Net\n\n`connect` dials once. Embed with `YoutubeEmbed`.\n";
    repo.write("docs/net.md", tube);
    repo.write("src/tube.rs", "pub struct YouTubeEmbed;\n");
    repo.commit();
    repo.judged();
    let old = repo.id("Embed with");
    let wrong = format!("{old} wrong src/tube.rs:1 -- it is YouTubeEmbed\n");
    repo.note("verdicts/c.txt", &wrong);
    has(&repo.init(&[]).1, &["1 wrong statements still stand"]);
    repo.change("docs/net.md", "YoutubeEmbed", "YouTubeEmbed");
    let new = repo.id("Embed with");
    assert_ne!(old, new);
    let right = format!("{wrong}{new} true src/tube.rs:1\n");
    repo.note("verdicts/c.txt", &right);
    let (code, out) = repo.init(&["--save"]);
    assert_eq!(code, 0, "{out}");
    repo.commit();
    repo.change("docs/net.md", "YouTubeEmbed", "YoutubeEmbed");
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 1, "{out}");
    has(&out, &["1 with a link that matches nothing", "To finish:"]);
}

#[test]
fn a_wrong_verdict_is_a_correction_for_preserve_and_review_shows_the_proof() {
    let repo = Repo::new();
    repo.judged();
    let verdicts = repo.work.join("verdicts");
    let base = fs::read_to_string(repo.work.join("base")).unwrap();
    let preserve = ["preserve", "--before", base.trim()];
    assert_eq!(repo.run(&preserve).0, 1);
    let with = [&preserve[..], &["--verdicts", verdicts.to_str().unwrap()]].concat();
    let (code, out) = repo.run(&with);
    assert_eq!(code, 0, "{out}");
    has(&out, &["corrected=1"]);

    let (code, out) = repo.init(&["--review"]);
    assert_eq!(code, 0, "{out}");
    has(
        &out,
        &[
            "`connect` dials once.\n        src/net.rs:3-5\n            3 | pub fn connect() {\n            4 |     dial(TIMEOUT);",
            " wrong :3 Run `make check` before you push.\n        Makefile:1\n            1 | test:\n        note: the target is test",
            "New or edited since the start\n\nAGENTS.md\n",
            "Run `make test` before you push.\n        Makefile:1-2",
        ],
    );
    assert!(!out.contains("Never push"), "{out}");
    has(&repo.init(&[]).1, &["0 of them lines in code blocks"]);
}

#[test]
fn a_line_that_several_ci_jobs_share_is_proof_under_one_of_them() {
    let job = |name: &str, python: &str| {
        format!("  {name}:\n    steps:\n      - uses: setup\n        with: {python}\n")
    };
    let ci = |lint: &str, test: &str| format!("jobs:\n{}{}", job("lint", lint), job("test", test));
    let repo = Repo::new();
    repo.write("ci.yml", &ci("3.10", "3.10"));
    repo.write("a.toml", "[tool.x]\nlimit = 1\n\n[tool.y]\nlimit = 1\n");
    repo.commit();
    repo.judged();
    let id = repo.id("dials once");
    let net = repo.id("time out");
    let first = fs::read_to_string(repo.work.join("verdicts/a.txt")).unwrap();
    let judge = |evidence: &str| {
        let text = first.replace(
            &format!("{id} true src/net.rs:3-5"),
            &format!("{id} true {evidence}"),
        );
        repo.note("verdicts/a.txt", &text);
        repo.init(&["--save"])
    };
    assert!(first.contains(&net));
    for (evidence, says) in [
        ("ci.yml:9", "stands 2 times in the file"),
        ("ci.yml:9 under 2", "does not belong to line 2"),
        ("ci.yml:9 under 3", "stands 2 times in the file"),
        ("ci.yml:9 under job", "needs a line number"),
        ("a.toml:1", "only a section header"),
    ] {
        let (code, out) = judge(evidence);
        assert_eq!(code, 1, "{out}");
        has(&out, &[says]);
    }
    let (code, out) = judge("ci.yml:9 under 6, a.toml:5 under 4");
    assert_eq!(code, 0, "{out}");
    repo.commit();
    // The other job may change, and this one may move.
    repo.write("ci.yml", &format!("# ci\n{}", ci("3.12", "3.10")));
    assert_eq!(repo.run(&["audit"]).0, 0);
    repo.write("ci.yml", &ci("3.10", "3.12"));
    let (code, out) = repo.run(&["audit"]);
    assert_eq!(code, 1, "{out}");
    has(&out, &["ci.yml:9 under 6 changed"]);
}

#[test]
fn a_release_note_does_not_keep_a_name_alive() {
    let repo = Repo::new();
    repo.write("src/old.rs", "pub struct PipelineMaxLoops;\n");
    repo.change(
        "AGENTS.md",
        "Never push",
        "It raises `PipelineMaxLoops`. Never push",
    );
    repo.commit();
    repo.write("src/old.rs", "pub struct Other;\n");
    let note = "fixes: PipelineMaxLoops is gone\n";
    repo.write("releasenotes/notes/a-1.yaml", note);
    repo.write("docs/changes/12.removal.rst", note);
    repo.commit();
    has(&repo.run(&["names"]).1, &["`PipelineMaxLoops`"]);
    has(&repo.run(&["names"]).1, &["1 gone from the code"]);
    // Anything else that says it counts.
    repo.write("src/notes.yaml", note);
    has(&repo.run(&["names"]).1, &["0 gone from the code"]);
}

#[test]
fn a_gone_name_stays_gone_when_only_the_links_file_holds_it() {
    let repo = Repo::new();
    repo.write("src/old_place.rs", "pub const OLD_LIMIT: u8 = 1;\n");
    repo.change("AGENTS.md", "Never push", "See `old_place`. Never push");
    repo.commit();
    repo.write(".jit-doc-tree.links", "aaaaaaaaaa - - - src/old_place.rs\n");
    repo.git(&["rm", "-q", "src/old_place.rs"]);
    repo.commit();
    has(&repo.run(&["names"]).1, &["AGENTS.md:5 `old_place`"]);
}

#[test]
fn a_large_repository_is_audited_in_steps_that_each_save() {
    let repo = Repo::new();
    repo.write(
        "docs/late.md",
        "# Late\n\nThe pool holds four sockets.\n\nClose it by hand.\n",
    );
    repo.change(
        "AGENTS.md",
        "- [Net]",
        "- [Late](docs/late.md): the pool\n- [Net]",
    );
    repo.commit();
    let (_, all) = repo.run(&["inventory"]);
    has(&all, &["statements by document:", "    2 docs/late.md"]);

    assert_eq!(repo.init(&[]).0, 0);
    repo.note(
        "scope.txt",
        "# the start\nAGENTS.md\ndocs/net.md\ndocs/typo.md\n",
    );
    let late = repo.id("](docs/late.md)");
    repo.judged_again(&format!("{late} no-claim\n"));
    let (code, out) = repo.init(&["--save"]);
    assert_eq!(code, 0, "{out}");
    has(
        &out,
        &[
            "`docs/typo.md` matches no document",
            "Not audited yet: 2 statements in 1 documents",
            "docs/late.md: 2",
        ],
    );
    has(
        &repo.read(".jit-doc-tree.links"),
        &["not-audited docs/late.md"],
    );
    repo.commit();
    has(&repo.run(&["init"]).1, &["set up in part", "docs/late.md"]);
    has(
        &repo.run(&["audit"]).1,
        &["2 statements in 1 documents that nobody has audited yet: docs/late.md (2)"],
    );

    // A move and another save keep it on the list.
    repo.git(&["mv", "docs/late.md", "docs/pool.md"]);
    repo.change("AGENTS.md", "docs/late.md", "docs/pool.md");
    let (code, out) = repo.run(&["audit", "--save"]);
    assert_eq!(code, 0, "{out}");
    has(
        &repo.read(".jit-doc-tree.links"),
        &["not-audited docs/pool.md"],
    );
    repo.commit();
    let earlier = repo
        .read(".jit-doc-tree.links")
        .lines()
        .filter(|l| l.contains("src/net.rs"))
        .count();
    assert_eq!(earlier, 2);

    // The next step starts in a new folder and asks only about what is left.
    fs::remove_dir_all(&repo.work).unwrap();
    let (code, out) = repo.init(&[]);
    assert_eq!(code, 0, "{out}");
    has(&out, &["audited in an earlier step", "1 to go"]);
    let (_, out) = repo.init(&[]);
    has(
        &out,
        &["0 of 2 statements have a verdict", "docs/pool.md: 2"],
    );
    repo.note(
        "verdicts/a.txt",
        &format!(
            "{} true src/net.rs:1\n{} rule x\n",
            repo.id("four sockets"),
            repo.id("by hand")
        ),
    );
    let (code, out) = repo.init(&["--save"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Not audited yet"), "{out}");
    let links = repo.read(".jit-doc-tree.links");
    assert!(!links.contains("not-audited"), "{links}");
    assert_eq!(
        links.lines().filter(|l| l.contains("src/net.rs")).count(),
        3
    );
    repo.commit();
    has(&repo.run(&["init"]).1, &["set up already"]);
    assert_eq!(repo.run(&["audit"]).0, 0);
}

#[test]
fn the_work_is_split_into_parts_and_each_part_checked() {
    let repo = Repo::new();
    assert_eq!(repo.init(&[]).0, 0);
    let (code, out) = repo.init(&["--parts", "2"]);
    assert_eq!(code, 0, "{out}");
    let part =
        |n: usize| fs::read_to_string(repo.work.join(format!("parts/part-0{n}.txt"))).unwrap();
    let ids = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.starts_with("    ") && !line.trim().starts_with("also"))
            .map(|line| line.split_whitespace().next().unwrap().to_string())
            .collect()
    };
    let (one, two) = (ids(&part(1)), ids(&part(2)));
    assert_eq!(one.len() + two.len(), 5);
    assert!(one.iter().all(|id| !two.contains(id)));

    let (code, out) = repo.init(&["--part", "part-01"]);
    assert_eq!(code, 1, "{out}");
    has(&out, &["part-01: 0 of", "Without a verdict"]);
    let mut verdicts: String = one.iter().map(|id| format!("{id} rule x\n")).collect();
    repo.note(
        "verdicts/part-01.txt",
        &format!("{verdicts}{} rule x\n", two[0]),
    );
    let (code, out) = repo.init(&["--part", "part-01"]);
    assert_eq!(code, 1, "{out}");
    has(&out, &["is not in this part"]);
    repo.note("verdicts/part-01.txt", &verdicts);
    assert_eq!(repo.init(&["--part", "part-01"]).0, 0);

    // An ID that no document has is said, not passed over.
    verdicts.push_str("0123456789 rule x\n");
    repo.note("verdicts/part-01.txt", &verdicts);
    has(&repo.init(&[]).1, &["no statement has the ID 0123456789"]);
    // Splitting again hands out only what is left.
    repo.init(&["--parts", "1"]);
    assert_eq!(ids(&part(1)), two);
    assert!(!repo.work.join("parts/part-02.txt").exists());
}

#[test]
fn sentences_that_differ_only_in_a_link_target_are_shown_together() {
    let repo = Repo::new();
    repo.write(
        "docs/a.md",
        "# A\n\nSee [the guide](net.md#net).\n\nSee [the guide](a.md#a).\n",
    );
    repo.commit();
    repo.init(&[]);
    repo.init(&["--parts", "1"]);
    let list = fs::read_to_string(repo.work.join("parts/part-01.txt")).unwrap();
    has(
        &list,
        &["(net.md#net)", "also docs/a.md:5 See [the guide](a.md#a)."],
    );
}
