# When an agent ignores its rules

Use this when the owner says that an agent skips, forgets or drifts from its instructions, or asks how to enforce them. The result is, for each rule that matters, an answer to four questions: does it arrive, does it stay, does anything enforce it, and did a real session follow it.

No file can make a model obey. Fix the cheap causes first: a rule that never arrived looks the same as a rule that was ignored.

This guide finds causes. Editing instruction files, hooks, permission rules or CI needs the owner's request, as a repair or as [pruning](prune.md).

## 1. Does it arrive?

```bash
scripts/jit-doc-tree agents --repo .
```

It lists the instruction files each agent loads at startup, where a size limit cuts them, and the files an agent never receives. It changes nothing, and exits 1 when it finds a problem. `--agent claude` limits it to the agents the team uses, and `--dir packages/web` shows a session that starts in a folder. The [technical reference](https://github.com/grantnegri/jit-doc-tree/blob/main/REFERENCE.md#what-each-agent-loads) gives the rules it applies, with their sources and the date they were read. Clients change them often, so read the current page before you rely on one.

| It reports | What to do |
|---|---|
| `AGENTS.md` is not loaded because there is a `CLAUDE.md` or `GEMINI.md` | Add the import that the message gives, or replace that file with a symlink when it has nothing of its own. Compare the two first: they may disagree |
| `nothing: it looks for GEMINI.md here` | If the team uses Gemini CLI, set `context.fileName` to `["AGENTS.md"]` in `.gemini/settings.json`. Otherwise ignore it, or name the agents you use with `--agent` |
| A file is cut | Move task detail into guides with [the reorganization steps](restructure.md). Until then, move the rules that matter most above the cut |
| A file loads only from its own folder | Move a rule that every task needs up to the root. Otherwise start the agent in that folder |
| An import that does not exist | Correct the path or delete the line |

It reads the repository only. Look yourself at what it cannot see: the user's own instruction files, organization settings, and a personal setting that renames or turns off instruction files. Then ask a fresh session in each client to quote the rule without opening any file. In Claude Code, `/context` lists what loaded.

## 2. Does it stay?

A rule can arrive and then fade in a long session.

- **After the conversation is compacted.** Claude Code reads the root `CLAUDE.md` again, but a subfolder's file returns only when the agent next opens a file there. Other clients document less. After a compaction, ask the agent to quote the rule.
- **Said only in chat.** A correction typed into the conversation may not survive the summary. Write it down where the rule belongs.
- **Read once from a guide.** The text of a guide opened early is lost in the same way. Have the startup file say when to read the guide again, such as before each release.
- **Outweighed.** Look for a statement elsewhere that says something different, and for a rule buried among many that do not matter. [Pruning](prune.md) covers both.

## 3. Does anything enforce it?

The second half of the same report lists the agent hooks, permission rules, Git hooks and CI files, any hook whose script is missing or cannot run, and the firm rules that name something no check mentions. A mention is a lead: open the check and confirm that it refuses the action. Rules in a client's hook do not bind the other clients.

Choose the enforcement by what breaking the rule costs:

| If breaking it | Use |
|---|---|
| Does damage that is hard to undo, or leaks something | A permission rule or a hook that runs before the action and refuses it, and a server-side control such as branch protection. An agent can work around a local hook |
| Breaks the build, the style or a contract | A lint, type or test, run by CI. It binds every agent and person |
| Is caught easily in review | The sentence is enough |
| Is a matter of judgment | Keep the sentence with its reason. No script can check it |

Before you rely on a hook:

- Make it refuse something. Try the forbidden action in a scratch checkout, once in each client the team uses.
- Check that it is active. Some clients run a project's hooks only after someone trusts the folder or approves the hook. `agents` reports hooks that are configured, which is not proof that they run.
- Check how it fails. In several clients, a hook that crashes or times out lets the action through. Exit code 2 refuses it in Claude Code, Codex, Gemini CLI and Cursor.
- Have the refusal say what to do instead. The agent reads that message.

Then shorten the prose, as the [pruning table](prune.md#2-sort-each-statement) describes.

## 4. Was it followed?

Read three things from recent sessions where the rule applied: was the rule in the context, did the agent open the guide that holds it, and what did it do. That separates the causes:

- **Not in context:** return to step 1 or 2.
- **In context and broken once:** note it and move on, unless the damage was serious.
- **In context and broken again:** reword it as a plain instruction with its reason, or enforce it with step 3. Repeating it louder or in more files does not help and costs context in every session.

Report which rules never arrived, which nothing enforces, what you changed, and what you saw a real session do. Say which clients you tested and which you only read about.
