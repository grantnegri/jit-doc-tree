---
name: jit-doc-tree
description: "Organize a repository's documentation for coding agents. Use it to audit and reorganize scattered, oversized or contradictory docs once (init); to check on a change which statements the changed code may have made wrong (audit); to repair routes, dead links and instruction sizes; to find code names and files in AGENTS.md, README and similar guides that are gone; to prune outdated or repeated agent instructions when asked; and to find out why an agent ignores its rules: which instruction files each client loads, which hooks cannot run, and which rules nothing enforces."
---

# JIT documentation tree

For exact CLI behavior, open the [technical reference](https://github.com/grantnegri/jit-doc-tree/blob/main/REFERENCE.md) directly.

Start at the instructions a fresh agent receives and the places readers already enter the docs. Keep standing rules in startup and task-specific guidance with its owner. An index should map a recognizable question to the guide, section or evidence that answers it.

## Scope, repo gates and path choice

Look for repository gates before editing anything. Search code, tests, CI, hooks and review-bot settings for the names of the files you may touch, and for code that reads their content, not only their path:

- contribution or no-AI policies, fork rules about upstream files, and any rule about where agent instructions must live;
- tests or scripts that pin a sentence, a heading, a section or a byte count in a startup file, or require copies to stay identical;
- blocks that a plugin or generator owns, and runtime code that parses them;
- Markdown formatters, including ones configured in one package. A formatter pads every table row to its widest cell, so measure the formatted size and use a bullet list where padding would break a limit. If you may not run it, match its output by hand;
- documentation sites and docs linters that publish or check a folder, translations that change together, `.gitignore` rules for `*.md`, and Markdown that a program reads or a product ships.

A gate outranks the size advice here. When one pins an oversized instruction file, leave the pinned text, improve the rest, and report the remaining failure with its source. That size failure is the only one a finished job may leave. Raise a byte limit only if the owner chooses to.

Set `exclude_prefixes` in `.jit-doc-tree.toml` before capturing a baseline. It takes `*`, `?`, `**` and `!` negation. Leave out vendored copies, translations, fixtures, generated files, program input, shipped product skills and end-user documentation, unless the owner wants those reorganized. The root `.claude/` folder is out of scope by default; add `!.claude/...` for the parts that guide work on this repository. When one folder mixes guidance with product text, decide file by file. Links inside an excluded file do not make other documents reachable, and links into it are checked only for whether the file exists.

Give every other document one of these places:

- **Routed:** someone can reach it from startup or the entry point for the task. Keep rules that matter across folders reachable from startup. A component's README, invoked skill or local instructions can own guidance for that component.
- **Unrouted** (`<!-- jit-unrouted -->` or `unrouted_files`): only a person already in that folder needs it, it only redirects to another file, or it is a dated record best found by search. Give a large set of records one route to its folder or index. `validate` reports these as their own count.
- **Sealed** (`sealed_prefixes`): nobody edits it any more. Sealing hides its dead links, so fix the links in records that people still update.

Changing the excluded set after a baseline needs a new baseline. Changing only the unrouted set does not.

Choose the path by what has to change. The owner may name one: "init" or "audit" means the path of that name.

- **Repair** when instruction files and chains fit their limits and the files do not contradict each other as a pattern. Fix dead links, bad read scopes, and gaps in routes readers need. Link to an existing hub when it gives the intended readers access to its branch. Keep a compact startup file when local entry points already serve the tasks.
- **Reorganize once (`init`)** when the owner asks for a full audit or reorganization. Suggest it when there is no agent startup file, an instruction file or chain exceeds a limit, the startup file routes to nothing useful, client files disagree throughout, or a repair keeps finding wrong statements. It judges every statement against the code, tests the result with fresh agents, and links each true statement to its proof. Follow [the reorganization stages](references/init.md).
- **Check a change (`audit`)** in a repository that has a `.jit-doc-tree.links` file, before you finish any change to code or docs. Follow [the short check](references/audit.md).
- **Public landing page as root** (a product `README.md`, catalog or VitePress `layout: home` page): keep it for its readers. With the owner's confirmation, create an `AGENTS.md` that links into the repository.
- **Prune** only when the owner asks to trim, modernize or re-audit what agents are told, alone or with a repair or reorganization. Follow [the pruning steps](references/prune.md). Otherwise list the candidates you notice and leave them in place.

- **Diagnose** when the complaint is that an agent ignores, forgets or drifts from its rules. Follow [the loading and enforcement steps](references/loading.md), which change nothing by themselves.

Every path that edits checks facts. The reorganization and pruning guides say how. On a repair, check against the code each statement you reword, move or route to, and every claim where two client files differ. Then check the guides that startup already routes to, since those are the ones agents act on and most real errors are in them: run `names` over them with `--docs`, and read each against the code it describes, the most used first. Check commands, paths, defaults, limits, versions, and lists of files, options or steps. Say which guides you checked and which you did not. Settle or record conflicts with stages 2 and 5 of the reorganization guide, and run `preserve` whenever you delete or reword an instruction.

## Find names and files that are gone

Run `scripts/jit-doc-tree names --repo . --json` when asked whether the docs still match the code, and before you prune or move instructions. It checks code names and file paths (`kind` says which) in the files agents and contributors act on. Add other current guides with `--docs PATTERN`.

- `gone: true` means the code had the name when a line using it was written, or that Git once had the file or folder. For a path, `near` is a file of today with the same name, or what it was renamed to. For a name, `near` lists names in today's code that contain it or that it contains, often what it was renamed to. If they do not settle it, `git log -S NAME -- FOLDER` finds the change that dropped it; without a folder that can take minutes. Then fix the sentence, not only the word: the instruction around it may be out of date too. If nothing replaced it, delete the instruction. A sentence may also name something on purpose to say it was removed; leave that one.
- `gone: false` means the name was not in the code when the line was written. It is usually another tool's name or an example. Read it, and fix it only if it is wrong.
- `gone: null` means the clone lacks the history to tell. Fetch the full history before you act on these.

Leave dated records as they are. A clean result covers names and paths only, not whether the sentences are true. `validate` checks names only when the owner sets `validate_names = true` in `.jit-doc-tree.toml`; offer that once the list is empty, and do not set it yourself.

## Build and inspect the routes

Run the [skill launcher](scripts/jit-doc-tree) or an installed `jit-doc-tree`. Its commands are `agents`, `validate`, `compile`, `reduce`, `graph`, `report`, `fix`, `inventory`, `names`, `preserve`, `init` and `audit`. Start with `report` to see which documents startup exposes, which have another entry, which are intentionally local and which have no known route. Its JSON includes each branch's scoped hop chains, estimated tokens and shared documents. Entry points include the repository README, folder indexes that link documents in their folder, local instructions, invoked skills and configured `entry_points`. A path mention is a candidate. Verify it in context before adding a link.

Use the startup coverage policy for repositories that require a startup route to every in-scope guide. When the repository deliberately uses local entry points, set `coverage = "entry-points"` in `.jit-doc-tree.toml` with the owner's authorization. Document any project-specific entry points as tracked paths in `entry_points`. Keep the same policy and inventory for comparisons. Pass `--include-skills` or repeatable `--skills-dir DIR` to include installed skills and report their frontmatter cost.

Capture a report before changing a tree. Run the same commands against the same checkout and root afterward, with `work` set to a scratch directory for the task:

```bash
scripts/jit-doc-tree validate --repo . --root AGENTS.md
scripts/jit-doc-tree report --repo . --root AGENTS.md --out-json "$work/before.json"
```

Inspect the branches before repairing gaps. A full read of a hub can expose links that a section read leaves out. Preview with `scripts/jit-doc-tree fix --repo . --root AGENTS.md` and use `--apply` to write suitable edits. List upstream and generated files in `read_only_files` first. A read-only index can still own a branch and receive an incoming link. `fix` adds no startup or root README row for a document beside it that nothing names, and no row for a dated or versioned record, a translation, an exact copy, a test fixture, a page of vendored code, a prompt that the code loads, a license, an issue or pull request template, evidence from a past check, or a page that says it is archived or replaced, itself or in its folder's README. A page replaced only in part still gets a row. Documents that another page names one by one are counted with that page: route the page if a task needs them. The documents of a package with a README of its own are counted too. For one that is `named in plain text only`, make that name a link. It counts these by kind and lists every withheld route: route the ones a task needs and mark the rest unrouted. For `needs a route to its own index`, link that README from its owner and run `fix` again. Correct the gone names a note reports in a routed document before sending readers there. If the tool prints `needs a domain route`, check whether a scoped read, an unresolved path or a missing owner explains the gap before adding any new index. A drafted description is empty when the page opens with a log or list; write one from what the page is for.

Drafted rows and converted path mentions carry `DRAFT(jit):`. Open the exact target, check the intended document and read scope, and confirm the edit belongs in its navigation section. `fix` leaves a document alone in place when it finds code that reads it and names that code; its search is textual, so before keeping an edit to any other file, search tests and scripts for a reader yourself. For new rows, use the question a fresh agent would ask; where the target does not say when to read it, `fix` leaves the question empty and prints the target's opening and sections. Place each `needs a row` entry where the file's reader would look, often inside a sentence or list the page already has. Remove the marker after review. Validate fails while any drafts remain.

Where a docs site has its own slug rules and the repository checks its fragments, declare those pages under `site_checked_anchors`; do not rewrite their anchors to GitHub's. For a dead link, use the moved target when you can find it; otherwise remove the link, keep the words, and record it as `corrected`. Keep a fat hub in place only when the full guide is required context: mark it with `<!-- jit-read-in-full -->` (or `read_in_full_files`) and say so in the router. Give each orphan a route from the domain that owns it. A link in a table of evidence may be a citation. Write a task row when a reader should choose a destination from that table. A question shared by several links must apply to each one; give each destination its own descriptive label. Preserve immutable evidence and repair its editable incoming routes. For a required full read, keep the link to the full guide.

When a startup or client file is a symlink, edit its target and leave the link: an `@AGENTS.md` import in either would loop. The tool reads both names as one document. Cursor rules (`.mdc`) are in `inventory` and `preserve`, and `.cursorrules` files are not read by any command; `validate` only counts both, so check their links and claims yourself. A skill with `disable-model-invocation: true` loads only when a person calls it, so give its guides another route if an agent needs them.

Prefer ordinary links and headings. Mark a domain router (`<!-- jit-role: hub -->`), intentionally unrouted folder README (`<!-- jit-unrouted -->`), or required full-read hub (`<!-- jit-read-in-full -->`) when the analyzer needs its role or exemption. Put standalone markers in the first 25 lines. A guarded edge names a target and uses quoted attributes. For example:

```html
<!-- jit-role: hub -->
<!-- jit: target="guide.md#restore" when="env == dev" mode="section" -->
```

The analyzer distinguishes startup, directives, task tables, router lists (including two-line wrapped bullets), structured manifests and prose references; `strict_jit` counts routes reached strictly via those structured edges without falling back to inline prose cross-references. Each hop specifies a full document, its first nine lines (`head9`), or a named section (with `section_lines` `[start, end]` in `compile`/`report` JSON so you can spot `#section` targets that clip sibling headings or span almost the entire file). Check that the next link is visible in that read scope and that its guard is compatible with the request. The graph is a projection of representative routes. A rollback section and a release procedure can take different routes to the same guide. Use the token estimate for the reads the task actually requires. The fat-hub threshold identifies candidates for inspection.

## Verify graph coverage and actual retrieval

In a Git checkout the graph inventories Markdown using `git ls-files`. Check `.gitignore` for `*.md` rules before creating new guides, and stage a new guide or mark it with `git add -N -- path/to/guide.md` when it belongs in the check. Compare the graph with the guides present in the checkout and available through the live reader. Check material external paths and optional linked workspaces separately.

`validate` checks reachability under the selected policy, plus active dead links and anchors, scope and guard problems, strict routing cycles, directives, drafts and instruction limits. The [technical reference](https://github.com/grantnegri/jit-doc-tree/blob/main/REFERENCE.md#cli-reference) lists the checks and flags. Read the notes about unrecognized routes, unmatched configuration and unchecked links. Confirm that a section read delivers the full answer.

Walk the domain routes from the entry a fresh agent would actually have. At each fork, check that the question fits the selected child. Before testing search, record the expected owner, section and answer. To compare two layouts, use [stage 8](references/init.md#8-test-with-fresh-agents) of the reorganization.

If the workspace provides a bounded search or section reader, run the request against it and read the returned file and anchor excerpt directly. Otherwise inspect the exact section or nine-line opening named by the route's read scope. Verify that the excerpt contains the answer. Report misleading results and any answer clipped out of the excerpt.

For an interactive view, run the [explorer renderer](scripts/render-explorer.py) with `--repo`, `--root` and an `--out` path in task scratch. In Flow, select an entry point and open a destination to inspect its hops. Add `--before` to compare to a captured report and `--after` to use a saved snapshot. The [template](references/explorer-template.html) shows the report date and whether its documents have changed.

When maintaining the skill, run [the command and directive smoke check](scripts/check-skill.py) with `--scratch DIR`. The `jit-doc-tree` Rust test suite covers scope reopening, competing guards, hidden links, manifest routes and nested instruction limits.
