<div align="center">

# jit-doc-tree

**Shows which of your rules reach each coding agent, and helps you turn one long manual into short linked guides.**

A rule in `AGENTS.md` does nothing if the agent never receives it. A just-in-time (JIT) doc tree fixes the cause: short guides that point to each other, so an agent loads only what its task needs.

[Website](https://jit-doc-tree.pennant.run) · [Reference](REFERENCE.md) · [Evaluation](EVALUATION.md) · [untangle, Its Companion](https://github.com/grantnegri/untangle)

[![CI](https://github.com/grantnegri/jit-doc-tree/actions/workflows/ci.yml/badge.svg)](https://github.com/grantnegri/jit-doc-tree/actions/workflows/ci.yml)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-0284c7?logo=rust)](Cargo.toml)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-10b981)](Cargo.toml)
[![Agent Skill](https://img.shields.io/badge/agent%20skill-included-6366f1)](REFERENCE.md#install-the-agent-skill)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-64748b)](#license)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/hero-dark.svg">
  <img src="assets/hero-light.svg" width="960" alt="The same AGENTS.md as four agents receive it. Claude Code gets it all, Codex is cut at 32 KB, Antigravity is cut at 24 KB and Gemini CLI never gets it.">
</picture>

<sub>The same 38 KB <code>AGENTS.md</code> in an example repository. Highlighted lines reached the agent.</sub>

</div>

## Quick Setup

You need [Rust](https://rustup.rs) 1.88+, and Node for the skill. Neither command edits your docs.

**1. Install the tool**

```bash
cargo install --git https://github.com/grantnegri/jit-doc-tree
```

**2. Add the skill for your coding agent**

```bash
npx skills add grantnegri/jit-doc-tree
```

**3. See what your agents load now**

```bash
jit-doc-tree agents
```

## What It Shows You

Claude Code skips `AGENTS.md` when there is a `CLAUDE.md` that does not import it. Codex stops reading at 32 KB, and Antigravity cuts each file at 24,000 bytes. Gemini CLI reads only `GEMINI.md` until you tell it otherwise. None of this looks like an error; the agent just seems to ignore you.

From an example repository, shortened:

```text
$ jit-doc-tree agents
Loaded when an agent starts in the repository root

Codex        AGENTS.md    38.2 KB  CUT at line 444
Claude Code  CLAUDE.md       11 B
             AGENTS.md    38.2 KB  imported by CLAUDE.md
Gemini CLI   nothing: it looks for GEMINI.md here
Antigravity  AGENTS.md    38.2 KB  CUT at line 330

Problems
  AGENTS.md is cut at line 444, under "## Releases": Codex reads 32768 bytes
  AGENTS.md is cut at line 330, under "## Area 27": Antigravity reads 24000 bytes
  .claude/settings.json runs scripts/guard.sh on PreToolUse, and that file does not exist
```

It also reads your agent hooks, permission rules, Git hooks and CI. It reports a hook whose script is missing or cannot run, and lists the firm rules that name something no check mentions, so you can turn the important ones into a hook.

### Docs That Name Code or Files Which Are Gone

```text
$ jit-doc-tree names
names: 3 code names in 1 guide: 1 gone from the code, 1 not in it when written

Gone (the code had it when the line was written):
    AGENTS.md:1 `parse_config` (the code has `parse_config_file`)
```

It checks the code names and file paths in your `README.md`, `AGENTS.md` and similar files. Git history tells a name that went away from one that was never yours, such as another tool's command. `validate` ignores these unless you [turn that on](REFERENCE.md#names-that-are-gone-from-the-code).

### Everything Your Docs Say

To list what your docs say today and what they repeat, run `jit-doc-tree inventory`. That changes nothing either.

## With Your Agent

Ask for a plan first:

> Use the jit-doc-tree skill to init this repository's documentation. Show me the plan and any conflicts before you edit.

This is a long job that runs once, and it can stop and go on. The skill walks your agent through it:

1. Judge every statement in your docs against your code: true, wrong, a rule, or unclear.
2. Collect real tasks from your issues and commits, and design the guides around them.
3. Ask you once about everything it can't settle.
4. Move the text, and account for every original statement: kept, moved, corrected, or dropped for a reason you can read.
5. Test old and new docs with fresh agents on tasks the design never saw.
6. Link each true statement to the code that proves it.

You review the result like any other diff. Your docs stay ordinary Markdown. The links go in one file that only the tool writes.

When an agent keeps ignoring a rule, ask this instead:

> Use the jit-doc-tree skill to find out why you ignore the rules in this repository. Don't edit anything yet.

## Keep It That Way

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/route-dark.svg">
  <img src="assets/route-light.svg" width="480" alt="An agent sent to the Restore section of ops.md sees the link to backup.md inside it. It never sees the link to runbook.md further down.">
</picture>
</div>

An agent sent to one section of a guide sees only the links inside that section. An ordinary link checker passes both links in this picture. This command reports the one your agent will miss:

```bash
jit-doc-tree validate --repo . --root AGENTS.md
```

After an `init`, run the wider check on each change instead:

```bash
jit-doc-tree audit
```

It lists the statements whose code changed, and shows new sentences beside others on the same subject. Your agent reads those few again, not all your docs. It cannot see a statement that nobody linked to code, and it prints how many there are. [What it checks](REFERENCE.md#audit-once-then-check-each-change).

Run either in CI or before each push, and a change that breaks a route fails there. [How to add it](REFERENCE.md#ci-and-pre-push-integration).

The report also shows what readers can reach from your README, a folder index, local instructions or a skill, where branches overlap, and which documents still need a route.

## How Far to Trust It

- No tool can make a model obey a sentence. This one shows whether the sentence arrived, and whether anything besides the model's memory enforces it.
- On 35 widely used repositories that have an `AGENTS.md`, Antigravity cuts it short in 11, Codex cuts it in 4 and Claude Code skips it in 5. [See the method](EVALUATION.md#what-agents-receive-in-35-repositories).
- How much you save depends on how much stale or rarely needed text your agent loads every session. In test rebuilds on local copies, the startup files shrank by 90% for Cline (66 KB to 6 KB) and by 25% for Next.js (31 KB to 23 KB). [See the evaluation and its limits](EVALUATION.md).

## Where to Read Next

| Task | Read First |
| --- | --- |
| Use the commands, configure the checker or add a CI gate | [Technical reference](REFERENCE.md) |
| Check what each agent loads, and what enforces the rules | [What each agent loads](REFERENCE.md#what-each-agent-loads) |
| Find code names and files that your guides use and your repository no longer has | [Names that are gone from the code](REFERENCE.md#names-that-are-gone-from-the-code) |
| Audit all docs once, then check each change | [Audit once, then check each change](REFERENCE.md#audit-once-then-check-each-change) |
| Write a route that stays visible in a partial read | [Route authoring](REFERENCE.md#authoring-routes-and-directives) |
| Repeat the scoped-read example or inspect the benchmark inputs | [Evaluation](EVALUATION.md) |
| Find code that was written twice instead of reused | [untangle](https://github.com/grantnegri/untangle) |
| See the project both tools come from | [The Pennant Run factory](https://factory.pennant.run) |

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option.
