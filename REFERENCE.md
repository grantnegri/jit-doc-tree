# Technical reference

Use this guide for CLI behavior, authoring routes, configuration and CI. For measurements and a runnable partial-read example, see [Evaluation](EVALUATION.md).

[Scope](#why-scope-aware-routing-matters) · [Quick start](#quick-start) · [CLI](#cli-reference) · [Names](#names-that-are-gone-from-the-code) · [Directives](#authoring-routes-and-directives) · [Explorer](#interactive-html-diff-explorer) · [Configuration](#optional-jit-doc-treetoml-configuration) · [CI](#ci-and-pre-push-integration)

## Why Scope-Aware Routing Matters

Google Antigravity truncates individual rule files at 24,000 bytes after expanding inline includes. Codex defaults to 32 KiB across the combined project instruction chain. The checker uses these sizes as configurable budgets on the source files it inventories. [Antigravity rules](https://antigravity.google/docs/rules/#size-limits-and-token-budgets) · [Codex instructions](https://learn.chatgpt.com/docs/agent-configuration/agents-md#how-codex-discovers-guidance)

Just-in-time (JIT) guides bring three routing problems into view.

1. **The partial-read visibility gap**: When a router directs an agent to a specific section (`ops.md#restore`, lines 42–68) or an agent peeks at the opening summary of a long guide (`head -n 9`) before deciding whether to read further, a link sitting at line 184 of `ops.md` exists on disk—so standard link checkers pass—yet the declared slice never delivers that link. An explicit full-file route can still make that link visible.
2. **Contradicted guards and routing loops**: Task tables, conditional directives (`when="env == prod"`), and JSON manifests can form cyclic routing hubs or dead-end guard combinations.
3. **Silent orphans and bloated transit hubs**: New guides added in pull requests silently lose incoming routes from domain indexes, or force agents to load 18,000-token monolithic intermediate files just to reach a 300-token section.

`jit-doc-tree` models the exact line range visible at each hop, compiles predicates across every path, computes the DAG transitive reduction and immediate dominators, and validates committed Git trees directly from object storage (`--rev HEAD`). Read scopes describe declared routing behavior. An agent can choose to read more, which can change both visibility and read cost.

## How It Compares

| Capability | Monolithic `AGENTS.md` | Standard Link Checkers | `jit-doc-tree` |
| --- | :---: | :---: | :---: |
| Dead file & heading `#anchor` detection | — | Yes | **Yes** |
| Partial-read link visibility (full file, opening preview, `#section`) | — | No | **Yes** |
| Startup file & root-to-leaf `AGENTS.md` chain byte caps | Client-dependent | No | **Yes** (24,000 bytes and 32 KiB by default, configurable) |
| Guard predicate satisfiability & strict-JIT cycle (SCC) checks | — | No | **Yes** |
| Structured JSON manifest routing (`directory.json` -> `.md`) | — | No | **Yes** (`[[manifest]]`) |
| Dominator-based orphan router suggestions (`orphan_plan`) | — | No | **Yes** |
| Per-route cumulative transit token accounting & fat-hub detection | High turn-0 cost | No | **Yes** |
| Zero-worktree Git revision validation (`--rev HEAD`) | — | Rare | **Yes** (`git ls-tree` + `cat-file --batch`) |
| Agent skill `SKILL.md` frontmatter token & link auditing | — | No | **Yes** (`--include-skills` / `--skills-dir`) |

---

## Quick Start

### Install the Rust CLI

Requires Rust **1.88+** (`edition = "2024"`, zero external crate dependencies):

```bash
cargo install --git https://github.com/grantnegri/jit-doc-tree
```

Or build from a local checkout:

```bash
git clone https://github.com/grantnegri/jit-doc-tree.git
cd jit-doc-tree
cargo build --release
```

### Install the Agent Skill

Install the bundled skill (`skills/jit-doc-tree`) via the skills CLI or symlink it into your agent's skill directory:

```bash
npx skills add grantnegri/jit-doc-tree
```

```bash
# Manual symlink for Codex, Claude Code, or workspace-local agents
ln -s /path/to/jit-doc-tree/skills/jit-doc-tree ~/.codex/skills/jit-doc-tree
ln -s /path/to/jit-doc-tree/skills/jit-doc-tree ~/.claude/skills/jit-doc-tree
```

### Run Your First Audit

```bash
jit-doc-tree validate --repo . --root AGENTS.md --include-skills
```

Example terminal output:

```text
validate: PASS (docs=269/269, strict_jit=245, orphans=0, active_dead_links=0, active_dead_anchors=0, sealed_dead=(0/0), strict_sccs=0, unsatisfiable=0, startup_bytes=15749/24000, max_repo_instruction_chain=15749/32768, skills=22 (script_backed=4, prose_only=18, frontmatter_tokens=1972))
```

When a check fails, `validate` exits `1` and prints exact source coordinates plus dominator-derived router suggestions:

```text
validate: FAIL (docs=268/269, strict_jit=244, orphans=1, active_dead_links=0, active_dead_anchors=1, ...)
Orphan documents (1):
  - services/api/webhooks.md -> suggest `services/api/AGENTS.md`
Active dead anchor: docs/index.md:48 `DEPLOYMENT.md#rolback` -> `docs/DEPLOYMENT.md#rolback`
```

Pass `--json` for structured CI output:

```bash
jit-doc-tree validate --repo . --rev HEAD --root AGENTS.md --json
```

### Documentation Entry Points

`report` counts each inventoried document once across four groups. It shows docs reachable from startup, docs reachable from another entry point, intentionally local docs, and docs with no known route. The alternate entries are the repository README, directory READMEs and indexes, scoped client instructions, skills and explicitly declared documents. A directory README or `index.md` is an entry when it links another document in its folder or below; one that does not needs a route like any other page. A folder index assumes the reader has found that folder. A skill assumes the reader invokes it. A declared entry is a tracked path in `entry_points`, optionally named through a tracked alias. A client loads `.github/copilot-instructions.md`, and a file beside the startup file that opens by importing it (`CODEX.md` holding `@AGENTS.md`), so neither needs a route. Byte limits still apply to them only when `startup_files` lists them.

Each branch begins with a full read of its entry document. Its downstream hops use the same scope and guard checks as startup. Documents can appear in several branches. The explorer's entry selector shows each branch's paths and read cost. The JSON `entry_points` object also lists shared membership, raw document-level reference cycles and code-span path candidates. Candidate mentions add no routes. A code span with several possible targets lists them for review. A path that resolves nowhere lists the documents whose paths end with it, and a path to a file the inventory excludes is not listed.

The default `coverage = "startup"` preserves the existing validation contract and JSON summary. The entry report distinguishes repository-wide startup routes from client loads that depend on a folder or skill; `validate` and `report` say how many documents under another entry startup coverage also counts for that reason. With `coverage = "entry-points"`, the coverage gate accepts a valid route from either a repository-wide startup or an alternate entry, reports docs that rely on another entry and fails on docs with no known route. Both policies check broken links and anchors, drafts, directives, guards, strict routing cycles and instruction limits. A declared entry outside the inventory fails validation.

### Repair Orphans and Fat Hubs Automatically

```bash
jit-doc-tree fix --repo . --root AGENTS.md           # preview the drafted route rows
jit-doc-tree fix --repo . --root AGENTS.md --apply   # write them; rolls back if any check gets worse
```

`fix` repairs gaps under the selected coverage policy. It prefers an existing owner in this order:

1. an index that already names the target in an unambiguous code span. A startup or nested instruction file, `SKILL.md`, hub, or README or `index.md` in the target's folder or one above it can own the conversion. A folder span counts in a table row or list item that points to it: the span leads the cell or item, or follows a label, another span or a word such as `see`. It does not count in running text (a bold sentence is running text), after other words ("Store screenshots in `media/`" names a place), or on a line that already links a file in that folder. A span right after `a` or `an` names a kind of file and is not a mention. A one-word span that is a whole table cell of a README or `index.md` names the folder. A folder with an `AGENTS.md` means that file, and one without means its README or `index.md`. The closest index wins, then the file's own path over its folder, then the first line; `validate` cites the same line. A table column or a list whose leading spans get one conversion gets every other one, including the rest of the same cell, with one link per document on a line;
2. the declared `[[subsystem]]` router;
3. the nearest existing index in the orphan's folder or above it: a nested `AGENTS.md`, the `SKILL.md` of the skill folder that holds the file (never a repository-root `SKILL.md` by position alone), a hub, the folder's own README or `index.md` (whatever it lists), or a README above it that already links the files below it. An index that is itself an orphan, or that readers reach only through one section, gets one whole-file route and then takes its folder's documents. An index above the orphan's folder owns it only when that index already links into the folder document by document, when it is a nested index that names the folder in a code span, or when the orphan is itself an index (a README with no documents to list is not one). A subfolder's README or `index.md` also belongs to the README or `index.md` of the folder that holds that subfolder, and one at any depth to a nested instruction file above it. The startup file and the root README are the front page: by position they take index pages of top folders only, not deeper ones. Every session reads the startup file, so beside it the startup file and the root README take only an index, a document they name in a code span, or one a `[[subsystem]]` rule gives them; `fix` lists the other orphans there for the author and adds no row for them. A file named for a date (`2026-11-03.md`, `audit-2026-09-15.md`) is a record: unless a code span names it, `fix` lists it and drafts no row. Even then, when listing a folder's documents in an index would cost more tokens than an index for that folder (the saving `fix` computes for `--folder-indexes`), the folder is reported as a group.

When a route to an existing hub also exposes its guides, the plan keeps that route and drops redundant leaf rows. A read-only index can receive a route from an editable owner. When a folder's docs need a route and lack an existing owner, `fix` prints one `needs a domain route` group without writing an index, naming its documents, any page that already links or names the whole group (including by paths written from another folder), and any index that names the folder. When the folder has a README or `index.md` of its own that nothing routes to, the group is `needs a route to its own index` and holds everything below that folder: link the index from its owner and run `fix` again. Sibling folders that each hold one such document and no other index are reported as one group under the folder that holds them. Under startup coverage, a folder index that startup reaches only through prose links gets a startup row when it is a hub (marked, listed in `hub_files`, or `docs/README.md` and `docs/index.md` by default) or when the startup file links documents in its folder and not the index; other such indexes are noted. `--folder-indexes` explicitly requests the folder-mirror `DOC-INDEX.md` tree for automated batches.

A fat hub is reported as a note with its token cost and the documents only reachable through it; `--fat-hub-bypasses` drafts a row for each of them in the index nearest to them.

`fix` does not link a mention in place inside a document that tracked code reads: a test or script that names its path, or opens it from the path pieces in a read call. A parser can expect the exact text, so the run names the code and lists the mentions for the author.

A document that no task opens by a route of its own gets no row. The run prints one line for each kind, with the count and the first three paths: a file named for a date or a release, or in a folder named for a date, a translation (in a language folder or with a language suffix, ISO 639-1, of a page in the tree, or under `translations/`, `i18n/`, `locales/` or `l10n/`), an exact copy of another document, a test fixture (`fixtures/`, `test-fixtures/`, `testdata/`), a page of vendored code (`vendor/`, `third_party/`, `node_modules/`), a prompt or other text that code beside it or above it loads, a license or notice, a template for issues or pull requests, evidence from a past check (under a folder such as `qa-evidence/`, except that folder's own index), and a page whose frontmatter, title or opening says that it is archived, superseded, obsolete, retired or replaced. A page that is only marked deprecated still gets a row, unless it names what to use instead. A document that already names one in code still gets its link. Three more kinds are counted when no file owns them, instead of asking for a domain route: documents in a folder below the top level that a reached document links, directly or through a folder above it, or names in code; a README in a folder that holds other files but no other document, which describes that folder to those who work in it; and the documents of a package (a folder with a `package.json`, `Cargo.toml`, `pyproject.toml` or similar) that has a README of its own. A document beside the startup file that a reached page names in plain text is listed with that page and line, so the name can be made a link.

The preview shows each new row or list entry exactly as `--apply` writes it. A drafted description skips the `Key: value` lines a page opens with, such as `Status: Draft`. When a routed document uses names that are gone from the code (see [Names That Are Gone From the Code](#names-that-are-gone-from-the-code)), a note lists them; change logs, plans and records are left out.

A drafted question is what the target says about when to open it: its frontmatter `description`, a sentence such as "Read this before…" or "Use when…" or a `When to read:` label in its opening, or the first paragraph of a `When to use` section. A title says what a page is, so it is never drafted as a question: the cell holds `DRAFT(jit):` alone and the preview shows the target's opening and section titles.

A new row goes to the route table or navigation list whose entries share the target's folder, otherwise to the file's only one. A file with no such table or list is left alone: the run prints `needs a row` with the link and the target's opening and section titles, for the author to place. Only `--folder-indexes`, which runs unattended, adds a `## More routes` section, padded when at least as many of the file's tables are padded as not. A table that lists paths in code spans in its first column (`Path | Contents`) takes a row only for a folder it already lists. A navigation list item starts with its link (its description may link more) or is a question followed by one link. A table with rows that link no document is left alone, and a padded table stays padded after a link is made in it. `fix` respects instruction byte limits and protected files; every route refused for size or withheld from an unread index is listed by line or document so it can be made by hand. A public README (the root one, or one beside a package manifest that lists no document below it) is not routed from a startup file, except by the instruction file in its own folder. A drafted question comes from the frontmatter `description`, then the page's title (a level-1 first heading or a frontmatter `title`, without emoji), then the first sentence of its first paragraph. An opening section headed by a question whose every paragraph links to another site is a pointer elsewhere, so the page's text after it is used. Inserted questions start with `DRAFT(jit):`. In-place link conversions carry the same marker in an inline comment. Verify the target and context before removing the marker. Rewrite inserted question text for a fresh reader, then rerun `validate`.

> [!TIP]
> In a Git repository, `jit-doc-tree` inventories tracked Markdown via `git ls-files`. When drafting a new untracked guide, run `git add -N -- path/to/guide.md` so `validate` includes it before your first commit.

---

## CLI Reference

| Subcommand | Purpose | Default `--format` |
| --- | --- | --- |
| `agents` | Show the instruction files each agent loads at startup, hooks that cannot run, and firm rules that no check mentions. Exits `1` when it finds a problem. See [What each agent loads](#what-each-agent-loads) | text |
| `validate` | Gate reachability, scope visibility, links, anchors, directives, SCC cycles, and instruction byte budgets (exits `0` on pass, `1` on findings, `2` on usage error). Findings follow the summary on stdout, or go to stderr with `--json`. `Note:` lines name things to review that do not fail the check: a table in a startup or hub file that names documents but whose header is not read as routes (one note per table, with its line and header), startup or hub links into folders left out by default such as `.claude/`, Cursor rule files (`.mdc`, `.cursorrules`) that `validate` does not read, a symlink counted as one document with its target, an anchor that matches only when case is ignored, a config pattern that matches no tracked file, links into uninitialized submodules, and unanalyzed `.mdx` files. `open_conflicts=N` counts the `<!-- jit-open-conflict: ... -->` markers and each prints with its line; they do not fail the check. Documents marked unrouted and unreached print as `unrouted=N` and are not part of the `docs=` total | Human summary (or `--json`) |
| `compile` | Compile representative scoped routes, guard predicates, and cumulative transit token costs per document | `json` (`markdown` supported) |
| `reduce` | Compute DAG transitive reduction, immediate dominators, fat-hub candidates, and `orphan_plan` | `json` (`markdown` supported) |
| `graph` | Render the documentation routing graph for visualization | `mermaid` (`dot`, `json` supported) |
| `report` | Show startup coverage and alternate entry branches. Write scoped paths, shared membership and path candidates with `--out-json`, or the startup graph with `--out-mermaid` | `markdown` |
| `inventory` | List every sentence, table row and code line of the Markdown files and Cursor rules (`.mdc`) with a stable ID, then what several documents repeat word for word or name in code spans. Headings and HTML comments that state a rule (RFC 2119 keywords, `never`, `always`, `do not`, `ensure`, `please` and similar) are statements; `jit-` markers are not. The ID ignores the case of prose and keeps it in code spans and code blocks, so `fooBar` and `foobar` differ. Of the names, those in an instruction file or stated differently in each document are listed; punctuation and one lowercase word (`main`, `git`) and names stated identically outside instruction files are counted, and `--all-names` lists every one | Plain text |
| `names` | List the code names and file paths in guides that the repository no longer has, with what they were probably renamed to. Exits `0` whatever it finds. See [Names that are gone from the code](#names-that-are-gone-from-the-code) | text (`json` supported, or `--json`) |
| `preserve` | Compare the documents with `--before REV` (default `HEAD`): exits `1` until each earlier statement copy is present (tracking multiplicity, link presence and external URLs) or listed in `--ledger` as `<id> moved <path>[#<anchor>]`, `<id> corrected <reason>` or `<id> dropped <reason>`. Moved checks keep code spans, external URLs and numbers inside `<path>` (or its `#<anchor>` section), and files deleted behind new `exclude_prefixes` are still checked. When a statement that several documents repeated loses a copy and an identical statement still stands in another document, no ledger line is needed; the count prints as `deduped`. Code spans compare without line continuations and spacing, and a code-span path equals a link to the same file. A file replaced by a symlink to a kept file keeps its statements. An ID with several copies prints once with its copies. `relinked` lists statements whose words stayed but whose local link now names something else, and code spans that became links; `left_startup` lists rules kept word for word that no longer load for the same tasks and that no route from startup reaches, while `left_startup_routed` counts those whose new document a route reaches. A rule moved from the root file into a nested `AGENTS.md` has left root startup. The report ends with the number of open `jit-open-conflict` markers and their lines. None of these fails the check | Plain text |
| `fix` | Draft (and with `--apply`, write) routes from the owner described under [Repair Orphans and Fat Hubs Automatically](#repair-orphans-and-fat-hubs-automatically). It skips reserved scanned folders (`agents/`, `skills/`, `.changeset/`, etc.), writes nothing on a VitePress `layout: home` page, holds rows that would push an instruction file over its byte limit, and does not write to `read_only_files`, to a file whose opening comment says it is generated, or inside a tool's `BEGIN`/`END` block. It creates no index in a Git-ignored folder or one that a documentation site publishes (Mintlify, Fumadocs, Docusaurus, MkDocs, VitePress, Sphinx, mdBook, Antora, Astro, Hugo, Read the Docs) or that a `docs` check script in `package.json` names; `--apply` rolls back, naming the measure that rose or the edit that had no effect, if orphans, dead links, cycles or byte limits get worse | Plain text |
| `init` | Track a one-time audit and reorganization, and link the true statements to their proof. It judges and writes nothing in your docs. See [Audit once, then check each change](#audit-once-then-check-each-change) | text |
| `audit` | List the statements whose proof a change touched and the new ones beside others on the same subject, then run `validate`. Exits `1` when a statement needs a recheck, a link matches no statement, or `validate` fails | text (`json` supported, or `--json`) |

### Options

| Flag | Default | Description |
| --- | --- | --- |
| `--repo <DIR>` | Auto-detected | Repository root to analyze |
| `--rev <GIT_REV>` | Working tree | Read tracked Markdown, symlinks, manifests, and `.gitignore` rules directly from a Git revision (e.g. `--rev HEAD`) |
| `--agent <NAME>` | All | (`agents`) Only `codex`, `claude`, `gemini` or `antigravity` (repeatable) |
| `--dir <DIR>` | Repository root | (`agents`) Folder the agent starts in |
| `--all-rules` | Off | (`agents`) List every firm rule, not only those that no check mentions |
| `--root <REL_PATH>` | `AGENTS.md` | Startup root document relative to `--repo` |
| `--config <PATH>` | `<repo>/.jit-doc-tree.toml` | Explicit configuration file path |
| `--max-startup-bytes <N>` | `24000` | Per-file byte ceiling for `--root`, nested `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `AGENTS.override.md`, `.agents/rules/*.md`, and configured `startup_files` (excluding `fixtures/`/`testdata/`/`snapshots/`/`mocks/`/`golden/`/`templates/`). Enforces byte budgets without truncating link extraction |
| `--max-instruction-chain-bytes <N>` | `32768` | Maximum cumulative byte ceiling along any root-to-leaf `AGENTS.md` directory chain |
| `--fat-hub-tokens <N>` | `4 * median_doc_tokens` | Override the derived token threshold used to flag oversized transit hubs |
| `--include-skills` | Off | Audit workspace `.agents/skills` and global `~/.codex/skills` (`$CODEX_HOME/skills`). Tracked `SKILL.md` files under `skills/` or a client's `skills/` folder, including `.github/skills/`, count as client-loaded without this flag |
| `--skills-dir <DIR>` | None | Audit an explicit skills directory (repeatable) |
| `--collapse-leaves` | Off | Group terminal leaf guides by subsystem under each router in Mermaid output |
| `--format <FMT>` | Subcommand-specific | `json`, `mermaid`, `dot`, or `markdown` |
| `--json` | Off | Emit machine-readable JSON from `validate`, `names` or `audit` |
| `--out <PATH>` | `stdout` | Write primary command output to `<PATH>` |
| `--out-json <PATH>` | None | (`report`) Write complete compiled + reduced JSON snapshot for `render-explorer.py` |
| `--out-mermaid <PATH>` | None | (`report`) Write collapsed Mermaid flowchart |
| `--out-md <PATH>` | None | (`report`) Write Markdown audit report |
| `--before <REV>` | `HEAD` | (`preserve`) Revision that holds the original documents |
| `--before <REV>` | Where the branch left the default branch | (`audit`) What the change started from. On the default branch: the last commit, or with `--rev` the one before it |
| `--work <DIR>` | None | (`init`) Folder outside the repository that holds the run. The first run makes it |
| `--review` | Off | (`init`) Print each statement judged `true` or `wrong` beside the lines named for it |
| `--parts <N>` | None | (`init`) Split the statements that wait for a verdict into about N lists, `<work>/parts/part-01.txt` and on. No statement is in two |
| `--part <NAME>` | None | (`init`) Check one of these lists against the verdicts. Exits `1` until each statement in it has one and the evidence holds |
| `--again` | Off | (`init`) Start over in a repository that has links |
| `--verdicts <PATH>` | None | (`preserve`) Count each `wrong` verdict as a correction. (`audit`, with `--save`) The answers. A file of verdicts, or a folder of `.txt` files |
| `--save` | Off | (`init`, `audit`) Write `.jit-doc-tree.links`. Refused while something that was listed has no verdict |
| `--ledger <PATH>` | None | (`preserve`) Where reworded statements went and why others were dropped |
| `--apply` | Off | (`fix`) Write the drafted routes instead of only printing them |
| `--folder-indexes` | Off | (`fix`) Build `DOC-INDEX.md` folder indexes for orphans that no existing file owns |
| `--fat-hub-bypasses` | Off | (`fix`) Draft a row that bypasses each fat hub instead of only reporting it |
| `--all-names` | Off | (`inventory`) List every name that several documents put in code spans. (`names`) Also list the names that were not in the code when written |
| `--docs <PATTERN>` | None | (`names`) Check these documents too: a prefix or glob, as in the configuration (repeatable) |

---

## What Each Agent Loads

`agents` applies these rules, read on 2026-12-22 from each client's documentation, and from its source for Codex and Gemini CLI:

| Client | Loads at startup | Limit | Source |
| --- | --- | --- | --- |
| Codex | In each folder from the Git root to the starting folder, the first of `AGENTS.override.md`, `AGENTS.md` and the names in `project_doc_fallback_filenames` | 32,768 bytes for all of them together (`project_doc_max_bytes`); the rest is cut | [guide](https://learn.chatgpt.com/docs/agent-configuration/agents-md), [source](https://github.com/openai/codex/blob/main/codex-rs/core/src/agents_md.rs) |
| Claude Code | `CLAUDE.md`, `.claude/CLAUDE.md` and `CLAUDE.local.md` in the starting folder and every folder above it, with `@` imports four deep, and `.claude/rules/` files without `paths:`. `AGENTS.md` only when none of the three exists there (version 2.1.277 or later) | None that cuts a startup file | [memory](https://code.claude.com/docs/en/memory) |
| Gemini CLI | `GEMINI.md`, or the names in `context.fileName`, from the Git root to the starting folder, with `@` imports five deep | None found | [guide](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/gemini-md.md), [source](https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/utils/memoryDiscovery.ts) |
| Antigravity | `AGENTS.md` and `GEMINI.md`, both also under `.agents/`, from the repository root to the starting folder, and `.agents/rules/*.md` (or the older `.agent/rules/`) with `trigger: always_on`. A rule file without a valid `trigger` is discarded | 24,000 bytes for each file; the rest is cut. All always-on rules also share 20,000 tokens, which this command does not add up | [rules](https://antigravity.google/docs/rules-workflows) |

Cursor and GitHub Copilot also read `AGENTS.md`. Their documentation gives no limit that cuts it, so they are not listed, but their hook files are read.

**Hooks and rules.** At the repository root, the command reads the hooks in `.claude/settings.json`, `.claude/settings.local.json`, `.codex/hooks.json`, `.gemini/settings.json`, `.agents/hooks.json`, `.cursor/hooks.json` and `.github/hooks/*.json`. It reports a repository script that a hook runs and that is missing, or that is run by its own name without being executable. It finds the script when the command names it directly, passes it to an interpreter such as `bash`, `node` or `python3`, or runs it through `npx`, `uv run` and similar. A file the command only reads or writes is ignored. A script that Git ignores, such as one under `node_modules/`, gets a note. A firm rule is a sentence with a word such as `never`, `must`, `always` or `do not`. It counts as mentioned when a hook, its script, a permission rule, a Git hook or a CI file contains a name the rule puts in a code span. That is a lead, not proof of enforcement.

**What it cannot see.** A script reached any other way, such as through another variable, `make` or an `npm` script; hook files in subfolders; personal and organization settings, including a user-level instruction file or a setting that renames, adds or turns off instruction files (Claude Code can be set to read `AGENTS.md` beside `CLAUDE.md`); whether a client trusts the folder or has approved a hook; hooks in `.codex/config.toml`, which it only notes; and what a model does with the text.

---

## Names That Are Gone From the Code

`names` finds instructions that outlived the code they describe:

```bash
jit-doc-tree names --repo .              # the names that are gone
jit-doc-tree names --repo . --all-names  # and those that were never in the code
jit-doc-tree names --repo . --rev HEAD --json
```

**What counts as a name.** A code span that holds one identifier, with or without `()`, and that has an underscore inside or a capital after a small letter: `parse_config`, `parseConfig()`. Plain words such as `config` and commands with several words are too often something else. Code blocks and HTML comments are not read.

**Files and folders.** A code span that holds one path counts too: `src/a.ts`, `src/a.ts:12`, or `src/server/` with its last slash. It is missing when nothing is there today, looked for from the guide's folder, from each folder above it, and at the end of any longer path, so one written from a package's own folder is found. It is `gone` when Git once had a file there. Paths that a tracked `.gitignore` names are passed over, and so is a line that says something was deleted, removed, moved, renamed or replaced. The hint is a file of the same name, or what the file was renamed to.

**When it is missing.** No file in the Git repository has it as a whole word, in its text or its path. Vendored, generated and new uncommitted files count. Markdown, `.mdx` and Cursor rules do not. Nor do the release notes that reno, changesets and towncrier keep in a file for each change (`releasenotes/`, `.changeset/`, `newsfragments/`, `changelog.d/`, `123.bugfix.rst`), because they go on naming what was removed. The whole repository is searched even when `--repo` names a folder in it.

**Gone, or never here.** Git blame finds the commit that last changed the line. If the code had the name then, it is `gone`. If not, it is usually another tool's name or an example, so these are only counted unless you pass `--all-names`. Claude Code's own tools, such as `AskUserQuestion`, always count as another tool's. When several lines use a name, one line written while the code had it settles it for all. Without the full history (a shallow or partial clone, or no commits) the command lists what is missing and says that it cannot tell the two apart.

**What it was renamed to.** Up to three names from today's code that contain the missing name or that it contains, ignoring case and underscores. They come from source files that are not tests, vendored or under `exclude_prefixes`. They are leads: `git log -S NAME -- FOLDER` finds the change that dropped the name.

**Which documents.** From the [inventory](#documentation-entry-points): the startup document, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md` and the other files a client loads, `SKILL.md`, `README.md`, `CONTRIBUTING.md`, `ARCHITECTURE.md` and `.cursor/rules/`. A document counts when a symlink gives it one of these names. Change logs, plans and records may name what is gone, so they are left out, and so is anything under `sealed_prefixes` or with the `evidence` role. So are `vendor/`, `third_party/` and `node_modules/`, and what fixture and template folders hold, except a README that sits right in such a folder. Unlike the inventory, this check reads the root `.claude/` folder, unless `exclude_prefixes` names it. Add or remove documents with `name_check_files`, or add some for one run with `--docs`.

**JSON.** `guides`, `checked` and `paths` count documents, distinct code names and distinct paths. `history` is `false` when the history could not settle a missing name. `missing` lists every place with its `name`, `kind` (`name` or `path`), the guide's `path`, `line`, `gone` (`true`, `false`, or `null` when unknown) and `near`, those that are gone first.

**As a gate.** `validate` does not look at names unless `.jit-doc-tree.toml` sets `validate_names = true`. It then fails on each name or path that is gone, never on one that was not in the code when written, and adds `gone_names` to its summary and JSON. It also fails when it cannot tell, so give a CI checkout its full history (`fetch-depth: 0` for `actions/checkout`).

---

## Audit Once, Then Check Each Change

`init` follows one long audit of all documents. `audit` is the small check afterwards. An agent or a person does the reading and judging, with [the skill](#install-the-agent-skill); the tool prepares the lists, checks that nothing was left out, and never says that a sentence is false.

```bash
jit-doc-tree init --repo . --work ../docs-audit          # begin, and later see what is left
jit-doc-tree init --repo . --work ../docs-audit --save   # link the statements to their proof
jit-doc-tree audit --repo .                              # on each change
```

**Stages of `init`.** Nothing is stored about progress: each run works it out from the files in `--work` and the repository.

| Stage | Done when |
| --- | --- |
| `before` | Every statement at the starting commit has a verdict in `verdicts/*.txt`, and the evidence for the true ones exists |
| `tasks` | `tasks.txt` and `held.txt` each have a task, and share none |
| `text` | `preserve` passes with `ledger.md`, and no statement judged wrong still stands |
| `after` | The same as `before`, for the documents as they are now |
| `trial` | `results.txt` has a run of every held task on the old and the new docs. The averages are printed side by side |
| `links` | `.jit-doc-tree.links` matches the verdicts |

`--save` needs `before`, `text` and `after`.

**A large repository, in steps.** Name the documents of this step in `<work>/scope.txt`, one path, folder or pattern a line. `inventory` ends with the number of statements in each document, which helps to choose. Only their statements need a verdict. `text` still covers every document, so nothing is lost from the others. `init` counts and names the documents that wait, and `--save` writes them into `.jit-doc-tree.links` as `not-audited`. They stay in the tree: `validate` checks them, and `audit` counts and names them apart from the statements without a link. Such a document that is moved stays on the list as long as half of its statements are found under the new name.

`init` with a new `--work` folder begins the next step from the current commit. It keeps the links of earlier steps and lists the documents they covered in `<work>/earlier.txt`, whose statements need no verdict again. Without a `scope.txt`, that step takes all that is left.

**Several agents at once.** `--parts 6` writes six lists of about the same length. The agent with `part-02.txt` writes `verdicts/part-02.txt` and runs `init --part part-02`, which shows what is missing, evidence that does not hold, and IDs that belong to another part.

**Verdicts.** One a line: `<id> true <places>`, `<id> wrong|rule|unclear|record|gone <reason>`, or `<id> no-claim`. IDs come from `inventory`. A document, or a folder with its last `/`, can be a `record` as a whole, and `sealed_prefixes` are. A place is `src/a.rs:12-14`, `src/a.rs:12`, a file or folder without lines (which proves only that it is there), or a web address (which gives no link). Separate places with commas; a note follows ` -- `. `ci.yml:88 under 71` means line 88 as part of what line 71 heads, such as a CI job: the lines indented deeper, or up to the next `[section]`. A place with lines may have at most 40 lines, must stand once in its file (or once under that line), and cannot be only a `[section]` header of a TOML or INI file. A document cannot be a place. `init` names each verdict whose ID no document has. `--review` prints each `true` and `wrong` statement beside these lines, for someone else to check.

**Links.** `.jit-doc-tree.links` has a line for each statement and place: the statement's ID, a fingerprint of the proving lines, their count without blank ones, where they were (with `<71=` and a fingerprint for the line above them), and the file. Commit it. It is written only by the tool and no agent loads it. The ID survives a move to another guide. It leaves out where a link leads, since a moved guide needs new paths, so `See [the guide](b.md#one)` and `See [the guide](b.md#two)` share one ID and one verdict; the lists of `--parts` and `--review` show both targets. The fingerprint survives lines that shift or are indented anew. When a file is renamed, the lines are found in the one other file of its kind that has them.

**What counts as a statement.** Each different sentence, table row or code line once. `init` counts lines in code blocks too, because `preserve` accounts for them. `audit` prints them apart as `code_lines`, and `statements` and `unlinked` leave them out.

**What `audit` lists.**

- **Recheck:** the proving lines are not in the file any more, or the file is gone. If one other file has them now, it says where.
- **Link without a statement:** the sentence was reworded or taken out. It shows what the sentence said, and the new one that reads most like it.
- **New or edited:** each statement that `--before` did not have, with up to three others that name the same thing in a code span or share half of their words. A name that more than 12 statements use is no subject. These do not fail the check.
- Everything `validate` checks, and the [names that are gone](#names-that-are-gone-from-the-code) when the clone has the history.

**What it cannot see.** Statements without a link (it prints their number), code that nobody linked, facts from outside the repository, and a sentence whose proof covers only part of what it says. In a replay of 27 linked statements in one repository over 12 weeks and 2,716 commits, it listed 7: 3 were out of date and 4 still true. It missed at least 4 that had become partly wrong, each linked only to a number or a name and not to the behavior the sentence described.

---

## Authoring Routes and Directives

`jit-doc-tree` extracts routing structure from idiomatic Markdown first—no proprietary frontmatter required:

- **Task routing tables**: Two-column or multi-column tables matching recognized task headers (`Task`, `Question`, `For`, `Purpose`, `Topic`, `When`, `Use for`, `Directory`, `Area`, `Domain`, `Scope`) and destination headers (`Read`, `Read first`, `Read next`, `Guide`, `Documentation`, `Docs`, `Doc`, `Destination`, `Staff entry`, `Path`, `File`, `Link`, `Source`, `Entry`, `Reference`, `Where`, `Local docs`, `Skill`, `Skills`, `Target`) turn the prompt into a route cue and select `section#<anchor>` automatically when a link carries `#anchor`.
- **Router bullet lists**: Top-level bullet lists inside `root` and `hub` documents (both single-line `- Label: [link](path)` and Prettier-wrapped two-line `- Label\n  [link](path)`) register structured outgoing routes (`RouteList`).
- **Prose citations & HTML links (`strict_jit` vs reachability)**: Inline `[label](target)`, also when the label wraps onto the next line, CommonMark shortcut `[ref]` links, root-relative `/docs/...` paths, and HTML `<a href="...">` links provide reachability edges while remaining distinct from `strict_jit` routes (startup, directives, task tables, router bullet lists, and manifests). External schemes (`https:`, `irc:`, `stun:`, `jetbrains:`, etc.), rustdoc `::` paths, CLI `-flag=val`, `#L` line anchors, and paths inside initialized or uninitialized git submodules are skipped/recognized rather than treated as dead paths. A target with an unquoted space, such as `[=](const int x)`, is not a link. A reference such as `[notes][mac]` that the document does not define is a dead link, except a code path (`crate::Foo`, `package.module.Class`), a label that is only a code span with an empty reference, and any page under an `mkdocs.yml` that uses `mkdocstrings` or `autorefs`, because those site plugins resolve such references. A label of one word counts only when the document defines a reference. A link into a folder that the inventory leaves out is checked only for whether its file exists, with or without `.md`. Relative `@import` lines in agent-loaded files emit dead-link diagnostics when missing.

A symlink to another tracked document is that document under a second name: one node, counted and costed once, with links resolved from the target's folder, and a client file such as `CLAUDE.md` that links to `AGENTS.md` loads that document at startup.

When you need to declare a role or exemption explicitly (placed within the first 25 lines) or attach a guard predicate and partial read scope, add standalone HTML comment directives:

```html
<!-- jit-role: hub -->
<!-- jit-unrouted -->
<!-- jit-read-in-full -->
<!-- jit: target="ops/recovery.md#restore" when="env == prod" mode="section" -->
```

| Read Scope (`mode`) | Lines Exposed to Downstream Hops | Typical Use |
| --- | --- | --- |
| `full` | Entire file | Short guides, mandatory safety policies, startup files |
| `head9` | Lines `1..=9` | Peeking at a long guide's opening overview (`head -n 9 FILE`). In the JIT doc-tree convention, long guides open with a ≤9-line summary of scope and triggers so agents can check fit in ~150 tokens before loading the full file. |
| `section` | Heading `#anchor` range until next peer/parent heading (emitted as `section_lines: [start, end]` in JSON) | Targeted operational procedures and domain subsections |

Supported `jit-role` values: `root`, `hub`, `guide`, `reference`, `evidence`. Heading anchors accept GitHub slugs, `{#id}`, and `[#id]` custom heading IDs. A slug is built from the heading as rendered (escapes, entities and code are literal; tags and images add nothing), keeping letters, marks, numbers other than category No, connector punctuation and hyphens and turning each space into `-`, as [github-slugger](https://github.com/Flet/github-slugger) does; ATX headings follow CommonMark (`<= 3` leading spaces) and list-item headings (`- ## Topic`), while fenced code blocks (including indented fences) are ignored. `<!-- jit-unrouted -->` exempts local folder READMEs from orphan checks, and `<!-- jit-read-in-full -->` exempts required full-read docs from fat-hub bypass suggestions.

---

## Interactive HTML Diff Explorer

![JIT-IR Documentation Tree HTML Explorer Preview](assets/explorer-preview.svg)

When refactoring documentation routes or trimming startup tokens, capture a `before.json` snapshot, make your edits, and generate a self-contained HTML explorer (zero external CDN requests or server needed):

```bash
# 1. Capture baseline snapshot before editing
jit-doc-tree report --repo . --root AGENTS.md --out-json /tmp/before.json

# 2. Edit Markdown routes, split fat hubs, or add directives, then render the explorer.
#    It reports on the tree as it is now; leave out --before to see only the current state.
python3 skills/jit-doc-tree/scripts/render-explorer.py \
  --repo . --root AGENTS.md \
  --before /tmp/before.json \
  --out /tmp/doc-tree-explorer.html
```

Pass `--after FILE` to draw a saved report instead. The page shows when its report was made and warns when documents have changed since.

Open `/tmp/doc-tree-explorer.html` in any browser to inspect reachability deltas, search by guard predicate or path, step hop-by-hop through representative and alternate read traces, and spot reopened files or fat hubs.

---

## Optional `.jit-doc-tree.toml` Configuration

The checker needs no configuration file to analyze Markdown. It selects `AGENTS.md` by default. Use `--root README.md`, or name another guide, when your project starts elsewhere. A missing `docs/index.md` falls back to an existing router or the chosen root. Add `.jit-doc-tree.toml` at your repository root when you want globs/negation in `exclude_prefixes` (including `!.claude/...` opt-ins), `unrouted_files`, `read_in_full_files`, extra `startup_files`, custom domain hubs, immutable sealed-evidence prefixes (whose historical dead links report as warnings rather than active failures), subsystem groupings, or structured JSON manifests that route to Markdown files. Default hub, evidence, and folder-router inference stays active whenever those lists or `[[subsystem]]` rules are omitted.

<details>
<summary><strong>Full <code>.jit-doc-tree.toml</code> schema and annotated example</strong></summary>

```toml
default_subsystem = "Workspace"
default_router = "docs/index.md"

# Preserve startup as the coverage gate. Use "entry-points" to also accept alternate entries.
coverage = "startup"
# Exact paths for project-specific ways into the documentation
entry_points = ["docs/operations-map.md"]

# Exclude vendored or translated subtrees with globs, and opt in specific hidden client files
exclude_prefixes = ["vendor/", "docs/i18n/**", "!docs/i18n/en/**", "!.claude/CLAUDE.md"]

# Exempt local folder READMEs from orphan checks, or keep guides read in full without fat-hub bypasses
unrouted_files = ["**/README.md", "!docs/README.md"]
read_in_full_files = ["docs/SYSTEM.md"]
# Upstream or generated files that `fix` must not edit, or folders where it must not add an index
read_only_files = ["packages/upstream/"]
# Pages whose #fragments a docs site slugs by its own rules (Mintlify keeps "&" and em dashes, for one) and a
# check in this repository verifies. `validate` counts them in a note instead of failing on them.
site_checked_anchors = ["docs/**"]
startup_files = [".github/copilot-instructions.md"]

# Documents whose code names `names` checks besides the usual guides, or leaves out with "!"
name_check_files = ["docs/guides/", "!examples/"]
# Let `validate` fail on a name that is gone from the code. Needs the full Git history
validate_names = true

# Mark domain routers as hubs without needing HTML comments in each file
hub_files = [
  "docs/index.md",
  "services/api/AGENTS.md",
]

# Classify historical evidence and sealed snapshots
evidence_prefixes = ["docs/evidence/"]
sealed_prefixes = ["docs/evidence/"]
reference_prefixes = ["docs/adr/"]
reference_files = ["CHANGELOG.md"]

# Group documents into subsystems and assign default orphan routers
[[subsystem]]
name = "API"
prefix = "services/api/"
router = "services/api/AGENTS.md"

# Shorten long path prefixes in Mermaid / DOT graph labels
[[short_prefix]]
strip = "services/"
replace = "svc/"

# Compile routes from structured JSON manifests (arrays or {"entries": [...]} objects)
[[manifest]]
path = "staff/directory.json"
source_doc = "staff/docs/README.md"
id_field = "id"
name_field = "name"
group_field = "department"
topic_guard_key = "staff.department"
topic_guard_label = "Department: {topic}"
guard_key = "staff.role"
template_target = "staff/roles/{id}.md"
template_guard_label = "Specialist {label} ({id})"
template_context = "Role guide for {label}"
```

</details>

---

## CI and Pre-Push Integration

> [!IMPORTANT]
> Always pass `--rev HEAD` (or the pushed commit SHA) in Git hooks and CI jobs. `--rev` reads blobs, tracked `120000` symlinks, `.jit-doc-tree.toml`, and hierarchical `.gitignore` rules directly from Git's object database, so untracked local scratch files or half-saved working-tree edits can never cause false passes or false failures.

### Git `pre-push` Hook

```bash
#!/usr/bin/env bash
set -euo pipefail
jit-doc-tree validate --repo . --rev HEAD --root AGENTS.md
```

After `init`, use `audit` in place of `validate`, which it includes: `jit-doc-tree audit --repo . --rev HEAD`. In CI, fetch the full history (`fetch-depth: 0`), so that it finds where the branch began.

<details>
<summary><strong>GitHub Actions workflow (<code>.github/workflows/docs.yml</code>)</strong></summary>

```yaml
name: Documentation Tree
on:
  pull_request:
  push:
    branches: [main, master]

jobs:
  jit-doc-tree:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - name: Install jit-doc-tree
        run: cargo install --git https://github.com/grantnegri/jit-doc-tree
      - name: Validate JIT documentation routes and byte budgets
        run: jit-doc-tree validate --repo . --rev HEAD --root AGENTS.md
```

</details>

---

## Repository Layout

```text
jit-doc-tree/
├── Cargo.toml                                  # Zero-dependency Rust 2024 package (MSRV 1.88)
├── assets/                                     # Architecture & HTML explorer vector diagrams
├── src/
│   ├── agents.rs                               # Which instruction files each agent client loads
│   ├── checks.rs                               # Agent hooks, permission rules, Git hooks and CI
│   ├── config.rs                               # Zero-dep .jit-doc-tree.toml parser & defaults
│   ├── init.rs                                 # How far a one-time audit has come
│   ├── audit.rs                                # What a change asks to read again
│   ├── proof.rs                                # Verdicts, and links from statements to code
│   ├── names.rs                                # Code names and paths in guides that are gone
│   ├── names/history.rs                        # Whether the code had a name when a line was written
│   ├── names/paths.rs                          # Whether Git once had a path that a guide names
│   ├── git_tree.rs                             # Batched git ls-tree / cat-file revision loader
│   ├── parser.rs                               # Scope, table, directive, manifest & skill parser
│   ├── guard.rs                                # Guard predicate AST & contradiction solver
│   ├── graph.rs                                # Scope-visible path compiler & transit token model
│   ├── dominator.rs                            # Tarjan SCCs & Cooper-Harvey-Kennedy dominators
│   ├── reduce.rs                               # DAG transitive reducer & orphan router planner
│   ├── render.rs                               # JSON, Markdown, Mermaid & Graphviz DOT emitters
│   ├── shell.rs                                # Which files a hook command runs
│   ├── tokens.rs                               # Heuristic token estimator & GFM slugifier
│   └── unicode_tables.rs                       # Unicode categories the slugifier keeps or drops
├── tests/
│   ├── agents.rs                               # What clients load, broken hooks and unchecked rules
│   ├── audit.rs                                # A one-time audit, and what later changes list
│   ├── names.rs                                # Names that are gone, never here or impossible to tell
│   └── rev_validate.rs                         # Git revision vs. dirty-worktree parity suite
└── skills/jit-doc-tree/                        # Portable coding-agent skill bundle
    ├── SKILL.md                                # Agent workflow instructions
    ├── scripts/
    │   ├── jit-doc-tree                        # Safe binary resolver (never executes --repo)
    │   ├── render-explorer.py                  # Standalone Before/After HTML diff generator
    │   └── check-skill.py                      # Documented CLI & directive smoke test
    └── references/
        ├── init.md                             # Stages of the one-time audit and reorganization
        ├── audit.md                            # The small check on each change
        ├── loading.md                          # Steps for finding out why an agent ignores its rules
        ├── prune.md                            # Steps for pruning agent instructions on request
        ├── explorer-template.html              # Interactive single-file explorer UI
        └── explorer.css                        # Explorer styles
```
