<div align="center">

# jit-doc-tree

**A JIT (just-in-time) doc tree is a chain of short guides, each pointing to the next, so an agent loads only what its task needs.**

A manual loaded at the start of every session puts the whole document in context, even for a small task. Short guides can keep startup reads small. `jit-doc-tree` checks whether each link is visible in the file or section the route asks the agent to read.

The entry-point report also shows what readers can reach from a repository README, folder index, local instructions or skill. It shows where branches overlap and which documents still need a route.

[CLI and configuration](REFERENCE.md) · [Evaluation and reproduction](EVALUATION.md)

[![CI](https://github.com/grantnegri/jit-doc-tree/actions/workflows/ci.yml/badge.svg)](https://github.com/grantnegri/jit-doc-tree/actions/workflows/ci.yml)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B%20(2024)-0284c7?logo=rust)](Cargo.toml)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-0-10b981)](Cargo.toml)
[![Agent Skill](https://img.shields.io/badge/agent%20skill-Codex%20%C2%B7%20Claude%20%C2%B7%20Cursor%20%C2%B7%20Gemini-6366f1)](REFERENCE.md#install-the-agent-skill)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-64748b)](#license)

</div>

![An agent sent to one section of ops.md finds the link inside it and never sees the link outside it. A link checker passes both; jit-doc-tree reports the missed one.](assets/hero.svg)

## Did your agent get the rules?

A rule in `AGENTS.md` does nothing if the agent never receives it. Claude Code skips `AGENTS.md` when there is a `CLAUDE.md` that does not import it. Codex stops reading at 32 KB, and Antigravity cuts each file at 24,000 bytes. Gemini CLI reads only `GEMINI.md` until you tell it otherwise. None of this looks like an error; the agent just seems to ignore you.

`jit-doc-tree agents` shows what each one loads, and changes nothing. From an example repository, shortened:

```text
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

On 35 widely used repositories that have an `AGENTS.md`, Antigravity cuts it short in 11, Codex cuts it in 4 and Claude Code skips it in 5. [See the method](EVALUATION.md#what-agents-receive-in-35-repositories).

No tool can make a model obey a sentence. This one shows whether the sentence arrived, and whether anything besides the model's memory enforces it.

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

**Is it worth it?** It depends on how much stale or rarely needed text your agent loads every session. In test rebuilds on local copies, the startup files shrank by 90% for Cline (66 KB to 6 KB) and by 25% for Next.js (31 KB to 23 KB). [See the evaluation and its limits](EVALUATION.md).

### Try it

Install both (needs [Rust](https://rustup.rs) 1.88+ and Node):

```bash
cargo install --git https://github.com/grantnegri/jit-doc-tree
```

```bash
npx skills add grantnegri/jit-doc-tree
```

See what your agents load now:

```bash
jit-doc-tree agents
```

Then, in your repository, ask your agent:

> Use the jit-doc-tree skill to reorganize this repository's documentation. Show me the plan and any conflicts before you edit.

Or, when an agent keeps ignoring a rule:

> Use the jit-doc-tree skill to find out why you ignore the rules in this repository. Don't edit anything yet.

To list what your docs say today, and what they repeat, without changing anything:

```bash
jit-doc-tree inventory
```


## Where to read next

| Task | Read first |
| --- | --- |
| Use the CLI, configure the checker, or add a CI gate | [Technical reference](REFERENCE.md) |
| Check what each agent loads, and what enforces the rules | [What each agent loads](REFERENCE.md#what-each-agent-loads) |
| Write a route that remains visible in a partial read | [Route authoring](REFERENCE.md#authoring-routes-and-directives) |
| Reproduce the scoped-read example or inspect the benchmark inputs | [Evaluation](EVALUATION.md) |

## License

Choose either license.

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.
