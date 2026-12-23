use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use jit_doc_tree::agents::{AGENTS, Client, Start, clients, nested_files, tracked_files};
use jit_doc_tree::audit::{Texts, audit, settle};
use jit_doc_tree::checks::{Rules, read_checks, read_rules};
use jit_doc_tree::config::CoveragePolicy;
use jit_doc_tree::content::{Startup, check_preserved, render_inventory};
use jit_doc_tree::entries::coverage;
use jit_doc_tree::git_tree::validate_rev_arg;
use jit_doc_tree::graph::{AGENTS_MD_MAX_BYTES, CODEX_CHAIN_MAX_BYTES};
use jit_doc_tree::init;
use jit_doc_tree::names::{self, Names};
use jit_doc_tree::parser::{
    link_routed_docs, load_config, load_config_at_rev, parse_repo_at_rev_with_options,
    parse_repo_with_options, read_documents, read_documents_with_aliases,
    read_preserve_before_documents,
};
use jit_doc_tree::proof::{LINKS_FILE, Saved, Tree, Verdicts, follow, load_links, write_links};
use jit_doc_tree::{
    AnalysisBundle, analyze_repo_at_rev_with_options, analyze_repo_with_options, render,
};

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}

fn print_help() -> Result<(), String> {
    print(
        "\
jit-doc-tree — deterministic JIT documentation tree validator, constraint compiler & token minimizer

USAGE:
    jit-doc-tree <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
    agents     Show what each agent loads at startup, which hooks cannot run, and which rules no check mentions
    validate   Check active routes, anchors, directives, strict cycles and instruction byte limits
    fix        Wire orphans and bypass fat hubs from the file that owns them (dry run unless --apply)
    compile    Show representative scoped routes, constraints, and token costs by destination (JSON or Markdown)
    reduce     Compute a document-level graph projection and identify fat-hub bypasses
    graph      Render Mermaid, DOT, or JSON graph
    report     Emit full summary + JSON/Mermaid/Markdown files
    inventory  List every statement in the documents, and what several documents repeat or name
    names      List code names in the guides that are gone from the code, with what they were probably renamed to
    preserve   Check that every statement at --before is still present, or accounted for in --ledger
    init       Track a one-time audit and reorganization in --work: what is judged, moved and tested. An agent or a person
               does the judging and writing (the skill says how); this checks that nothing was left out, then links each
               true statement to the code that proves it (--save)
    audit      Check a change against those links: statements whose code changed, new ones beside others on the same
               subject, then `validate`. It lists what to read again; an agent or a person judges

OPTIONS:
    --repo <DIR>                        Repository root [default: auto-detected repository root or cwd]
    --dir <DIR>                         (agents) Folder the agent starts in, relative to the repository [default: its root]
    --agent <NAME>                      (agents) Only codex, claude, gemini or antigravity (repeatable) [default: all]
    --all-rules                         (agents) List every firm rule, not only those that no check mentions
    --rev <REV>                         Validate/analyze tracked Git tree at revision <REV> without reading working-tree files
    --root <PATH>                       Root doc relative path [default: AGENTS.md]
    --config <PATH>                     Optional .jit-doc-tree.toml path [default: <repo>/.jit-doc-tree.toml when present]
    --fat-hub-tokens <N>                Override derived fat-hub threshold (default: 4 * median_doc_tokens)
    --max-startup-bytes <N>             Per-file byte ceiling for root, AGENTS.md, and .agents/rules/*.md [default: 24000]
    --max-instruction-chain-bytes <N>   Maximum root-to-leaf AGENTS.md chain byte ceiling [default: 32768]
    --json                              (validate, names, audit) Emit structured JSON
    --before <REV>                      (preserve) Revision that holds the original documents [default: HEAD]; (audit) what the change started from [default: where the branch left the default branch, or HEAD]
    --work <DIR>                        (init) Working folder outside the repository, made on the first run
    --again                             (init) Start over in a repository that has links already
    --parts <N>                         (init) Split the statements that wait for a verdict into N lists under <work>/parts, one for each agent
    --part <NAME>                       (init) Check the verdicts for one of these lists; exits 1 until each statement has one that holds
    --review                            (init) Print each statement judged true or wrong beside the lines named for it
    --verdicts <PATH>                   (preserve) Count each `wrong` verdict as a correction; (audit) with --save: lines of `<id> true <file:lines>, ...`, `<id> rule|unclear|gone <reason>` or `<id> no-claim`, in a file or a folder of .txt files
    --save                              (init, audit) Write .jit-doc-tree.links; refused while anything listed has no verdict
    --ledger <PATH>                     (preserve) Lines of `<id> moved <path>[#<anchor>]`, `<id> corrected <reason>`, or `<id> dropped <reason>`
    --apply                             (fix) Write the drafted routes; rolls back if checks get worse
    --all-names                         (inventory) List every name that several documents put in code spans; (names) also list names that were never in the code
    --docs <PATTERN>                    (names) Check these documents too: a prefix or glob, as in the configuration (repeatable)
    --folder-indexes                    (fix) Build DOC-INDEX.md folder indexes for orphans that no existing file owns
    --fat-hub-bypasses                  (fix) Draft a row that bypasses each fat hub (reported as a note otherwise)
    --format <FMT>                      Output format: json | mermaid | dot | markdown [default varies by subcommand]
    --collapse-leaves                   Group terminal leaves by subsystem under each router in Mermaid output
    --include-skills                    Include workspace .agents/skills and global ~/.codex/skills in validation/graph
    --skills-dir <DIR>                  Include an explicit skills directory (repeatable)
    --out <PATH>                        Write primary output to file instead of stdout
    --out-json <PATH>                   (report) Write full JSON bundle
    --out-mermaid <PATH>                (report) Write collapsed Mermaid flowchart
    --out-md <PATH>                     (report) Write Markdown report"
    )
}

struct CliOpts {
    sub: String,
    repo: Option<PathBuf>,
    rev: Option<String>,
    root_doc: String,
    config: Option<PathBuf>,
    fat_hub_tokens: Option<usize>,
    max_startup_bytes: usize,
    max_instruction_chain_bytes: usize,
    json: bool,
    apply: bool,
    all_names: bool,
    docs: Vec<String>,
    all_rules: bool,
    agents: Vec<String>,
    dir: PathBuf,
    folder_indexes: bool,
    fat_hub_bypasses: bool,
    before: Option<String>,
    ledger: Option<PathBuf>,
    work: Option<PathBuf>,
    again: bool,
    review: bool,
    parts: Option<usize>,
    part: Option<PathBuf>,
    verdicts: Option<PathBuf>,
    save: bool,
    format: Option<String>,
    collapse_leaves: bool,
    include_skills: bool,
    skills_dirs: Vec<PathBuf>,
    out: Option<PathBuf>,
    out_json: Option<PathBuf>,
    out_mermaid: Option<PathBuf>,
    out_md: Option<PathBuf>,
}

fn parse_args() -> Result<Option<CliOpts>, String> {
    parse_args_from(env::args().skip(1))
}

fn parse_args_from<I: IntoIterator<Item = String>>(iter: I) -> Result<Option<CliOpts>, String> {
    let mut args = iter.into_iter();
    let Some(sub) = args.next() else {
        print_help()?;
        return Err("missing subcommand".to_string());
    };
    if matches!(sub.as_str(), "-h" | "--help") {
        print_help()?;
        return Ok(None);
    };
    let rest: Vec<String> = args.collect();
    let mut opts = CliOpts {
        sub,
        repo: None,
        rev: None,
        root_doc: "AGENTS.md".to_string(),
        config: None,
        fat_hub_tokens: None,
        max_startup_bytes: AGENTS_MD_MAX_BYTES,
        max_instruction_chain_bytes: CODEX_CHAIN_MAX_BYTES,
        json: false,
        apply: false,
        all_names: false,
        docs: Vec::new(),
        all_rules: false,
        agents: Vec::new(),
        dir: PathBuf::new(),
        folder_indexes: false,
        fat_hub_bypasses: false,
        before: None,
        ledger: None,
        work: None,
        again: false,
        review: false,
        parts: None,
        part: None,
        verdicts: None,
        save: false,
        format: None,
        collapse_leaves: false,
        include_skills: false,
        skills_dirs: Vec::new(),
        out: None,
        out_json: None,
        out_mermaid: None,
        out_md: None,
    };

    let mut i = 0usize;
    while i < rest.len() {
        let arg = rest[i].as_str();
        match arg {
            "-h" | "--help" => {
                print_help()?;
                return Ok(None);
            }
            "--collapse-leaves" => opts.collapse_leaves = true,
            "--include-skills" => opts.include_skills = true,
            "--skills-dir" => {
                i += 1;
                opts.skills_dirs.push(PathBuf::from(
                    rest.get(i).ok_or("missing --skills-dir value")?,
                ));
            }
            "--repo" => {
                i += 1;
                opts.repo = Some(PathBuf::from(rest.get(i).ok_or("missing --repo value")?));
            }
            "--rev" => {
                i += 1;
                let rev = rest.get(i).ok_or("missing --rev value")?;
                validate_rev_arg(rev)?;
                opts.rev = Some(rev.clone());
            }
            _ if arg.starts_with("--rev=") => {
                let rev = &arg["--rev=".len()..];
                validate_rev_arg(rev)?;
                opts.rev = Some(rev.to_string());
            }
            "--root" => {
                i += 1;
                opts.root_doc = rest.get(i).ok_or("missing --root value")?.clone();
            }
            "--config" => {
                i += 1;
                opts.config = Some(PathBuf::from(rest.get(i).ok_or("missing --config value")?));
            }
            "--fat-hub-tokens" => {
                i += 1;
                let v = rest.get(i).ok_or("missing --fat-hub-tokens value")?;
                opts.fat_hub_tokens = Some(
                    v.parse::<usize>()
                        .map_err(|_| format!("invalid --fat-hub-tokens `{v}`"))?,
                );
            }
            "--max-startup-bytes" => {
                i += 1;
                let v = rest.get(i).ok_or("missing --max-startup-bytes value")?;
                opts.max_startup_bytes = v
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-startup-bytes `{v}`"))?;
            }
            "--max-instruction-chain-bytes" => {
                i += 1;
                let v = rest
                    .get(i)
                    .ok_or("missing --max-instruction-chain-bytes value")?;
                opts.max_instruction_chain_bytes = v
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-instruction-chain-bytes `{v}`"))?;
            }
            "--json" => opts.json = true,
            "--apply" => opts.apply = true,
            "--all-names" => opts.all_names = true,
            "--docs" => {
                i += 1;
                opts.docs
                    .push(rest.get(i).ok_or("missing --docs value")?.clone());
            }
            "--all-rules" => opts.all_rules = true,
            "--agent" => {
                i += 1;
                let name = rest.get(i).ok_or("missing --agent value")?;
                if !AGENTS.contains(&name.as_str()) {
                    return Err(format!(
                        "unknown --agent `{name}`; use {}",
                        AGENTS.join(", ")
                    ));
                }
                opts.agents.push(name.clone());
            }
            "--dir" => {
                i += 1;
                opts.dir = PathBuf::from(rest.get(i).ok_or("missing --dir value")?);
            }
            "--folder-indexes" => opts.folder_indexes = true,
            "--fat-hub-bypasses" => opts.fat_hub_bypasses = true,
            "--before" => {
                i += 1;
                let rev = rest.get(i).ok_or("missing --before value")?;
                validate_rev_arg(rev)?;
                opts.before = Some(rev.clone());
            }
            "--ledger" => {
                i += 1;
                opts.ledger = Some(PathBuf::from(rest.get(i).ok_or("missing --ledger value")?));
            }
            "--work" => {
                i += 1;
                opts.work = Some(PathBuf::from(rest.get(i).ok_or("missing --work value")?));
            }
            "--again" => opts.again = true,
            "--review" => opts.review = true,
            "--parts" => {
                i += 1;
                let count = rest.get(i).ok_or("missing --parts value")?;
                let count = count.parse::<usize>().ok().filter(|count| *count > 0);
                opts.parts = Some(count.ok_or("--parts needs a number above 0")?);
            }
            "--part" => {
                i += 1;
                opts.part = Some(PathBuf::from(rest.get(i).ok_or("missing --part value")?));
            }
            "--verdicts" => {
                i += 1;
                opts.verdicts = Some(PathBuf::from(
                    rest.get(i).ok_or("missing --verdicts value")?,
                ));
            }
            "--save" => opts.save = true,
            "--format" => {
                i += 1;
                opts.format = Some(rest.get(i).ok_or("missing --format value")?.clone());
            }
            "--out" => {
                i += 1;
                opts.out = Some(PathBuf::from(rest.get(i).ok_or("missing --out value")?));
            }
            "--out-json" => {
                i += 1;
                opts.out_json = Some(PathBuf::from(
                    rest.get(i).ok_or("missing --out-json value")?,
                ));
            }
            "--out-mermaid" => {
                i += 1;
                opts.out_mermaid = Some(PathBuf::from(
                    rest.get(i).ok_or("missing --out-mermaid value")?,
                ));
            }
            "--out-md" => {
                i += 1;
                opts.out_md = Some(PathBuf::from(rest.get(i).ok_or("missing --out-md value")?));
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
        i += 1;
    }

    Ok(Some(opts))
}

fn find_repo_root(explicit: Option<PathBuf>, has_rev: bool) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        return Ok(p);
    }
    let cwd = env::current_dir().map_err(|e| format!("cwd error: {e}"))?;
    if let Some(root) = cwd.ancestors().find(|path| {
        path.join(".git").exists()
            || (has_rev && path.join("HEAD").is_file() && path.join("objects").is_dir())
    }) {
        return Ok(root.to_path_buf());
    }
    if has_rev {
        return Ok(cwd);
    }
    let mut cur = cwd.as_path();
    loop {
        if cur.join("AGENTS.md").is_file() && cur.join("docs").is_dir() {
            return Ok(cur.to_path_buf());
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => return Ok(cwd),
        }
    }
}

fn write_or_print(path: Option<&Path>, text: &str) -> Result<(), String> {
    if let Some(p) = path {
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create_dir_all {}: {e}", parent.display()))?;
        }
        fs::write(p, text).map_err(|e| format!("write {}: {e}", p.display()))?;
    } else {
        print(text)?;
    }
    Ok(())
}

fn print(text: &str) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    let newline = if text.ends_with('\n') { "" } else { "\n" };
    match std::io::Write::write_all(&mut out, format!("{text}{newline}").as_bytes()) {
        // The reader, such as `head`, has what it wanted.
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(format!("write stdout: {error}"))
        }
        _ => Ok(()),
    }
}

/// The folder whose tasks load an instruction file by themselves: `""` for every task, or the folder of a nested
/// `AGENTS.md`, which loads only where the agent works under it.
fn startup_folder(path: &str, root_doc: &str, config: &jit_doc_tree::config::RepoConfig) -> String {
    if path == root_doc || config.is_explicit_startup(path) || path.starts_with(".agents/rules/") {
        return String::new();
    }
    path.rsplit_once('/')
        .map_or_else(String::new, |(folder, _)| folder.to_string())
}

fn instruction_chains<'a>(
    files: impl Iterator<Item = (&'a Path, usize)>,
) -> BTreeMap<&'a Path, usize> {
    let mut selected = BTreeMap::new();
    for (path, bytes) in files {
        let name = path.file_name().and_then(|name| name.to_str());
        if !matches!(name, Some("AGENTS.md" | "AGENTS.override.md")) || bytes == 0 {
            continue;
        }
        let dir = path.parent().unwrap_or(Path::new(""));
        if name == Some("AGENTS.override.md") || !selected.contains_key(dir) {
            selected.insert(dir, bytes);
        }
    }
    selected
        .keys()
        .map(|&dir| {
            let bytes = dir
                .ancestors()
                .filter_map(|parent| selected.get(parent))
                .sum();
            (dir, bytes)
        })
        .collect()
}

fn json_escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Every `jit-open-conflict` marker, as `(path, line)`.
fn open_conflicts(texts: &BTreeMap<String, String>) -> Vec<(String, usize)> {
    texts
        .iter()
        .flat_map(|(path, text)| {
            jit_doc_tree::tokens::open_conflicts(text)
                .into_iter()
                .map(move |line| (path.clone(), line))
        })
        .collect()
}

/// What `validate` found: its summary line or JSON, and the findings that follow it.
struct Validated {
    ok: bool,
    summary: String,
    findings: String,
}

/// `names` is there when they are checked.
fn check_tree(
    bundle: &AnalysisBundle,
    names: Option<&Names>,
    drafted: &[(String, usize)],
    conflicts: &[(String, usize)],
    opts: &CliOpts,
    scope_notes: &[String],
) -> Validated {
    let (max_startup_bytes, max_chain_bytes) =
        (opts.max_startup_bytes, opts.max_instruction_chain_bytes);
    let as_json = opts.json || opts.format.as_deref() == Some("json");
    let notes: Vec<&String> = scope_notes.iter().chain(&bundle.repo.notes).collect();
    let mut findings = String::new();
    let mut say = |line: String| {
        findings.push_str(&line);
        findings.push('\n');
    };
    let m = &bundle.reduced.metrics;
    let docs = &bundle.repo.docs;
    let entries = coverage(&bundle.repo);
    let policy = bundle.repo.config.coverage;
    let coverage_gaps = match policy {
        CoveragePolicy::Startup => m.orphan_docs,
        CoveragePolicy::EntryPoints => entries.uncovered.len(),
    };
    let chains = instruction_chains(docs.values().flat_map(|doc| {
        std::iter::once(&doc.path)
            .chain(&doc.aliases)
            .map(|path| (Path::new(path.as_str()), doc.metrics.full_bytes))
    }));
    let max_chain = chains.values().copied().max().unwrap_or(0);
    let oversized_files: Vec<_> = docs
        .values()
        .filter(|doc| {
            doc.metrics.full_bytes > max_startup_bytes
                && std::iter::once(&doc.path).chain(&doc.aliases).any(|path| {
                    jit_doc_tree::parser::is_client_instruction_file(
                        path,
                        &bundle.repo.root_doc,
                        &bundle.repo.config,
                    )
                })
        })
        .collect();
    let oversized_chains: Vec<_> = chains
        .into_iter()
        .filter(|(_, n)| *n > max_chain_bytes)
        .collect();
    // A gate that cannot tell has not passed.
    let names = names.map(|names| (names.gone(), names.unknown().is_empty()));
    let names_ok = names
        .as_ref()
        .is_none_or(|(gone, known)| gone.is_empty() && *known);
    let ok = coverage_gaps == 0
        && names_ok
        && entries.missing_entries.is_empty()
        && m.active_dead_links == 0
        && m.active_dead_anchors == 0
        && m.strict_jit_sccs == 0
        && m.unsatisfiable_paths == 0
        && bundle.repo.directive_errors.is_empty()
        && drafted.is_empty()
        && m.startup_bytes <= max_startup_bytes
        && oversized_files.is_empty()
        && oversized_chains.is_empty();

    let summary = if as_json {
        let oversized_files_json: Vec<String> = oversized_files
            .iter()
            .map(|doc| {
                format!(
                    "{{\"path\":{},\"bytes\":{}}}",
                    json_escape_str(&doc.path),
                    doc.metrics.full_bytes
                )
            })
            .collect();
        let oversized_chains_json: Vec<String> = oversized_chains
            .iter()
            .map(|(dir, bytes)| {
                format!(
                    "{{\"dir\":{},\"bytes\":{bytes}}}",
                    json_escape_str(&dir.to_string_lossy())
                )
            })
            .collect();
        let total_skills = bundle.repo.skills.len();
        let script_backed = bundle.repo.skills.iter().filter(|s| s.has_scripts).count();
        let frontmatter_tokens: usize = bundle
            .repo
            .skills
            .iter()
            .map(|s| s.frontmatter_tokens)
            .sum();
        let gone_names_json = match &names {
            None => String::new(),
            Some((_, false)) => "  \"gone_names\": null,\n".to_string(),
            Some((gone, true)) => format!(
                "  \"gone_names\": [{}],\n",
                gone.iter()
                    .map(|name| name.json())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        format!(
            "{{\n  \"ok\": {ok},\n  \"coverage_policy\": \"{}\",\n  \"coverage_gaps\": {coverage_gaps},\n  \"entry_coverage\": {{\"startup\": {}, \"other_entry\": {}, \"no_known_route\": {}, \"intentionally_local\": {}}},\n  \"missing_entries\": [{}],\n  \"reachable_docs\": {},\n  \"total_docs\": {},\n  \"strict_jit_reachable_docs\": {},\n  \"orphan_docs\": {},\n  \"unrouted_docs\": {},\n  \"active_dead_links\": {},\n  \"active_dead_anchors\": {},\n  \"sealed_dead_links\": {},\n  \"sealed_dead_anchors\": {},\n  \"strict_jit_sccs\": {},\n  \"unsatisfiable_paths\": {},\n  \"directive_errors\": {},\n  \"drafted_rows\": {},\n  \"open_conflicts\": {},\n  \"startup_bytes\": {},\n  \"max_startup_bytes\": {max_startup_bytes},\n  \"max_repo_instruction_chain_bytes\": {max_chain},\n  \"max_instruction_chain_bytes\": {max_chain_bytes},\n  \"oversized_files\": [{}],\n  \"oversized_chains\": [{}],\n  \"skill_count\": {total_skills},\n  \"script_backed_skills\": {script_backed},\n  \"skill_frontmatter_tokens\": {frontmatter_tokens},\n{gone_names_json}  \"notes\": [{}]\n}}\n",
            policy.as_str(),
            entries.startup.len(),
            entries.other_entry,
            entries.uncovered.len(),
            entries.intentionally_local,
            entries
                .missing_entries
                .iter()
                .map(|path| json_escape_str(path))
                .collect::<Vec<_>>()
                .join(","),
            m.reachable_docs,
            m.total_docs,
            m.strict_jit_reachable_docs,
            m.orphan_docs,
            m.unrouted_docs,
            m.active_dead_links,
            m.active_dead_anchors,
            m.sealed_dead_links,
            m.sealed_dead_anchors,
            m.strict_jit_sccs,
            m.unsatisfiable_paths,
            bundle.repo.directive_errors.len(),
            drafted.len(),
            conflicts.len(),
            m.startup_bytes,
            oversized_files_json.join(","),
            oversized_chains_json.join(","),
            notes
                .iter()
                .map(|note| json_escape_str(note))
                .collect::<Vec<_>>()
                .join(","),
        )
    } else {
        let skills_suffix = if bundle.repo.skills.is_empty() {
            String::new()
        } else {
            let total = bundle.repo.skills.len();
            let script_backed = bundle.repo.skills.iter().filter(|s| s.has_scripts).count();
            let prose_only = total - script_backed;
            let frontmatter_tokens: usize = bundle
                .repo
                .skills
                .iter()
                .map(|s| s.frontmatter_tokens)
                .sum();
            format!(
                ", skills={total} (script_backed={script_backed}, prose_only={prose_only}, frontmatter_tokens={frontmatter_tokens})"
            )
        };

        format!(
            "validate: {} (docs={}/{}, strict_jit={}, orphans={}{}, active_dead_links={}, active_dead_anchors={}, sealed_dead=({}/{}), strict_sccs={}, unsatisfiable={}, drafted_rows={}, open_conflicts={}, startup_bytes={}/{}, max_repo_instruction_chain={}/{}{}{})\n",
            if ok { "PASS" } else { "FAIL" },
            m.reachable_docs,
            m.total_docs - m.unrouted_docs,
            m.strict_jit_reachable_docs,
            m.orphan_docs,
            if m.unrouted_docs > 0 {
                format!(", unrouted={}", m.unrouted_docs)
            } else {
                String::new()
            },
            m.active_dead_links,
            m.active_dead_anchors,
            m.sealed_dead_links,
            m.sealed_dead_anchors,
            m.strict_jit_sccs,
            m.unsatisfiable_paths,
            drafted.len(),
            conflicts.len(),
            m.startup_bytes,
            max_startup_bytes,
            max_chain,
            max_chain_bytes,
            match &names {
                None => String::new(),
                Some((_, false)) => ", gone_names=unknown".to_string(),
                Some((gone, true)) => format!(", gone_names={}", gone.len()),
            },
            skills_suffix,
        )
    };

    say(format!(
        "Entry-point coverage ({} policy): {} from startup, {} from another entry, {} intentionally local, {} with no known route.",
        policy.as_str(),
        entries.startup.len(),
        entries.other_entry,
        entries.intentionally_local,
        entries.uncovered.len()
    ));
    let loaded = entries.loaded_by_client(&bundle.compiled);
    if loaded > 0 && policy == CoveragePolicy::Startup {
        say(format!(
            "{loaded} of those from another entry count in `docs=`: the client loads a nested instruction file or skill that reaches them."
        ));
    }
    for path in &entries.missing_entries {
        say(format!("Declared entry is outside the inventory: {path}"));
    }
    for (path, line) in conflicts {
        say(format!("Open conflict: {path}:{line}"));
    }
    for doc in oversized_files {
        say(format!(
            "Instruction file exceeds {max_startup_bytes} bytes: {} ({} bytes)",
            doc.path, doc.metrics.full_bytes
        ));
    }
    for (dir, bytes) in oversized_chains {
        say(format!(
            "Instruction chain to ./{} exceeds {max_chain_bytes} bytes ({bytes} bytes)",
            dir.display()
        ));
    }

    if policy == CoveragePolicy::EntryPoints {
        for path in &entries.uncovered {
            say(format!("No known route: {path}"));
        }
        if entries.other_entry > 0 {
            say(format!(
                "Note: {} documents rely on another entry point. Run `report` for their branches.",
                entries.other_entry
            ));
        }
    } else if m.orphan_docs > 0 {
        say(format!("Orphan documents ({}):", m.orphan_docs));
        let names: Vec<&str> = bundle
            .reduced
            .orphan_plan
            .iter()
            .map(|o| o.orphan.as_str())
            .collect();
        let owners = jit_doc_tree::fix::owners_for(&bundle.repo, &bundle.compiled, &names);
        for o in &bundle.reduced.orphan_plan {
            // The line `fix` would convert, or else the first that names the orphan.
            let named = match &owners[&o.orphan] {
                jit_doc_tree::fix::Owner::Mention { doc, line } => Some((doc, *line)),
                _ => bundle
                    .repo
                    .code_mentions
                    .get(&o.orphan)
                    .and_then(|m| m.first())
                    .map(|(doc, line, _)| (doc, *line)),
            };
            let hint = match named {
                Some((doc, line)) => format!(" (named in code at {doc}:{line}, not linked)"),
                None => String::new(),
            };
            if owners[&o.orphan] == jit_doc_tree::fix::Owner::Unowned {
                say(format!(
                    "  - {} -> needs a domain route: no index owns its folder{hint}",
                    o.orphan
                ));
                continue;
            }
            say(format!(
                "  - {} -> suggest `{}`{hint}",
                o.orphan, o.recommended_router
            ));
        }
    }
    for d in bundle.repo.dead_links.iter().filter(|d| !d.sealed_source) {
        say(format!(
            "Active dead link: {}:{} `{}` -> `{}`",
            d.from, d.line, d.raw_target, d.resolved
        ));
    }
    for d in bundle.repo.dead_anchors.iter().filter(|d| !d.sealed_source) {
        say(format!(
            "Active dead anchor: {}:{} `{}` -> `{}`",
            d.from, d.line, d.raw_target, d.resolved
        ));
    }
    match &names {
        Some((gone, true)) => {
            for name in gone {
                say(format!("Gone name: {}", name.describe()));
            }
        }
        Some((_, false)) => say(format!("Names not checked: {}", names::NO_HISTORY)),
        None => {}
    }
    for (path, line) in drafted {
        say(format!(
            "Drafted route: {path}:{line} contains `{}`; verify the target and placement, then remove the marker",
            jit_doc_tree::fix::DRAFT_MARKER.trim_end()
        ));
    }
    for scc in &bundle.reduced.strict_sccs {
        say(format!("Strict JIT cycle (SCC): {}", scc.join(" <-> ")));
    }
    for err in &bundle.repo.directive_errors {
        say(format!(
            "Directive error: {}:{} {}",
            err.path, err.line, err.message
        ));
    }

    for note in notes {
        say(format!("Note: {note}"));
    }
    Validated {
        ok,
        summary,
        findings,
    }
}

/// Everything `validate` checks. The names in the guides are part of it when the configuration says so, or when
/// `with_names` asks for them and the history can tell.
fn validated(
    repo_root: &Path,
    opts: &CliOpts,
    bundle: &AnalysisBundle,
    texts: &BTreeMap<String, String>,
    with_names: bool,
) -> Result<Validated, String> {
    let (rev, config) = (opts.rev.as_deref(), &bundle.repo.config);
    let drafted = jit_doc_tree::fix::drafted_rows(repo_root, rev, config)?;
    let mut scope_notes = jit_doc_tree::parser::scope_notes(repo_root, rev, config);
    let mut names = None;
    if config.validate_names || with_names {
        let found = names::find(&names::Scope {
            repo_root,
            rev,
            root_doc: &opts.root_doc,
            config,
            docs: &[],
            only: None,
        })?;
        if config.validate_names || found.unknown().is_empty() {
            names = Some(found);
        } else {
            scope_notes.push(format!("names were not checked: {}", names::NO_HISTORY));
        }
    }
    Ok(check_tree(
        bundle,
        names.as_ref(),
        &drafted,
        &open_conflicts(texts),
        opts,
        &scope_notes,
    ))
}

/// The commit a change started from: where it left the default branch. On that branch, the commit before `rev`, or the
/// last commit when the working tree is read.
fn started_from(repo_root: &Path, rev: Option<&str>) -> Option<String> {
    let ask = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(args)
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_string())
    };
    let commit = |name: &str| ask(&["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")]);
    let tip = commit(rev.unwrap_or("HEAD"))?;
    let base = [
        "origin/HEAD",
        "origin/main",
        "origin/master",
        "main",
        "master",
    ]
    .into_iter()
    .find_map(commit)
    .and_then(|main| ask(&["merge-base", &tip, &main]));
    match base {
        Some(base) if base != tip => Some(base),
        _ if rev.is_some() => commit(&format!("{tip}^")),
        _ => Some(tip),
    }
}

/// The commit that last wrote the links.
fn links_commit(repo_root: &Path, rev: Option<&str>) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "log",
            "-1",
            "--format=%H",
            rev.unwrap_or("HEAD"),
            "--",
            LINKS_FILE,
        ])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let commit = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !commit.is_empty()).then_some(commit)
}

fn save_links(repo_root: &Path, saved: &Saved) -> Result<(), String> {
    fs::write(repo_root.join(LINKS_FILE), write_links(saved))
        .map_err(|e| format!("cannot write {LINKS_FILE}: {e}"))?;
    eprintln!(
        "{} written to {LINKS_FILE}; commit it with the documents",
        counted(saved.links.len(), "link", "links")
    );
    Ok(())
}

fn run_audit(
    repo_root: &Path,
    opts: &CliOpts,
    bundle: &AnalysisBundle,
) -> Result<ExitCode, String> {
    let rev = opts.rev.as_deref();
    if opts.save && rev.is_some() {
        return Err("--save writes the working tree and cannot be combined with --rev".to_string());
    }
    if opts.verdicts.is_some() && !opts.save {
        return Err("--verdicts is read with --save".to_string());
    }
    let config = &bundle.repo.config;
    let now = read_documents(repo_root, rev, config)?;
    let before = match &opts.before {
        Some(before) => Some(before.clone()),
        None => started_from(repo_root, rev),
    };
    let at = |commit: &str| read_documents(repo_root, Some(commit), config);
    let before_docs = before.as_deref().map(at).transpose()?;
    let saved = load_links(repo_root, rev)?;
    // In a shallow clone the commit may be missing; the texts are only shown.
    let linked_docs = saved
        .as_ref()
        .and_then(|_| links_commit(repo_root, rev))
        .and_then(|commit| at(&commit).ok());
    let tree = Tree::new(repo_root, rev)?;
    let listed = saved.as_ref().map(|saved| saved.unaudited.clone());
    let (unaudited, lost) = follow(&listed.unwrap_or_default(), linked_docs.as_ref(), &now);
    for doc in lost {
        eprintln!(
            "note: {doc} is listed as not audited and is gone; if it was moved, judge its statements under the new name"
        );
    }
    let texts = Texts {
        unaudited: &unaudited,
        now: &now,
        before: before_docs.as_ref(),
        linked: linked_docs.as_ref(),
    };
    let mut found = audit(&texts, saved.as_ref().map(|saved| &saved.links), &tree);
    if opts.save {
        let Some(old) = &saved else {
            return Err(format!("there is no {LINKS_FILE} yet; `init` makes it"));
        };
        let verdicts = match &opts.verdicts {
            Some(path) => Verdicts::read(path)?,
            None => Verdicts::default(),
        };
        let old_docs = linked_docs.as_ref().unwrap_or(&now);
        for note in init::unknown(old_docs, &now, &verdicts) {
            eprintln!("note: {note}");
        }
        match settle(&found, &old.links, &verdicts, &now, &tree) {
            Ok(links) => {
                let kept = Saved {
                    links,
                    unaudited: unaudited.clone(),
                };
                save_links(repo_root, &kept)?;
                found = audit(&texts, Some(&kept.links), &tree);
            }
            Err(problems) => {
                print(&format!(
                    "audit: not saved\n    {}\n",
                    problems.join("\n    ")
                ))?;
                return Ok(ExitCode::from(1));
            }
        }
    }
    let structure = validated(repo_root, opts, bundle, &now, true)?;
    let ok = found.is_settled() && structure.ok;
    let before = before.as_deref();
    let short = before.map(|rev| if rev.len() == 40 { &rev[..10] } else { rev });
    let text = if opts.json || opts.format.as_deref() == Some("json") {
        eprint!("{}", structure.findings);
        format!(
            "{{\"ok\":{ok},{},\"validate\":{}}}\n",
            found.json(before),
            structure.summary.trim_end()
        )
    } else {
        format!(
            "{}\n{}{}",
            found.text(short),
            structure.summary,
            structure.findings
        )
    };
    write_or_print(opts.out.as_deref(), &text)?;
    Ok(ExitCode::from(u8::from(!ok)))
}

fn run_init(repo_root: &Path, opts: &CliOpts) -> Result<ExitCode, String> {
    if opts.rev.is_some() {
        return Err("`init` follows work in the working tree; it does not take --rev".to_string());
    }
    let saved = load_links(repo_root, None)?;
    let known = saved.as_ref().map(|saved| {
        let links = counted(saved.links.len(), "link", "links");
        let mut names: Vec<&str> = saved.unaudited.iter().map(String::as_str).collect();
        let more = names.len().saturating_sub(12);
        names.truncate(12);
        let mut names = names.join(", ");
        if more > 0 {
            names.push_str(&format!(" and {more} more; that file lists them all"));
        }
        if saved.unaudited.is_empty() {
            format!(
                "init: this repository is set up already, with {links} in {LINKS_FILE}. For a change, run `audit`. To audit everything anew, run `init --again --work <DIR>` with a new folder.\n"
            )
        } else {
            format!(
                "init: this repository is set up in part, with {links} in {LINKS_FILE}. {} not audited yet: {}\nTo go on with them, run `init --work <DIR>` with a new folder. For a change, run `audit`.\n",
                counted(saved.unaudited.len(), "document is", "documents are"),
                names
            )
        }
    });
    let goes_on = saved
        .as_ref()
        .is_some_and(|saved| !saved.unaudited.is_empty());
    let Some(work) = &opts.work else {
        print(&known.unwrap_or_else(|| {
            "init: not begun. Run `init --work <DIR>` with a folder outside the repository, then follow the skill: this command prepares the work and checks it, and an agent or a person does it.\n".to_string()
        }))?;
        return Ok(ExitCode::SUCCESS);
    };
    let base_file = work.join("base");
    let config = load_config(repo_root, opts.config.as_deref())?;
    if !base_file.exists() {
        if let Some(known) = known.filter(|_| !opts.again && !goes_on) {
            print(&known)?;
            return Ok(ExitCode::from(1));
        }
        let earlier = saved.filter(|_| goes_on && !opts.again);
        return begin(repo_root, opts, work, &config, earlier.as_ref());
    }
    let base = fs::read_to_string(&base_file)
        .map_err(|e| format!("cannot read {}: {e}", base_file.display()))?;
    let base = base.trim();
    validate_rev_arg(base)?;
    let old = read_documents(repo_root, Some(base), &config)?;
    let now = read_documents(repo_root, None, &config)?;
    let verdicts = Verdicts::read(&work.join("verdicts"))?;
    let sealed = |doc: &str| config.is_sealed_evidence(doc);
    let old_tree = Tree::new(repo_root, Some(base))?;
    let tree = Tree::new(repo_root, None)?;
    if opts.review {
        if opts.save {
            return Err("--review only prints; run --save by itself".to_string());
        }
        let at_start = init::review(&old, &verdicts, &old_tree, &BTreeSet::new());
        let known = jit_doc_tree::content::all_statements(&old);
        let known = known.iter().map(|statement| statement.id()).collect();
        let since = init::review(&now, &verdicts, &tree, &known);
        let mut out = "review: for each true statement, do these lines prove every part of it? For each wrong one, does the code really say otherwise?\n".to_string();
        out.push_str(&at_start);
        if !since.is_empty() {
            out.push_str("\nNew or edited since the start\n");
            out.push_str(&since);
        }
        write_or_print(opts.out.as_deref(), &out)?;
        return Ok(ExitCode::SUCCESS);
    }
    let scope = init::Scope::read(work, &old);
    if let Some(count) = opts.parts {
        return split(work, &init::parts(&old, &verdicts, &sealed, &scope, count));
    }
    if let Some(part) = &opts.part {
        let mut path = part.clone();
        if !path.exists() {
            path = work.join("parts").join(part).with_extension("txt");
        }
        let list = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let (report, done) = init::part_report(&name, &list, &old, &verdicts, &old_tree);
        write_or_print(opts.out.as_deref(), &report)?;
        return Ok(ExitCode::from(u8::from(!done)));
    }
    let (old_links, wrong) = init::links_before(&old, &verdicts, &old_tree);
    let problems = [verdicts.problems.clone(), wrong].concat();
    let (mut before, _) = init::verdict_stage("before", &old, &verdicts, &sealed, &scope, problems);
    before.details.extend(init::unknown(&old, &now, &verdicts));
    let (mut links, wrong) = init::links_after(&old, &now, &verdicts, &old_links, &tree);
    let (after, later) = init::verdict_stage("after", &now, &verdicts, &sealed, &scope, wrong);
    if let Some(saved) = saved.as_ref().filter(|_| work.join("earlier.txt").exists()) {
        links.extend(init::links_earlier(saved, &now, &verdicts, &tree));
    }
    let wanted = Saved {
        links,
        unaudited: later.keys().cloned().collect(),
    };
    // A wrong statement that went needs no second line in the ledger.
    let ledger_path = work.join("ledger.md");
    let mut ledger = fs::read_to_string(&ledger_path).unwrap_or_default();
    ledger = init::with_corrections(&ledger, &verdicts);
    let (report, preserved) = preserve_report(repo_root, opts, base, &ledger, &config)?;
    let still = init::still_wrong(&now, &verdicts);
    let begun = old != now || before.done == Some(true);
    let mut stages = vec![
        before,
        init::task_stage(work),
        init::text_stage(begun, preserved, &report, &still),
        after,
        init::trial_stage(work),
    ];
    let mut saved = saved;
    if opts.save {
        let open: Vec<&str> = [&stages[0], &stages[2], &stages[3]]
            .into_iter()
            .filter(|stage| stage.done != Some(true))
            .map(|stage| stage.name)
            .collect();
        if open.is_empty() {
            save_links(repo_root, &wanted)?;
            saved = Some(wanted.clone());
        } else {
            print(&init::render(&stages, &scope, &later))?;
            print(&format!("\nNot saved: {} still open\n", open.join(", ")))?;
            return Ok(ExitCode::from(1));
        }
    }
    stages.push(init::links_stage(saved.as_ref(), &wanted));
    let text = init::render(&stages, &scope, &later);
    write_or_print(opts.out.as_deref(), &text)?;
    Ok(ExitCode::SUCCESS)
}

/// Write the lists of `init --parts` in place of those of an earlier call.
fn split(work: &Path, parts: &[String]) -> Result<ExitCode, String> {
    let folder = work.join("parts");
    let failed = |e: std::io::Error| format!("cannot write {}: {e}", folder.display());
    fs::create_dir_all(&folder).map_err(failed)?;
    for entry in fs::read_dir(&folder).map_err(failed)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with("part-") {
            fs::remove_file(entry.path()).map_err(failed)?;
        }
    }
    if parts.is_empty() {
        print("init: no statement of this step waits for a verdict\n")?;
    }
    for (at, text) in parts.iter().enumerate() {
        let path = folder.join(format!("{}.txt", init::part_name(at)));
        fs::write(&path, text).map_err(failed)?;
        let head = text.lines().next().unwrap_or("");
        print(&format!("{}\n    {head}\n", path.display()))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Record the commit and what the documents say there.
fn begin(
    repo_root: &Path,
    opts: &CliOpts,
    work: &Path,
    config: &jit_doc_tree::config::RepoConfig,
    earlier: Option<&Saved>,
) -> Result<ExitCode, String> {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(args)
            .output();
        let out = out.map_err(|e| format!("cannot run git: {e}"))?;
        if !out.status.success() {
            return Err("`init` needs a Git repository with a commit".to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let base = git(&["rev-parse", "--verify", "HEAD"])?;
    let changed = git(&["status", "--porcelain", "--untracked-files=no"])?;
    if !changed.is_empty() {
        return Err(
            "there are uncommitted changes; commit or stash them, so that the run starts from a commit"
                .to_string(),
        );
    }
    fs::create_dir_all(work.join("verdicts"))
        .map_err(|e| format!("cannot make {}: {e}", work.display()))?;
    let inside = work
        .canonicalize()
        .ok()
        .zip(repo_root.canonicalize().ok())
        .is_some_and(|(work, root)| work.starts_with(root));
    if inside {
        let _ = fs::remove_dir(work.join("verdicts"));
        let _ = fs::remove_dir(work);
        return Err("--work is inside the repository; choose a folder outside it".to_string());
    }
    let docs = read_documents(repo_root, Some(&base), config)?;
    let inventory = render_inventory(
        &docs,
        |path| jit_doc_tree::parser::is_client_instruction_file(path, &opts.root_doc, config),
        opts.all_names,
    );
    let write = |name: &str, text: &str| {
        fs::write(work.join(name), text).map_err(|e| format!("cannot write {name}: {e}"))
    };
    write("statements.txt", &inventory)?;
    let mut steps = "To audit a part of the documents in this step, name them in scope.txt there, one path, folder or pattern a line.".to_string();
    if let Some(saved) = earlier {
        let linked = links_commit(repo_root, None)
            .and_then(|commit| read_documents(repo_root, Some(&commit), config).ok());
        let (left, _) = follow(&saved.unaudited, linked.as_ref(), &docs);
        let done: Vec<&str> = docs
            .keys()
            .filter(|doc| !left.contains(*doc))
            .map(String::as_str)
            .collect();
        write("earlier.txt", &format!("{}\n", done.join("\n")))?;
        steps = format!(
            "{} audited in an earlier step (earlier.txt), {} to go. {steps}",
            counted(done.len(), "document was", "documents were"),
            left.len()
        );
    }
    write("base", &format!("{base}\n"))?;
    print(&format!(
        "init: begun at {}. {} lists every statement with its ID; put a verdict for each in .txt files under {}. Run the same command again to see what is left. {steps}\n{}\n",
        &base[..10],
        work.join("statements.txt").display(),
        work.join("verdicts").display(),
        inventory.lines().next().unwrap_or("")
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn size(bytes: usize) -> String {
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    let tenths = (bytes + 50) / 100;
    format!("{}.{} KB", tenths / 10, tenths % 10)
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn render_clients(out: &mut String, all: &[Client]) {
    let width = all
        .iter()
        .flat_map(|client| &client.loaded)
        .map(|file| file.path.chars().count())
        .max()
        .unwrap_or(0);
    for client in all {
        let mut label = client.name;
        for file in &client.loaded {
            let mut tail = String::new();
            if let Some(by) = &file.imported_by {
                let _ = write!(tail, "  imported by {by}");
            }
            if let Some(cut) = &file.cut {
                let _ = write!(tail, "  CUT at line {}", cut.line);
            }
            let size = size(file.bytes);
            let _ = writeln!(out, "{label:<13}{:<width$}  {size:>9}{tail}", file.path);
            label = "";
        }
        for note in &client.notes {
            let _ = writeln!(out, "{label:<13}{note}");
            label = "";
        }
    }
}

fn render_rules(out: &mut String, rules: &Rules, every_rule: bool) {
    let groups = [
        (
            &rules.mentioned,
            "a check mentions something the rule names",
            every_rule,
        ),
        (
            &rules.judgment,
            "the rule names nothing a script could look for, so it rests on the agent's judgment",
            every_rule,
        ),
        (
            &rules.unmentioned,
            "no check mentions what the rule names; if breaking it does damage, give it a hook, permission rule or test",
            true,
        ),
    ];
    let total: usize = groups.iter().map(|(rules, ..)| rules.len()).sum();
    let _ = writeln!(
        out,
        "\nFirm rules (\"never\", \"must\", \"always\") in those files: {total}"
    );
    for (rules, meaning, listed) in groups {
        if rules.is_empty() {
            continue;
        }
        let _ = writeln!(out, "  {}: {meaning}", rules.len());
        for rule in rules.iter().filter(|_| listed) {
            let _ = writeln!(out, "    {}:{}  {}", rule.doc, rule.line, rule.text);
        }
    }
}

/// What each agent client receives, and what else enforces it. Exits 1 when something written for an agent does not
/// reach it, or a hook cannot run.
fn run_agents(repo_root: &Path, opts: &CliOpts) -> Result<ExitCode, String> {
    if opts.rev.is_some() {
        return Err("`agents` reads the working tree; it does not take --rev".to_string());
    }
    if opts.json || opts.format.is_some() {
        return Err("`agents` prints text only".to_string());
    }
    let repo = fs::canonicalize(repo_root)
        .map_err(|e| format!("cannot open {}: {e}", repo_root.display()))?;
    let asked_dir = if opts.dir.is_absolute() {
        fs::canonicalize(&opts.dir).unwrap_or_else(|_| opts.dir.clone())
    } else {
        opts.dir.clone()
    };
    let folder = asked_dir.strip_prefix(&repo).unwrap_or(&asked_dir);
    let folder: PathBuf = folder
        .components()
        .filter(|part| !matches!(part, std::path::Component::CurDir))
        .collect();
    let inside = folder
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    if !inside || !repo.join(&folder).is_dir() {
        return Err(format!(
            "--dir {} is not a folder in the repository",
            opts.dir.display()
        ));
    }
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        // `repo` has no symlinks in it, so the comparison needs a home without them.
        .map(|home| fs::canonicalize(&home).unwrap_or(home));
    let start = Start {
        repo: &repo,
        folder: &folder,
    };
    let tracked = tracked_files(&repo);
    let ignored = |path: &str| {
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["check-ignore", "-q", "--", path])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    let asked =
        |name: &str| opts.agents.is_empty() || opts.agents.iter().any(|agent| agent == name);
    let named: Vec<&str> = AGENTS.into_iter().filter(|name| asked(name)).collect();
    let all = clients(&named, &start, home.as_deref());
    let checks = read_checks(&repo, &asked, &tracked, &ignored);
    let rules = read_rules(&all, &checks);

    let mut out = String::new();
    let _ = writeln!(
        out,
        "Loaded when an agent starts in {}\n",
        if folder.as_os_str().is_empty() {
            "the repository root".to_string()
        } else {
            format!("{}/", folder.display())
        }
    );
    render_clients(&mut out, &all);
    let mut nested = nested_files(&tracked, &folder);
    nested.retain(|path| {
        !all.iter()
            .flat_map(|client| &client.loaded)
            .any(|file| file.path == *path)
    });
    if !nested.is_empty() {
        let _ = writeln!(
            out,
            "\nFiles in subfolders, not loaded from here: {}\n  Claude Code and Gemini CLI add theirs when they open a file in that folder. For Codex and Antigravity, start the\n  agent there. Check one with `--dir <folder>`.",
            nested.join(", ")
        );
    }

    let _ = writeln!(
        out,
        "\nChecks: {}, {}, {}",
        counted(checks.hooks.len(), "agent hook", "agent hooks"),
        counted(
            checks.permissions,
            "permission rule that denies or asks",
            "permission rules that deny or ask"
        ),
        counted(checks.gates, "Git hook or CI file", "Git hook and CI files")
    );
    for hook in &checks.hooks {
        let _ = writeln!(out, "  {} {}  {}", hook.file, hook.event, hook.command);
    }
    if tracked.is_empty() {
        out.push_str("  Git tracks no files here, so Git hooks, CI files and files in subfolders were not checked\n");
    }
    for note in &checks.notes {
        let _ = writeln!(out, "  {note}");
    }
    render_rules(&mut out, &rules, opts.all_rules);

    let problems: Vec<&String> = all
        .iter()
        .flat_map(|client| &client.problems)
        .chain(&checks.problems)
        .collect();
    if problems.is_empty() {
        out.push_str("\nNo problems found.\n");
    } else {
        let _ = writeln!(out, "\nProblems: {}", problems.len());
        for problem in &problems {
            let _ = writeln!(out, "  {problem}");
        }
    }
    write_or_print(opts.out.as_deref(), &out)?;
    Ok(ExitCode::from(u8::from(!problems.is_empty())))
}

/// The report of `preserve`, and whether every statement at `before_rev` is accounted for.
fn preserve_report(
    repo_root: &Path,
    opts: &CliOpts,
    before_rev: &str,
    ledger: &str,
    config: &jit_doc_tree::config::RepoConfig,
) -> Result<(String, bool), String> {
    let before_config = load_config_at_rev(repo_root, before_rev, opts.config.as_deref())?;
    let before_state = read_preserve_before_documents(
        repo_root,
        before_rev,
        opts.rev.as_deref(),
        &before_config,
        config,
    )?;
    let (mut after, aliases) = read_documents_with_aliases(repo_root, opts.rev.as_deref(), config)?;
    let conflicts = open_conflicts(&after);
    for (alias, owner) in &aliases {
        if before_state.docs.contains_key(alias)
            && let Some(text) = after.get(owner).cloned()
        {
            after.insert(alias.clone(), text);
        }
    }
    let routed = match opts.rev.as_deref() {
        Some(rev) => parse_repo_at_rev_with_options(
            repo_root,
            rev,
            &opts.root_doc,
            &[],
            opts.config.as_deref(),
        ),
        None => parse_repo_with_options(repo_root, &opts.root_doc, &[], opts.config.as_deref()),
    }
    .map(|repo| link_routed_docs(&repo))
    .unwrap_or_default();
    let startup = Startup {
        scope: Box::new(|path| {
            jit_doc_tree::parser::is_client_instruction_file(path, &opts.root_doc, config)
                .then(|| startup_folder(path, &opts.root_doc, config))
        }),
        routed: Box::new(|path| routed.contains(path)),
    };
    let (mut report, ok) = check_preserved(&startup, &before_state.docs, &after, ledger, |path| {
        after.get(path).cloned().or_else(|| {
            if opts.rev.is_none() {
                fs::read_to_string(repo_root.join(path)).ok()
            } else {
                None
            }
        })
    })?;
    report.push_str(&format!(
        "\nOpen conflicts: {} `jit-open-conflict` markers\n",
        conflicts.len()
    ));
    for (path, line) in &conflicts {
        report.push_str(&format!("    {path}:{line}\n"));
    }
    if before_state.excluded_still_present > 0 || !before_state.excluded_deleted.is_empty() {
        use std::fmt::Write as _;
        let _ = writeln!(
            report,
            "\nExcluded by current config compared to `{before_rev}`: {} files still present (their statements were not checked), {} deleted files (checked above)",
            before_state.excluded_still_present,
            before_state.excluded_deleted.len()
        );
        for path in &before_state.excluded_deleted {
            let _ = writeln!(report, "    deleted under exclude_prefixes: {path}");
        }
    }
    Ok((report, ok))
}

fn run() -> Result<ExitCode, String> {
    let Some(opts) = parse_args()? else {
        return Ok(ExitCode::SUCCESS);
    };
    let repo_root = find_repo_root(opts.repo.clone(), opts.rev.is_some())?;
    if opts.sub == "agents" {
        return run_agents(&repo_root, &opts);
    }
    if opts.sub == "init" {
        return run_init(&repo_root, &opts);
    }
    if opts.sub == "inventory" {
        let config = load_config(&repo_root, opts.config.as_deref())?;
        let docs = read_documents(&repo_root, opts.rev.as_deref(), &config)?;
        let inventory = render_inventory(
            &docs,
            |path| jit_doc_tree::parser::is_client_instruction_file(path, &opts.root_doc, &config),
            opts.all_names,
        );
        write_or_print(opts.out.as_deref(), &inventory)?;
        return Ok(ExitCode::SUCCESS);
    }
    if opts.sub == "names" {
        let as_json = match opts.format.as_deref() {
            None => opts.json,
            Some("json") => true,
            Some(other) => return Err(format!("unsupported format `{other}` for names")),
        };
        let config = match opts.rev.as_deref() {
            Some(rev) => load_config_at_rev(&repo_root, rev, opts.config.as_deref())?,
            None => load_config(&repo_root, opts.config.as_deref())?,
        };
        let found = names::find(&names::Scope {
            repo_root: &repo_root,
            rev: opts.rev.as_deref(),
            root_doc: &opts.root_doc,
            config: &config,
            docs: &opts.docs,
            only: None,
        })?;
        for pattern in &found.unmatched {
            eprintln!("note: --docs `{pattern}` matches no document in the inventory");
        }
        let text = if as_json {
            found.json()
        } else {
            found.text(opts.all_names)
        };
        write_or_print(opts.out.as_deref(), &text)?;
        return Ok(ExitCode::SUCCESS);
    }
    if opts.sub == "preserve" {
        let config = load_config(&repo_root, opts.config.as_deref())?;
        let ledger = match &opts.ledger {
            Some(path) if !path.exists() => {
                eprintln!(
                    "note: {} does not exist yet; checking without a ledger",
                    path.display()
                );
                String::new()
            }
            Some(path) => fs::read_to_string(path)
                .map_err(|e| format!("failed to read ledger `{}`: {e}", path.display()))?,
            None => String::new(),
        };
        let before_rev = opts.before.as_deref().unwrap_or("HEAD");
        let ledger = match &opts.verdicts {
            Some(path) => init::with_corrections(&ledger, &Verdicts::read(path)?),
            None => ledger,
        };
        let (report, ok) = preserve_report(&repo_root, &opts, before_rev, &ledger, &config)?;
        write_or_print(opts.out.as_deref(), &report)?;
        return Ok(if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }
    let mut skill_dirs = opts.skills_dirs.clone();
    if opts.include_skills {
        let workspace_skills = repo_root.join(".agents/skills");
        if opts.rev.is_some() || workspace_skills.is_dir() {
            skill_dirs.push(workspace_skills);
        }
        if let Some(codex_skills) = env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".codex"))
            })
            .map(|base| base.join("skills"))
            .filter(|dir| dir.is_dir())
        {
            skill_dirs.push(codex_skills);
        }
    }
    if opts.sub == "fix" {
        if opts.rev.is_some() {
            return Err(
                "`fix` edits the working tree and cannot be combined with --rev".to_string(),
            );
        }
        let options = jit_doc_tree::fix::FixOptions {
            folder_indexes: opts.folder_indexes,
            fat_hub_bypasses: opts.fat_hub_bypasses,
            max_startup_bytes: opts.max_startup_bytes,
        };
        let outcome = jit_doc_tree::fix::run_fix_with(
            &repo_root,
            &opts.root_doc,
            opts.fat_hub_tokens,
            &skill_dirs,
            opts.config.as_deref(),
            opts.apply,
            &options,
        )?;
        let rendered = jit_doc_tree::fix::render_outcome(&outcome);
        if !rendered.stdout.is_empty() {
            print(&rendered.stdout)?;
        }
        eprint!("{}", rendered.stderr);
        return Ok(ExitCode::from(rendered.exit_code));
    }
    let bundle = match opts.rev.as_deref() {
        Some(rev) => analyze_repo_at_rev_with_options(
            &repo_root,
            rev,
            &opts.root_doc,
            opts.fat_hub_tokens,
            &skill_dirs,
            opts.config.as_deref(),
        )?,
        None => analyze_repo_with_options(
            &repo_root,
            &opts.root_doc,
            opts.fat_hub_tokens,
            &skill_dirs,
            opts.config.as_deref(),
        )?,
    };

    match opts.sub.as_str() {
        "validate" => {
            let texts = read_documents(&repo_root, opts.rev.as_deref(), &bundle.repo.config)?;
            let found = validated(&repo_root, &opts, &bundle, &texts, false)?;
            write_or_print(opts.out.as_deref(), &found.summary)?;
            // JSON output keeps stdout parseable.
            if opts.json || opts.format.as_deref() == Some("json") {
                eprint!("{}", found.findings);
            } else {
                print(&found.findings)?;
            }
            Ok(ExitCode::from(u8::from(!found.ok)))
        }
        "audit" => run_audit(&repo_root, &opts, &bundle),
        "compile" | "reduce" => {
            let fmt = opts.format.as_deref().unwrap_or("json");
            let text = match fmt {
                "json" => render::render_json(&bundle.repo, &bundle.compiled, &bundle.reduced),
                "markdown" | "md" => {
                    render::render_markdown(&bundle.repo, &bundle.compiled, &bundle.reduced)
                }
                other => return Err(format!("unsupported format `{other}` for {}", opts.sub)),
            };
            write_or_print(opts.out.as_deref(), &text)?;
            Ok(ExitCode::SUCCESS)
        }
        "graph" => {
            let fmt = opts.format.as_deref().unwrap_or("mermaid");
            let text = match fmt {
                "mermaid" | "mmd" => render::render_mermaid(
                    &bundle.repo,
                    &bundle.compiled,
                    &bundle.reduced,
                    opts.collapse_leaves,
                ),
                "dot" => render::render_dot(&bundle.repo, &bundle.compiled, &bundle.reduced),
                "json" => render::render_json(&bundle.repo, &bundle.compiled, &bundle.reduced),
                other => return Err(format!("unsupported graph format `{other}`")),
            };
            write_or_print(opts.out.as_deref(), &text)?;
            Ok(ExitCode::SUCCESS)
        }
        "report" => {
            let (md, json) = render::render_report(
                &bundle.repo,
                &bundle.compiled,
                &bundle.reduced,
                opts.out_json.is_some(),
            );
            if let (Some(p), Some(j)) = (&opts.out_json, json) {
                write_or_print(Some(p), &j)?;
            }
            if let Some(p) = &opts.out_mermaid {
                let m =
                    render::render_mermaid(&bundle.repo, &bundle.compiled, &bundle.reduced, true);
                write_or_print(Some(p), &m)?;
            }
            if let Some(p) = &opts.out_md {
                write_or_print(Some(p), &md)?;
            } else if let Some(p) = &opts.out {
                write_or_print(Some(p), &md)?;
            } else {
                print(&md)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown subcommand `{other}`; run with --help")),
    }
}

#[cfg(test)]
mod validate_tests {
    use super::*;

    #[test]
    fn nested_instruction_limits_use_one_file_per_ancestor_directory() {
        let files = [
            ("AGENTS.md", 20_000),
            ("sub/AGENTS.md", 20_000),
            ("sibling/AGENTS.override.md", 100),
            ("sibling/AGENTS.md", 20_000),
            ("sibling/deep/AGENTS.md", 800),
        ];
        let chains =
            instruction_chains(files.iter().map(|(name, bytes)| (Path::new(name), *bytes)));
        assert!(chains[Path::new("sub")] > CODEX_CHAIN_MAX_BYTES);
        assert_eq!(chains[Path::new("sibling/deep")], 20_900);
        assert_eq!(chains[Path::new("")], 20_000);
    }

    #[test]
    fn cli_parses_documented_byte_limit_and_json_flags() {
        let opts = parse_args_from(
            [
                "validate",
                "--repo",
                ".",
                "--max-startup-bytes",
                "16000",
                "--max-instruction-chain-bytes",
                "28000",
                "--json",
            ]
            .into_iter()
            .map(String::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(opts.max_startup_bytes, 16_000);
        assert_eq!(opts.max_instruction_chain_bytes, 28_000);
        assert!(opts.json);
    }

    #[test]
    fn validates_all_client_instruction_files_under_startup_byte_limit() {
        let cfg = jit_doc_tree::config::RepoConfig::default();
        assert!(jit_doc_tree::parser::is_client_instruction_file(
            "CLAUDE.md",
            "AGENTS.md",
            &cfg
        ));
        assert!(jit_doc_tree::parser::is_client_instruction_file(
            "packages/a/GEMINI.md",
            "AGENTS.md",
            &cfg
        ));
        assert!(!jit_doc_tree::parser::is_client_instruction_file(
            "tests/fixtures/CLAUDE.md",
            "AGENTS.md",
            &cfg
        ));
    }
}
