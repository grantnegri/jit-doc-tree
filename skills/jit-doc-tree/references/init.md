# Reorganize scattered documentation

Use this when a repository has no startup file, one oversized file, or notes that repeat and contradict each other. The result is a small startup file, one owner for each topic, and a record of where every earlier statement went.

`validate` proves that documents can be reached. It does not prove that they agree or are still true, so linking the mess with `fix --apply` is not a start. Work through the steps below in order.

## 1. Check repo gates, set the scope and record the starting point

Find the repository gates and set the scope as described under [Scope, repo gates and path choice](../SKILL.md#scope-repo-gates-and-path-choice), **before** recording `inventory.txt` or `--before` baselines. That section also says when a repair is enough.

Run the commands below from the root of the repository you are reorganizing. `scripts/jit-doc-tree` stands for the launcher in this skill's directory, so give its full path or use an installed `jit-doc-tree`.

Start from a clean commit on a branch. `audit` is a scratch directory outside the repository.

```bash
base=$(git rev-parse HEAD)
scripts/jit-doc-tree inventory --repo . --out "$audit/inventory.txt"
```

The inventory gives every sentence, table row and code line an ID, then lists what several documents repeat or name. Read all of it when you can. When it is too large, read every startup and instruction file line by line, then the repeated and `named in more than one document` sections for names that appear in those files, then the guides you plan to move or route to. Say in your report what you did not read. It includes Cursor rules (`.mdc`). Compare the files that different agent clients load, such as `AGENTS.md`, `CLAUDE.md` and Cursor rules, line by line: each client sees only its own, so nobody notices when they disagree.

## 2. Find out what is true

Check each factual statement against the code, configuration, build targets and CI before you trust it. When there are too many, check the ones that stay in or leave the startup file, the ones you move, and every command, path and version they name, and report the rest as unchecked. `git log` and `git blame` show which of two statements is newer. Sort every statement:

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

Group the cards and ask them together. Without a question tool, send the same content as a numbered list. Continue with work that no open question affects. Never choose silently: an unanswered conflict stays in the guide, marked with `<!-- jit-open-conflict: card N — short summary -->`. Put the marker on its own line before the block that holds the statement: after any frontmatter, before a table, and indented to match inside a list. When the statements are in two documents, mark both. When one side is code or configuration, mark the document. `validate` and `preserve` count the markers and list their lines.

Report a generated file that is wrong to the owner and name its generator; editing the output does not last.

## 4. Design the tree

Write down the questions people and agents bring to this repository. Each guide answers one group of them. Then plan:

- **Startup file** (`AGENTS.md`): what the project is, the rules every task needs (preserving any test-pinned or plugin-managed blocks), and a route table (`| Task/Question/Topic/Directory/Area/Domain/Scope | Read/Read first/Guide/Local docs/Skill/Target |`) or bullet list (single-line or wrapped two-line bullets).
- **Guides:** one owner per topic, next to the code when it concerns one directory. Open with a line that says when to read it. Use a heading for each question so a route can point to the section.
- **Index files:** for a folder or domain whose guides have no index, and when the startup table is too long to scan or its routes would push a file or chain near a limit.
- **Size:** aim for about 12 KB of startup. Rules that every task needs, and text that a gate pins, come first; stop above the aim rather than move them. Leave room below the chain limit for the next edit.
- **Location:** put guides beside the code they describe, or in a folder that no client loads whole and no site publishes. A moved rule must still sit where the repository says rules live.
- **Nested instruction files:** include one when it exceeds a limit, pushes a chain over, or contradicts the root. Leave generated ones to their generator.
- **Other clients:** one set of rules. Only when CI, tests, and review bots do not require standalone text in another file, point other client startup files at `AGENTS.md` (for example, `CLAUDE.md` containing `@AGENTS.md`); otherwise leave the required client copy or keep them in sync.

Before you choose where guides live, find out what each agent client loads by itself, from its source or documentation. A folder that a client reads in full puts every guide back into startup.

Show the owner the planned files and the open cards before you edit, unless they asked you to go straight through.

## 5. Move the text

Move sentences as they are and rewrite only what is wrong or unclear. Use `git mv` when a file keeps most of its content, and update any code/test/CI/review-bot string references to moved paths. Where a fact appeared in several places, keep it in its owner and link to it from the others. Check `.gitignore` before creating new Markdown files and run `git add -N` on new guides so the tool sees them. Delete an old file when all of its statements have a new home or a reason to go.

## 6. Prove nothing was lost

```bash
scripts/jit-doc-tree preserve --repo . --before "$base" --ledger "$audit/ledger.md"
scripts/jit-doc-tree validate --repo . --root AGENTS.md
```

`preserve` fails until every earlier statement is still present, with its external URLs and links, or has a line in the ledger. A removed copy needs no line while an identical statement stands in another document; the count prints as `deduped`. A ledger line takes one of three forms:

```text
7b8fb974df moved docs/api.md#auth
9c12a81e04 corrected scripts/check.sh now invokes pytest directly
fc69aa55f8 dropped replaced by make release; no host still uses it (owner, card 2)
```

Run it once without entries to get the list of IDs. One line covers every copy of an ID. A statement that you reworded on purpose needs a `moved` line (adding `#anchor` checks specifics inside that named section; text after the target is a note). Use `corrected` for facts fixed against source code or CI in Step 2 (reported separately from owner-confirmed `dropped` entries). When `exclude_prefixes` changed since `--before`, `preserve` still catches statements in newly excluded files that were deleted, and prints how many untouched newly excluded files were skipped.

For a moved statement, it also checks that the named file or `#anchor` section still has the original's code spans, external URLs and numbers. It cannot compare meaning. Reread every reworded rule and confirm that "never", "only", "unless" and "before" survived.

`left_startup` lists rules that left the startup file and have no route from it. Add a route for each, or put back any rule that a task could break before it opens a guide: safety rules, required confirmations and things never to do. Rules that do have a route are only counted.

## 7. Try it as a newcomer

Take ordinary requests from each area, including one for each rule you dug out of a note. Give them to a fresh agent that starts from the startup file, or walk the route yourself. Record which files it opened and whether the answer was right. Fix the route or heading that misled it, and rerun step 6.

The work is done when `preserve` passes, `validate` passes or fails only on the size of a file whose text a gate pins, the requests reach the right answers, and no conflict is open without the owner knowing. Report the startup size before and after, the corrected and dropped statements with their reasons, any open card, and any size failure that is left with the gate that pins the text. Where the repository uses CI, contribution policy permits workflow edits, and the owner approves, propose or add `validate --rev HEAD` so the tree stays in order.
