# Evaluation

This guide covers one reproducible scoped read, two agent-led document rebuilds and a batch of automated route repairs. File sizes use exact bytes. Route costs use the built-in Markdown token heuristic.

## Reproduce a scoped read

Run the public end-to-end fixture:

```bash
cargo test --test rev_validate scoped_read_exposes_the_answer_only_after_the_route_is_repaired -- --exact --nocapture
```

The task is to find the rollback command. Both Git revisions contain the same links in the intermediate guide and the same target runbook. In the first revision, the declared slice ends before the link to that runbook. In the second, an added task route points to the section containing it. The fixture checks the compiler’s route through the CLI’s rendered JSON and prints the exact bytes delivered by replaying the declared reads. The first replay delivers 127 bytes without the answer. The repaired route delivers 253 bytes and reaches `deployctl rollback --previous`. This is a deterministic scope check for one task.

To measure live agent behavior, run the same question in two fresh sessions on the paired revisions with identical model and tool settings. Record the file reads and line ranges actually returned, their bytes, and whether the final answer contains the exact rollback command. Report full-file reopens and alternate routes when they occur. Keep model token usage separate from both file bytes and estimated route tokens.

### Live agent check

Four fresh read-only sessions (`read_file` plus shell `grep`) tested two paired variants of the rollback question: the 9-line `ops.md` fixture above (`97` bytes) and a 911-line variant (`87,970` bytes) with `## Rollback` at lines `909–911`.

| Variant | Returned file reads (line ranges) | File bytes | Alternate route | Model tokens (in / cached / out) |
| --- | --- | ---: | --- | --- |
| 9-line, before | `AGENTS.md` L1–5, `ops.md` L3–6 & L7–9, `rollback.md` L1–3 | 234 | `grep -n '^#' ops.md` after `#deploy` miss | 40,286 / 149,799 / 1,880 |
| 9-line, after | `AGENTS.md` L1–6, `ops.md` L7–9, `rollback.md` L1–3 | 253 | `grep -n '^#' ops.md` to locate `#rollback` | 37,132 / 117,347 / 1,449 |
| 911-line, before | `AGENTS.md` L1–5, `ops.md` L1–8 & L909–911, `rollback.md` L1–3 | 382 | `grep -n '^#' ops.md` (38 headings) | 40,097 / 143,553 / 1,916 |
| 911-line, after | `AGENTS.md` L1–6, `ops.md` L909–911, `rollback.md` L1–3 | 253 | `grep -n '^#' ops.md` to locate `#rollback` | 37,096 / 118,843 / 1,437 |

All four sessions returned `deployctl rollback --previous`. Shell heading search (`grep`) let the unrepaired sessions locate `## Rollback` without reopening the full 88 KB file, at the cost of one dead-end `#deploy` read, one extra turn (`7` vs `6`), and more cached/output model tokens.

## Results

The December 2026 public study contains 101 runs across 100 distinct repositories. It combines 99 automated repairs with two separate agent-led rebuilds. Next.js appears in both groups. These runs used local copies of public repositories.

### Full rebuilds by an agent

A fresh agent followed the skill on each repository's agent-facing documentation.

| | Next.js | Cline |
| --- | ---: | ---: |
| Startup file size | 31,016 → 23,373 bytes (**-25%**) | 65,587 → 6,345 bytes (**-90%**) |
| Documents reachable from startup | 43 of 138 → 142 of 142 | 5 of 24 → 26 of 26 |
| Original statements kept word for word | 5,313 of 5,348 | 2,994 of 3,652 |
| Reworded and moved | 2 | 56 |
| Dropped with a recorded reason | 33 | 602 |

Cline's old guides described code that no longer exists, which is why so much was dropped. A maintainer would still need to approve that.

### Automatic repair on the 100 most-starred GitHub repositories

The batch started with the 100 most-starred repositories in the snapshot. It ran `fix --apply` on 99 repositories with 62,980 inventoried Markdown files. Linux was excluded because its tree had no qualifying startup file. Fifty runs started at an agent instruction file. The other 49 used a README as the analysis root. [Per-repository inputs and results](benchmarks/top-repositories.tsv)

| | Before | After | Change |
| --- | ---: | ---: | --- |
| Reachable Markdown files, including new indexes | 12,104 / 62,980 | 65,600 / 65,615 | 2,635 indexes added |
| Estimated root tokens, all repositories | 1,026,265 | 1,031,218 | +0.5% |
| Estimated startup tokens, 50 agent instruction files | 143,407 | 145,808 | +1.7% |
| Mean estimated tokens on the preferred route | 22,237 | 18,994 | **-14.6%** |
| Mean estimated tokens on the cheapest valid route | 21,176 | 15,488 | **-26.9%** |

The means sum estimated route costs across the 12,104 documents reachable both before and after and divide by that document count. This is a document-weighted structural comparison using the tool’s own cost model on its repairs. It measures route availability and predicted reading cost. Live agent reads, task success and provider token usage require a separate test. All 99 repairs completed, retaining the prior reachable and strict routes.

To verify the route means from the table, sum the paired cost columns before dividing by the shared document count:

```bash
awk -F '\t' '$4 == "completed" {n += $11; a += $12; b += $13; c += $14; d += $15}
END {printf "%d paired documents; preferred %.0f -> %.0f; minimum %.0f -> %.0f\n", n, a/n, b/n, c/n, d/n}' \
  benchmarks/top-repositories.tsv
```

Grouping section links under an index kept DeepSeek Harness's startup increase to 48 tokens (5,475 to 5,523). A 48-token startup row also opened 18 more documents in Ollama. In morluto/rea, some preferred routes now read the changelog in full, while the mean minimum read cost fell 3.9%. The JSON report gives both the preferred route's `tokens` and the cheapest satisfiable route's `minimum_read_tokens`.

### Token estimator error

`estimate_tokens` was compared against `tiktoken` (`o200k_base` and `cl100k_base`) on the exact source Markdown blobs of all 99 benchmark repositories (`62,980` files; `62,902` non-empty) and the `3` root-tree docs of `jit-doc-tree`. Signed error is `(estimated - actual) / actual`.

| Cohort (docs) | `o200k_base` corpus / median (IQR) | `o200k_base` p95 \|err\| | `cl100k_base` corpus / median (IQR) | `cl100k_base` p95 \|err\| |
| --- | --- | ---: | --- | ---: |
| All 99 repos (62,980) | +44.9% / +44.1% (+33.2% to +55.6%) | 81.3% | +33.1% / +41.2% (+31.9% to +51.1%) | 65.7% |
| ASCII ≥95% (54,228) | +35.3% / +41.8% (+32.1% to +51.5%) | 65.0% | +35.3% / +42.1% (+32.4% to +52.3%) | 66.2% |
| Non-ASCII <95% (8,752) | +78.9% / +72.9% (+57.5% to +85.9%) | 168.0% | +27.5% / +37.5% (+28.1% to +43.5%) | 55.8% |
| Root docs (99) | +37.6% / +42.4% (+36.1% to +49.5%) | 58.6% | +36.4% / +41.5% (+34.8% to +48.7%) | 53.3% |
| `jit-doc-tree` (3) | +39.5% / +38.4% (9,010 vs 6,458) | 41.3% | +40.1% / +37.5% (9,010 vs 6,432) | 42.2% |

The heuristic systematically overestimates BPE token counts by ~35–45% on ASCII-heavy Markdown and ~73–79% on CJK/non-ASCII text under `o200k_base` (where `ceil(bytes / 2)` overcharges merged multi-byte tokens). Relative changes stay consistent: across the archived pre-grouping repair snapshots, startup-token deltas agreed within 0.25 percentage points (`+1.12%` estimated vs `+1.03%` `o200k_base` and `+1.04%` `cl100k_base` across 99 roots; `+5.98%` vs `+5.74%` and `+5.80%` across the 50 agent roots).

### Full-skill run across the 100 most-starred repositories

On 2026-12-16, autonomous agents applied the full `jit-doc-tree` workflow (at commit `075c209024eb2e0847125cc29bc2f550c34df3ac`) end-to-end against full local checkouts at the pinned commits of all 100 repositories in `benchmarks/top-repositories.tsv` (65 chose restructure, 35 repair; 47 introduced `AGENTS.md`, mostly where only `README.md` existed). Unsettled maintainer decisions stayed open in place rather than guessing (250 skipped question cards across 83 repos; 17 needed none). Across all 100 repositories, 806 files changed (median 5 per repo) in 296 wall minutes at 8-way concurrency (median 2.2 min, max 10.9 min).

| Measure | Before (unscoped) | After (scoped) |
| --- | ---: | ---: |
| `validate` PASS | 1 / 100 | 84 / 100 |
| `--root` files over 24,000 bytes | 23 | 0 (`debpalash/VoiceStudio` kept a 27.9 KB `CLAUDE.md`) |
| Median startup bytes | 8,812 | 5,060 |
| Orphan docs, all repos | 53,957 | 164 |
| Docs in scope / reachable | 66,129 / 12,172 | 8,159 / 7,995 |

`preserve` passed on 98 of 100 repositories (checking 778,888 scoped statements: 778,322 kept, 335 moved/reworded, 227 dropped, 1 incomplete, and 3 unaccounted in `avelino/awesome-go`; `tensorflow/tensorflow` had 1 false positive). Interpret these aggregate deltas carefully:

- In 53 repositories, step-1 scoping (`exclude_prefixes` for end-user docs, translations, vendored/generated files, and fixtures) removed more than half of the documents before restructuring, so before and after measure different document sets (`torvalds/linux` also resolved to a symlink over plain text/RST rather than Markdown).
- At commit `075c2090`, `preserve` applied current `exclude_prefixes` to both `--before` and the working tree, `validate` checked byte limits only on `--root`, and route walks were graded by the same agent that wrote the tree rather than an independent fresh session.
- Of the 16 remaining `validate` failures, the majority came from parser/slugger/URI edge cases (`&nbsp;`/`<sup>` entities, `{#id}` custom IDs, `irc:`/`stun:` schemes, HTML comments, `#L` line anchors, CLI `-flag=val`, rustdoc `::` paths), upstream-missing targets (`AutoGPT`, `996.ICU`, `flutter`, `llama.cpp`, `vscode`), or intentional repo constraints (`ponytail` CI byte-identical startup copies, `deepseek-harness` size/scope needing owner decisions, `dify` local folder READMEs).

Those findings drove the subsequent updates to the Rust CLI and skill workflow (HTML/entity/Fumadocs slugger and URI/link parsing, `exclude_prefixes` globs/negation, `jit-unrouted`/`jit-read-in-full`, multi-file client instruction byte limits, `preserve` `corrected` verb/anchor-scoped moves/multiplicity/link checks/`--before` exclusion visibility, and `fix` subsystem-router and reserved-folder guards).

### Full-skill run on 35 repositories that already have an `AGENTS.md`

On 2026-12-17, one agent per repository followed the whole skill at commit `4fbd234` on 35 widely used repositories with agent instructions. `preserve` passed on all 35, and one statement was dropped (a command whose line breaks changed). `validate` passed on 28.

The saved edits were then replayed, without an agent, against the current tool. `validate` is run on the tree each agent finished with. `fix` is run on the pinned commit with the scope that agent chose, and each draft is compared with the documents that link the same target in the finished tree. An agent's choice is one good answer, so this understates how many drafts are usable.

| Measure | `4fbd234` | Current |
| --- | ---: | ---: |
| `validate` PASS on the finished trees | 28 / 35 | 30 / 35 |
| `fix` drafts | 2,279 | 567 |
| Drafts that match a link in the finished tree | 147 / 2,039 (7%) | 310 / 566 (55%) |
| Drafts that route through a generated folder index | 2,175 | 0 |
| Orphans before and after `fix --apply` | 1,872 → 13 | 1,872 → 1,089 |
| Files changed by `fix --apply` | 280 | 151 |
| New dead links after `fix --apply` | 0 | 0 |

- The earlier version left fewer orphans because it generated folder indexes whose rows repeat document titles. Agents discarded or rewrote them in most runs. The current version leaves those documents unrouted and says so; `--folder-indexes` restores the old behavior for unattended batches.
- 82 of the 147 earlier matches come from one repository whose agent kept the generated file name and rewrote the index by hand.
- The two added passes were false failures: footnotes read as dead links.
- The five remaining failures are instruction files or chains over the byte limits. Four are held there by repository tests, review bots, a placement rule or an upstream; the fifth has 170 generated nested files.
- 771 orphans have no existing index that owns them. `fix` lists them by folder for the agent to write an index. The agents routed 153 of them through a document that already existed, so those are misses.
- The rules for choosing an owner were revised while looking at these same 35 repositories. The match rate is therefore not a measure of unseen repositories.

### What agents receive in 35 repositories

On 2026-12-22, `jit-doc-tree agents` ran on the untouched pinned commits of the same 35 repositories. Each result below was then checked against the files in the snapshot.

| What the client does with the root `AGENTS.md` | Repositories |
| --- | --- |
| Claude Code skips it, because a `CLAUDE.md` beside it does not import it | 5 / 35: `activepieces/activepieces`, `CopilotKit/CopilotKit`, `ruvnet/ruflo`, `ruvnet/RuView`, `Yeachan-Heo/oh-my-claudecode` |
| Antigravity cuts it at 24,000 bytes | 11 / 35: the four below, and `BerriAI/litellm`, `can1357/oh-my-pi`, `career-ops-hq/career-ops`, `cheaper-inference/OmniRoute`, `dyad-sh/dyad`, `getpaseo/paseo`, `ruvnet/ruflo` |
| Codex cuts it at 32,768 bytes | 4 / 35: `code-yeongyu/oh-my-openagent`, `nanocoai/nanoclaw`, `tinyhumansai/openhuman`, `xerj-org/xerj` |

- The clients were not run. The counts apply their documented loading rules to the files.
- A project may keep the two files apart on purpose. In `activepieces/activepieces` they are nearly the same text; in the other four, `AGENTS.md` holds statements that are not in `CLAUDE.md`.
- No hook script was missing, apart from one that is installed with the project's dependencies.
- The repositories were chosen because they are widely used and have an `AGENTS.md`, so the share says nothing about repositories in general.

### One reorganized monorepo

A private 266-document monorepo used the same heuristic on both revisions of a guided reorganization. Treat these figures as an internal case study.

| Metric | Before | After | Change |
| --- | ---: | ---: | --- |
| Startup instruction file | 51 KB | 15.7 KB | -69% loaded every session |
| Documents reachable from startup | 223 / 266 | 266 / 266 | 43 orphans routed |
| Dead anchors / routing cycles | 2 / 1 | 0 / 0 | Fixed |
| Mean tokens to reach a document | 15,074 | 9,454 | **-37.3%** |
| p95 tokens to reach a document | 61,542 | 15,467 | **-74.9%** |
| Worst-case tokens to reach a document | 142,550 | 22,886 | **-83.9%** |
| Total tokens across all routes | 3,361,561 | 2,514,870 | -25.2% |

The always-loaded layer (instructions plus routing table) was about 38 KB and pointed to roughly 4 MB of guides. The internal follow-up reported 20 of 20 intended sections opened and 18 of 20 owning guides ranked first. The public fixture above is the reproducible check.
