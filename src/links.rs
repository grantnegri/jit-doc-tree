//! What counts as a Markdown link: its destination, a label that wraps onto the next line, and a reference that no
//! definition answers.

use std::collections::BTreeSet;

use crate::tokens::{
    MarkdownLine, fence_marker, in_spans, inline_code_spans, parse_atx_heading, reference_label,
};

/// How many lines one label may wrap over.
const LABEL_LINES: usize = 8;

/// The destination between the parentheses of a link, without its title. `None` when the text is not a destination:
/// `(const int x)` after `[=]` is the parameter list of a C++ lambda.
pub(crate) fn link_destination(inner: &str) -> Option<&str> {
    let inner = inner.trim();
    let (target, title) = match inner.strip_prefix('<') {
        Some(rest) => rest.split_once('>')?,
        None => inner.split_once(char::is_whitespace).unwrap_or((inner, "")),
    };
    let title = title.trim();
    let quoted = [('"', '"'), ('\'', '\''), ('(', ')')]
        .iter()
        .any(|(open, close)| {
            title.len() > 1 && title.starts_with(*open) && title.ends_with(*close)
        });
    (!target.is_empty() && (title.is_empty() || quoted)).then_some(target)
}

/// A line without its indentation and blockquote markers.
fn unquoted(line: &str) -> &str {
    line.trim_start_matches(|c: char| c == '>' || c.is_whitespace())
}

fn starts_list_item(line: &str) -> bool {
    let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    ["- ", "* ", "+ "]
        .iter()
        .any(|marker| line.starts_with(marker))
        || number.len() < line.len() && (number.starts_with(". ") || number.starts_with(") "))
}

/// Whether `text` ends inside a bracket. A closing bracket that nothing opened belongs to an earlier line.
fn leaves_open(text: &str, open: char, close: char) -> bool {
    text.chars().fold(0usize, |depth, c| match c {
        c if c == open => depth + 1,
        c if c == close => depth.saturating_sub(1),
        _ => depth,
    }) > 0
}

/// The line at `at` joined with the rest of its paragraph, when the line leaves a bracket open. A link that starts
/// before the returned length and ends after it wraps onto a later line.
pub(crate) fn wrapped(lines: &[MarkdownLine], at: usize) -> Option<(String, usize)> {
    let line = lines[at].text.trim_end();
    let open = leaves_open(line, '[', ']')
        || line
            .rfind("](")
            .is_some_and(|at| leaves_open(&line[at..], '(', ')'));
    if !open || line.trim_start().starts_with('|') || parse_atx_heading(line).is_some() {
        return None;
    }
    let quoted = line.trim_start().starts_with('>');
    let mut joined = line.to_string();
    for next in lines[at + 1..].iter().take(LABEL_LINES) {
        let next = next.text.trim();
        if next.starts_with('>') && !quoted {
            break;
        }
        let next = unquoted(next);
        if next.is_empty()
            || next.starts_with('|')
            || starts_list_item(next)
            || parse_atx_heading(next).is_some()
            || fence_marker(next).is_some()
        {
            break;
        }
        joined.push(' ');
        joined.push_str(next);
    }
    (joined.len() > line.len()).then_some((joined, line.len()))
}

/// `crate::Foo` or `package.module.Class`: rustdoc and the API plugins of site builders resolve such a reference
/// themselves, so no definition is due.
fn is_code_path(id: &str) -> bool {
    id.contains("::")
        || id.contains('.')
            && id.split('.').all(|part| {
                part.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && part.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
}

/// The labels that some line of `content` may define, in a quote or a list as well. Only their absence is evidence.
pub(crate) fn possible_definitions(content: &str) -> BTreeSet<String> {
    content
        .lines()
        .filter_map(|line| {
            let (label, _) = unquoted(line).strip_prefix('[')?.split_once("]:")?;
            Some(reference_label(label))
        })
        .collect()
}

/// A `[label][id]` whose `id` has no definition, and where it stands in the text.
pub(crate) struct UndefinedReference {
    pub written: String,
    pub id: String,
    pub start: usize,
    pub end: usize,
}

/// References in `text` that `defined` does not answer. `[a][b]` can also be an index or a pair of tags, such as
/// `[Affects R1][Needs research]`. In a document that defines no reference at all, only text of several words or in code
/// counts, and only before an id without capitals or spaces.
pub(crate) fn undefined_references(
    text: &str,
    defined: &BTreeSet<String>,
) -> Vec<UndefinedReference> {
    let spans = inline_code_spans(text);
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find('[') {
        let start = at + found;
        at = start + 1;
        let before = text[..start].chars().next_back();
        if in_spans(start, &spans)
            || before.is_some_and(|c| c.is_alphanumeric() || "!\\_])$".contains(c))
        {
            continue;
        }
        // A bracket inside code belongs to the code.
        let close = |from: usize| {
            text[from..]
                .match_indices(']')
                .map(|(i, _)| from + i)
                .find(|&i| !in_spans(i, &spans))
        };
        let Some(first) = close(start + 1).filter(|&i| bytes.get(i + 1) == Some(&b'[')) else {
            continue;
        };
        let Some(last) = close(first + 2) else {
            continue;
        };
        let (label, id) = (&text[start + 1..first], &text[first + 2..last]);
        // `[PR][#12](url)` is text before an ordinary link.
        if matches!(bytes.get(last + 1), Some(b'[' | b'(' | b':')) {
            continue;
        }
        let key = reference_label(if id.trim().is_empty() { label } else { id });
        let links = label.chars().any(char::is_alphabetic)
            && !label.starts_with('^')
            && !label.contains('[')
            && key.chars().any(char::is_alphanumeric)
            && !key.starts_with('^')
            && !key.contains('[')
            && !is_code_path(&key)
            // "[`sqlite3`][]" asks an API plugin for the page of that name.
            && !(id.trim().is_empty() && label.starts_with('`') && label.ends_with('`'))
            && (!defined.is_empty()
                || label.contains([' ', '`'])
                    && !id.trim().contains(|c: char| c.is_uppercase() || c.is_whitespace()));
        if links && !defined.contains(&key) {
            out.push(UndefinedReference {
                written: text[start..=last].to_string(),
                id: key,
                start,
                end: last + 1,
            });
        }
        at = last + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destination_is_one_word_or_angled_with_an_optional_quoted_title() {
        for (inner, expected) in [
            ("a.md", Some("a.md")),
            (" <a b.md> ", Some("a b.md")),
            ("a.md \"The title\"", Some("a.md")),
            ("a.md 'title'", Some("a.md")),
            ("const int x", None),
            ("a.md title", None),
            ("", None),
        ] {
            assert_eq!(link_destination(inner), expected, "{inner}");
        }
    }

    #[test]
    fn a_reference_without_a_definition_is_told_from_indexes_and_tags() {
        let defined = BTreeSet::from(["known".to_string()]);
        let found = |text: &str, defined: &BTreeSet<String>| -> Vec<String> {
            undefined_references(text, defined)
                .into_iter()
                .map(|reference| reference.id)
                .collect()
        };
        assert_eq!(found("Read [mac notes][mac].", &BTreeSet::new()), ["mac"]);
        assert_eq!(
            found("Read [mac notes][].", &BTreeSet::new()),
            ["mac notes"]
        );
        assert_eq!(found("Read [mac][Mac  OS].", &defined), ["mac os"]);
        assert_eq!(found("Read [the log][v1.2].", &defined), ["v1.2"]);
        for text in [
            "Read [the guide][Known].",
            "`[mac notes][mac]`",
            "m[the row][col] and grid[0][1]",
            "![mac notes][mac]",
            "[PR title][#12](https://x.test)",
            "[the type][crate::Foo]",
            "[`sqlite3`][]",
            "[`Agent.run`][lib.agent.Agent.run]",
            "\\[mac notes][mac]",
            "text[^a][^b]",
        ] {
            assert!(found(text, &defined).is_empty(), "{text}");
        }
        for tags in [
            "Title: [area][type]",
            "- [Affects R1][Technical] Which panels?",
            "- [Affects R7][Needs research] How long?",
        ] {
            assert!(found(tags, &BTreeSet::new()).is_empty(), "{tags}");
        }
        assert_eq!(
            found("Read [the flag][hydrate-true].", &BTreeSet::new()),
            ["hydrate-true"]
        );
        assert_eq!(
            found("Read [the notes][Technical].", &defined),
            ["technical"]
        );
    }
}
