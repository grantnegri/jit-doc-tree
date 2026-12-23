//! Deterministic validator, constraint compiler, graph reducer, and token minimizer for JIT doc trees.

pub mod agents;
pub mod audit;
pub mod checks;
pub mod config;
pub mod content;
pub mod dominator;
pub mod entries;
pub mod fix;
pub mod git_tree;
pub mod graph;
pub mod guard;
pub mod init;
pub mod json_min;
mod links;
pub mod names;
pub mod parser;
pub mod proof;
pub mod reduce;
pub mod render;
mod shell;
pub mod tokens;
mod unicode_tables;

use std::path::{Path, PathBuf};

use dominator::immediate_dominators;
use graph::{CompiledGraph, compile_paths};
use parser::{
    ParsedRepo, parse_repo_at_rev_with_options, parse_repo_at_rev_with_skills,
    parse_repo_with_options, parse_repo_with_skills,
};
use reduce::{ReductionResult, build_adjacency, reduce_and_plan};

#[derive(Debug, Clone)]
pub struct AnalysisBundle {
    pub repo: ParsedRepo,
    pub compiled: CompiledGraph,
    pub reduced: ReductionResult,
}

pub fn analyze_repo(
    repo_root: &Path,
    root_doc: &str,
    fat_hub_override: Option<usize>,
) -> Result<AnalysisBundle, String> {
    analyze_repo_with_skills(repo_root, root_doc, fat_hub_override, &[])
}

pub fn analyze_repo_with_skills(
    repo_root: &Path,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
) -> Result<AnalysisBundle, String> {
    let repo = parse_repo_with_skills(repo_root, root_doc, skill_dirs)?;
    compile_parsed_repo(repo, fat_hub_override)
}

pub fn analyze_repo_with_options(
    repo_root: &Path,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
) -> Result<AnalysisBundle, String> {
    let repo = parse_repo_with_options(repo_root, root_doc, skill_dirs, config_path)?;
    compile_parsed_repo(repo, fat_hub_override)
}

pub fn analyze_repo_at_rev(
    repo_root: &Path,
    rev: &str,
    root_doc: &str,
    fat_hub_override: Option<usize>,
) -> Result<AnalysisBundle, String> {
    analyze_repo_at_rev_with_skills(repo_root, rev, root_doc, fat_hub_override, &[])
}

pub fn analyze_repo_at_rev_with_skills(
    repo_root: &Path,
    rev: &str,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
) -> Result<AnalysisBundle, String> {
    let repo = parse_repo_at_rev_with_skills(repo_root, rev, root_doc, skill_dirs)?;
    compile_parsed_repo(repo, fat_hub_override)
}

pub fn analyze_repo_at_rev_with_options(
    repo_root: &Path,
    rev: &str,
    root_doc: &str,
    fat_hub_override: Option<usize>,
    skill_dirs: &[PathBuf],
    config_path: Option<&Path>,
) -> Result<AnalysisBundle, String> {
    let repo = parse_repo_at_rev_with_options(repo_root, rev, root_doc, skill_dirs, config_path)?;
    compile_parsed_repo(repo, fat_hub_override)
}

fn compile_parsed_repo(
    repo: ParsedRepo,
    fat_hub_override: Option<usize>,
) -> Result<AnalysisBundle, String> {
    let raw_adj = build_adjacency(&repo.edges, false);
    let dominators = immediate_dominators(&repo.root_doc, &raw_adj);
    let compiled = compile_paths(&repo, &dominators, fat_hub_override);
    let reduced = reduce_and_plan(&repo, &compiled)?;
    Ok(AnalysisBundle {
        repo,
        compiled,
        reduced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn files_the_client_loads_are_reachable_and_imports_are_followed() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "jit_doc_tree_client_{}_{stamp}",
            std::process::id()
        ));
        let write = |path: &str, text: &str| {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("AGENTS.md", "# Rules\n\nSee [evals](evals/).\n");
        write("evals/README.md", "# Evals\n");
        write("CLAUDE.md", "@AGENTS.md\n@docs/claude.md\n");
        write("docs/claude.md", "# Claude only\n");
        write("src/AGENTS.md", "# Source rules\n");
        write("skills/x/SKILL.md", "# X\n");
        write("tests/fixtures/AGENTS.md", "# Fixture rules\n");
        write("packages/app/nested/SKILL.md", "# Not a root skill\n");
        write("sub/README.md", "<!-- jit-unrouted -->\n# Folder index\n");
        write("docs/lost.md", "# Nobody links here\n");
        std::os::unix::fs::symlink("gone.md\n", dir.join("README.md")).unwrap();
        track_fixture(&dir);
        let bundle = analyze_repo(&dir, "AGENTS.md", None).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let orphans: Vec<_> = bundle
            .reduced
            .orphan_plan
            .iter()
            .map(|p| p.orphan.as_str())
            .collect();
        assert_eq!(
            orphans,
            [
                "docs/lost.md",
                "packages/app/nested/SKILL.md",
                "tests/fixtures/AGENTS.md"
            ]
        );
        assert!(bundle.reduced.strict_sccs.is_empty());
    }

    fn track_fixture(dir: &Path) {
        for args in [
            &["init", "--quiet"][..],
            &["add", "--intent-to-add", "."][..],
        ] {
            let result = Command::new("git")
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }

    #[test]
    fn test_determinism_on_synthetic_tree() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-det-{nanos}"));
        fs::create_dir_all(dir.join("docs")).expect("mkdir");
        fs::write(
            dir.join("AGENTS.md"),
            "# Root\n\n| Task | Read |\n|---|---|\n| Index | [index](docs/index.md) |\n",
        )
        .expect("write root");
        fs::write(
            dir.join("docs/index.md"),
            "# Index\n\n| Task | Read |\n|---|---|\n| Guide | [guide](guide.md#usage) |\n",
        )
        .expect("write index");
        fs::write(
            dir.join("docs/guide.md"),
            "# Guide\n\nOverview.\n\n## Usage\n\nDetails here.\n",
        )
        .expect("write guide");

        track_fixture(&dir);
        let a = analyze_repo(&dir, "AGENTS.md", None).expect("analyze a");
        let b = analyze_repo(&dir, "AGENTS.md", None).expect("analyze b");
        let ja = render::render_json(&a.repo, &a.compiled, &a.reduced);
        let jb = render::render_json(&b.repo, &b.compiled, &b.reduced);
        assert_eq!(ja, jb);
        let ma = render::render_mermaid(&a.repo, &a.compiled, &a.reduced, true);
        let mb = render::render_mermaid(&b.repo, &b.compiled, &b.reduced, true);
        assert_eq!(ma, mb);
        assert_eq!(a.reduced.metrics.orphan_docs, 0);
        assert_eq!(a.reduced.metrics.active_dead_links, 0);
        assert_eq!(a.reduced.metrics.active_dead_anchors, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefers_task_routes_and_only_follows_links_in_the_selected_read_scope() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-routes-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        for (path, content) in [
            (
                "AGENTS.md",
                "# Root\n\nSee [shortcut](inside.md#inside).\n\n| Task | Read |\n|---|---|\n| Work | [Scoped index](index.md#first), [Full index](index.md), [Scope only](scope.md#first) |\n| Policy | [Values](values.md) |\n",
            ),
            (
                "index.md",
                "# Index\n\n## First\n\n### Subsection\n\n| Task | Read |\n|---|---|\n| Inside | [Target](inside.md) |\n\n## Second\n\n| Task | Read |\n|---|---|\n| Outside | [Target](outside.md) |\n",
            ),
            (
                "values.md",
                "# Authoritative policy values\n\n| Value | Where | Why authored | Reopen when |\n|---|---|---|---|\n| A unit rule | [Receipt](inside.md#inside) | Evidence | Owner changes it |\n",
            ),
            (
                "scope.md",
                "# Scope\n\n## First\n\nVisible.\n\n## Second\n\n| Outside | [Target](hidden.md) |\n",
            ),
            ("inside.md", "# Inside\n"),
            ("outside.md", "# Outside\n"),
            ("hidden.md", "# Hidden\n"),
        ] {
            fs::write(dir.join(path), content).unwrap();
        }
        track_fixture(&dir);
        let analysis = analyze_repo(&dir, "AGENTS.md", None).unwrap();
        let _ = fs::remove_dir_all(&dir);
        // The cheap reach used for coverage agrees with the routes it stands in for, guards and scopes included.
        let index = graph::RouteIndex::new(&analysis.repo);
        for root in analysis.repo.docs.keys() {
            assert!(
                index.alternate(root).into_keys().eq(index.reached(root)),
                "{root}"
            );
        }
        let paths = analysis.compiled.paths;
        let inside = &paths["inside.md"];
        assert_eq!(inside.hops.len(), 2);
        assert_eq!(inside.hops[0].guard_label, "Work — Scoped index");
        assert_eq!(
            inside.hops[0].read_mode,
            guard::ReadMode::Section("first".into())
        );
        assert_eq!(inside.hops[1].source_line, 9);
        assert!(inside.alt_paths.iter().any(|route| {
            route.last().is_some_and(|hop| {
                hop.from == "values.md" && hop.kind == parser::EdgeKind::CrossRef
            })
        }));
        assert!(
            inside
                .alt_paths
                .iter()
                .any(|route| route[0].guard_label == "Work — Full index")
        );
        assert!(
            inside
                .alt_paths
                .iter()
                .any(|route| route[0].kind == parser::EdgeKind::CrossRef)
        );
        let outside = &paths["outside.md"];
        assert_eq!(outside.hops[0].read_mode, guard::ReadMode::Full);
        assert_eq!(
            outside.hops[1].transit_cost,
            paths["index.md"].tokens.target_full
        );
        assert!(outside.alt_paths.is_empty());
        assert!(!paths["hidden.md"].reachable);
        assert!(!paths["hidden.md"].strict_jit_reachable);
    }

    #[test]
    fn reports_minimum_read_cost_without_replacing_authored_navigation() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-minimum-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let long_guide = format!(
            "# Long guide\n\n{}\n| Task | Read |\n|---|---|\n| Find the hub | [Hub](hub.md) |\n",
            "Background that is costly to read every time.\n".repeat(40)
        );
        for (path, content) in [
            (
                "AGENTS.md",
                "# Start\n\nSee [hub](hub.md).\n\n| Task | Read |\n|---|---|\n| Start | [Long guide](long.md) |\n",
            ),
            ("long.md", &long_guide),
            (
                "hub.md",
                "# Hub\n\n| Task | Read |\n|---|---|\n| Finish | [Leaf](leaf.md) |\n",
            ),
            ("leaf.md", "# Leaf\n"),
        ] {
            fs::write(dir.join(path), content).unwrap();
        }
        track_fixture(&dir);
        let analysis = analyze_repo(&dir, "AGENTS.md", None).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let leaf = &analysis.compiled.paths["leaf.md"];
        assert!(leaf.strict_jit_reachable);
        assert_eq!(leaf.hops[0].to, "long.md");
        assert_eq!(
            graph::minimum_read_tokens(&analysis.repo)["leaf.md"],
            leaf.tokens.total - analysis.repo.docs["long.md"].metrics.full_tokens
        );
    }

    #[test]
    fn structured_routes_keep_scope_and_use_manifest_cues() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-findings-{nanos}"));
        let docs = dir.join("research/docs");
        let staff = dir.join("staff");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(staff.join("docs/memory")).unwrap();
        fs::write(
            dir.join(".jit-doc-tree.toml"),
            concat!(
                "[[manifest]]\n",
                "path = \"staff/directory.json\"\n",
                "source_doc = \"staff/docs/README.md\"\n",
                "name_field = \"name\"\n",
                "group_field = \"department\"\n",
                "guard_key = \"staff.role\"\n",
                "template_target = \"staff/docs/memory/{id}.md\"\n",
                "template_guard_label = \"Staff role {name} ({id})\"\n",
                "template_context = \"Staff memory for {label}\"\n",
                "targets_field = \"authorities\"\n",
                "target_guard_label = \"Authority for staff role {name} ({id})\"\n",
                "target_context = \"Staff authority for {label}: {target}\"\n",
                "validate_targets = false\n\n",
                "[[manifest]]\n",
                "path = \"research/docs/findings.json\"\n",
                "source_doc = \"research/docs/README.md\"\n",
                "topic_field = \"topic\"\n",
                "topic_default = \"research\"\n",
                "topic_guard_key = \"finding.topic\"\n",
                "topic_guard_label = \"Topic: {topic}\"\n",
                "guard_key = \"finding.id\"\n",
                "target_guard_label = \"Finding {id}\"\n",
                "question_field = \"question\"\n",
                "targets_field = \"evidence\"\n",
                "target_prefix = \"research/\"\n",
                "target_context = \"Finding evidence: {question}\"\n",
                "validate_targets = true\n",
                "error_label = \"Finding\"\n",
                "error_target_noun = \"Markdown evidence\"\n",
            ),
        )
        .unwrap();
        fs::write(dir.join("AGENTS.md"), "# Root\n").unwrap();
        fs::write(
            docs.join("study.md"),
            "# Study\n\n## Results\n\nEvidence.\n",
        )
        .unwrap();
        fs::write(
            staff.join("docs/memory/statistician.md"),
            "# Staff memory\n",
        )
        .unwrap();
        fs::write(staff.join("docs/method.md"), "# Staff methods\n").unwrap();
        fs::write(
            staff.join("directory.json"),
            r#"[{"id":"statistician","name":"Theo","department":"Research","authorities":["staff/docs/method.md"]}]"#,
        )
        .unwrap();
        fs::write(
            docs.join("findings.json"),
            r#"[{"id":"study","question":"What does the study find after accounting for observed opportunities and available periods?","evidence":["docs/study.md#results","docs/study.md#missing","docs/absent.md","docs/evidence/","docs/data.csv","deadbeef"]}]"#,
        )
        .unwrap();
        track_fixture(&dir);
        let analysis = analyze_repo(&dir, "AGENTS.md", None).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let route = &analysis.compiled.paths["research/docs/study.md"];
        assert_eq!(route.hops[0].kind, parser::EdgeKind::Manifest);
        assert_eq!(
            route.hops[0].source_file.as_deref(),
            Some("research/docs/findings.json")
        );
        assert_eq!(
            route.hops[0].read_mode,
            guard::ReadMode::Section("results".into())
        );
        assert_eq!(
            route.hops[0].guard_label,
            "Finding evidence: What does the study find after accounting for observed opportunities and available periods?"
        );
        assert!(
            route.hops[0]
                .guard_formula
                .contains("finding.id == \"study\"")
        );
        let memory = &analysis.compiled.paths["staff/docs/memory/statistician.md"].hops[0];
        assert_eq!(memory.guard_label, "Staff memory for Theo (Research)");
        assert_eq!(memory.guard_formula, "staff.role == \"statistician\"");
        let authority = &analysis.compiled.paths["staff/docs/method.md"].hops[0];
        assert_eq!(
            authority.guard_label,
            "Staff authority for Theo (Research): staff/docs/method.md"
        );
        assert_eq!(authority.guard_formula, memory.guard_formula);
        assert_eq!(analysis.repo.dead_links.len(), 1);
        assert_eq!(analysis.repo.dead_links[0].raw_target, "docs/absent.md");
        assert_eq!(analysis.repo.dead_anchors.len(), 1);
        assert_eq!(
            analysis.repo.dead_anchors[0].raw_target,
            "docs/study.md#missing"
        );
    }

    #[test]
    fn a_full_reopen_exposes_a_later_section_without_suggesting_a_return_to_the_target() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-reopen-{nanos}"));
        fs::create_dir_all(dir.join("docs")).unwrap();
        for (file, body) in [
            (
                "AGENTS.md",
                "# Root\n\n| Introduction | [Part one](a.md#part-one) |\n",
            ),
            (
                "a.md",
                "# Guide\n\n## Part one\n\nSee [companion](b.md).\n\n## Part two\n\nSee [the result](c.md).\n",
            ),
            ("b.md", "# Companion\n\nReturn to the [full guide](a.md).\n"),
            ("c.md", "# Result\n"),
            ("docs/index.md", "# Unlinked index\n"),
        ] {
            fs::write(dir.join(file), body).unwrap();
        }
        track_fixture(&dir);
        let analysis = analyze_repo(&dir, "AGENTS.md", None).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let paths = analysis.compiled.paths;
        let route: Vec<_> = paths["c.md"]
            .hops
            .iter()
            .map(|hop| (hop.to.as_str(), hop.read_mode.as_str()))
            .collect();
        assert_eq!(
            route,
            [
                ("a.md", "section#part-one".into()),
                ("b.md", "full".into()),
                ("a.md", "full".into()),
                ("c.md", "full".into()),
            ]
        );
        assert!(paths["a.md"].alt_paths.is_empty());
        assert!(
            analysis
                .reduced
                .transitive_reduced_edges
                .iter()
                .any(|edge| edge.to == "c.md")
        );
        assert_eq!(
            analysis.reduced.orphan_plan[0].recommended_router,
            "AGENTS.md"
        );
    }

    #[test]
    fn guard_incompatible_prefix_does_not_hide_a_compatible_diamond_route() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jit-doc-tree-diamond-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        for (file, body) in [
            (
                "AGENTS.md",
                "# Root\n\n<!-- jit: target=\"a.md\" when=\"env == prod\" -->\n<!-- jit: target=\"b.md\" when=\"env == dev\" -->\n",
            ),
            (
                "a.md",
                "# Production\n\n| Task | Read |\n|---|---|\n| Shared | [Hub](hub.md) |\n",
            ),
            (
                "b.md",
                "# Development\n\nThe longer development notes make this entry more expensive than the shorter production route.\n\n| Task | Read |\n|---|---|\n| Shared | [Hub](hub.md) |\n",
            ),
            (
                "hub.md",
                "# Hub\n\n<!-- jit: target=\"dev.md\" when=\"env == dev\" -->\n<!-- jit: target=\"impossible.md\" when=\"env == other\" -->\n",
            ),
            ("dev.md", "# Development tools\n"),
            ("impossible.md", "# Incompatible route\n"),
        ] {
            fs::write(dir.join(file), body).unwrap();
        }
        track_fixture(&dir);
        let analysis = analyze_repo(&dir, "AGENTS.md", None).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(analysis.compiled.paths["hub.md"].hops[0].to, "a.md");
        let dev = &analysis.compiled.paths["dev.md"];
        assert_eq!(dev.hops[0].to, "b.md");
        assert!(dev.constraint.satisfiable && dev.strict_jit_reachable);
        assert!(
            !analysis.compiled.paths["impossible.md"]
                .constraint
                .satisfiable
        );
        assert_eq!(analysis.reduced.metrics.unsatisfiable_paths, 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_skill_that_is_a_link_is_checked_where_it_really_is() {
        use std::os::unix::fs::symlink;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("jit-doc-tree-linked-skills-{nanos}"));
        let (repo, elsewhere) = (base.join("repo"), base.join("elsewhere/linked"));
        let (global, workspace) = (base.join("global-skills"), repo.join(".agents/skills"));
        for folder in [
            &elsewhere.join("references"),
            &global,
            &workspace,
            &repo.join("tool/skill"),
        ] {
            fs::create_dir_all(folder).unwrap();
        }
        let head =
            |name: &str| format!("---\nname: {name}\ndescription: \"{name}\"\n---\n\n# {name}\n\n");
        let write = |path: std::path::PathBuf, text: String| fs::write(path, text).unwrap();
        write(
            repo.join("AGENTS.md"),
            "# Root\n\nRead [the tool](tool/README.md).\n".into(),
        );
        write(
            repo.join("tool/README.md"),
            "# Tool\n\nUse [its skill](skill/SKILL.md).\n".into(),
        );
        write(repo.join("tool/skill/SKILL.md"), head("tracked"));
        write(elsewhere.join("references/more.md"), "# More\n".into());
        write(
            elsewhere.join("SKILL.md"),
            head("linked") + "Read [more](references/more.md), then [gone](references/gone.md).\n",
        );
        symlink(&elsewhere, global.join("linked")).unwrap();
        symlink("../../tool/skill", workspace.join("tracked")).unwrap();
        track_fixture(&repo);

        let found =
            analyze_repo_with_skills(&repo, "AGENTS.md", None, &[workspace, global]).unwrap();
        let dead: Vec<&str> = found
            .repo
            .dead_links
            .iter()
            .map(|link| link.raw_target.as_str())
            .collect();
        assert_eq!(dead, ["references/gone.md"]);
        assert_eq!(found.reduced.metrics.orphan_docs, 0);
        let mut skills: Vec<&str> = found
            .repo
            .skills
            .iter()
            .map(|skill| skill.path.as_str())
            .collect();
        skills.sort_unstable();
        assert_eq!(skills, ["skills/linked/SKILL.md", "tool/skill/SKILL.md"]);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn skill_dirs_emit_manifest_routes_measure_frontmatter_and_catch_defects() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("jit-doc-tree-skills-{nanos}"));
        let repo = base.join("repo");
        let global_skills = base.join("global-skills");
        let ws_skill = repo.join(".agents/skills/ws-helper");
        let g_alpha = global_skills.join("alpha");
        let g_beta = global_skills.join("beta");
        let g_broken = global_skills.join("broken");
        fs::create_dir_all(ws_skill.join("scripts")).unwrap();
        fs::create_dir_all(&g_alpha).unwrap();
        fs::create_dir_all(&g_beta).unwrap();
        fs::create_dir_all(&g_broken).unwrap();

        fs::write(repo.join("AGENTS.md"), "# Root\n").unwrap();
        fs::write(ws_skill.join("scripts/run.sh"), "#!/bin/sh\n").unwrap();
        fs::write(
            ws_skill.join("SKILL.md"),
            "---\nname: ws-helper\ndescription: \"Workspace helper.\"\n---\n\n# Helper\n\nRuns [runner](scripts/run.sh).\n",
        )
        .unwrap();
        fs::write(
            global_skills.join("WRITING_SHARED.md"),
            "# Shared Rules\n\n## Tone\n\nClear.\n",
        )
        .unwrap();
        fs::write(
            g_alpha.join("SKILL.md"),
            "---\nname: alpha\ndescription: \"First global skill.\"\n---\n\n# Alpha\n\nSee [shared](../WRITING_SHARED.md#tone) and [beta](../beta/SKILL.md).\n",
        )
        .unwrap();
        fs::write(
            g_beta.join("SKILL.md"),
            "---\nname: beta\ndescription: \"Second global skill.\"\n---\n\n# Beta\n\nPlain prose.\n",
        )
        .unwrap();
        fs::write(
            g_broken.join("SKILL.md"),
            "# Broken without frontmatter\n\nSee [missing](../WRITING_SHARED.md#nope) and [dead](../ghost.md).\n",
        )
        .unwrap();

        track_fixture(&repo);

        // Default repo-only analysis excludes external skills and un-tracked .agents/skills.
        let repo_only = analyze_repo(&repo, "AGENTS.md", None).unwrap();
        assert!(repo_only.repo.skills.is_empty());

        // Passing clean dirs succeeds with 0 orphans, 0 dead links/anchors, and measures frontmatter.
        fs::remove_dir_all(&g_broken).unwrap();
        let clean = analyze_repo_with_skills(
            &repo,
            "AGENTS.md",
            None,
            &[repo.join(".agents/skills"), global_skills.clone()],
        )
        .unwrap();
        assert_eq!(clean.repo.skills.len(), 3);
        assert_eq!(clean.reduced.metrics.orphan_docs, 0);
        assert_eq!(clean.reduced.metrics.active_dead_links, 0);
        assert_eq!(clean.reduced.metrics.active_dead_anchors, 0);
        assert!(clean.repo.directive_errors.is_empty());
        let ws_entry = clean
            .repo
            .skills
            .iter()
            .find(|s| s.name == "ws-helper")
            .unwrap();
        assert_eq!(ws_entry.source_kind, "workspace");
        assert!(ws_entry.has_scripts);
        assert!(ws_entry.frontmatter_tokens > 0);
        let alpha_entry = clean
            .repo
            .skills
            .iter()
            .find(|s| s.name == "alpha")
            .unwrap();
        assert_eq!(alpha_entry.source_kind, "global");
        assert!(!alpha_entry.has_scripts);
        let json = render::render_json(&clean.repo, &clean.compiled, &clean.reduced);
        assert!(json.contains("\"skill_count\": 3"));
        assert!(json.contains("\"script_backed_skills\": 1"));

        // Missing frontmatter, dead anchors, and dead links are flagged when present.
        fs::create_dir_all(&g_broken).unwrap();
        fs::write(
            g_broken.join("SKILL.md"),
            "# Broken without frontmatter\n\nSee [missing](../WRITING_SHARED.md#nope) and [dead](../ghost.md).\n",
        )
        .unwrap();
        let broken = analyze_repo_with_skills(
            &repo,
            "AGENTS.md",
            None,
            std::slice::from_ref(&global_skills),
        )
        .unwrap();
        assert_eq!(broken.repo.directive_errors.len(), 1);
        assert_eq!(broken.repo.dead_anchors.len(), 1);
        assert_eq!(broken.repo.dead_links.len(), 1);

        // Embedded `---` inside YAML frontmatter (which truncates substring-based frontmatter
        // splitters), unescaped quotes, and unquoted `: ` in plain scalars are caught.
        fs::write(
            g_broken.join("SKILL.md"),
            "---\nname: broken\ndescription: \"Valid description.\"\nmetadata:\n  purpose: \"Valid.\"\n  unique_knowledge: \"Phone-safe Markdown (no ### headings, no ---, no leading #123).\"\n---\n\n# Broken\n",
        )
        .unwrap();
        let embedded_delim = analyze_repo_with_skills(
            &repo,
            "AGENTS.md",
            None,
            std::slice::from_ref(&global_skills),
        )
        .unwrap();
        assert_eq!(embedded_delim.repo.directive_errors.len(), 1);
        assert_eq!(embedded_delim.repo.directive_errors[0].line, 6);
        assert!(
            embedded_delim.repo.directive_errors[0]
                .message
                .contains("embedded `---`")
        );

        fs::write(
            g_broken.join("SKILL.md"),
            "---\nname: broken\ndescription: Use when: debugging frontmatter\nmetadata:\n  purpose: \"Unescaped \"inner\" quote\"\n---\n\n# Broken\n",
        )
        .unwrap();
        let bad_scalars = analyze_repo_with_skills(
            &repo,
            "AGENTS.md",
            None,
            std::slice::from_ref(&global_skills),
        )
        .unwrap();
        assert_eq!(bad_scalars.repo.directive_errors.len(), 2);
        assert_eq!(bad_scalars.repo.directive_errors[0].line, 3);
        assert_eq!(bad_scalars.repo.directive_errors[1].line, 5);

        // Valid block scalars and escaped quotes pass with zero frontmatter errors.
        fs::write(
            g_broken.join("SKILL.md"),
            "---\nname: 'clean-skill'\ndescription: |\n  Multi-line block: colons allowed here.\nmetadata:\n  note: 'Single quote ''escaped'' cleanly'\n  extra: \"Double quote \\\"escaped\\\" cleanly\"\n---\n\n# Clean\n",
        )
        .unwrap();
        let valid_complex =
            analyze_repo_with_skills(&repo, "AGENTS.md", None, &[global_skills]).unwrap();
        let _ = fs::remove_dir_all(&base);
        assert!(valid_complex.repo.directive_errors.is_empty());
    }
}
