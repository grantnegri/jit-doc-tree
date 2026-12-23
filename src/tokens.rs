//! Deterministic token estimator and Markdown section/anchor analyzer.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use crate::unicode_tables::{CONNECTORS, MARKS, OTHER_NUMBERS};

/// The `head9` read mode exposes the first nine source lines.
pub const OVERVIEW_LINE_BUDGET: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocMetrics {
    pub full_bytes: usize,
    pub full_tokens: usize,
    pub overview_tokens: usize,
    pub routing_surface_tokens: usize,
    pub anchors: Vec<String>,
    pub section_tokens: BTreeMap<String, usize>,
    /// One-based source lines, with an exclusive end.
    pub section_lines: BTreeMap<String, Range<usize>>,
}

/// Deterministic Markdown token heuristic based on byte-run lengths:
/// - ASCII alphanumeric runs charge `ceil(len / 4)` tokens
/// - ASCII punctuation/symbol runs charge 1 token per contiguous run (up to 2 chars per token)
/// - Whitespace separates runs; newlines charge 1 token per line break
/// - Non-ASCII UTF-8 sequences charge `ceil(bytes / 2)` tokens
pub fn estimate_tokens(text: &str) -> usize {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            tokens += 1;
            i += 1;
        } else if b.is_ascii_whitespace() {
            while i < len && bytes[i].is_ascii_whitespace() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b.is_ascii_alphanumeric() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let run = i - start;
            tokens += run.div_ceil(4);
        } else if b.is_ascii() {
            let start = i;
            while i < len
                && bytes[i].is_ascii()
                && !bytes[i].is_ascii_whitespace()
                && !bytes[i].is_ascii_alphanumeric()
                && bytes[i] != b'_'
            {
                i += 1;
            }
            let run = i - start;
            tokens += run.div_ceil(2);
        } else {
            let start = i;
            while i < len && !bytes[i].is_ascii() {
                i += 1;
            }
            let run = i - start;
            tokens += run.div_ceil(2);
        }
    }
    tokens
}

pub fn strip_md_links_and_code(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '[' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != ']' {
                j += 1;
            }
            if j + 1 < chars.len() && chars[j + 1] == '(' {
                let mut k = j + 2;
                while k < chars.len() && chars[k] != ')' {
                    k += 1;
                }
                if k < chars.len() {
                    for ch in &chars[i + 1..j] {
                        out.push(*ch);
                    }
                    i = k + 1;
                    continue;
                }
            }
        }
        if !matches!(chars[i], '`' | '*') {
            out.push(chars[i]);
        }
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn in_table(ch: char, table: &[(u32, u32)]) -> bool {
    let cp = ch as u32;
    table
        .binary_search_by(|&(first, last)| {
            if last < cp {
                std::cmp::Ordering::Less
            } else if first > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn decode_html_entity(entity: &str) -> Option<char> {
    if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        let code = u32::from_str_radix(hex, 16).ok()?;
        return char::from_u32(code);
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        return char::from_u32(code);
    }
    match entity {
        "nbsp" => Some('\u{a0}'),
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

fn strip_custom_heading_id(heading: &str) -> (&str, Option<String>) {
    let trimmed = heading.trim();
    if let Some(before_close) = trimmed.strip_suffix('}')
        && let Some(open) = before_close.rfind("{#")
    {
        let id = before_close[open + 2..].trim();
        if !id.is_empty() && !id.contains(char::is_whitespace) {
            let text = before_close[..open].trim().trim_end_matches('#').trim();
            return (text, Some(id.to_string()));
        }
    }
    if let Some(before_close) = trimmed.strip_suffix(']')
        && let Some(open) = before_close.rfind("[#")
    {
        let id = before_close[open + 2..].trim();
        if !id.is_empty() && !id.contains(char::is_whitespace) {
            let text = before_close[..open].trim().trim_end_matches('#').trim();
            return (text, Some(id.to_string()));
        }
    }
    (trimmed, None)
}

/// One character of a heading as a reader sees it, and whether it is literal text (escaped, code or an entity) that
/// cannot be an emphasis marker.
type Shown = (char, bool);

/// Where the run of backticks at `at` closes: the content's end and the position after the closing run.
fn code_close(chars: &[char], at: usize) -> Option<(usize, usize, usize)> {
    let run = |from: usize| chars[from..].iter().take_while(|&&c| c == '`').count();
    let ticks = run(at);
    let mut i = at + ticks;
    while i < chars.len() {
        if chars[i] == '`' {
            let width = run(i);
            if width == ticks {
                return Some((at + ticks, i, i + width));
            }
            i += width;
        } else {
            i += 1;
        }
    }
    None
}

/// The position after the `close` that matches the `open` at `at`, skipping escapes, code spans and quoted values.
fn balanced_end(chars: &[char], at: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = at;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '`' => {
                if let Some((_, _, end)) = code_close(chars, i) {
                    i = end;
                    continue;
                }
            }
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The position after the HTML tag or comment that opens at `at`.
fn tag_end(chars: &[char], at: usize) -> Option<usize> {
    let next = *chars.get(at + 1)?;
    if !(next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?')) {
        return None;
    }
    let mut quote = None;
    for (i, &c) in chars.iter().enumerate().skip(at + 1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if c == '>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

/// The text of an autolink `<scheme:...>` or `<user@host>` that opens at `at`, and the position after it.
fn autolink(chars: &[char], at: usize) -> Option<(&[char], usize)> {
    let end = at + chars[at..].iter().position(|&c| c == '>')?;
    let inner = &chars[at + 1..end];
    if inner.iter().any(|&c| c.is_whitespace() || c == '<') {
        return None;
    }
    let scheme = inner
        .iter()
        .take_while(|&&c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        .count();
    let uri = scheme >= 2 && inner[0].is_ascii_alphabetic() && inner.get(scheme) == Some(&':');
    let email = inner.contains(&'@') && !inner.contains(&':') && !inner.contains(&'/');
    (uri || email).then_some((inner, end + 1))
}

/// A link reference label as CommonMark compares it.
pub(crate) fn reference_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Append what GitHub shows of the inline Markdown in `chars`: link labels without their targets, code and escapes
/// as literal text, and nothing for images, tags and comments.
fn render_inline(chars: &[char], refs: &BTreeSet<String>, out: &mut Vec<Shown>) {
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if chars.get(i + 1).is_some_and(char::is_ascii_punctuation) => {
                out.push((chars[i + 1], true));
                i += 2;
                continue;
            }
            '`' => {
                if let Some((start, end, after)) = code_close(chars, i) {
                    let mut code = &chars[start..end];
                    if code.len() > 1
                        && code.first() == Some(&' ')
                        && code.last() == Some(&' ')
                        && code.iter().any(|&c| c != ' ')
                    {
                        code = &code[1..code.len() - 1];
                    }
                    out.extend(code.iter().map(|&c| (c, true)));
                    i = after;
                    continue;
                }
                while chars.get(i) == Some(&'`') {
                    out.push(('`', true));
                    i += 1;
                }
                continue;
            }
            '<' => {
                if let Some((text, after)) = autolink(chars, i) {
                    out.extend(text.iter().map(|&c| (c, true)));
                    i = after;
                    continue;
                }
                if let Some(after) = tag_end(chars, i) {
                    i = after;
                    continue;
                }
            }
            '&' => {
                if let Some(semi) = chars[i + 1..].iter().take(13).position(|&c| c == ';') {
                    let name: String = chars[i + 1..i + 1 + semi].iter().collect();
                    if let Some(decoded) = decode_html_entity(&name) {
                        out.push((decoded, true));
                        i += semi + 2;
                        continue;
                    }
                }
            }
            '!' | '[' => {
                let image = c == '!';
                let open = i + usize::from(image);
                if chars.get(open) == Some(&'[')
                    && let Some(label_end) = balanced_end(chars, open, '[', ']')
                {
                    let label = &chars[open + 1..label_end - 1];
                    let after = match chars.get(label_end) {
                        Some('(') => balanced_end(chars, label_end, '(', ')'),
                        Some('[') => balanced_end(chars, label_end, '[', ']').filter(|&end| {
                            let named = &chars[label_end + 1..end - 1];
                            let named = if named.is_empty() { label } else { named };
                            refs.contains(&reference_label(&named.iter().collect::<String>()))
                        }),
                        _ => None,
                    };
                    if let Some(after) = after {
                        if !image {
                            render_inline(label, refs, out);
                        }
                        i = after;
                        continue;
                    }
                }
            }
            _ => {}
        }
        out.push((c, false));
        i += 1;
    }
}

/// Drop `_emphasis_` markers and keep underscores inside words and literal ones.
fn strip_underscore_emphasis(shown: &[Shown]) -> Vec<char> {
    let mut drop = vec![false; shown.len()];
    let mut open: Vec<(usize, usize)> = Vec::new();
    let marker = |i: usize| shown.get(i) == Some(&('_', false));
    let mut i = 0;
    while i < shown.len() {
        if !marker(i) {
            i += 1;
            continue;
        }
        let start = i;
        while marker(i) {
            i += 1;
        }
        let before = start.checked_sub(1).map(|p| shown[p].0);
        let after = shown.get(i).map(|&(c, _)| c);
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        if !word(after)
            && !space(before)
            && let Some(at) = open.iter().rposition(|&(_, len)| len == i - start)
        {
            let (from, len) = open[at];
            open.truncate(at);
            drop[from..from + len].fill(true);
            drop[start..i].fill(true);
            continue;
        }
        if !word(before) && !space(after) {
            open.push((start, i - start));
        }
    }
    shown
        .iter()
        .zip(drop)
        .filter_map(|(&(c, _), gone)| (!gone).then_some(c))
        .collect()
}

/// The heading without an ATX closing sequence, which needs a space before it.
fn without_closing_sequence(heading: &str) -> &str {
    let text = heading.trim();
    let rest = text.trim_end_matches('#');
    if rest.is_empty() || rest.ends_with([' ', '\t']) {
        rest.trim_end()
    } else {
        text
    }
}

/// Generate the anchor slug GitHub builds for a heading with no link reference definitions.
pub fn gfm_slug(heading: &str) -> String {
    slug_with_references(heading, &BTreeSet::new())
}

/// GitHub lowercases the rendered heading text, turns each space into `-` and removes everything else that is not a
/// letter, mark, number other than No, connector punctuation or `-`, as `github-slugger` does.
fn slug_with_references(heading: &str, refs: &BTreeSet<String>) -> String {
    let (clean_heading, _) = strip_custom_heading_id(without_closing_sequence(heading));
    let source: Vec<char> = clean_heading.trim().chars().collect();
    let mut shown = Vec::with_capacity(source.len());
    render_inline(&source, refs, &mut shown);
    strip_underscore_emphasis(&shown)
        .into_iter()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            let kept = c == '-'
                || c.is_alphabetic()
                || (c.is_numeric() && !in_table(c, OTHER_NUMBERS))
                || in_table(c, MARKS)
                || in_table(c, CONNECTORS);
            if c == ' ' {
                Some('-')
            } else {
                kept.then_some(c)
            }
        })
        .collect()
}

/// The labels of the link reference definitions among `lines`.
fn reference_labels(lines: &[MarkdownLine]) -> BTreeSet<String> {
    lines
        .iter()
        .filter_map(|row| {
            let line = row.text.strip_prefix("   ").unwrap_or(&row.text);
            let (label, _) = line.trim_start().strip_prefix('[')?.split_once("]:")?;
            (!label.starts_with('^')).then(|| reference_label(label))
        })
        .collect()
}

pub fn fence_marker(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    // "```code```" on one line is inline code: the text after a backtick fence holds no backtick.
    if first == '`' && trimmed[count..].contains('`') {
        return None;
    }
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

/// Follows a document line by line and tells which lines a code fence holds.
#[derive(Default)]
pub(crate) struct Fences {
    open: Option<(char, usize)>,
}

impl Fences {
    /// Whether `line` opens, closes or sits in a fence. A fence closes on a mark of its own kind that is at least as
    /// long and has nothing after it, so three backticks do not end a block that four opened.
    pub(crate) fn hold(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start();
        let mark = fence_marker(trimmed);
        let Some((kind, width)) = self.open else {
            self.open = mark;
            return mark.is_some();
        };
        if mark.is_some_and(|(k, n)| k == kind && n >= width && trimmed[n..].trim().is_empty()) {
            self.open = None;
        }
        true
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// The lines, from 1, with a `<!-- jit-open-conflict: ... -->` marker, outside code.
pub fn open_conflicts(content: &str) -> Vec<usize> {
    let mut fences = Fences::default();
    let mut out = Vec::new();
    for (index, line) in content.lines().enumerate() {
        if fences.hold(line) {
            continue;
        }
        let spans = inline_code_spans(line);
        out.extend(
            line.match_indices("<!--")
                .filter(|(at, open)| {
                    let inner = line[at + open.len()..].trim_start();
                    !in_spans(*at, &spans)
                        && inner
                            .strip_prefix("jit-open-conflict")
                            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
                })
                .map(|_| index + 1),
        );
    }
    out
}

pub fn parse_atx_heading(line: &str) -> Option<(usize, &str)> {
    // CommonMark ATX headings admit at most 3 leading spaces and never a tab.
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 || line.as_bytes().get(spaces) == Some(&b'\t') {
        return None;
    }
    let trimmed = &line[spaces..];
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
        Some((level, rest.trim()))
    } else {
        None
    }
}

fn parse_list_item_heading(line: &str) -> Option<(usize, &str)> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return None;
    }
    let rest = &line[spaces..];
    let after_marker = if let Some(r) = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
    {
        r
    } else {
        let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after_digits = &rest[digits..];
        after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))?
    };
    parse_atx_heading(after_marker.trim_start())
}

pub fn inline_code_spans(line: &str) -> Vec<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            let mut ticks = 0usize;
            while i < bytes.len() && bytes[i] == b'`' {
                ticks += 1;
                i += 1;
            }
            let mut found = None;
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    let mut close_ticks = 0usize;
                    while i < bytes.len() && bytes[i] == b'`' {
                        close_ticks += 1;
                        i += 1;
                    }
                    if close_ticks == ticks {
                        found = Some(i);
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if let Some(end) = found {
                spans.push((start, end));
            }
        } else {
            i += 1;
        }
    }
    spans
}

pub fn in_spans(pos: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| pos >= s && pos < e)
}

/// A source line's rendered Markdown and any standalone JIT annotation.
#[derive(Default)]
pub struct MarkdownLine {
    pub text: String,
    pub annotation: Option<String>,
}

/// Whether `prefix` holds only blockquote and list markers, so a comment after it opens its own HTML block.
fn only_container_markers(prefix: &str) -> bool {
    let mut rest = prefix.trim_start();
    loop {
        if rest.is_empty() {
            return true;
        }
        if let Some(after) = rest.strip_prefix('>') {
            rest = after.trim_start();
            continue;
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let marker = if digits > 0 && digits <= 9 && rest[digits..].starts_with(['.', ')']) {
            digits + 1
        } else if rest.starts_with(['-', '*', '+']) {
            1
        } else {
            return false;
        };
        let after = &rest[marker..];
        if !after.is_empty() && !after.starts_with([' ', '\t']) {
            return false;
        }
        rest = after.trim_start();
    }
}

fn comment_closes_in_paragraph(line: &str, following: &[&str]) -> bool {
    parse_atx_heading(line).is_none()
        && following
            .iter()
            .take_while(|next| {
                let next = next.trim_start();
                !next.is_empty()
                    && !next.starts_with(['|', '>'])
                    && !is_bullet_line(next)
                    && parse_atx_heading(next).is_none()
                    && fence_marker(next).is_none()
            })
            .any(|next| next.contains("-->"))
}

pub fn markdown_lines(content: &str) -> Vec<MarkdownLine> {
    let raw_lines: Vec<&str> = content.lines().collect();
    let mut fence = None;
    let mut comment = false;
    let mut paragraph = false;
    raw_lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let trimmed = line.trim_start();
            if let Some((marker, width)) = fence {
                if let Some((c, n)) = fence_marker(trimmed)
                    && c == marker
                    && n >= width
                    && trimmed[n..].trim().is_empty()
                {
                    fence = None;
                }
                return MarkdownLine::default();
            }
            let indented = line.starts_with("    ") || line.starts_with('\t');
            if !comment && let Some((marker, width)) = fence_marker(trimmed) {
                let is_list_fence = indented
                    && raw_lines[idx + 1..].iter().any(|later| {
                        let lt = later.trim_start();
                        fence_marker(lt).is_some_and(|(c, n)| {
                            c == marker && n >= width && lt[n..].trim().is_empty()
                        })
                    });
                if !indented || is_list_fence {
                    fence = Some((marker, width));
                    paragraph = false;
                    return MarkdownLine::default();
                }
            }
            if !comment && indented && !paragraph {
                return MarkdownLine::default();
            }
            let mut text = String::new();
            let mut annotation = None;
            let spans = inline_code_spans(line);
            let mut pos = 0;
            while pos < line.len() {
                if comment {
                    let Some(end) = line[pos..].find("-->") else {
                        break;
                    };
                    pos += end + 3;
                    comment = false;
                    continue;
                }
                let Some(start) = line[pos..]
                    .match_indices("<!--")
                    .map(|(start, _)| pos + start)
                    .find(|&start| !in_spans(start, &spans))
                else {
                    text.push_str(&line[pos..]);
                    break;
                };
                text.push_str(&line[pos..start]);
                // Mid-text, a comment must close in its own paragraph; otherwise GitHub shows `<!--` as text.
                if !only_container_markers(&line[..start])
                    && !line[start + 4..].contains("-->")
                    && !comment_closes_in_paragraph(line, &raw_lines[idx + 1..])
                {
                    text.push_str(&line[start..]);
                    break;
                }
                if let Some(end) = line[start + 4..].find("-->") {
                    let end = start + 4 + end + 3;
                    if line[..start].trim().is_empty() && line[end..].trim().is_empty() {
                        annotation = Some(line[start..end].to_owned());
                    }
                    pos = end;
                } else {
                    comment = true;
                    break;
                }
            }
            let visible = text.trim();
            paragraph = !visible.is_empty()
                && parse_atx_heading(visible).is_none()
                && !visible.starts_with(['|', '<'])
                && setext_level(visible).is_none();
            MarkdownLine { text, annotation }
        })
        .collect()
}

fn setext_level(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    if trimmed.starts_with('=') && trimmed.bytes().all(|c| c == b'=') {
        Some(1)
    } else if trimmed.starts_with('-') && trimmed.bytes().all(|c| c == b'-') {
        Some(2)
    } else {
        None
    }
}

fn extract_html_anchors(line: &str, out: &mut Vec<String>) {
    let spans = inline_code_spans(line);
    for (start, _) in line.match_indices('<') {
        if in_spans(start, &spans) {
            continue;
        }
        let Some(end) = line[start..].find('>') else {
            continue;
        };
        let tag = &line[start + 1..start + end];
        if !tag.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        extract_tag_anchors(tag, out);
    }
}

fn extract_tag_anchors(tag: &str, out: &mut Vec<String>) {
    let bytes = tag.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        if i == 0 || !bytes[i - 1].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let attr_len = if bytes
            .get(i..i + 2)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"id"))
        {
            2
        } else if bytes
            .get(i..i + 4)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"name"))
        {
            4
        } else {
            i += 1;
            continue;
        };
        let mut j = i + attr_len;
        while j < len && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= len || bytes[j] != b'=' {
            i += attr_len;
            continue;
        }
        j += 1;
        while j < len && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= len || !matches!(bytes[j], b'"' | b'\'') {
            i = j;
            continue;
        }
        let quote = bytes[j];
        let val_start = j + 1;
        if let Some(rel_end) = bytes[val_start..].iter().position(|&b| b == quote) {
            let val_end = val_start + rel_end;
            let val = tag[val_start..val_end].trim();
            if !val.is_empty() {
                out.push(val.to_string());
            }
            i = val_end + 1;
        } else {
            break;
        }
    }
}

fn is_bullet_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("- ") || trimmed.starts_with("* ")
}

fn is_wrapped_bullet_continuation(prev: &str, line: &str) -> bool {
    is_bullet_line(prev)
        && !prev.trim().contains("](")
        && (line.starts_with(' ') || line.starts_with('\t'))
        && !is_bullet_line(line)
        && line.trim().contains("](")
}

fn is_routing_line_at(visible: &[MarkdownLine], idx: usize) -> bool {
    let cur = &visible[idx].text;
    let trimmed = cur.trim();
    if trimmed.starts_with('|') {
        return true;
    }
    if is_bullet_line(cur) && trimmed.contains("](") {
        return true;
    }
    if is_bullet_line(cur)
        && let Some(next) = visible.get(idx + 1)
        && is_wrapped_bullet_continuation(cur, &next.text)
    {
        return true;
    }
    idx > 0 && is_wrapped_bullet_continuation(&visible[idx - 1].text, cur)
}

pub fn parse_doc_metrics(content: &str) -> DocMetrics {
    let full_bytes = content.len();
    let full_tokens = estimate_tokens(content);

    let lines: Vec<&str> = content.lines().collect();
    let overview_end = lines.len().min(OVERVIEW_LINE_BUDGET);
    let overview_tokens = estimate_tokens(&lines[..overview_end].join("\n"));

    let visible = markdown_lines(content);
    let mut routing_lines: Vec<&str> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if idx < overview_end || is_routing_line_at(&visible, idx) {
            routing_lines.push(*line);
        }
    }
    let routing_surface_tokens = estimate_tokens(&routing_lines.join("\n"))
        .min(full_tokens)
        .max(overview_tokens);

    let refs = reference_labels(&visible);
    let mut seen_slugs: HashMap<String, usize> = HashMap::new();
    let mut anchors: Vec<String> = Vec::new();
    let mut headings: Vec<(usize, usize, String)> = Vec::new();

    for (idx, row) in visible.iter().enumerate() {
        let line = &row.text;
        extract_html_anchors(line, &mut anchors);

        let heading = parse_atx_heading(line)
            .or_else(|| parse_list_item_heading(line))
            .or_else(|| {
                if line.starts_with("    ") || line.starts_with('\t') {
                    return None;
                }
                let title = line.trim();
                if title.is_empty()
                    || title.starts_with(['<', '|', '#', '>'])
                    || title.starts_with("- ")
                    || title.starts_with("* ")
                    || setext_level(title).is_some()
                {
                    return None;
                }
                let next = visible.get(idx + 1)?;
                if next.text.starts_with("    ") || next.text.starts_with('\t') {
                    return None;
                }
                setext_level(&next.text).map(|level| (level, title))
            });
        if let Some((level, title)) = heading {
            let (_, explicit_id) = strip_custom_heading_id(title);
            let base = explicit_id.unwrap_or_else(|| slug_with_references(title, &refs));
            let count = seen_slugs.entry(base.clone()).or_insert(0);
            let slug = if *count == 0 {
                base
            } else {
                format!("{base}-{}", *count)
            };
            *count += 1;
            if !slug.is_empty() {
                anchors.push(slug.clone());
                headings.push((idx, level, slug));
            }
        }
    }

    let mut section_tokens = BTreeMap::new();
    let mut section_lines = BTreeMap::new();
    for i in 0..headings.len() {
        let (start_line, level, ref slug) = headings[i];
        let mut end_line = lines.len();
        for &(next_line, next_level, _) in &headings[i + 1..] {
            if next_level <= level {
                end_line = next_line;
                break;
            }
        }
        let slice = lines[start_line..end_line].join("\n");
        let tok = estimate_tokens(&slice).max(1);
        section_tokens.insert(slug.clone(), tok);
        section_lines.insert(slug.clone(), start_line + 1..end_line + 1);
    }

    DocMetrics {
        full_bytes,
        full_tokens,
        overview_tokens,
        routing_surface_tokens,
        anchors,
        section_tokens,
        section_lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_triple_backticks_do_not_hide_later_headings() {
        let m = parse_doc_metrics("# A\n\n```{\"code\":404}```\n\n## B\n");
        assert_eq!(m.anchors, ["a", "b"]);
    }

    #[test]
    fn test_gfm_slug_duplicates_and_punctuation() {
        let doc = "# Title\n\n## Alpha & Beta\nline\n\n## Alpha & Beta\nline 2\n\n```md\n## Ignored Heading\n```\n";
        let m = parse_doc_metrics(doc);
        assert!(m.anchors.contains(&"title".to_string()));
        assert!(m.anchors.contains(&"alpha--beta".to_string()));
        assert!(m.anchors.contains(&"alpha--beta-1".to_string()));
        assert!(!m.anchors.contains(&"ignored-heading".to_string()));
    }

    #[test]
    fn markdown_headings_use_visible_labels_and_keep_source_locations() {
        let doc = "# Read the [source notes](docs/SOURCE.md#rights)\n\n\
                   Historic evidence\n-----------------\nActual text.\n\n\
                   <!--\n## Hidden\n-->\n\n    ## Literal\n\n\
                   `<a id=\"literal-id\"></a>`\n<a id=\"existing-id\"></a>\n";
        let metrics = parse_doc_metrics(doc);
        assert_eq!(
            metrics.anchors,
            ["read-the-source-notes", "historic-evidence", "existing-id"]
        );
        assert_eq!(metrics.section_lines["historic-evidence"].start, 3);
    }

    #[test]
    fn test_section_and_overview_tokens() {
        let mut lines = vec!["# Header".to_string(), "Intro line".to_string()];
        for i in 0..30 {
            lines.push(format!(
                "Body line {i} with enough words to count tokens reliably."
            ));
        }
        lines.push("## Sub".to_string());
        lines.push("Small sub section.".to_string());
        let doc = lines.join("\n");
        let m = parse_doc_metrics(&doc);
        assert!(m.overview_tokens < m.full_tokens);
        let sub_tokens = *m.section_tokens.get("sub").expect("sub section");
        assert!(sub_tokens < m.overview_tokens);
    }

    #[test]
    fn slugger_handles_entities_tags_custom_ids_marks_and_tabbed_code_comments() {
        let doc = "# Main\n\nIntro paragraph before code.\n\t```sh\n\t# Not a heading\n\techo hi\n\t```\n\n\
                   ## Item&nbsp;One<sup>1</sup> {#custom-one}\nBody.\n\n\
                   - ## List Item [#fuma-id]\n\n\
                   ## देवनागरी ไทย\n";
        let m = parse_doc_metrics(doc);
        assert!(m.anchors.contains(&"custom-one".to_string()));
        assert!(m.anchors.contains(&"fuma-id".to_string()));
        assert!(!m.anchors.contains(&"not-a-heading".to_string()));
        assert_eq!(gfm_slug("Item&nbsp;One<sup>1</sup>"), "itemone1");
        assert_eq!(gfm_slug("देवनागरी ไทย"), "देवनागरी-ไทย");
    }

    #[test]
    fn slugs_match_what_github_builds_from_the_rendered_heading() {
        for (heading, slug) in [
            (
                "\u{2328}\u{fe0f} Tool CLI \u{2014} Agent",
                "\u{fe0f}-tool-cli--agent",
            ),
            (r"WindowedList\<T\>", "windowedlistt"),
            (r"A \*star\* and \_under\_", "a-star-and-_under_"),
            (r"Lit \&amp; entity &amp; real", "lit-amp-entity--real"),
            (
                "<https://example.com/a> autolink",
                "httpsexamplecoma-autolink",
            ),
            ("![logo](x.png) Title", "-title"),
            ("[![badge](b.png)](u) Badged", "-badged"),
            ("x\u{b2} \u{bd} \u{216b} 7", "x--\u{217b}-7"),
            ("a\u{200d}b \u{203f} c", "ab-\u{203f}-c"),
            ("\u{24b6} \u{2603} e\u{947}", "\u{24d0}--e\u{947}"),
            (r"Foo \#", "foo-"),
            ("Closed ##", "closed"),
        ] {
            assert_eq!(gfm_slug(heading), slug, "{heading}");
        }
        let defined = parse_doc_metrics("## [ref text][r] here\n\n[r]: https://example.com\n");
        assert_eq!(defined.anchors, ["ref-text-here"]);
    }

    #[test]
    fn slugger_preserves_literal_tags_inside_inline_code_and_parses_case_insensitive_anchors() {
        assert_eq!(
            gfm_slug("Per-provider context length (`CONTEXT_LENGTH_<PROVIDER>`)"),
            "per-provider-context-length-context_length_provider"
        );
        let doc = "# Main\n\n<a ID = \"af-123\"></a>\n<a Name='LegacyAnchor'></a>\n";
        let m = parse_doc_metrics(doc);
        assert!(m.anchors.contains(&"af-123".to_string()));
        assert!(m.anchors.contains(&"LegacyAnchor".to_string()));
    }

    #[test]
    fn wrapped_two_line_bullet_routes_count_toward_routing_surface() {
        let mut lines = vec!["# Root".to_string()];
        for i in 0..OVERVIEW_LINE_BUDGET {
            lines.push(format!("Intro line {i}."));
        }
        lines.push("- **Authentication**".to_string());
        lines.push("  [Auth Guide](docs/auth.md)".to_string());
        let doc = lines.join("\n");
        let m = parse_doc_metrics(&doc);
        assert!(m.routing_surface_tokens > m.overview_tokens);
    }
}
