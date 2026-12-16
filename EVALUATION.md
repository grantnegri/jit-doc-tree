# Evaluation

This guide covers one reproducible scoped read, two agent-led document rebuilds and a batch of automated route repairs. File sizes use exact bytes. Route costs use the built-in Markdown token heuristic.

## Reproduce a scoped read

Run the public end-to-end fixture:

```bash
cargo test --test rev_validate scoped_read_exposes_the_answer_only_after_the_route_is_repaired -- --exact --nocapture
```

The task is to find the rollback command. Both Git revisions contain the same links in the intermediate guide and the same target runbook. In the first revision, the declared slice ends before the link to that runbook. In the second, an added task route points to the section containing it. The fixture checks the compiler’s route through the CLI’s rendered JSON and prints the exact bytes delivered by replaying the declared reads. The first replay delivers 127 bytes without the answer. The repaired route delivers 253 bytes and reaches `deployctl rollback --previous`. This is a deterministic scope check for one task.

To measure live agent behavior, run the same question in two fresh sessions on the paired revisions with identical model and tool settings. Record the file reads and line ranges actually returned, their bytes, and whether the final answer contains the exact rollback command. Report full-file reopens and alternate routes when they occur. Keep model token usage separate from both file bytes and estimated route tokens.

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
