# Audit and reorganize once (`init`)

Use this when the owner asks for a full audit or reorganization, or when a repository has no startup file, one oversized file, or notes that repeat and contradict each other. It is long, because it runs once. Afterwards each change needs only [the small check](audit.md).

The process may be complex. The result may not: a small startup file, one owner for each topic, ordinary Markdown. Add no format or metadata that people must maintain by hand. Drop statements that are wrong or repeated. Any other pruning needs the owner's word.

`scripts/jit-doc-tree` stands for the launcher in this skill's directory. Give its full path or use an installed `jit-doc-tree`.

```bash
scripts/jit-doc-tree init --repo . --work "$work"
```

`$work` is a new folder outside the repository. The first run records the commit and writes `statements.txt`, which gives every sentence, table row and code line an ID. Each later run shows how far every stage has come and changes nothing. **To resume, run it again and go on with the first stage that is open.** Keep everything the run needs in that folder and not only in the conversation. If the command says that the repository is set up already, use [the small check](audit.md) unless the owner wants to start over.

| File in `$work` | What it holds |
|---|---|
| `scope.txt` | The documents this step audits. Without it, all of them |
| `verdicts/*.txt` | A verdict for each statement. One file for each part lets several agents write at once |
| `parts/*.txt` | The lists that `--parts` made, one for each agent |
| `tasks.txt`, `held.txt` | Tasks to design from, and tasks kept aside for the test |
| `questions.md`, `plan.md` | Open questions with their answers, and the planned files |
| `ledger.md` | Where reworded statements went and why others were dropped |
| `results.txt` | What fresh agents did with the held tasks |

Where your client has subagents, give each part of stage 2 to one of its own, and use fresh ones for stages 3 and 8. Tell each only what its stage needs.

## 1. Find the gates and record the start

Find the repository gates and set the scope as described under [Scope, repo gates and path choice](../SKILL.md#scope-repo-gates-and-path-choice) before the first run, because the scope decides which statements count. Start on a branch, from a clean commit.

**When there is too much for one run, work in steps.** The first `init` prints the number of statements, and the end of `statements.txt` has the number for each document. One step should be what you can judge, move, test and hand over together. As a rough guide, take up to about 1,000 statements. Do not hide the rest with `exclude_prefixes`, because that also stops the link checks. Choose in this order:

1. The startup files that clients load, and the guides they route to. Agents act on these in every task.
2. The guides that the most tasks need. Look at recent commits and issues for the areas people work in.
3. The remaining working guides, one area at a time.

Write the documents of this step into `$work/scope.txt`, one path, folder or pattern a line, and tell the owner what waits. Then do every stage for this step only:

- Correct, move and test the documents in scope. Leave the text of the others alone, except for links that a move breaks and copies of a sentence you found wrong.
- The others stay in the tree with their routes, and `validate` checks them. `init` names them, `--save` records them as not audited, and `audit` keeps saying so. Say it in your summary too. Never call the docs audited while that list is not empty.
- Merge the step before you begin the next. Each one leaves the docs better and can be the last.

For the next step, run `init` with a new `$work` folder, on another day if you like. It starts from the current commit, keeps the earlier links and asks only about documents that nobody audited. Run `audit` first and settle what changed since.

## 2. Give every statement a verdict

Read each statement and then the code, configuration, build targets or CI that decide it. Write one line for each ID:

```text
7b8fb974df true src/net.rs:12-14, package.json:8
9c12a81e04 wrong scripts/check.sh:3 -- it runs pytest now
fc69aa55f8 rule the owner's choice, in commit 1a2b3c4
4e0d6b1f27 unclear nothing in the repository sets this limit
30f1c2aa9b no-claim
docs/meetings/ record dated notes, nobody updates them
```

| Verdict | Meaning |
|---|---|
| `true` | The places after it prove it. Give an address for a fact from outside the repository |
| `wrong` | The code says otherwise. Say what is right |
| `rule` | A rule, decision or preference, which no code can prove. Say whose it is or where it comes from |
| `unclear` | You looked and cannot tell. Say where you looked. It becomes a question in stage 5 |
| `no-claim` | It says nothing that could be false: an example, a pointer, a heading |
| `record` | It tells what was. A whole document or folder can be a record; nothing current may be |

"Not checked" is no verdict. When this step has too many statements for one session, stop and resume. When it has too many for the whole run, put fewer documents in `scope.txt`.

To share the work, split what still waits into one list for each agent:

```bash
scripts/jit-doc-tree init --repo . --work "$work" --parts 6
scripts/jit-doc-tree init --repo . --work "$work" --part part-02
```

The agent with `parts/part-02.txt` writes `verdicts/part-02.txt` and runs the second command until it exits with 0. It shows what is missing and which evidence does not hold. That checks the form only, so the fresh agents below are still needed. Split again only when no agent is at work, because it replaces the lists.

Where a line of the list says `also`, the same sentence stands in another place, perhaps with a link to somewhere else. One verdict counts for all of them, so look at each target.

- **Prove everything the sentence says.** The links you give here are what the small check watches later. For "a full queue falls back to polling after 5 seconds", name the line with the 5 seconds and the lines that fall back. With only the first, a change to the fallback goes unnoticed. If no lines prove a part, split the sentence or say so in the verdict.
- **Name the few lines that decide it**, not a function that changes for other reasons. The tool refuses more than 40 lines, a bare section header, and lines that stand twice in the file. When several CI jobs share a line, name the job above it: `.github/workflows/ci.yml:88 under 71`, where line 71 holds the job's name. A path without lines says only that the file or folder is there.
- **Leave out lines that change by routine:** pinned action hashes, versions that a bot raises, dates, lock files. Each such change would ask for a recheck of a sentence that is still true. Name the line beside it that carries the meaning.
- **Commands:** compare each with the scripts, the build file and CI. Run one only if it is safe and the owner allowed it.
- **A document proves nothing about another.** When two disagree, `git log` and `git blame` show which is newer, and the code shows which is right. Compare the files that different clients load, such as `AGENTS.md`, `CLAUDE.md` and Cursor rules, line by line: each client sees only its own, so nobody notices when they disagree.
- Run `names` with `--docs` for all guides. Each name it calls gone stands in a statement that needs a close look.

**Have fresh agents check the verdicts before you go on.** Your own mistakes look right to you, and a mistaken `wrong` puts an error into a guide.

```bash
scripts/jit-doc-tree init --repo . --work "$work" --review --out "$work/review.txt"
```

This prints each `true` and `wrong` statement beside the lines named for it. Give each agent a part of it and the repository:

- **Every `wrong` one:** try to show that the statement is right after all, in the code and not only in the lines shown. Correct a guide only where that failed.
- **Every `true` one:** name the parts of the sentence that the lines do not prove. Find the lines for them, or change the verdict.

Settle each disagreement by reading the code yourself. If one kind of statement went wrong often, redo that kind. Do the same later for the statements you add or reword; the review lists them at its end.

## 3. Collect real tasks

Take them from recent commits, pull requests, issues and CI failures, and add one for each rule that would do harm if missed. Aim for at least 20, from every area. Write the request in the words a person would use, then the right answer and where the code proves it:

```text
t07 The release build fails with "missing signature". What do I run?
    answer: `make sign` first; Makefile:41
```

Put half in `tasks.txt` and half in `held.txt`, picked at random. Whoever designs the tree must not read `held.txt`, so let a fresh agent collect the tasks if you can. If you cannot, say in the summary that you wrote both.

## 4. Look for what no guide says

List what the code or CI requires and no statement mentions: a step every pull request needs, a setting without which nothing starts, a check that rejects a change, generated files that must not be edited. Commits that fix the same mistake twice are a good place to look. Each becomes a new sentence with its own verdict and proof, or a question.

## 5. Ask the owner once

Collect every open question first, then ask them all together, using the question tool your client provides or a numbered list. Ask about each conflict and `unclear` statement that matters, each fact from stage 4 you could not settle, and before you drop a safety rule, a contract term, a whole procedure or section, or anything with a named person behind it. A question holds one decision:

- the statements, with file and line;
- what the code or history shows, or that it shows nothing;
- the choices, with your recommendation first, and "both are right, in different cases" when that is possible.

Ask here too whether you may run commands, and whether `audit` may go into CI or a hook. Go on with work that no question affects. Never choose silently: an unanswered conflict stays in the guide, marked with `<!-- jit-open-conflict: question N — short summary -->`. Put the marker on its own line before the block that holds the statement: after any frontmatter, before a table, and indented to match inside a list. When the statements are in two documents, mark both. When one side is code, mark the document. `validate` and `preserve` count the markers and list their lines.

Report a generated file that is wrong to the owner and name its generator; editing the output does not last.

## 6. Design from the tasks

Group the tasks in `tasks.txt` by the knowledge they need. Each guide answers one group. Do not start from the folder layout or from the documents you happen to have.

**Leaving the structure as it is can be the right answer.** A small repository needs no tree, and some projects have agents read everything on purpose. Then correct the statements, go on with stage 8, and say why you kept the structure.

Otherwise plan:

- **Startup file** (`AGENTS.md`): what the project is, the rules every task needs (with any text that a gate pins or a plugin manages), and a route table (`| Task/Question/Topic/Directory/Area/Domain/Scope | Read/Read first/Guide/Local docs/Skill/Target |`) or bullet list. Aim for about 12 KB. Rules that every task needs come first; stop above the aim rather than move them, and leave room below the chain limit for the next edit.
- **Guides:** one owner per topic, next to the code when it concerns one directory. Open with a line that says when to read it. Use a heading for each question so a route can point to the section.
- **Index files:** for a folder whose guides have no index, and when the startup table is too long to scan.
- **Nested instruction files:** include one when it exceeds a limit, pushes a chain over, or contradicts the root. Leave generated ones to their generator.
- **Other clients:** one set of rules. When no gate requires text of its own in another client's file, point that file at `AGENTS.md` (for example, a `CLAUDE.md` that holds `@AGENTS.md`).

Find out first what each client loads by itself, from its source or documentation: a folder that a client reads in full puts every guide back into startup. A moved rule must still sit where the repository says rules live. Show the owner the plan before you edit, unless they asked you to go straight through.

## 7. Move the text and prove nothing was lost

Move sentences as they are and rewrite only what is wrong or unclear. Use `git mv` when a file keeps most of its content, and update tests, code and CI that name a moved path. Keep a repeated fact in its owner and link to it from the others. Check `.gitignore` before you create Markdown files and run `git add -N` on new guides so the tool sees them.

```bash
scripts/jit-doc-tree preserve --repo . --before "$(cat "$work/base")" --ledger "$work/ledger.md" --verdicts "$work/verdicts"
scripts/jit-doc-tree validate --repo . --root AGENTS.md
```

`preserve` fails until every earlier statement is still present, with its external URLs and links, or has a line in the ledger. Run it without entries to get the IDs. A removed copy needs no line while an identical statement stands in another document, and with `--verdicts` a `wrong` verdict counts as a correction. `init` counts it too. A line takes one of three forms:

```text
7b8fb974df moved docs/api.md#auth
9c12a81e04 corrected scripts/check.sh now invokes pytest directly
fc69aa55f8 dropped replaced by make release; no host still uses it (owner, question 2)
```

For a moved statement it checks that the named file or section still has the original's code spans, external URLs and numbers. It cannot compare meaning: reread every reworded rule and confirm that "never", "only", "unless" and "before" survived.

`left_startup` lists rules that left the startup file and have no route from it. Add a route for each, or put back any rule that a task could break before it opens a guide: safety rules, required confirmations and things never to do.

Give each new or reworded statement a verdict too. When `init` shows `before`, `text` and `after` as done, save the links:

```bash
scripts/jit-doc-tree init --repo . --work "$work" --save
```

It writes `.jit-doc-tree.links`, which ties each true statement to the lines that prove it. Commit it. Only the tool edits it, and no client loads it.

## 8. Test with fresh agents

You have read every guide, so your own walk through the routes proves little. Give each task in `held.txt` to a fresh agent, once with the old docs and once with the new ones, with the same model and effort. **Let it read only the docs.** An agent that may also read the code finds nearly every answer there, whatever the docs say, so the test would show nothing. Put the docs of each commit in a folder of their own, outside the repository, and give the agent only that folder:

```bash
mkdir -p "$work/old-docs" "$work/new-docs"
git archive "$(cat "$work/base")" -- ':(glob)**/*.md' | tar -x -C "$work/old-docs"
git archive HEAD -- ':(glob)**/*.md' | tar -x -C "$work/new-docs"
```

Commit the new docs first, and add patterns such as `':(glob)**/*.mdx'` for other kinds the repository has. Tell the agent to answer from these files alone and to say so when they don't tell. That counts as wrong. Do not give it the answer, this skill or `held.txt`. Write a line for each run in `results.txt`:

```text
t08 old wrong 6 21400
t08 new right 2 5200
```

That is the task, the docs, whether the answer was right, the files opened and the tokens used. Leave a number you cannot see at 0 and say so. `init` compares the two sides.

Where the new docs led an agent astray, fix the route, heading or sentence, and test that with tasks nobody has used yet. In the summary, say that this tested what the docs tell an agent, and not how well it works with the code at hand. If the new docs are not better, say so and offer the owner the old structure with the corrected statements. If your client cannot start fresh agents, report the stage as not done.

## 9. Set up the future

1. **A short rule in the startup file**, in the repository's own words:

   > When a change makes a guide wrong, correct the guide in the same change. Each topic has one guide; the table above names it. Put a new guide beside the code it describes and add a row for it. Split a guide when tasks need only part of it. Before you finish, run `jit-doc-tree audit`, read again what it lists, save the answers with `jit-doc-tree audit --save` (and `--verdicts FILE` when it asks for them), and commit `.jit-doc-tree.links` with the change.

2. **The check in CI or a hook**, if the owner agreed and the contribution rules allow it. [CI and Pre-Push Integration](https://github.com/grantnegri/jit-doc-tree/blob/main/REFERENCE.md#ci-and-pre-push-integration) has the steps.
3. **A trial.** On a scratch copy, have fresh agents make three ordinary changes: add a guide, rename something that a guide mentions, and remove a command. Ask only for the change and do not mention the docs. Then run `audit` and read the diff, `.jit-doc-tree.links` included. If the docs went wrong or the links were left unsaved, improve the rule or the check, not the prompt.

## 10. Hand over

Commit in stages that can be reviewed one by one: corrections in place first, then the move, then the rule, the links and CI. Add a summary of one page: what was wrong, what was dropped and why, the startup size and the test results before and after, what you did not do, and every question that is still open.

A step is done when `init` shows every stage as done, `audit` passes or fails only on the size of a file whose text a gate pins, and the owner knows about every open conflict. The whole audit is done when no document is listed as not audited.
