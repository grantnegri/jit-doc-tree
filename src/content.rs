//! What the documents say, statement by statement: an inventory before a reorganization, and a check after it that each
//! earlier statement is still present, or that a ledger says where it went or why it was dropped.
//!
//! A statement is one sentence, table row or code line. Two statements are the same when they differ only in case,
//! spacing, Markdown emphasis or local relative link targets. Deleting a link, changing an external URL or rewording a
//! statement requires a ledger line.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub doc: String,
    pub line: usize,
    pub heading: String,
    pub text: String,
    /// Inside a code fence: accounted for, but not compared between documents.
    pub code: bool,
    key: String,
}

impl Statement {
    /// Stable across moves and edits elsewhere: FNV-1a of the normalized text.
    pub fn id(&self) -> String {
        let hash = self
            .key
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
        format!("{:010x}", hash >> 24)
    }
}

fn rewrite_links<F>(text: &str, mut on_link: F) -> String
where
    F: FnMut(bool, &str, &str, &mut String),
{
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(mid) = rest.find("](") {
        let Some(end) = rest[mid..].find(')') else {
            break;
        };
        let before = &rest[..mid];
        let target_raw = rest[mid + 2..mid + end].trim();
        match before.rfind('[') {
            Some(open) => {
                let prefix = &before[..open];
                let is_image = prefix.ends_with('!');
                out.push_str(prefix.trim_end_matches('!'));
                let label = &before[open + 1..];
                on_link(is_image, label, target_raw, &mut out);
            }
            None => out.push_str(before),
        }
        rest = &rest[mid + end + 1..];
    }
    out.push_str(rest);
    out
}

fn clean_link_target(target_raw: &str) -> &str {
    let first_tok = target_raw.split_whitespace().next().unwrap_or("");
    first_tok.trim_start_matches('<').trim_end_matches('>')
}

/// `[label](target)` becomes `label` for visible-word and code-span inspection.
fn without_link_targets(text: &str) -> String {
    rewrite_links(text, |_is_image, label, _target, out| {
        out.push_str(label);
    })
}

/// Local link targets normalize to `<link>` so reorganization can repoint relative paths, while
/// deleting a link or changing an external URL (`https:`, `mailto:`, etc.) changes the statement key.
fn normalize_links(text: &str) -> String {
    rewrite_links(text, |is_image, label, target_raw, out| {
        if is_image {
            out.push('!');
        }
        out.push('[');
        out.push_str(label);
        out.push_str("](");
        let clean = clean_link_target(target_raw);
        if crate::parser::has_external_scheme(clean) {
            out.push_str(clean);
        } else {
            out.push_str("<link>");
        }
        out.push(')');
    })
}

fn normalize(text: &str) -> String {
    let plain: String = normalize_links(text)
        .chars()
        .filter(|c| !matches!(c, '`' | '*'))
        .collect();
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_end_matches(['.', ';', ':', ','])
        .to_string()
}

/// Split prose at sentence ends that are outside code spans and followed by the start of another sentence.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_code = false;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for window in chars.windows(3) {
        let [(_, end), (space_at, space), (_, next)] = window else {
            continue;
        };
        if *end == '`' {
            in_code = !in_code;
        }
        if !in_code
            && matches!(end, '.' | '!' | '?')
            && *space == ' '
            && !next.is_lowercase()
            && !next.is_whitespace()
        {
            out.push(text[start..*space_at].trim());
            start = *space_at;
        }
    }
    out.push(text[start..].trim());
    out
}

fn list_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
        .or_else(|| {
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0)
                .then(|| {
                    trimmed[digits..]
                        .strip_prefix(". ")
                        .or_else(|| trimmed[digits..].strip_prefix(") "))
                })
                .flatten()
        })?;
    let rest = rest.trim_start();
    Some(
        ["[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|mark| rest.strip_prefix(mark))
            .unwrap_or(rest),
    )
}

fn is_table_rule(line: &str) -> bool {
    let line = line.trim();
    line.contains('-')
        && line.contains('|')
        && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// The statements of one Markdown document in reading order.
pub fn statements(doc: &str, markdown: &str) -> Vec<Statement> {
    struct Reader<'a> {
        doc: &'a str,
        heading: String,
        open: Option<(usize, String)>,
        out: Vec<Statement>,
    }
    impl Reader<'_> {
        fn push(&mut self, line: usize, text: &str, code: bool) {
            let key = normalize(text);
            if key.chars().any(char::is_alphanumeric) {
                self.out.push(Statement {
                    doc: self.doc.to_string(),
                    line,
                    heading: self.heading.clone(),
                    text: text.to_string(),
                    code,
                    key,
                });
            }
        }
        fn close(&mut self) {
            if let Some((line, text)) = self.open.take() {
                for sentence in sentences(&text) {
                    self.push(line, sentence, false);
                }
            }
        }
    }
    let mut reader = Reader {
        doc,
        heading: String::new(),
        open: None,
        out: Vec::new(),
    };
    let lines: Vec<&str> = markdown.lines().collect();
    let mut fence: Option<&str> = None;
    let mut in_comment = false;
    for (index, raw) in lines.iter().enumerate() {
        let number = index + 1;
        let line = raw.trim_start().trim_start_matches("> ").trim_end();
        if let Some(mark) = fence {
            if line.trim_start().starts_with(mark) {
                fence = None;
            } else {
                reader.push(number, line.trim(), true);
            }
            continue;
        }
        if in_comment || line.starts_with("<!--") {
            reader.close();
            in_comment = !line.contains("-->");
            continue;
        }
        if let Some(mark) = ["```", "~~~"]
            .into_iter()
            .find(|mark| line.starts_with(mark) && crate::tokens::fence_marker(line).is_some())
        {
            reader.close();
            fence = Some(mark);
        } else if line.is_empty() || line == ">" {
            reader.close();
        } else if line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            reader.close();
            reader.heading = line.trim_start_matches('#').trim().to_string();
        } else if line.starts_with('|') {
            reader.close();
            let names_columns = lines.get(index + 1).is_some_and(|next| is_table_rule(next));
            if !is_table_rule(line) && !names_columns {
                reader.push(number, line.trim_matches(['|', ' ']), false);
            }
        } else if let Some(item) = list_item(line) {
            reader.close();
            reader.open = Some((number, item.to_string()));
        } else if let Some((_, text)) = &mut reader.open {
            text.push(' ');
            text.push_str(line);
        } else {
            reader.open = Some((number, line.to_string()));
        }
    }
    reader.close();
    reader.out
}

pub fn all_statements(docs: &BTreeMap<String, String>) -> Vec<Statement> {
    docs.iter()
        .flat_map(|(doc, text)| statements(doc, text))
        .collect()
}

fn code_spans(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(|span| span.trim().to_lowercase())
        .filter(|span| !span.is_empty())
        .collect()
}

/// The parts of a statement that a rewording must carry over: code spans, external URLs, and anything with a digit in it.
fn specifics(statement: &Statement) -> BTreeSet<String> {
    let text = without_link_targets(&statement.text);
    let outside_code: String = text.split('`').step_by(2).collect::<Vec<_>>().join(" ");
    let mut out: BTreeSet<String> = code_spans(&text).into_iter().collect();
    out.extend(
        outside_code
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '|' | '"'))
            .map(|word| {
                word.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|word| word.bytes().any(|b| b.is_ascii_digit())),
    );
    let _ = rewrite_links(&statement.text, |_, _, target_raw, _| {
        let clean = clean_link_target(target_raw);
        if crate::parser::has_external_scheme(clean) {
            out.insert(clean.to_lowercase());
        }
    });
    out
}

/// Every statement with its ID, then what more than one document repeats or names.
pub fn render_inventory(docs: &BTreeMap<String, String>) -> String {
    let all = all_statements(docs);
    let mut out = format!(
        "inventory: {} statements in {} documents\n",
        all.len(),
        docs.len()
    );
    let mut folders: BTreeMap<&str, usize> = BTreeMap::new();
    for doc in docs.keys() {
        *folders
            .entry(doc.split_once('/').map_or(".", |(folder, _)| folder))
            .or_default() += 1;
    }
    out.push_str(
        "documents by folder (exclude vendored copies, fixtures and generated files first):\n",
    );
    for (folder, count) in folders {
        let _ = writeln!(out, "    {count:>5} {folder}");
    }
    let mut repeated: BTreeMap<&str, Vec<&Statement>> = BTreeMap::new();
    let mut named: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let mut place = ("", "");
    for statement in &all {
        if place.0 != statement.doc {
            let _ = write!(out, "\n{}\n", statement.doc);
        }
        if place != (statement.doc.as_str(), statement.heading.as_str())
            && !statement.heading.is_empty()
        {
            let _ = writeln!(out, "  # {}", statement.heading);
        }
        place = (&statement.doc, &statement.heading);
        let _ = writeln!(
            out,
            "    {} :{} {}",
            statement.id(),
            statement.line,
            statement.text
        );
        if statement.code {
            continue;
        }
        repeated.entry(&statement.key).or_default().push(statement);
        for span in code_spans(&statement.text) {
            named.entry(span).or_default().insert(&statement.doc);
        }
    }
    let repeated: Vec<_> = repeated
        .into_values()
        .filter(|found| found.len() > 1)
        .collect();
    let _ = write!(out, "\nrepeated word for word: {}\n", repeated.len());
    for found in repeated {
        let places: Vec<_> = found
            .iter()
            .map(|s| format!("{}:{}", s.doc, s.line))
            .collect();
        let _ = writeln!(
            out,
            "    {} {} ({})",
            found[0].id(),
            found[0].text,
            places.join(", ")
        );
    }
    named.retain(|_, docs| docs.len() > 1);
    let _ = write!(
        out,
        "\nnamed in more than one document (compare what each says): {}\n",
        named.len()
    );
    for (span, docs) in named {
        let _ = writeln!(
            out,
            "    `{span}` ({})",
            docs.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Disposition {
    Moved {
        path: String,
        anchor: Option<String>,
    },
    Corrected(String),
    Dropped(String),
}

/// Ledger lines are `<id> moved <path>[#<anchor>] [note]`, `<id> corrected <reason>`, or `<id> dropped <reason>`,
/// with an optional list marker. Other lines are notes.
fn parse_ledger(text: &str) -> Result<BTreeMap<String, Disposition>, String> {
    let mut out = BTreeMap::new();
    for (index, raw) in text.lines().enumerate() {
        let line = list_item(raw).unwrap_or(raw.trim());
        let mut words = line.splitn(3, char::is_whitespace);
        let id = words.next().unwrap_or("").trim_matches('`');
        if id.len() != 10 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let verb = words.next().unwrap_or("");
        let rest = words.next().unwrap_or("").trim().to_string();
        let entry = match verb {
            "moved" if !rest.is_empty() => {
                let target = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches('`');
                let (path, anchor) = match target.split_once('#') {
                    Some((p, a)) => (p.to_string(), (!a.is_empty()).then(|| a.to_lowercase())),
                    None => (target.to_string(), None),
                };
                if path.is_empty() {
                    return Err(format!(
                        "ledger line {}: expected `<id> moved <path>[#<anchor>]`, got `{target}`",
                        index + 1
                    ));
                }
                Disposition::Moved { path, anchor }
            }
            "corrected" if !rest.is_empty() => Disposition::Corrected(rest),
            "dropped" if !rest.is_empty() => Disposition::Dropped(rest),
            _ => {
                return Err(format!(
                    "ledger line {}: expected `<id> moved <path>[#<anchor>]`, `<id> corrected <reason>` or `<id> dropped <reason>`",
                    index + 1
                ));
            }
        };
        if out.insert(id.to_string(), entry).is_some() {
            return Err(format!(
                "ledger line {}: {id} already has an entry",
                index + 1
            ));
        }
    }
    Ok(out)
}

fn decrement_count<K: Ord>(counts: &mut BTreeMap<K, usize>, key: &K) -> bool {
    let Some(count) = counts.get_mut(key) else {
        return false;
    };
    if *count == 0 {
        return false;
    }
    *count -= 1;
    true
}

/// Account for every statement of `before` in `after`. `read` returns the text of any current repository file.
/// Returns the report and whether everything is accounted for.
pub fn check_preserved(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    ledger: &str,
    read: impl Fn(&str) -> Option<String>,
) -> Result<(String, bool), String> {
    let ledger = parse_ledger(ledger)?;
    let before_all = all_statements(before);
    let after_all = all_statements(after);
    let mut after_by_doc: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut after_any: BTreeMap<String, usize> = BTreeMap::new();
    for statement in &after_all {
        *after_by_doc
            .entry((statement.doc.clone(), statement.key.clone()))
            .or_default() += 1;
        *after_any.entry(statement.key.clone()).or_default() += 1;
    }

    let mut matched = vec![false; before_all.len()];
    let mut kept = 0usize;
    for (idx, statement) in before_all.iter().enumerate() {
        let doc_key = (statement.doc.clone(), statement.key.clone());
        if decrement_count(&mut after_by_doc, &doc_key) {
            let _ = decrement_count(&mut after_any, &statement.key);
            matched[idx] = true;
            kept += 1;
        }
    }
    for (idx, statement) in before_all.iter().enumerate() {
        if !matched[idx] && decrement_count(&mut after_any, &statement.key) {
            matched[idx] = true;
            kept += 1;
        }
    }

    let mut moved = 0usize;
    let (mut corrected, mut dropped, mut problems, mut missing) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (idx, statement) in before_all.iter().enumerate() {
        if matched[idx] {
            continue;
        }
        let shown = format!(
            "{} {}:{} {}",
            statement.id(),
            statement.doc,
            statement.line,
            statement.text
        );
        match ledger.get(&statement.id()) {
            None => missing.push(shown),
            Some(Disposition::Corrected(reason)) => {
                corrected.push(format!("{shown}\n        corrected: {reason}"))
            }
            Some(Disposition::Dropped(reason)) => {
                dropped.push(format!("{shown}\n        reason: {reason}"))
            }
            Some(Disposition::Moved { path, anchor }) => match read(path) {
                None => problems.push(format!(
                    "{shown}\n        moved to {path}, which does not exist"
                )),
                Some(text) => {
                    let target_label = match anchor {
                        Some(a) => format!("{path}#{a}"),
                        None => path.clone(),
                    };
                    let haystack = if let Some(anchor) = anchor {
                        let metrics = crate::tokens::parse_doc_metrics(&text);
                        let Some(range) = metrics.section_lines.get(anchor) else {
                            problems.push(format!(
                                "{shown}\n        moved to {path}#{anchor}, which has no `#{anchor}` section"
                            ));
                            continue;
                        };
                        let lines: Vec<&str> = text.lines().collect();
                        let start = range.start.saturating_sub(1).min(lines.len());
                        let end = range.end.saturating_sub(1).min(lines.len());
                        lines[start..end].join("\n").to_lowercase()
                    } else {
                        text.to_lowercase()
                    };
                    let lost: Vec<_> = specifics(statement)
                        .into_iter()
                        .filter(|part| !haystack.contains(part.as_str()))
                        .map(|part| format!("`{part}`"))
                        .collect();
                    if lost.is_empty() {
                        moved += 1;
                    } else {
                        problems.push(format!(
                            "{shown}\n        moved to {target_label}, which lacks {}",
                            lost.join(", ")
                        ));
                    }
                }
            },
        }
    }
    let ok = missing.is_empty() && problems.is_empty();
    let mut out = format!(
        "preserve: {} (statements={}, kept={kept}, moved={moved}, corrected={}, dropped={}, incomplete={}, unaccounted={})\n",
        if ok { "PASS" } else { "FAIL" },
        before_all.len(),
        corrected.len(),
        dropped.len(),
        problems.len(),
        missing.len()
    );
    for (title, rows) in [
        (
            "Unaccounted: restore it, or add `<id> moved <path>[#<anchor>]`, `<id> corrected <reason>`, or `<id> dropped <reason>` to the ledger",
            missing,
        ),
        (
            "Incomplete move: the new text lost a name, command, URL or number (or target section is missing)",
            problems,
        ),
        ("Corrected against code/source", corrected),
        ("Dropped: confirm each reason with the owner", dropped),
    ] {
        if !rows.is_empty() {
            let _ = write!(out, "\n{title}\n");
            for row in rows {
                let _ = writeln!(out, "    {row}");
            }
        }
    }
    Ok((out, ok))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect()
    }

    fn texts(markdown: &str) -> Vec<String> {
        statements("a.md", markdown)
            .into_iter()
            .map(|s| s.text)
            .collect()
    }

    #[test]
    fn splits_prose_lists_tables_and_code() {
        let found = texts(
            "# T\n\nOne rule. Run `a. B` now,\nthen stop.\n\n- Item one\n  goes on. Second part.\n1. Step\n\n| K | V |\n|---|---|\n| x | 2 |\n\n```bash\nmake go\n```\n<!-- note\nhidden -->\n",
        );
        assert_eq!(
            found,
            [
                "One rule.",
                "Run `a. B` now, then stop.",
                "Item one goes on.",
                "Second part.",
                "Step",
                "x | 2",
                "make go"
            ]
        );
    }

    #[test]
    fn moving_relinking_and_reformatting_keep_a_statement() {
        let before = docs(&[("old.md", "Never push on *Friday*, see [rules](a.md).\n")]);
        let after = docs(&[(
            "new/b.md",
            "- never push on Friday, see [rules](../c.md#x)\n",
        )]);
        let (report, ok) = check_preserved(&before, &after, "", |_| None).unwrap();
        assert!(ok, "{report}");
    }

    #[test]
    fn a_lost_or_reworded_statement_fails_until_the_ledger_accounts_for_it() {
        let before = docs(&[(
            "old.md",
            "Wait 30 minutes, then run `make go`.\nOld SSH steps.\n",
        )]);
        let after = docs(&[("new.md", "# Go\n\nRun `make go` after the wait.\n")]);
        let read = |path: &str| after.get(path).cloned();
        let all = all_statements(&before);
        let (_, ok) = check_preserved(&before, &after, "", read).unwrap();
        assert!(!ok);
        let ledger = format!(
            "# Notes\n- {} moved new.md#go\n- {} dropped replaced in March\n",
            all[0].id(),
            all[1].id()
        );
        let (report, ok) = check_preserved(&before, &after, &ledger, read).unwrap();
        assert!(!ok && report.contains("lacks `30`"), "{report}");
        let after = docs(&[(
            "new.md",
            "# Go\n\nRun `make go` once 30 minutes have passed.\n",
        )]);
        let (report, ok) =
            check_preserved(&before, &after, &ledger, |p| after.get(p).cloned()).unwrap();
        assert!(
            ok && report.contains("reason: replaced in March"),
            "{report}"
        );
    }

    #[test]
    fn corrected_verb_accounts_for_statement_separately_from_dropped() {
        let before = docs(&[("old.md", "Run `npm run old-check` before push.\n")]);
        let after = docs(&[("new.md", "Run `cargo test` before push.\n")]);
        let id = all_statements(&before)[0].id();
        let ledger = format!("- {id} corrected package.json defines cargo test\n");
        let (report, ok) =
            check_preserved(&before, &after, &ledger, |p| after.get(p).cloned()).unwrap();
        assert!(ok, "{report}");
        assert!(report.contains("corrected=1, dropped=0"), "{report}");
        assert!(report.contains("Corrected against code/source"), "{report}");
        assert!(
            !report.contains("Dropped: confirm each reason with the owner"),
            "{report}"
        );
    }

    #[test]
    fn moved_with_anchor_checks_only_that_section_and_rejects_missing_anchor() {
        let before = docs(&[("old.md", "Wait 30 minutes, then run `make go`.\n")]);
        let id = all_statements(&before)[0].id();
        let after = docs(&[(
            "new.md",
            "# Doc\n\n## Other\n\nUnrelated.\n\n## Go\n\nRun `make go` after 30 minutes.\n",
        )]);
        let read = |p: &str| after.get(p).cloned();

        let wrong_section = format!("- {id} moved new.md#other\n");
        let (report, ok) = check_preserved(&before, &after, &wrong_section, read).unwrap();
        assert!(
            !ok && report.contains("moved to new.md#other, which lacks"),
            "{report}"
        );

        let missing_section = format!("- {id} moved new.md#missing\n");
        let (report, ok) = check_preserved(&before, &after, &missing_section, read).unwrap();
        assert!(
            !ok && report.contains("has no `#missing` section"),
            "{report}"
        );

        let right_section = format!("- {id} moved new.md#go\n");
        let (report, ok) = check_preserved(&before, &after, &right_section, read).unwrap();
        assert!(ok && report.contains("moved=1"), "{report}");
    }

    #[test]
    fn deleting_one_duplicate_copy_is_not_absorbed_as_kept_and_counts_match_inventory() {
        let before = docs(&[("a.md", "Same rule.\n"), ("b.md", "Same rule.\n")]);
        let after = docs(&[("b.md", "Same rule.\n")]);
        let inv = render_inventory(&before);
        assert!(
            inv.contains("inventory: 2 statements in 2 documents"),
            "{inv}"
        );

        let (report, ok) = check_preserved(&before, &after, "", |_| None).unwrap();
        assert!(!ok, "{report}");
        assert!(
            report.contains(
                "statements=2, kept=1, moved=0, corrected=0, dropped=0, incomplete=0, unaccounted=1"
            ),
            "{report}"
        );
        assert!(report.contains("a.md:1 Same rule."), "{report}");
    }

    #[test]
    fn deleting_a_link_or_changing_an_external_url_is_caught_while_relinking_local_passes() {
        let before = docs(&[
            ("a.md", "See [rules](old.md) before push.\n"),
            ("b.md", "Read [spec](https://a.example/v1) for 2 checks.\n"),
        ]);

        // Deleting a link `[rules](old.md)` -> `rules` must fail.
        let no_link_after = docs(&[
            ("a.md", "See rules before push.\n"),
            ("b.md", "Read [spec](https://a.example/v1) for 2 checks.\n"),
        ]);
        let (report, ok) = check_preserved(&before, &no_link_after, "", |_| None).unwrap();
        assert!(!ok && report.contains("a.md:1"), "{report}");

        // Changing an external URL must fail.
        let changed_url_after = docs(&[
            ("a.md", "See [rules](new/rules.md) before push.\n"),
            ("b.md", "Read [spec](https://a.example/v2) for 2 checks.\n"),
        ]);
        let (report, ok) = check_preserved(&before, &changed_url_after, "", |_| None).unwrap();
        assert!(!ok && report.contains("b.md:1"), "{report}");

        // `moved` rewording that drops the external URL must fail as incomplete.
        let b_id = all_statements(&before)
            .into_iter()
            .find(|s| s.doc == "b.md")
            .unwrap()
            .id();
        let moved_dropped_url = docs(&[
            ("a.md", "See [rules](new/rules.md) before push.\n"),
            ("b.md", "Follow 2 checks in the specification.\n"),
        ]);
        let ledger = format!("- {b_id} moved b.md\n");
        let (report, ok) = check_preserved(&before, &moved_dropped_url, &ledger, |p| {
            moved_dropped_url.get(p).cloned()
        })
        .unwrap();
        assert!(
            !ok && report.contains("lacks `https://a.example/v1`"),
            "{report}"
        );
    }

    #[test]
    fn a_ledger_entry_needs_a_path_or_a_reason() {
        assert!(parse_ledger("0123456789 dropped\n").is_err());
        assert!(parse_ledger("0123456789 kept x.md\n").is_err());
        assert!(parse_ledger("0123456789 moved a.md\n0123456789 moved b.md\n").is_err());
    }

    #[test]
    fn inventory_lists_repeats_and_shared_names() {
        let report = render_inventory(&docs(&[
            ("a.md", "Use `x`. Same line.\n"),
            ("b.md", "Avoid `x`. Same line.\n"),
        ]));
        assert!(report.contains("repeated word for word: 1"), "{report}");
        assert!(report.contains("`x` (a.md, b.md)"), "{report}");
    }
}
