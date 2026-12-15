<div align="center">

# jit-doc-tree

**A JIT (just-in-time) doc tree is a chain of short guides, each pointing to the next, so an agent loads only what its task needs.**

Everything an agent reads takes up context, so one big manual costs every task the full price. Chained reads keep startup small, but only if every link in the chain is one the agent will see. `jit-doc-tree` checks that.

[![CI](https://github.com/grantnegri/jit-doc-tree/actions/workflows/ci.yml/badge.svg)](https://github.com/grantnegri/jit-doc-tree/actions/workflows/ci.yml)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B%20(2024)-0284c7?logo=rust)](Cargo.toml)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-10b981)](Cargo.toml)
[![Agent Skill](https://img.shields.io/badge/agent%20skill-Codex%20%C2%B7%20Claude%20%C2%B7%20Cursor%20%C2%B7%20Gemini-6366f1)](#install-the-agent-skill)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-64748b)](#license)

</div>

![An agent sent to one section of ops.md finds the link inside it and never sees the link outside it. A link checker passes both; jit-doc-tree reports the missed one.](assets/hero.svg)

## What happens when you add it

You install two things: a command-line checker, and a skill that teaches your coding agent how to use it.

**Will it refactor my messy docs?** Yes, your agent will, when you ask. The skill walks it through five jobs:

1. List every statement in your current docs, and spot repeats.
2. Check facts against your code, and drop what is out of date.
3. Ask you about conflicts it can't settle, as question cards.
4. Move everything into a small startup file and short linked guides.
5. Account for every original statement: kept as it was, moved and reworded, or dropped for a reason you can read.

**What changes by itself?** Nothing. Installing it edits no files, and you review the result like any other diff.

**Do I need a special format?** No. It reads ordinary Markdown links, headings and tables.

**Is it worth it?** It depends on how much stale or rarely needed text your agent loads every session. In test rebuilds on local copies, that text shrank by 90% for Cline (66 KB to 6 KB) and by 25% for Next.js (31 KB to 23 KB). [See all results](#results).

### Try it

Install both (needs [Rust](https://rustup.rs) 1.85+ and Node):

```bash
cargo install --git https://github.com/grantnegri/jit-doc-tree
```

```bash
npx skills add grantnegri/jit-doc-tree
```

Then, in your repository, ask your agent:

> Use the jit-doc-tree skill to reorganize this repository's documentation. Show me the plan and any conflicts before you edit.

To see what your docs say today, and what they repeat, without changing anything:

```bash
jit-doc-tree inventory
```

---

# Reference

The rest of this page is detail for coding agents, CI and anyone who wants the exact behavior.

[Why Scope Matters](#why-scope-aware-routing-matters) · [Results](#results) · [Comparison](#how-it-compares) · [Quick Start](#quick-start) · [CLI Reference](#cli-reference) · [Directives](#authoring-routes-and-directives) · [HTML Explorer](#interactive-html-diff-explorer) · [Configuration](#optional-jit-doc-treetoml-configuration) · [CI & Hooks](#ci-and-pre-push-integration)

`jit-doc-tree` treats repository documentation as an executable routing graph starting from the instructions a fresh coding agent loads on turn zero (`AGENTS.md`, `CLAUDE.md`, or `README.md`). It ships as a **zero-dependency Rust CLI** paired with a **portable agent skill** (`skills/jit-doc-tree`) and a standalone **Before/After HTML read-trace explorer**.

---

## Why Scope-Aware Routing Matters

Coding agents impose hard byte caps on startup instruction files (commonly 24 KB per file and 32 KB across root-to-leaf `AGENTS.md` chains). Splitting monolithic manuals into just-in-time (JIT) domain guides keeps startup lean, but introduces failure modes that ordinary Markdown link checkers cannot see:

1. **The partial-read visibility gap**: When a router directs an agent to a specific section (`ops.md#restore`, lines 42–68) or an agent peeks at the opening summary of a long guide (`head -n 9`) before deciding whether to read further, a link sitting at line 184 of `ops.md` exists on disk—so standard link checkers pass—yet no agent following that route ever sees it.
2. **Contradicted guards and routing loops**: Task tables, conditional directives (`when="env == prod"`), and JSON manifests can form cyclic routing hubs or dead-end guard combinations.
3. **Silent orphans and bloated transit hubs**: New guides added in pull requests silently lose incoming routes from domain indexes, or force agents to load 18,000-token monolithic intermediate files just to reach a 300-token section.

`jit-doc-tree` models the exact line range visible at each hop, compiles predicates across every path, computes the DAG transitive reduction and immediate dominators, and validates committed Git trees directly from object storage (`--rev HEAD`) in milliseconds.

## Results

All token counts are the tool's estimates. The public repositories were tested on local copies in December 2026; their maintainers were not involved.

### Full rebuilds by an agent

A fresh agent followed the skill on each repository's agent-facing documentation.

| | Next.js | Cline |
| --- | ---: | ---: |
| Loaded every session | 31,016 → 23,373 bytes (**-25%**) | 65,587 → 6,345 bytes (**-90%**) |
| Documents reachable from startup | 43 of 138 → 142 of 142 | 5 of 24 → 26 of 26 |
| Original statements kept word for word | 5,313 of 5,348 | 2,994 of 3,652 |
| Reworded and moved | 2 | 56 |
| Dropped with a recorded reason | 33 | 602 |

Cline's old guides described code that no longer exists, which is why so much was dropped. A maintainer would still need to approve that.

### Automatic repair on the 100 most-starred GitHub repositories

The current `fix --apply` was tested on 99 repositories with 62,980 original Markdown files. Linux had no qualifying startup file.

| | Before | After | Change |
| --- | ---: | ---: | --- |
| Reachable Markdown files, including new indexes | 12,104 / 62,980 | 65,600 / 65,615 | 2,635 indexes added |
| Startup tokens, all repositories | 1,026,265 | 1,031,218 | +0.5% |
| Startup tokens, 50 agent startup files | 143,407 | 145,808 | +1.7% |
| Mean tokens on the preferred route | 22,237 | 18,994 | **-14.6%** |
| Mean minimum read tokens | 21,176 | 15,488 | **-26.9%** |

Both means use the same 12,104 documents reachable before and after. All previously reachable paths were preserved, including strict routes. All 99 repairs completed without refusal.

Grouping section links under an index kept DeepSeek Harness's startup increase to 48 tokens (5,475 to 5,523). A 48-token startup row also opened 18 more documents in Ollama. In rea, some preferred routes now read the changelog in full, while the mean minimum read cost fell 3.9%. The JSON report gives both the preferred route's `tokens` and the cheapest satisfiable route's `minimum_read_tokens`.

### One reorganized monorepo

Measured on a 266-document private monorepo maintained by several coding agents, before and after one reorganization pass guided by `jit-doc-tree` (same tokenizer estimate both times):

| Metric | Before | After | Change |
| --- | ---: | ---: | --- |
| Startup instruction file | 51 KB | 15.7 KB | -69% loaded every session |
| Documents reachable from startup | 223 / 266 | 266 / 266 | 43 orphans routed |
| Dead anchors / routing cycles | 2 / 1 | 0 / 0 | Fixed |
| Mean tokens to reach a document | 15,074 | 9,454 | **-37.3%** |
| p95 tokens to reach a document | 61,542 | 15,467 | **-74.9%** |
| Worst-case tokens to reach a document | 142,550 | 22,886 | **-83.9%** |
| Total tokens across all routes | 3,361,561 | 2,514,870 | -25.2% |

The always-loaded layer (instructions plus routing table) is about 38 KB and points to roughly 4 MB of guides read on demand, a 106x ratio. In a follow-up check, 20 of 20 test requests opened the exact intended section, and 18 of 20 ranked the owning guide first. Token counts are estimates from the built-in heuristic, not provider billing.

## How It Compares

| Capability | Monolithic `AGENTS.md` | Standard Link Checkers | `jit-doc-tree` |
| --- | :---: | :---: | :---: |
| Dead file & heading `#anchor` detection | — | Yes | **Yes** |
| Partial-read link visibility (full file, opening preview, `#section`) | — | No | **Yes** |
| Startup file & root-to-leaf `AGENTS.md` chain byte caps | Truncates silently | No | **Yes** (`24 KB` / `32 KB` defaults, configurable) |
| Guard predicate satisfiability & strict-JIT cycle (SCC) checks | — | No | **Yes** |
| Structured JSON manifest routing (`directory.json` -> `.md`) | — | No | **Yes** (`[[manifest]]`) |
| Dominator-based orphan router suggestions (`orphan_plan`) | — | No | **Yes** |
| Per-route cumulative transit token accounting & fat-hub detection | High turn-0 cost | No | **Yes** |
| Zero-worktree Git revision validation (`--rev HEAD`) | — | Rare | **Yes** (`git ls-tree` + `cat-file --batch`) |
| Agent skill `SKILL.md` frontmatter token & link auditing | — | No | **Yes** (`--include-skills` / `--skills-dir`) |

---

## Quick Start

### Install the Rust CLI

Requires Rust **1.85+** (`edition = "2024"`, zero external crate dependencies):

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

### Repair Orphans and Fat Hubs Automatically

```bash
jit-doc-tree fix --repo . --root AGENTS.md           # preview the drafted route rows
jit-doc-tree fix --repo . --root AGENTS.md --apply   # write them; rolls back if any check gets worse
```

`fix` adds a row to the recommended router's route table for every orphan and for every document that is reachable only by reading a large guide in full. Review the drafted questions and link labels, then rerun `validate`.

> [!TIP]
> In a Git repository, `jit-doc-tree` inventories tracked Markdown via `git ls-files`. When drafting a new untracked guide, run `git add -N -- path/to/guide.md` so `validate` includes it before your first commit.

---

## CLI Reference

| Subcommand | Purpose | Default `--format` |
| --- | --- | --- |
| `validate` | Gate reachability, scope visibility, links, anchors, directives, SCC cycles, and instruction byte budgets (exits `0` on pass, `1` on findings, `2` on usage error) | Human summary (or `--json`) |
| `compile` | Compile representative scoped routes, guard predicates, and cumulative transit token costs per document | `json` (`markdown` supported) |
| `reduce` | Compute DAG transitive reduction, immediate dominators, fat-hub candidates, and `orphan_plan` | `json` (`markdown` supported) |
| `graph` | Render the documentation routing graph for visualization | `mermaid` (`dot`, `json` supported) |
| `report` | Print Markdown summary and optionally write full JSON (`--out-json`) and Mermaid (`--out-mermaid`) artifacts | `markdown` |
| `inventory` | List every sentence, table row and code line of the Markdown files and Cursor rules (`.mdc`) with a stable ID, then what several documents repeat word for word or name in code spans | Plain text |
| `preserve` | Compare the documents with `--before REV` (default `HEAD`): exits `1` until each earlier statement is present word for word or listed in `--ledger` as `<id> moved <path>` or `<id> dropped <reason>`. A moved statement must keep its code spans and numbers. It does not compare meaning | Plain text |
| `fix` | Draft (and with `--apply`, write) route rows that wire orphans and bypass fat hubs; `--apply` rolls back if orphans, dead links, cycles or byte limits get worse | Plain text |

### Options

| Flag | Default | Description |
| --- | --- | --- |
| `--repo <DIR>` | Auto-detected | Repository root to analyze |
| `--rev <GIT_REV>` | Working tree | Read tracked Markdown, symlinks, manifests, and `.gitignore` rules directly from a Git revision (e.g. `--rev HEAD`) |
| `--root <REL_PATH>` | `AGENTS.md` | Startup root document relative to `--repo` |
| `--config <PATH>` | `<repo>/.jit-doc-tree.toml` | Explicit configuration file path |
| `--max-startup-bytes <N>` | `24000` | Per-file byte ceiling for `--root`, indexed `AGENTS.md` files, and `.agents/rules/*.md` |
| `--max-instruction-chain-bytes <N>` | `32768` | Maximum cumulative byte ceiling along any root-to-leaf `AGENTS.md` directory chain |
| `--fat-hub-tokens <N>` | `4 * median_doc_tokens` | Override the derived token threshold used to flag oversized transit hubs |
| `--include-skills` | Off | Audit workspace `.agents/skills` and global `~/.codex/skills` (`$CODEX_HOME/skills`) |
| `--skills-dir <DIR>` | None | Audit an explicit skills directory (repeatable) |
| `--collapse-leaves` | Off | Group terminal leaf guides by subsystem under each router in Mermaid output |
| `--format <FMT>` | Subcommand-specific | `json`, `mermaid`, `dot`, or `markdown` |
| `--json` | Off | Emit machine-readable JSON validation summary from `validate` |
| `--out <PATH>` | `stdout` | Write primary command output to `<PATH>` |
| `--out-json <PATH>` | None | (`report`) Write complete compiled + reduced JSON snapshot for `render-explorer.py` |
| `--out-mermaid <PATH>` | None | (`report`) Write collapsed Mermaid flowchart |
| `--out-md <PATH>` | None | (`report`) Write Markdown audit report |
| `--before <REV>` | `HEAD` | (`preserve`) Revision that holds the original documents |
| `--ledger <PATH>` | None | (`preserve`) Where reworded statements went and why others were dropped |
| `--apply` | Off | (`fix`) Write the drafted routes instead of only printing them |

---

## Authoring Routes and Directives

`jit-doc-tree` extracts routing structure from idiomatic Markdown first—no proprietary frontmatter required:

- **Task routing tables**: Two-column or multi-column tables (`| Question | Read first |` or `| Task | Guide |`) turn the task prompt into a route cue and select `section#<anchor>` automatically when a link carries `#anchor`.
- **Router bullet lists**: Top-level bullet lists inside `root` and `hub` documents register structured outgoing routes.
- **Prose citations**: Inline and reference-style links provide reachability edges while remaining distinct from strict-JIT routing edges.

When you need to declare a hub role explicitly (placed within the first 25 lines) or attach a guard predicate and partial read scope, add standalone HTML comment directives:

```html
<!-- jit-role: hub -->
<!-- jit: target="ops/recovery.md#restore" when="env == prod" mode="section" -->
```

| Read Scope (`mode`) | Lines Exposed to Downstream Hops | Typical Use |
| --- | --- | --- |
| `full` | Entire file | Short guides, mandatory safety policies, startup files |
| `head9` | Lines `1..=9` | Peeking at a long guide's opening overview (`head -n 9 FILE`). In the JIT doc-tree convention, long guides open with a ≤9-line summary of scope and triggers so agents can check fit in ~150 tokens before loading the full file. |
| `section` | Heading `#anchor` range until next peer/parent heading | Targeted operational procedures and domain subsections |

Supported `jit-role` values: `root`, `hub`, `guide`, `reference`, `evidence`.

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

`jit-doc-tree` runs out of the box with zero configuration on any Markdown repository. Add `.jit-doc-tree.toml` at your repository root when you want custom domain hubs, immutable sealed-evidence prefixes (whose historical dead links report as warnings rather than active failures), subsystem groupings, or structured JSON manifests that route to Markdown files.

<details>
<summary><strong>Full <code>.jit-doc-tree.toml</code> schema and annotated example</strong></summary>

```toml
default_subsystem = "Workspace"
default_router = "docs/index.md"

# Exclude vendored or generated subtrees from active doc inventory
exclude_prefixes = ["vendor/", "skills/"]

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
├── Cargo.toml                                  # Zero-dependency Rust 2024 package (MSRV 1.85)
├── assets/                                     # Architecture & HTML explorer vector diagrams
├── src/
│   ├── config.rs                               # Zero-dep .jit-doc-tree.toml parser & defaults
│   ├── git_tree.rs                             # Batched git ls-tree / cat-file revision loader
│   ├── parser.rs                               # Scope, table, directive, manifest & skill parser
│   ├── guard.rs                                # Guard predicate AST & contradiction solver
│   ├── graph.rs                                # Scope-visible path compiler & transit token model
│   ├── dominator.rs                            # Tarjan SCCs & Cooper-Harvey-Kennedy dominators
│   ├── reduce.rs                               # DAG transitive reducer & orphan router planner
│   ├── render.rs                               # JSON, Markdown, Mermaid & Graphviz DOT emitters
│   └── tokens.rs                               # BPE-calibrated token estimator & GFM slugifier
├── tests/
│   └── rev_validate.rs                         # Git revision vs. dirty-worktree parity suite
└── skills/jit-doc-tree/                        # Portable coding-agent skill bundle
    ├── SKILL.md                                # Agent workflow instructions
    ├── scripts/
    │   ├── jit-doc-tree                        # Safe binary resolver (never executes --repo)
    │   ├── render-explorer.py                  # Standalone Before/After HTML diff generator
    │   └── check-skill.py                      # Documented CLI & directive smoke test
    └── references/
        ├── restructure.md                      # Steps for reorganizing scattered or monolithic docs
        ├── explorer-template.html              # Interactive single-file explorer UI
        └── explorer.css                        # Explorer styles
```

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.
