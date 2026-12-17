---
name: jit-doc-tree
description: "Organize repository documentation so an agent can find the owning guide from a request. Turn a monolithic, scattered or contradictory set of docs into a clean tree without losing content. Validate Markdown routes, read scopes, instruction sizes and the source excerpt returned by live lookup."
---

# JIT documentation tree

For exact CLI behavior, open the [technical reference](https://github.com/grantnegri/jit-doc-tree/blob/main/REFERENCE.md) directly.

Start at the instructions a fresh agent receives. The startup file holds standing rules and points to domain indexes. Each index maps a recognizable question to the guide, section or evidence that answers it. Keep instructions at their owning source. A short opening should explain when to read a longer guide.

## Scope, repo gates and path choice

Look for repository gates before editing anything. Search code, tests, CI, hooks and review-bot settings for the names of the files you may touch, and for code that reads their content, not only their path:

- contribution or no-AI policies, fork rules about upstream files, and any rule about where agent instructions must live;
- tests or scripts that pin a sentence, a heading, a section or a byte count in a startup file, or require copies to stay identical;
- blocks that a plugin or generator owns, and runtime code that parses them;
- Markdown formatters, including ones configured in one package. A formatter pads every table row to its widest cell, so measure the formatted size and use a bullet list where padding would break a limit. If you may not run it, match its output by hand;
- documentation sites and docs linters that publish or check a folder, translations that change together, `.gitignore` rules for `*.md`, and Markdown that a program reads or a product ships.

A gate outranks the size advice here. When one pins an oversized instruction file, leave the pinned text, improve the rest, and report the remaining failure with its source. Raise a byte limit only if the owner chooses to.

Set `exclude_prefixes` in `.jit-doc-tree.toml` before capturing a baseline. It takes `*`, `?`, `**` and `!` negation. Leave out vendored copies, translations, fixtures, generated files, program input, shipped product skills and end-user documentation, unless the owner wants those reorganized. The root `.claude/` folder is out of scope by default; add `!.claude/...` for the parts that guide work on this repository. When one folder mixes guidance with product text, decide file by file. Links inside an excluded file do not make other documents reachable, and links into it are not checked.

Give every other document one of these places:

- **Routed:** someone starting elsewhere in the repository would need it. This includes design notes and architecture kept beside code.
- **Unrouted** (`<!-- jit-unrouted -->` or `unrouted_files`): only a person already in that folder needs it, it only redirects to another file, or it is a dated record best found by search. Give a large set of records one route to its folder or index. `validate` reports these as their own count.
- **Sealed** (`sealed_prefixes`): nobody edits it any more. Sealing hides its dead links, so fix the links in records that people still update.

Changing the excluded set after a baseline needs a new baseline. Changing only the unrouted set does not.

Choose the path by what has to change:

- **Repair** when every instruction file and chain is inside the limits that `validate` checks, and the files do not contradict each other as a pattern. A startup file that never links an existing index, or that names its guides in code spans, is still a repair. Fix scope, dead links and anchors, orphans and costly hubs. Do not trim a startup file that fits. If new routes would push it or a chain near a limit, add an index for that domain.
- **Restructure** when there is no agent startup file, an instruction file or chain exceeds a limit, the startup file routes to nothing useful, or client files disagree throughout. Follow [the reorganization steps](references/restructure.md).
- **Public landing page as root** (a product `README.md`, catalog or VitePress `layout: home` page): keep it for its readers. With the owner's confirmation, create an `AGENTS.md` that links into the repository.

Both paths check facts. On a repair, check against the code each statement you reword, move or route to, and every claim where two client files differ. Settle or record conflicts with steps 2 and 3 of the reorganization guide, and run `preserve` whenever you delete or reword an instruction.

## Build and inspect the routes

Run the [skill launcher](scripts/jit-doc-tree) (or an installed `jit-doc-tree` binary) with `--help` for flags. Its commands are `validate`, `compile`, `reduce`, `graph`, `report`, `fix`, `inventory` and `preserve`. The JSON report contains the per-document routes, alternatives and `orphan_plan`. Pass `--include-skills` (or repeatable `--skills-dir DIR`) to include workspace `.agents/skills/` and global `~/.codex/skills/` in validation, reporting script-backed vs. prose-only coverage and turn-0 frontmatter token cost. Place an optional `.jit-doc-tree.toml` at the repository root (or pass `--config PATH`) to declare domain `hub_files`, `evidence_prefixes`, `sealed_prefixes`, `reference_prefixes`, `[[subsystem]]` groupings and structured JSON `[[manifest]]` route sources.

Capture a report before changing a tree. Run the same commands against the same checkout and root afterward, with `audit` set to a scratch directory for the task:

```bash
scripts/jit-doc-tree validate --repo . --root AGENTS.md
scripts/jit-doc-tree report --repo . --root AGENTS.md --out-json "$audit/before.json"
```

Inspect the unreachable documents, dead targets and anchors, routing cycles and paths through large guides. Let the tool draft the mechanical repairs: `scripts/jit-doc-tree fix --repo . --root AGENTS.md` previews them, and `--apply` writes them. List upstream and generated files in `read_only_files` first. It links an orphan where an index already names it, or adds a row to the index that owns its folder, and rolls back if a check gets worse. Where no index owns a group, it prints `needs a domain route` and writes nothing: write that index yourself, with the questions its readers ask, and route to it once. It names costly hubs in a note; `--fat-hub-bypasses` drafts a row for each child.

Each drafted row starts with `DRAFT(jit):`, and `validate` fails until none remain. Replace the marker and title with the question a new agent would ask, check that the target answers it, and confirm the row belongs in that file. Skip `--apply` when the preview does not fit the tree. After a restructure there may be nothing for `fix` to draft.

For a dead link, use the moved target when you can find it; otherwise remove the link, keep the words, and record it as `corrected`. Keep a fat hub in place only when the full guide is required context: mark it with `<!-- jit-read-in-full -->` (or `read_in_full_files`) and say so in the router. Give each orphan a route from the domain that owns it. A link in a table of evidence may be a citation. Write a task row when a reader should choose a destination from that table. A question shared by several links must apply to each one; give each destination its own descriptive label. Preserve immutable evidence and repair its editable incoming routes. For a required full read, keep the link to the full guide.

When a startup or client file is a symlink, edit its target and leave the link: an `@AGENTS.md` import in either would loop. The tool reads both names as one document. Cursor rules (`.mdc`) are in `inventory` and `preserve`, and `.cursorrules` files are not read by any command; `validate` only counts both, so check their links and claims yourself. A skill with `disable-model-invocation: true` loads only when a person calls it, so give its guides another route if an agent needs them.

Prefer ordinary links and headings. Mark a domain router (`<!-- jit-role: hub -->`), intentionally unrouted folder README (`<!-- jit-unrouted -->`), or required full-read hub (`<!-- jit-read-in-full -->`) when the analyzer needs its role or exemption. Put standalone markers in the first 25 lines. A guarded edge names a target and uses quoted attributes. For example:

```html
<!-- jit-role: hub -->
<!-- jit: target="guide.md#restore" when="env == dev" mode="section" -->
```

The analyzer distinguishes startup, directives, task tables, router lists (including two-line wrapped bullets), structured manifests and prose references; `strict_jit` counts routes reached strictly via those structured edges without falling back to inline prose cross-references. Each hop specifies a full document, its first nine lines (`head9`), or a named section (with `section_lines` `[start, end]` in `compile`/`report` JSON so you can spot `#section` targets that clip sibling headings or span almost the entire file). Check that the next link is visible in that read scope and that its guard is compatible with the request. The graph is a projection of representative routes. A rollback section and a release procedure can take different routes to the same guide. Use the token estimate for the reads the task actually requires. The fat-hub threshold identifies candidates for inspection.

## Verify graph coverage and actual retrieval

In a Git checkout the graph inventories Markdown using `git ls-files`. Check `.gitignore` for `*.md` rules before creating new guides, and stage a new guide or mark it with `git add -N -- path/to/guide.md` when it belongs in the check. Compare the graph with the guides present in the checkout and available through the live reader. Check material external paths and optional linked workspaces separately.

`validate` requires every inventoried non-`unrouted` document to be reachable, zero active dead links and anchors, zero strict routing cycles and unsatisfiable destination routes, and zero directive errors. The startup file, nested `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `QWEN.md`, `AGENTS.override.md`, indexed Markdown under `.agents/rules/`, and configured `startup_files` must fit in 24,000 bytes each, and the longest inventoried repository instruction chain must fit in 32,768 bytes (both configurable via CLI flags). Some clients load a nested instruction file only for work in its folder, and some never load it, so give a rule that matters elsewhere a route from the startup file too. Prose-only paths can pass. Read the `Note:` lines too: they name router tables whose headers were not recognized, config patterns that match nothing, and links that were not checked. A `#section` read stops at the next heading of the same level, so confirm that the section holds the whole answer. Record sealed-evidence warnings, unverified external links and costly full-document transit where they affect the task.

Walk the domain routes from startup. At each fork, read the question as a new agent would and check that it still fits the selected child. To test search, record the expected owner, section and answer before running the query. Include ordinary requests, fresh paraphrases and tasks that could plausibly belong to a neighboring domain.

If the workspace provides a bounded search or section reader, run the request against it and read the returned file and anchor excerpt directly. Otherwise inspect the exact section or nine-line opening named by the route's read scope. Verify that the excerpt contains the answer. Report the rank of the first suitable result, misleading alternatives and any answer clipped out of the excerpt. Distinguish useful alternate authorities from wrong matches. A path opening successfully proves file access; a correct answer in the excerpt proves more.

For an interactive view, run the [explorer renderer](scripts/render-explorer.py) with `--repo`, `--root` and an `--out` path in task scratch. It reports on the tree as it is now. Add `--before` with the report captured earlier to compare. Pass `--after` only to draw a saved report instead; the page shows when its report was made and whether documents have changed since. Its [template](references/explorer-template.html) displays the graph projection and the read scope, guard and source location of a hop. The explorer opens as an overview: siblings collapse into subsystem clusters, so a tree of several hundred documents starts at about a dozen boxes. Click a cluster to open it, search or filter to cut the tree down, use Focus to show only the selected document's path from the root and its children, or click a row in the Reduction tab to jump to that fat hub or orphan. Compare structural coverage, unresolved findings and estimated read costs separately from request results.

When maintaining the skill, run [the command and directive smoke check](scripts/check-skill.py) with `--scratch DIR`. The `jit-doc-tree` Rust test suite covers scope reopening, competing guards, hidden links, manifest routes and nested instruction limits. Exercise any workspace lookup helper and the rendered explorer separately.
