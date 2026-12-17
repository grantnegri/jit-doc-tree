---
name: jit-doc-tree
description: "Organize repository documentation so an agent can find the owning guide from a request. Turn a monolithic, scattered or contradictory set of docs into a clean tree without losing content. Validate Markdown routes, read scopes, instruction sizes and the source excerpt returned by live lookup."
---

# JIT documentation tree

Start at the instructions a fresh agent receives. The startup file holds standing rules and points to domain indexes. Each index maps a recognizable question to the guide, section or evidence that answers it. Keep instructions at their owning source. A short opening should explain when to read a longer guide.

## Scope, repo gates and path choice

Check repository-specific gates before editing anything: no-AI or contribution policies, Markdown formatters, root `.gitignore` rules for `*.md`, tighter startup byte caps, code/tests/CI/review bots that read `CLAUDE.md` or match string paths to `AGENTS.md`/moved docs or require startup copies to stay byte-identical, plugin-managed sections, and Markdown used as program input or shipped product skills. Also check for documentation sites that render every page under `docs/`, review rules keyed to paths, upstream files a fork must not edit, translations that must change together, client files that are broken symlinks, and scripts that open `.md` paths (search for `readFileSync` and similar calls).

When a bot, test or upstream policy pins an oversized startup file, do not cut it to pass the cap. Report the conflict with its source, and raise `--max-startup-bytes` only if the owner chooses to.

Large sets of dated records such as plans, decisions and reports need one route to their folder or index, not one per record. `evidence_prefixes` labels them but does not waive reachability: list them in `unrouted_files` when agents should find them by search, or in `exclude_prefixes` when they are not guidance.

Set `.jit-doc-tree.toml` `exclude_prefixes` (supporting `*`, `?`, `**` globs and `!` negation, including `!.claude/...` opt-ins) for vendored copies, translations, fixtures, generated API docs, program-input Markdown, shipped product skills, and end-user documentation before capturing baselines (`inventory` or `--before` snapshots), unless the owner wants those docs reorganized. When inspecting client instruction files, `validate` checks `--root`, nested `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `QWEN.md`, `AGENTS.override.md`, `.agents/rules/*.md`, and configured `startup_files` (excluding `fixtures/`/`testdata/`/`snapshots/`/`mocks/`/`golden/`/`templates/`).

Choose the path from the scoped tree:
- **Repair path:** an agent startup file exists, fits well within 24,000 bytes (aiming for ~12 KB when tests or plugin-managed sections do not pin content in root), and already routes to topic guides without systemic contradictions. Fix scope, dead links/anchors, orphans, and fat hubs directly; run `preserve` with a ledger whenever deleting or rewording existing instructions.
- **Restructure path:** follow [the reorganization steps](references/restructure.md) when there is no agent startup file, an oversized startup file, a small stub routing to nothing, or scattered/contradictory docs. They record every existing statement, settle conflicts from the code or with question cards to the owner, and prove nothing was lost.
- **Product `README.md`, catalog, or VitePress home root:** do not gut a public landing page or `layout: home` file. Keep it intact for readers and create an agent-facing `AGENTS.md` (with owner confirmation) that links into the repository instead.

## Build and inspect the routes

Run the [skill launcher](scripts/jit-doc-tree) (or an installed `jit-doc-tree` binary) with `--help` for flags. Its commands are `validate`, `compile`, `reduce`, `graph`, `report`, `fix`, `inventory` and `preserve`. The JSON report contains the per-document routes, alternatives and `orphan_plan`. Pass `--include-skills` (or repeatable `--skills-dir DIR`) to include workspace `.agents/skills/` and global `~/.codex/skills/` in validation, reporting script-backed vs. prose-only coverage and turn-0 frontmatter token cost. Place an optional `.jit-doc-tree.toml` at the repository root (or pass `--config PATH`) to declare domain `hub_files`, `evidence_prefixes`, `sealed_prefixes`, `reference_prefixes`, `[[subsystem]]` groupings and structured JSON `[[manifest]]` route sources.

Capture a report before changing a tree. Run the same commands against the same checkout and root afterward, with `audit` set to a scratch directory for the task:

```bash
scripts/jit-doc-tree validate --repo . --root AGENTS.md
scripts/jit-doc-tree report --repo . --root AGENTS.md --out-json "$audit/before.json"
```

Inspect the unreachable documents, dead targets and anchors, routing cycles and paths through large guides. Let the tool draft the mechanical repairs: `scripts/jit-doc-tree fix --repo . --root AGENTS.md` previews them, and `--apply` writes them. It wires orphans and fat-hub bypasses into declared `[[subsystem]]` routers or existing route tables, and creates `DOC-INDEX.md` folder indexes when that saves startup tokens (never inside reserved scanned folders like `agents/`, `skills/`, or `.changeset/`, and refusing VitePress `layout: home` pages). List upstream or generated files in `read_only_files` first so it leaves them alone. It rolls every edit back if orphans, dead links, cycles or byte limits get worse. Because `validate` passes on mechanical drafts, always rewrite drafted questions and labels by hand—making the question cell what a fresh agent would ask—or replace a folder-mirror index with domain routes when needed, then rerun `validate` and `report`. Mark folder-local READMEs that only concern people opening that folder with `<!-- jit-unrouted -->` (or `unrouted_files` in `.jit-doc-tree.toml`) so `validate` leaves them unrouted instead of routing trivia. Keep a fat hub in place only when the full guide is required context: mark it with `<!-- jit-read-in-full -->` (or `read_in_full_files`) and say so in the router. Give each orphan a route from the domain that owns it. A link in a table of evidence may be a citation. Write a task row when a reader should choose a destination from that table. A question shared by several links must apply to each one; give each destination its own descriptive label. Preserve immutable evidence and repair its editable incoming routes. For a required full read, keep the link to the full guide.

Prefer ordinary links and headings. Mark a domain router (`<!-- jit-role: hub -->`), intentionally unrouted folder README (`<!-- jit-unrouted -->`), or required full-read hub (`<!-- jit-read-in-full -->`) when the analyzer needs its role or exemption. Put standalone markers in the first 25 lines. A guarded edge names a target and uses quoted attributes. For example:

```html
<!-- jit-role: hub -->
<!-- jit: target="guide.md#restore" when="env == dev" mode="section" -->
```

The analyzer distinguishes startup, directives, task tables, router lists (including two-line wrapped bullets), structured manifests and prose references; `strict_jit` counts routes reached strictly via those structured edges without falling back to inline prose cross-references. Each hop specifies a full document, its first nine lines (`head9`), or a named section (with `section_lines` `[start, end]` in `compile`/`report` JSON so you can spot `#section` targets that clip sibling headings or span almost the entire file). Check that the next link is visible in that read scope and that its guard is compatible with the request. The graph is a projection of representative routes. A rollback section and a release procedure can take different routes to the same guide. Use the token estimate for the reads the task actually requires. The fat-hub threshold identifies candidates for inspection.

## Verify graph coverage and actual retrieval

In a Git checkout the graph inventories Markdown using `git ls-files`. Check `.gitignore` for `*.md` rules before creating new guides, and stage a new guide or mark it with `git add -N -- path/to/guide.md` when it belongs in the check. Compare the graph with the guides present in the checkout and available through the live reader. Check material external paths and optional linked workspaces separately.

`validate` requires every inventoried non-`unrouted` document to be reachable, zero active dead links and anchors, zero strict routing cycles and unsatisfiable destination routes, and zero directive errors. The startup file, nested `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `QWEN.md`, `AGENTS.override.md`, indexed Markdown under `.agents/rules/`, and configured `startup_files` must fit in 24,000 bytes each, and the longest inventoried repository instruction chain must fit in 32,768 bytes (both configurable via CLI flags). Prose-only paths can pass. Read the `Note:` lines too: they name router tables whose headers were not recognized, config patterns that match nothing, and links that were not checked. A `#section` read stops at the next heading of the same level, so confirm that the section holds the whole answer. Record sealed-evidence warnings, unverified external links and costly full-document transit where they affect the task.

Walk the domain routes from startup. At each fork, read the question as a new agent would and check that it still fits the selected child. To test search, record the expected owner, section and answer before running the query. Include ordinary requests, fresh paraphrases and tasks that could plausibly belong to a neighboring domain.

If the workspace provides a bounded search or section reader, run the request against it and read the returned file and anchor excerpt directly. Otherwise inspect the exact section or nine-line opening named by the route's read scope. Verify that the excerpt contains the answer. Report the rank of the first suitable result, misleading alternatives and any answer clipped out of the excerpt. Distinguish useful alternate authorities from wrong matches. A path opening successfully proves file access; a correct answer in the excerpt proves more.

For an interactive view, run the [explorer renderer](scripts/render-explorer.py) with `--repo`, `--root` and an `--out` path in task scratch. It reports on the tree as it is now. Add `--before` with the report captured earlier to compare. Pass `--after` only to draw a saved report instead; the page shows when its report was made and whether documents have changed since. Its [template](references/explorer-template.html) displays the graph projection and the read scope, guard and source location of a hop. The explorer opens as an overview: siblings collapse into subsystem clusters, so a tree of several hundred documents starts at about a dozen boxes. Click a cluster to open it, search or filter to cut the tree down, use Focus to show only the selected document's path from the root and its children, or click a row in the Reduction tab to jump to that fat hub or orphan. Compare structural coverage, unresolved findings and estimated read costs separately from request results.

When maintaining the skill, run [the command and directive smoke check](scripts/check-skill.py) with `--scratch DIR`. The `jit-doc-tree` Rust test suite covers scope reopening, competing guards, hidden links, manifest routes and nested instruction limits. Exercise any workspace lookup helper and the rendered explorer separately.
