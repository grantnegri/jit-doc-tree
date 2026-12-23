//! The text of a run, and the drafts it leaves for `validate` to find.

use super::*;

/// What the `fix` command prints and returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: u8,
}

/// The report of a run: drafted rows, the groups that need a domain route, what was declined, and the result.
pub fn render_outcome(outcome: &FixOutcome) -> Rendered {
    let mut out = String::new();
    for insertion in &outcome.plan {
        out.push_str(&insertion.describe());
        out.push('\n');
    }
    let mut router = "";
    for row in &outcome.unplaced {
        if row.router != router {
            router = &row.router;
            out.push_str(&format!(
                "needs a row: `{router}` has no table or list that fits; add one where its reader would look:\n"
            ));
        }
        out.push_str(&format!(
            "  [{}]({})  ({})\n",
            row.label,
            row.link_target(),
            row.reason
        ));
        if !row.question.is_empty() {
            out.push_str(&format!("    when: {}\n", row.question));
        }
        // A question taken from the opening is not shown twice.
        for line in row
            .about
            .lines()
            .filter(|line| *line != format!("says: {}", row.question))
        {
            out.push_str(&format!("    {line}\n"));
        }
    }
    for group in &outcome.needs_route {
        if group.folder.is_empty() && group.existing_indexes.is_empty() {
            // Few enough to name: these are the files beside the startup file.
            out.push_str(&format!(
                "needs a route: no page that readers reach names these, and nothing was added to `{}` for {}; add a route there for each one a task needs, or mark it `jit-unrouted`\n",
                outcome.root_doc,
                group.documents.join(", ")
            ));
            continue;
        }
        let folder = if group.folder.is_empty() {
            "."
        } else {
            &group.folder
        };
        let plural = if group.documents.len() == 1 { "" } else { "s" };
        let count = group.documents.len();
        let names = group.documents.join(", ");
        if let Some(index) = &group.index {
            let check = if group.existing_indexes.is_empty() {
                String::new()
            } else {
                format!("; check {}", group.existing_indexes.join(", "))
            };
            out.push_str(&format!("needs a route to its own index: {folder} ({count} document{plural}); link {index} from its owner{check}, then run fix again for the rest: {names}\n"));
        } else if group.existing_indexes.is_empty() {
            out.push_str(&format!("needs a domain route: {folder} ({count} document{plural}); name an index for them and link it from its owner: {names}\n"));
        } else {
            out.push_str(&format!("needs a route through an existing index: {folder} ({count} document{plural}); check {}: {names}\n", group.existing_indexes.join(", ")));
        }
    }
    for note in &outcome.notes {
        out.push_str(&format!("Note: {note}\n"));
    }
    if outcome.plan.is_empty() {
        out.push_str(
            if outcome.needs_route.is_empty()
                && outcome.unplaced.is_empty()
                && outcome.notes.is_empty()
            {
                "fix: nothing to repair (no orphans or fat-hub bypasses)\n"
            } else if outcome.needs_route.is_empty() && outcome.unplaced.is_empty() {
                "fix: nothing written; see the notes above\n"
            } else {
                "fix: nothing written; review the remaining routes above\n"
            },
        );
        return Rendered {
            stdout: out,
            stderr: String::new(),
            exit_code: 0,
        };
    }
    if let Some(reason) = &outcome.rollback_reason {
        return Rendered {
            stdout: out,
            stderr: format!("fix: rolled back all edits because {reason}\n"),
            exit_code: 1,
        };
    }
    let files: BTreeSet<&str> = outcome.plan.iter().map(|p| p.router.as_str()).collect();
    let drafts = outcome.plan.len();
    if outcome.applied {
        out.push_str(&format!(
            "applied {} routes in {} files; review {drafts} drafted routes marked `{}`, then run validate (it fails while any remain)\n",
            outcome.plan.len(),
            files.len(),
            DRAFT_MARKER.trim_end()
        ));
    } else {
        out.push_str(&format!(
            "{} routes drafted (dry run); rerun with --apply to write them\n",
            outcome.plan.len()
        ));
    }
    Rendered {
        stdout: out,
        stderr: String::new(),
        exit_code: 0,
    }
}

/// Lines (1-based) of `text` with a drafted question: a table cell or list entry that starts with [`DRAFT_MARKER`]
/// outside code and comments.
pub fn drafted_lines(text: &str) -> Vec<usize> {
    let marker = DRAFT_MARKER.trim_end();
    markdown_lines(text)
        .iter()
        .zip(text.lines())
        .enumerate()
        .filter(|(_, (row, raw))| {
            let line = row.text.trim_start();
            if raw.contains(DRAFT_LINK_COMMENT)
                && row.text.contains("](")
                && row.text == raw.replace(DRAFT_LINK_COMMENT, "")
            {
                return true;
            }
            if line.starts_with('|') {
                line.trim_matches('|')
                    .split('|')
                    .any(|cell| cell.trim().starts_with(marker))
            } else if let Some(entry) = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("+ "))
            {
                entry.trim_start().starts_with(marker)
                    || (entry.contains("](") && entry.contains(&format!(" {marker}")))
            } else {
                false
            }
        })
        .map(|(index, _)| index + 1)
        .collect()
}

/// Every drafted row in the documents at `rev` (or the working tree), as `(path, line)`.
pub fn drafted_rows(
    repo_root: &Path,
    rev: Option<&str>,
    config: &RepoConfig,
) -> Result<Vec<(String, usize)>, String> {
    let mut out = Vec::new();
    for (path, text) in read_documents(repo_root, rev, config)? {
        out.extend(
            drafted_lines(&text)
                .into_iter()
                .map(|line| (path.clone(), line)),
        );
    }
    Ok(out)
}
