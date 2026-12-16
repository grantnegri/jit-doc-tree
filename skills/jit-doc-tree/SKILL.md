---
name: jit-doc-tree
description: "Organize repository documentation so an agent can find the owning guide from a request. Turn a monolithic, scattered or contradictory set of docs into a clean tree without losing content. Validate Markdown routes, read scopes, instruction sizes and the source excerpt returned by live lookup."
---

# JIT documentation tree

For exact CLI behavior, open the [technical reference](https://github.com/grantnegri/jit-doc-tree/blob/main/REFERENCE.md) directly.

Start at the instructions a fresh agent receives. The startup file holds standing rules and points to domain indexes. Each index maps a recognizable question to the guide, section or evidence that answers it. Keep instructions at their owning source. A short opening should explain when to read a longer guide.

## Reorganize scattered or monolithic documentation

When the repository has no startup file, one oversized file, or notes that repeat and contradict each other, follow [the reorganization steps](references/restructure.md). They record every existing statement, settle conflicts from the code or with question cards to the owner, and prove that nothing was lost. The sections below cover a tree that is already in order.

## Build and inspect the routes

Run the [skill launcher](scripts/jit-doc-tree) (or an installed `jit-doc-tree` binary) with `--help` for flags. Its commands are `validate`, `compile`, `reduce`, `graph`, `report`, `fix`, `inventory` and `preserve`. The JSON report contains the per-document routes, alternatives and `orphan_plan`. Pass `--include-skills` (or repeatable `--skills-dir DIR`) to include workspace `.agents/skills/` and global `~/.codex/skills/` in validation, reporting script-backed vs. prose-only coverage and turn-0 frontmatter token cost. Place an optional `.jit-doc-tree.toml` at the repository root (or pass `--config PATH`) to declare domain `hub_files`, `evidence_prefixes`, `sealed_prefixes`, `reference_prefixes`, `[[subsystem]]` groupings and structured JSON `[[manifest]]` route sources.

Capture a report before changing a tree. Run the same commands against the same checkout and root afterward, with `audit` set to a scratch directory for the task:

```bash
scripts/jit-doc-tree validate --repo . --root AGENTS.md
scripts/jit-doc-tree report --repo . --root AGENTS.md --out-json "$audit/before.json"
```

Inspect the unreachable documents, dead targets and anchors, routing cycles and paths through large guides. Let the tool draft the mechanical repairs: `scripts/jit-doc-tree fix --repo . --root AGENTS.md` previews them, and `--apply` writes them. For every orphan and every document reached only through a fat hub, it adds a row to the recommended router's route table, and it rolls every edit back if orphans, dead links, cycles or byte limits get worse. Then rewrite each drafted row by hand: make the question cell the question a new agent would ask, give the link a descriptive label, rerun `validate` and `report`, and read the result. Keep a fat hub in place only when the full guide is required context, and say so in the router. Give each orphan a route from the domain that owns it. A link in a table of evidence may be a citation. Write a task row when a reader should choose a destination from that table. A question shared by several links must apply to each one; give each destination its own descriptive label. Preserve immutable evidence and repair its editable incoming routes. For a required full read, keep the link to the full guide.

Prefer ordinary links and headings. Mark a domain router explicitly when the analyzer needs its role. Put the standalone marker in its first 25 lines. A guarded edge names a target and uses quoted attributes. For example:

```html
<!-- jit-role: hub -->
<!-- jit: target="guide.md#restore" when="env == dev" mode="section" -->
```

The analyzer distinguishes startup, directives, task tables, router lists, structured manifests and prose references. Each hop specifies a full document, its first nine lines (`head9`), or a named section. Check that the next link is visible in that read scope and that its guard is compatible with the request. The graph is a projection of representative routes. A rollback section and a release procedure can take different routes to the same guide. Use the token estimate for the reads the task actually requires. The fat-hub threshold identifies candidates for inspection.

## Verify graph coverage and actual retrieval

In a Git checkout the graph inventories Markdown using `git ls-files`. Stage a new guide, or mark it with `git add -N -- path/to/guide.md`, when it belongs in the check. Compare the graph with the guides present in the checkout and available through the live reader. Check material external paths and optional linked workspaces separately.

`validate` requires every inventoried document to be reachable, zero active dead links and anchors, zero strict routing cycles and unsatisfiable destination routes, and zero directive errors. The startup file, indexed `AGENTS.md` files and indexed Markdown under `.agents/rules/` must fit in 24,000 bytes each, and the longest inventoried repository instruction chain must fit in 32,768 bytes (both configurable via CLI flags). Prose-only paths can pass. Record sealed-evidence warnings, unverified external links and costly full-document transit where they affect the task.

Walk the domain routes from startup. At each fork, read the question as a new agent would and check that it still fits the selected child. To test search, record the expected owner, section and answer before running the query. Include ordinary requests, fresh paraphrases and tasks that could plausibly belong to a neighboring domain.

If the workspace provides a bounded search or section reader, run the request against it and read the returned file and anchor excerpt directly. Otherwise inspect the exact section or nine-line opening named by the route's read scope. Verify that the excerpt contains the answer. Report the rank of the first suitable result, misleading alternatives and any answer clipped out of the excerpt. Distinguish useful alternate authorities from wrong matches. A path opening successfully proves file access; a correct answer in the excerpt proves more.

For an interactive view, run the [explorer renderer](scripts/render-explorer.py) with `--repo`, `--root` and an `--out` path in task scratch. It reports on the tree as it is now. Add `--before` with the report captured earlier to compare. Pass `--after` only to draw a saved report instead; the page shows when its report was made and whether documents have changed since. Its [template](references/explorer-template.html) displays the graph projection and the read scope, guard and source location of a hop. The explorer opens as an overview: siblings collapse into subsystem clusters, so a tree of several hundred documents starts at about a dozen boxes. Click a cluster to open it, search or filter to cut the tree down, use Focus to show only the selected document's path from the root and its children, or click a row in the Reduction tab to jump to that fat hub or orphan. Compare structural coverage, unresolved findings and estimated read costs separately from request results.

When maintaining the skill, run [the command and directive smoke check](scripts/check-skill.py) with `--scratch DIR`. The `jit-doc-tree` Rust test suite covers scope reopening, competing guards, hidden links, manifest routes and nested instruction limits. Exercise any workspace lookup helper and the rendered explorer separately.
