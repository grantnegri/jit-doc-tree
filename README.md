# jit-doc-tree

`jit-doc-tree` compiles, validates, and reduces just-in-time (JIT) Markdown documentation trees for coding agents. It ships as a zero-dependency Rust CLI alongside a portable agent skill (`skills/jit-doc-tree`).

## Why Scope-Aware Routing Matters

Coding agents enforce strict startup instruction budgets (for example, per-file caps around 24 KB and root-down `AGENTS.md` chains around 32 KB). Moving detail out of startup files into domain guides solves the startup cap only if an agent can reliably navigate from a request to the owning section without loading entire intermediate manuals or hitting dead routes.

Ordinary Markdown link checkers test whether `target.md#section` exists on disk. `jit-doc-tree` models what an agent actually sees at each read step:

- **Read-scope visibility**: Every edge carries a read scope (`full`, `head9` for a nine-line opening overview, or `section#<anchor>`). An outgoing link from a document is reachable only if that link falls inside the line range read by the incoming hop, or if a subsequent hop widens the read scope.
- **Guarded route compilation**: Task-routing tables, router bullet lists, HTML directives, and structured JSON manifests compile into guarded routes. The compiler detects unsatisfiable guard intersections and strict-JIT routing cycles (strongly connected components).
- **Transitive reduction and transit token accounting**: `reduce` strips cyclic back-edges and redundant transitive shortcuts on the routing DAG, identifies dominators and fat hubs, and estimates cumulative transit tokens from startup to every leaf guide.
- **Zero-worktree Git revision validation**: Passing `--rev <GIT_REV>` reads blobs, symlinks, and hierarchical `.gitignore` rules directly from Git object storage (`git ls-tree` + batched `git cat-file --batch`), making pre-push and CI gates deterministic even with dirty working trees.

## Installation

### Rust CLI

Requires Rust 1.85 or newer (`edition = "2024"`, zero external crate dependencies):

```bash
cargo install --git https://github.com/grantnegri/jit-doc-tree
```

Or build from a local checkout:

```bash
cargo build --release
```

### Agent Skill

Install the bundled skill (`skills/jit-doc-tree`) with the skills CLI or by symlinking into your agent's skill directory:

```bash
npx skills add grantnegri/jit-doc-tree
```

```bash
ln -s /path/to/jit-doc-tree/skills/jit-doc-tree ~/.codex/skills/jit-doc-tree
ln -s /path/to/jit-doc-tree/skills/jit-doc-tree ~/.claude/skills/jit-doc-tree
```

The skill includes:

- `skills/jit-doc-tree/SKILL.md`: workflow instructions for building, repairing, and verifying JIT documentation trees.
- `skills/jit-doc-tree/scripts/jit-doc-tree`: safe launcher that resolves `$JIT_DOC_TREE_BIN`, a bundled crate checkout, or an installed `jit-doc-tree` binary without executing binaries from an inspected `--repo`.
- `skills/jit-doc-tree/scripts/render-explorer.py` and `skills/jit-doc-tree/references/explorer-template.html`: standalone HTML Before/After graph and read-trace explorer generator.
- `skills/jit-doc-tree/scripts/check-skill.py`: self-contained smoke check for the documented commands and directives.

## CLI Subcommands

```text
jit-doc-tree <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
    validate    Validate doc reachability, read-scope visibility, links, anchors, directives, and byte caps
    compile     Compile guarded routes, read scopes, and per-document transit token costs
    reduce      Compute DAG transitive reduction, dominator tree, fat hubs, and orphan routing plan
    graph       Emit Mermaid flowchart (`--format mermaid`) or JSON (`--format json`)
    report      Print human summary and optionally write full JSON (`--out-json`) and Mermaid (`--out-mermaid`)
```

Common flags:

- `--repo <DIR>`: repository root to analyze (default: `.`).
- `--rev <GIT_REV>`: read tracked files directly from a Git revision (for example, `--rev HEAD`) instead of the working tree.
- `--root <REL_PATH>`: startup root document relative to `--repo` (default: `AGENTS.md`).
- `--config <PATH>`: path to `.jit-doc-tree.toml` (default: `<repo>/.jit-doc-tree.toml` when present).
- `--include-skills` / `--skills-dir <DIR>`: validate `.agents/skills` and `~/.codex/skills` (or explicit directories) for dead links, dead anchors, script-backed ratio, and turn-0 frontmatter token cost.
- `--max-startup-bytes <N>`: per-file byte ceiling for the startup root, indexed `AGENTS.md` files, and `.agents/rules/*.md` (default: `24000`).
- `--max-instruction-chain-bytes <N>`: root-to-leaf `AGENTS.md` chain byte ceiling (default: `32768`).
- `--json`: emit structured JSON output from `validate`.

### Example Workflow

```bash
# 1. Validate a repository's documentation tree from AGENTS.md
jit-doc-tree validate --repo . --root AGENTS.md --include-skills

# 2. Capture baseline and post-change JSON snapshots
jit-doc-tree report --repo . --root AGENTS.md --out-json /tmp/before.json
# ... edit documentation routes ...
jit-doc-tree report --repo . --root AGENTS.md --out-json /tmp/after.json

# 3. Render an interactive HTML diff explorer
python3 skills/jit-doc-tree/scripts/render-explorer.py \
  --before /tmp/before.json \
  --after /tmp/after.json \
  --out /tmp/doc-tree-explorer.html
```

## Authoring Routes and Directives

`jit-doc-tree` extracts routes automatically from Markdown task tables (`| Question | Read first |`), router bullet lists, and prose links. Use HTML comments only when you need to override a document's role or attach an explicit predicate and partial read scope:

```html
<!-- jit-role: hub -->
<!-- jit: target="ops/recovery.md#restore" when="env == prod" mode="section" -->
```

Supported `jit-role` values: `root`, `hub`, `guide`, `reference`, `evidence`.
Supported `mode` values on `jit:` edges: `full`, `head9` (first 9 lines), and `section` (uses the `#anchor` on `target`).

## Optional `.jit-doc-tree.toml` Configuration

`jit-doc-tree` works with zero configuration on any Git repository or Markdown directory. Place `.jit-doc-tree.toml` at the repository root to declare domain hubs, sealed immutable evidence prefixes, subsystem groupings, or structured JSON manifests that route to Markdown guides:

```toml
default_subsystem = "Workspace"
default_router = "docs/index.md"

exclude_prefixes = ["vendor/"]

hub_files = [
  "docs/index.md",
  "services/api/AGENTS.md",
]

evidence_prefixes = ["docs/evidence/"]
sealed_prefixes = ["docs/evidence/"]
reference_prefixes = ["docs/adr/"]

[[subsystem]]
name = "API"
prefix = "services/api/"
router = "services/api/AGENTS.md"

[[short_prefix]]
strip = "services/"
replace = "svc/"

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

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.
