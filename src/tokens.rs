//! Deterministic token estimator and Markdown section/anchor analyzer.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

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

fn is_unicode_mark(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0300..=0x036F // Combining Diacritical Marks
        | 0x0591..=0x05BD
        | 0x05BF
        | 0x05C1..=0x05C2
        | 0x05C4..=0x05C5
        | 0x05C7
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED
        | 0x0900..=0x0903 // Devanagari signs
        | 0x093A..=0x093C
        | 0x093E..=0x094F
        | 0x0951..=0x0957
        | 0x0962..=0x0963
        | 0x0981..=0x0983 // Bengali signs
        | 0x09BC
        | 0x09BE..=0x09C4
        | 0x09C7..=0x09C8
        | 0x09CB..=0x09CD
        | 0x09D7
        | 0x09E2..=0x09E3
        | 0x0A01..=0x0A03 // Gurmukhi/Gujarati/Oriya/Tamil/Telugu/Kannada/Malayalam marks
        | 0x0A3C..=0x0A4D
        | 0x0A70..=0x0A71
        | 0x0A81..=0x0A83
        | 0x0ABC..=0x0ACD
        | 0x0AE2..=0x0AE3
        | 0x0B01..=0x0B03
        | 0x0B3C..=0x0B4D
        | 0x0B82
        | 0x0BBE..=0x0BCD
        | 0x0BD7
        | 0x0C00..=0x0C04
        | 0x0C3E..=0x0C56
        | 0x0C62..=0x0C63
        | 0x0C81..=0x0C83
        | 0x0CBC..=0x0CD6
        | 0x0CE2..=0x0CE3
        | 0x0D00..=0x0D03
        | 0x0D3E..=0x0D4D
        | 0x0D57
        | 0x0D62..=0x0D63
        | 0x0E31 // Thai marks
        | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E
        | 0x0EB1 // Lao marks
        | 0x0EB4..=0x0EBC
        | 0x0EC8..=0x0ECD
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20FF
        | 0xFE20..=0xFE2F
    )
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
        "nbsp" => Some(' '),
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

fn decode_html_entities_and_strip_tags(s: &str) -> String {
    let mut no_tags = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        no_tags.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let is_tag = after.starts_with('/')
            || after.starts_with('!')
            || after.starts_with(|c: char| c.is_ascii_alphabetic());
        if is_tag && let Some(close) = after.find('>') {
            rest = &after[close + 1..];
        } else {
            no_tags.push('<');
            rest = after;
        }
    }
    no_tags.push_str(rest);

    let mut decoded = String::with_capacity(no_tags.len());
    let mut cur = no_tags.as_str();
    while let Some(amp) = cur.find('&') {
        decoded.push_str(&cur[..amp]);
        let after = &cur[amp + 1..];
        if let Some(semi) = after.find(';')
            && semi > 0
            && semi <= 12
            && !after[..semi].contains(char::is_whitespace)
            && let Some(ch) = decode_html_entity(&after[..semi])
        {
            decoded.push(ch);
            cur = &after[semi + 1..];
            continue;
        }
        decoded.push('&');
        cur = after;
    }
    decoded.push_str(cur);
    decoded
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

/// Generate a GFM-compatible heading anchor slug.
pub fn gfm_slug(heading: &str) -> String {
    let (clean_heading, _) = strip_custom_heading_id(heading);
    let rendered = decode_html_entities_and_strip_tags(&strip_md_links_and_code(clean_heading));
    let trimmed = rendered.trim().trim_end_matches('#').trim();
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        for lc in ch.to_lowercase() {
            if lc.is_alphanumeric() || is_unicode_mark(lc) || lc == '_' || lc == '-' {
                out.push(lc);
            } else if lc == ' ' || lc == '\t' {
                out.push('-');
            }
        }
    }
    out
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

fn extract_tag_anchors(line: &str, out: &mut Vec<String>) {
    for attr in [" id=\"", " id='", " name=\"", " name='"] {
        let quote = attr.as_bytes()[attr.len() - 1] as char;
        let mut rest = line;
        while let Some(pos) = rest.find(attr) {
            let after = &rest[pos + attr.len()..];
            if let Some(end) = after.find(quote) {
                let val = after[..end].trim();
                if !val.is_empty() {
                    out.push(val.to_string());
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
}

fn is_routing_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with('|') {
        return true;
    }
    if (trimmed.starts_with("- ") || trimmed.starts_with("* ")) && trimmed.contains("](") {
        return true;
    }
    false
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
        if idx < overview_end || is_routing_line(&visible[idx].text) {
            routing_lines.push(*line);
        }
    }
    let routing_surface_tokens = estimate_tokens(&routing_lines.join("\n"))
        .min(full_tokens)
        .max(overview_tokens);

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
            let base = explicit_id.unwrap_or_else(|| gfm_slug(title));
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
        assert_eq!(gfm_slug("Item&nbsp;One<sup>1</sup>"), "item-one1");
        assert_eq!(gfm_slug("देवनागरी ไทย"), "देवनागरी-ไทย");
    }
}
