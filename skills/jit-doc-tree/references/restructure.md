# Reorganize scattered documentation

Use this when a repository has no startup file, one oversized file, or notes that repeat and contradict each other. The result is a small startup file, one owner for each topic, and a record of where every earlier statement went.

`validate` proves that documents can be reached. It does not prove that they agree or are still true, so linking the mess with `fix --apply` is not a start. Work through the steps below in order.

## 1. Set the scope and record the starting point

Run `scripts/jit-doc-tree` from this skill's directory, or an installed `jit-doc-tree`, with `--repo` naming the repository.

Decide whose documents these are first. Leave out vendored copies, licences, generated files, test fixtures and translations with `exclude_prefixes` in `.jit-doc-tree.toml`; the inventory's folder counts show where they are. Product documentation for end users has its own readers, so leave it out too unless the owner wants it reorganized.

Then run `validate`. If the startup file is already small and routes to one guide per topic, do not restructure: fix the dead links, conflicts and unrouted guides that you find, report them, and stop. `validate` calls every unrouted document an orphan. Route the ones an agent needs for a task, and leave a README that only concerns its own folder to the people who open that folder.

Otherwise start from a clean commit on a branch. `audit` is a scratch directory outside the repository.

```bash
base=$(git rev-parse HEAD)
scripts/jit-doc-tree inventory --repo . --out "$audit/inventory.txt"
```

The inventory gives every sentence, table row and code line an ID, then lists what several documents repeat or name. Read all of it. It includes Cursor rules (`.mdc`). Compare the files that different agent clients load, such as `AGENTS.md`, `CLAUDE.md` and Cursor rules, line by line: each client sees only its own, so nobody notices when they disagree.

## 2. Find out what is true

Check each factual statement against the code, configuration, build targets and CI before you trust it. `git log` and `git blame` show which of two statements is newer. Sort every statement:

| Kind | Where it goes |
|---|---|
| Rule or fact that every task needs | Startup file |
| Rule, fact or procedure for one kind of task | The guide that owns that task |
| Rule buried in a changelog or incident note | The guide that owns it, as a rule |
| Finished work that Git already records | Dropped, with that reason |
| Wrong according to the code | Dropped or corrected, with the evidence |
| Old but still used somewhere | Kept, with the case it applies to |

## 3. Ask about what the evidence does not settle

Put each remaining conflict to the owner as a question card, using the question tool your client provides. Ask too before you drop a safety rule, a contract term, a whole procedure or section, or anything with a named person behind it. When the code shows that a section is stale, the card gives that evidence and the number of statements it would remove. A card holds one decision:

- both statements, with file and line;
- what the code or history shows, or that it shows nothing;
- the choices, with your recommendation first, and "both are right, in different cases" when that is possible.

Group the cards and ask them together. Without a question tool, send the same content as a numbered list. Continue with work that no open question affects. Never choose silently: an unanswered conflict stays in the guide, marked as open, with both statements.

## 4. Design the tree

Write down the questions people and agents bring to this repository. Each guide answers one group of them. Then plan:

- **Startup file** (`AGENTS.md`): what the project is, the rules every task needs, and a table from question to guide.
- **Guides:** one owner per topic, next to the code when it concerns one directory. Open with a line that says when to read it. Use a heading for each question so a route can point to the section.
- **Index files:** only when the startup table has grown too long to scan.
- **Other clients:** one set of rules. Point their startup files at `AGENTS.md`; for example, `CLAUDE.md` can contain `@AGENTS.md`.

Before you choose where guides live, find out what each agent client loads by itself, from its source or documentation. A folder that a client reads in full puts every guide back into startup.

Show the owner the planned files and the open cards before you edit, unless they asked you to go straight through.

## 5. Move the text

Move sentences as they are and rewrite only what is wrong or unclear. Use `git mv` when a file keeps most of its content. Where a fact appeared in several places, keep it in its owner and link to it from the others. Run `git add -N` on new guides so the tool sees them. Delete an old file when all of its statements have a new home or a reason to go.

## 6. Prove nothing was lost

```bash
scripts/jit-doc-tree preserve --repo . --before "$base" --ledger "$audit/ledger.md"
scripts/jit-doc-tree validate --repo . --root AGENTS.md
```

`preserve` fails until every earlier statement is still present word for word or has a line in the ledger:

```text
7b8fb974df moved docs/api.md
fc69aa55f8 dropped replaced by make release; no host still uses it (owner, card 2)
```

Run it once without entries to get the list of IDs. A statement that you reworded on purpose needs a `moved` line; text after the path is a note.

For a moved statement, it also checks that the named file still has the original's code spans and numbers. It cannot compare meaning. Reread every reworded rule and confirm that "never", "only", "unless" and "before" survived.

## 7. Try it as a newcomer

Take ordinary requests from each area, including one for each rule you dug out of a note. Give them to a fresh agent that starts from the startup file, or walk the route yourself. Record which files it opened and whether the answer was right. Fix the route or heading that misled it, and rerun step 6.

The work is done when both commands pass, the requests reach the right answers, and no conflict is open without the owner knowing. Report the startup size before and after, the dropped statements with their reasons, and any open card. Then add `validate` to CI so the tree stays in order.
