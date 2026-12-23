# Check a change (`audit`)

Use this when a change touched code or docs in a repository that `init` set up, before you call the change finished, and when CI reports a failed `audit`. It looks only at what the change touched.

```bash
scripts/jit-doc-tree audit --repo .
```

It compares with the place where the branch left the default branch; `--before REV` names another. It lists what to read and why. It does not know whether a sentence is true, so you judge each entry:

| It lists | What to do |
|---|---|
| **Recheck:** the lines that proved a statement changed | Read the statement and the code. If it is still true, give it a verdict with the lines that prove it now. If not, correct the sentence |
| **Link without a statement:** it was reworded or taken out | If it was reworded, give the new ID a verdict. In both cases write `gone` for the old one with the reason |
| **New or edited** | Check it against the code and give it a verdict. Read the statements shown beside it: where one says the same, keep it in the guide that owns the topic; where they differ, find out which is right and correct the other |
| `validate` findings and gone names | Repair them as usual |

Write the verdicts in a file, in the form that [stage 2 of the reorganization](init.md#2-give-every-statement-a-verdict) describes, and save:

```text
7b8fb974df true src/net.rs:14-16
9c12a81e04 gone reworded, now 51aa03be7c
51aa03be7c true src/retry.rs:8, src/retry.rs:20-23
```

```bash
scripts/jit-doc-tree audit --repo . --save --verdicts "$work/verdicts.txt"
```

**Always save, also after a rename:** when only files moved, there is nothing to judge, and `audit --save` records the new places. Without that, the next change to the moved file loses the proof. It refuses while a listed recheck or lost link has no verdict. Commit `.jit-doc-tree.links` with the change. After a merge conflict in that file, keep the lines of both sides and run `audit` again: it lists any link that no longer fits. Taking one side drops the other's links unseen.

Ask the owner when two statements conflict and neither the code nor the history settles it.

## What it cannot see

Statements with no link, documents that nobody has audited yet (it names them; `init` goes on with them when the owner wants), code that nobody linked to a statement, and facts from outside the repository. It prints how many statements have no link. A new file can also make an old sentence incomplete without touching its proof. So when a change adds a command, a setting or a step, search the guides for the list it belongs in.

Without a links file, it runs only the scripted checks and says so. Offer `init` then; do not start it unasked.
