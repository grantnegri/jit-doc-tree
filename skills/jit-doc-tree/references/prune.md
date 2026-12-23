# Prune agent instructions

Use this when the owner asks to trim, modernize or re-audit what agents are told, for example after a model upgrade. The result is a set of instructions where each statement tells the agent something it could not find out by itself, and says it once.

Pruning is a request of its own. A repair or a reorganization does not authorize it. When you notice candidates during either one, list them for the owner.

`validate` can pass on a repository that badly needs pruning. It proves that guides can be reached, and it does not judge what they say.

## Know where the advice comes from

These rules follow Anthropic's guidance for current Claude models: [what to write down and what to stop doing](https://code.claude.com/docs/en/best-practices), [instruction file size and loading](https://code.claude.com/docs/en/memory), [removing structure a model no longer needs](https://claude.dev/blog/unhobbling-agent-harnesses/) and [Opus 5.6](https://claude.dev/blog/getting-the-most-out-of-opus-5-6/). Read the current page before you quote a limit or a model's behavior.

Removing duplicates, stale facts and contradictions helps every reader. Advice about how much a model checks, delegates or hesitates applies to the models it was measured on. When several clients share a file, change it only where the edit suits all of them, and put a model-specific line in the file that only that client loads.

## 1. Measure what a session loads

List what is in context before the first request, with bytes and lines for each. If the owner limited the pass to certain files, measure those and name the rest as not reviewed.

- the repository's startup file, nested instruction files and rules without a path scope;
- user-level files, and instruction files in parent directories;
- imported files. An import loads in full, so moving text into one saves nothing;
- the memory index;
- skill names and descriptions. Look for the same skill installed twice, such as from a plugin and a connector, and for descriptions the client has cut short;
- hooks that add text to the conversation. Read what they say, and check in recent sessions how often they fire and whether anyone acts on them.

`inventory` and `preserve` cover only Markdown and Cursor rules tracked in the repository, and leave out the root `.claude/` folder until you add the parts in scope, such as `!.claude/rules/`, to `exclude_prefixes`. Read everything else directly. Files outside the repository, along with hooks, permissions and other settings, belong to the user: report what you would change, and edit them only when asked.

In Claude Code, `/context` shows what is loaded, and `/doctor prompt-audit` gives a second opinion on instruction files and skills. Run the audit without asking it to apply anything, and add its findings to your plan so that one set of edits goes through the checks below. If you cannot run it, ask the user to, or say that it was not run and continue. It may skip a symlinked or imported file, so give it the file's real path. Its checks are written for Claude: reject a finding that would hurt another client that loads the same file.

## 2. Sort each statement

A plan changes nothing, so it needs no branch or clean tree. Note the commit you read. `inventory` always lists every document in scope, so for a pass over a few files, read those files line by line instead.

Respect the gates in [Scope, repo gates and path choice](../SKILL.md#scope-repo-gates-and-path-choice). Search for the headings and phrases you may change as well as the file names. A common name such as `AGENTS.md` returns many hits, so look first in tests, hooks, CI and scripts, where a gate would be.

Go through every statement that loads at startup, then the guides the owner put in scope. Split a line that mixes two kinds, such as a folder list that also says where new files go. For every path, command, setting, model and agent name in a statement you keep, check that the current code or configuration still uses it for what the statement says. `names --json` finds the code names that are gone; see [what it reports](../SKILL.md#names-the-code-no-longer-has). It does not see a retired name that survives in an alias or an old setting.

| Statement | What to do |
|---|---|
| A decision, preference, outside constraint, exact command or trap that reading the code would not reveal | Keep it. Add the reason when the history or the owner supplies one |
| Describes folders, the stack or code the agent will read anyway | Drop it, naming where it can be seen |
| One rule given in several places | Keep it once: in the startup file when every task needs it, otherwise in the guide for that task. Between startup files that load together, keep it in the widest one it is true for. Link to it from the others. First check that every client that loaded a removed copy still loads the rule or a route to it. `inventory` lists word-for-word repeats; read for the same rule in other words |
| Differs from another statement | A narrower file may override a wider one on purpose. Otherwise settle it with [steps 2 and 3](restructure.md#2-find-out-what-is-true) of the reorganization guide. Ask when the newer statement loosens a restriction, or when you cannot tell which is newer |
| A tool could check it | Find the check, or propose a lint, test, hook or permission rule. Drop the text once the check has rejected a violation and binds every client that loads the text; a hook in one client does not stop the others. Keep one plain sentence when an agent should know before it tries. In a plan, name the check and say whether you saw it reject anything |
| A procedure used for some tasks | Move it to a skill or to the guide that owns the task |
| Applies to one area of the code | Move it to that directory's instruction file or a path-scoped rule |
| Written after one session's problem | Keep it if other recent sessions would have needed it. Otherwise move it to the guide for that task, or drop it |
| Several narrow rules, each from one incident | Replace them with the principle they share, if it covers every case |
| Capitals, "IMPORTANT" or "CRITICAL" used for emphasis | Restate it as a normal sentence with the reason, which also shows where it stops applying |
| "Try to" or "if possible" on something required | State the requirement plainly |
| "Now", "no longer" or "also" describing a change the reader never saw | State the current rule |
| "Think hard", "be thorough", "double-check your work" | Drop it. The effort setting controls this |
| Fixed steps for work whose result can be checked | State the outcome, what must not change and the check that decides it is done. Keep steps where order matters |
| Requires a subagent or a review at every step | Say when one is worth it. Keep the independent review of finished work, and any security or safety reviewer |
| Testing advice spread over several sections | State once which checks to run, when, and what justifies running more |
| A time, token or count limit | Find what enforces it or who chose it. If neither turns up, ask the owner |
| A blanket "never" or "stop and ask" left from an old incident | Find the incident in `git log -S`. Narrow the rule to the real risk and name the routine steps that need no approval |
| Works around a mistake an earlier model made | Try real tasks without it. Remove it if the mistake does not come back |
| Names a retired model, file or command | Correct it. Check a claim about a model's behavior on the new model before carrying the claim over |

Keep approval steps for destructive, irreversible, production, spending and outside-facing actions, even when they read as excess caution. Keep rules that protect people, secrets or data too, however rarely they apply: recent sessions will not show the need for them.

A rule you cannot explain is a question for the owner. So is anything that records their taste, since a model without it falls back on its own defaults. Quote the statement with its file and line, say what you found and what you recommend, and ask as in [step 3](restructure.md#3-ask-about-what-the-evidence-does-not-settle) of the reorganization guide. If you cannot ask, put the questions in the plan and leave those statements alone.

Size is no reason to remove a rule that still does something. Claude Code's documentation advises under 200 lines for each `CLAUDE.md`. That is advice; the byte limits `validate` checks are limits set by clients.

## 3. Show the plan, then edit

Give the owner:

- the startup size now;
- the statements you would drop, merge, move, narrow or enforce, with a reason for each group;
- the sections you went through and the ones you did not;
- the open questions.

Edit after they choose, unless they asked you to go straight through. For tracked files, first record the base commit and the inventory as in [step 1](restructure.md#1-check-repo-gates-set-the-scope-and-record-the-starting-point), then edit as in [step 5](restructure.md#5-move-the-text) and account for the changes with `preserve`. Give the evidence in each ledger reason:

```text
7b8fb974df dropped folder layout; visible from the repository root
9c12a81e04 dropped enforced by the no-restricted-imports lint, which rejected a test violation
4e0d6b1f27 moved docs/release.md#cut-a-release
fc69aa55f8 dropped same rule as AGENTS.md "Testing", in other words
```

A file outside the repository gets no loss check, and may have no history. Save a copy before you edit it, compare the two line by line afterwards, and give each removed statement a reason in the same way. Read the file again later in the task: a tool that syncs settings between machines can write an older version back.

Pruned text needs no replacement note, dated entry or list of what was removed.

## 4. Check that the work did not get worse

Run `validate` and `preserve`, then compare real tasks before and after the edit in fresh sessions with the same model and effort. Include a task for each rule you narrowed or dropped on judgment. Compare whether the result was right, what the user had to correct, and the tokens and time used. Put back any rule whose absence caused a miss, with the reason you now know.

If you cannot run the comparison, say so, and describe the effect as expected rather than shown.

Report the startup size before and after, what was dropped or moved and why, which rules a tool now enforces, what you would change outside the repository, and any open question. Suggest another pass when the models the team uses change.
