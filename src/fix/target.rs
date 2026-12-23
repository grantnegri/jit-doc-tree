//! What a target document says about itself: its title, its opening and the text a row is drafted from.

use super::*;
use crate::tokens::Fences;

pub(super) fn frontmatter_lines(text: &str) -> Option<&str> {
    let stripped = text.strip_prefix("\u{feff}").unwrap_or(text);
    let rest = stripped
        .strip_prefix("---\n")
        .or_else(|| stripped.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---").or_else(|| rest.find("\r\n---"))?;
    Some(&rest[..end])
}

pub(super) fn frontmatter_title(text: &str) -> Option<String> {
    let fm = frontmatter_lines(text)?;
    for line in fm.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("title:") {
            let val = val.trim().trim_matches('"').trim_matches('\'').trim();
            let clean = strip_md_links_and_code(val);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

pub(super) fn is_generic_or_numeric_stem(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "readme"
            | "index"
            | "overview"
            | "changelog"
            | "contributing"
            | "pull_request_template"
            | "issue_template"
            | "license"
            | "code_of_conduct"
            | "security"
    ) || (!stem.is_empty()
        && stem
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '_' | 'v' | 'V')))
}

pub(super) fn truncate_clean(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", text[..idx].trim_end()),
        None => text.to_string(),
    }
}

pub(super) fn body_after_frontmatter(text: &str) -> &str {
    if let Some(fm) = frontmatter_lines(text) {
        let after_fm = fm.as_ptr() as usize - text.as_ptr() as usize + fm.len();
        text.get(after_fm..)
            .and_then(|s| s.split_once("---"))
            .map_or(text, |(_, tail)| tail)
    } else {
        text
    }
}

/// Words that head a line about the document itself, not about its subject.
const HEADER_KEYS: [&str; 20] = [
    "as of",
    "audience",
    "author",
    "authors",
    "branch",
    "commit",
    "created",
    "date",
    "issue",
    "last reviewed",
    "last updated",
    "last verified",
    "owner",
    "owners",
    "pr",
    "reviewed",
    "status",
    "tracking issue",
    "updated",
    "version",
];

/// The key and value of a line such as `Status: Ready`. A key is a few words, and never says when to read the page.
fn key_value(text: &str) -> Option<(String, &str)> {
    let (key, value) = text.split_once(':')?;
    let key = key.trim_matches(['*', '_', ' ']).to_lowercase();
    let value = value
        .strip_prefix(['*', '_'])
        .map_or(value, |rest| rest.trim_start_matches(['*', '_']));
    let words = key.split_whitespace().count();
    // A line that goes on in small letters is the rest of a sentence.
    let opens = !text.trim_start().starts_with(|c: char| c.is_lowercase())
        || HEADER_KEYS.contains(&key.as_str());
    let says_when = ["when", "read when", "use when", "use this when"]
        .iter()
        .any(|start| key == *start || key.starts_with(&format!("{start} ")));
    (opens
        && (1..=4).contains(&words)
        && value.starts_with(' ')
        && !value.trim().is_empty()
        && !says_when
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || " -_/&".contains(c)))
    .then(|| (key, value.trim()))
}

/// Whether a value is a fact and no sentence: a date, a version, a name or two.
fn is_bare_value(value: &str) -> bool {
    let first = value.split_whitespace().next().unwrap_or("");
    let dated = first.len() >= 10
        && first.char_indices().take(10).all(|(i, c)| match i {
            4 | 7 => c == '-',
            _ => c.is_ascii_digit(),
        });
    value.split_whitespace().count() <= if dated { 6 } else { 3 }
}

/// A paragraph, given line by line, without the `Key: value` lines and sentences it opens with.
fn without_header(paragraph: &[&str]) -> String {
    let plain = |line: &str| strip_md_links_and_code(line.trim_end_matches(['\\', ' ']));
    let mut start = 0;
    while let Some(line) = paragraph.get(start) {
        let line = plain(line);
        let Some((key, value)) = key_value(&line) else {
            break;
        };
        let next = paragraph.get(start + 1).map(|next| plain(next));
        // A sentence that wraps goes on in small letters, or runs to the full width.
        let ends = match &next {
            None => !value.ends_with(['.', '?', '!', '。', ',']),
            Some(next) => {
                key_value(next).is_some()
                    || !next.starts_with(|c: char| c.is_lowercase()) && line.chars().count() < 60
            }
        };
        if !(ends
            && (HEADER_KEYS.contains(&key.as_str()) || next.is_some() || is_bare_value(value)))
        {
            break;
        }
        start += 1;
    }
    let mut text = plain(&paragraph[start..].join(" "));
    loop {
        let sentence = first_sentence(&text);
        let header = key_value(&sentence).is_some_and(|(key, value)| {
            HEADER_KEYS.contains(&key.as_str()) || is_bare_value(value)
        });
        if !header {
            return text;
        }
        text = text[sentence.len()..].trim_start().to_string();
    }
}

/// The opening of the first paragraph of prose: its first line and the lines that wrap it. A line that continues a
/// list item or table, or sits in a fence or comment, starts no paragraph.
pub(super) fn first_prose_summary(text: &str) -> Option<String> {
    let mut fences = Fences::default();
    let mut in_comment = false;
    let mut starts_block = true;
    let mut lines = body_after_frontmatter(text).lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if !fences.is_open() && (in_comment || trimmed.starts_with("<!--")) {
            in_comment = !trimmed.contains("-->");
            continue;
        }
        if fences.hold(trimmed) {
            starts_block = true;
            continue;
        }
        let opens = starts_block;
        // A heading, a rule and a line of HTML end their block, as a blank line does.
        starts_block = trimmed.is_empty() || trimmed.starts_with(['#', '<']) || trimmed == "---";
        if starts_block || !opens || !is_prose(trimmed) {
            continue;
        }
        let mut paragraph = vec![trimmed];
        paragraph.extend(
            lines
                .clone()
                .map(str::trim)
                .take_while(|next| is_prose(next)),
        );
        let clean = first_sentence(&without_header(&paragraph));
        if introduces_a_list(&clean) {
            // Empty, so that the author writes it: the title would only say again what the link says.
            return Some(String::new());
        }
        if clean.chars().count() >= 4 {
            return Some(truncate_clean(&clean, 80));
        }
    }
    None
}

/// Whether `sentence` only leads to a list or a log, "The board includes the following merges: #1, #2" or "Covered here:".
/// It says nothing about the page, and neither does the first entry behind it.
fn introduces_a_list(sentence: &str) -> bool {
    sentence.ends_with([':', '：'])
        || sentence.split_once(": ").is_some_and(|(lead, _)| {
            lead.split(|c: char| !c.is_alphanumeric())
                .any(|word| matches!(word, "following" | "follows"))
        })
}

/// A line of running text: not a list item, table row, heading, fence, HTML or rule.
pub(super) fn is_prose(trimmed: &str) -> bool {
    let number = trimmed.trim_start_matches(|c: char| c.is_ascii_digit());
    !(trimmed.is_empty()
        || trimmed == "---"
        || trimmed.starts_with(['#', '|', '<', '>'])
        || trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
        || ["- ", "* ", "+ "]
            .iter()
            .any(|bullet| trimmed.starts_with(bullet))
        || (number.len() < trimmed.len() && number.starts_with(". ")))
}

pub(super) struct Drafted {
    pub(super) label: String,
    pub(super) question: String,
    pub(super) summary: Option<String>,
    pub(super) about: String,
}

pub(super) fn drafted(repo_root: &Path, rel: &str) -> Drafted {
    let (label, question) = doc_label_and_question(repo_root, rel);
    let text = fs::read_to_string(repo_root.join(rel)).ok();
    Drafted {
        label,
        question,
        summary: text.as_deref().and_then(first_prose_summary),
        about: text.as_deref().map(about).unwrap_or_default(),
    }
}

/// The text after a signpost: an opening section headed by a question whose every paragraph links to another site,
/// such as "Looking for the docs?". It says where else to go, not what this page is. `None` for any other opening.
pub(super) fn after_signpost(text: &str) -> Option<String> {
    let lines = markdown_lines(body_after_frontmatter(text));
    let mut headings = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| parse_atx_heading(&line.text).map(|(_, title)| (i, title)));
    let (start, title) = headings.next()?;
    let end = headings.next().map_or(lines.len(), |(i, _)| i);
    let paragraphs: Vec<String> = lines[start + 1..end]
        .split(|line| line.text.trim().is_empty())
        .map(|block| {
            let text: Vec<&str> = block.iter().map(|line| line.text.trim()).collect();
            text.join(" ")
        })
        // A badge row is decoration, not a paragraph.
        .filter(|block| {
            !block.is_empty() && !block.starts_with(['<', '!']) && !block.starts_with("[![")
        })
        .collect();
    let elsewhere = title.ends_with('?')
        && !paragraphs.is_empty()
        && paragraphs.iter().all(|block| block.contains("://"));
    elsewhere.then(|| {
        lines[end..]
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Pictographs, dingbats and the joiners and selectors that build them.
pub(super) fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D)
}

/// `text` up to the end of its first sentence.
pub(super) fn first_sentence(text: &str) -> String {
    let end = text
        .match_indices(['.', '?', '!', '。'])
        .find(|(at, mark)| {
            let before = &text[..*at];
            let after = &text[at + mark.len()..];
            *mark == "。"
                || after.is_empty()
                || after.starts_with(' ')
                    && !after.trim_start().starts_with(|c: char| c.is_lowercase())
                    && !["e.g", "i.e", "vs", "cf"].iter().any(|abbreviation| {
                        before
                            .strip_suffix(abbreviation)
                            .is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric()))
                    })
        })
        .map_or(text.len(), |(at, mark)| at + mark.len());
    text[..end].trim().to_string()
}

fn sentences(text: &str) -> Vec<String> {
    let mut rest = text.trim();
    let mut out = Vec::new();
    while !rest.is_empty() {
        let sentence = first_sentence(rest);
        rest = rest[sentence.len()..].trim_start();
        out.push(sentence);
    }
    out
}

/// `sentence` when it tells a reader when to open its page: "Read this before…", "Use when…", "When to read: …".
fn trigger(sentence: &str) -> Option<String> {
    let text = sentence
        .trim_start_matches(['>', '*', '_', ' '])
        .replace("**", "");
    let lower = text.to_ascii_lowercase();
    for label in ["when to read", "when to use", "read when", "use when"] {
        if let Some(rest) = lower.strip_prefix(label)
            && rest.starts_with(':')
        {
            let rest = text[label.len() + 1..].trim();
            return (!rest.is_empty()).then(|| rest.to_string());
        }
    }
    let opens = [
        "read this",
        "read it ",
        "read before ",
        "read when ",
        "use this",
        "use it ",
        "use when ",
        "use whenever ",
        "use for ",
        "use before ",
        "use after ",
        "use if ",
        "load this",
        "consult this",
        "open this",
        "start here",
        "this skill should be used",
    ];
    // "Read this first." names no occasion.
    let occasion = [" when", " before ", " after ", " if ", " to ", " for "];
    (opens.iter().any(|open| lower.starts_with(open))
        && (occasion.iter().any(|word| lower.contains(word))
            || lower.starts_with("use when")
            || lower.starts_with("read when")))
    .then_some(text)
}

/// What the page itself says about when to read it: its frontmatter, its opening, or a "When to use" section. A title
/// says what a page is, which is another thing, so it is never offered as a question.
fn when_to_read(text: &str) -> Option<String> {
    if let Some(description) = frontmatter_description(text) {
        let all = sentences(&strip_md_links_and_code(&description));
        let stated = all.iter().find_map(|sentence| trigger(sentence));
        // A skill or agent definition names itself, and its description is what a client matches a task against.
        let definition = frontmatter_lines(text)
            .is_some_and(|fm| fm.lines().any(|line| line.starts_with("name:")));
        if definition {
            let first = all.first()?;
            let conditional = [" when ", " before ", " after "]
                .iter()
                .any(|word| first.contains(word));
            return if conditional {
                Some(first.clone())
            } else {
                stated.or_else(|| Some(first.clone()))
            };
        }
        if stated.is_some() {
            return stated;
        }
    }
    let mut heading_says_when = false;
    let mut opening = true;
    for (heading, paragraph) in blocks(text) {
        if let Some((level, title)) = heading {
            opening &= level == 1;
            let title = title.to_ascii_lowercase();
            heading_says_when = ["when to use", "when to read"]
                .iter()
                .any(|words| title.starts_with(words));
            continue;
        }
        if !(opening || heading_says_when) {
            continue;
        }
        let all = sentences(&without_header(&paragraph.lines().collect::<Vec<_>>()));
        if let Some(stated) = all.iter().find_map(|sentence| trigger(sentence)) {
            return Some(stated);
        }
        if heading_says_when {
            return all.into_iter().next();
        }
    }
    None
}

/// A heading with its level, or nothing for a paragraph of prose.
type Block = (Option<(usize, String)>, String);

/// The headings and paragraphs of prose of a page, in order. A paragraph keeps its line breaks.
fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut starts_block = true;
    let mut skipping = false;
    let lines = markdown_lines(body_after_frontmatter(text));
    for line in &lines {
        let trimmed = line.text.trim();
        let heading = parse_atx_heading(trimmed);
        if trimmed.is_empty() || heading.is_some() {
            if !paragraph.is_empty() {
                out.push((None, paragraph.join("\n")));
                paragraph.clear();
            }
            starts_block = true;
            skipping = false;
            if let Some((level, title)) = heading {
                out.push((Some((level, title.to_string())), String::new()));
            }
            continue;
        }
        // A quote carries notices as often as it carries "read this when", so its marker is dropped and kept in play.
        let prose = trimmed.trim_start_matches(['>', ' ']);
        if starts_block {
            skipping = !is_prose(prose);
        }
        starts_block = false;
        if !skipping {
            paragraph.push(prose);
        }
    }
    if !paragraph.is_empty() {
        out.push((None, paragraph.join("\n")));
    }
    out
}

/// A header block such as "Status: Ready" or "Last reviewed: 2026-04-28", which is no sentence about the page.
fn is_metadata(paragraph: &str) -> bool {
    !paragraph.contains('\n')
        && !paragraph.ends_with(['.', '?', '!', '。'])
        && paragraph
            .split_once(": ")
            .is_some_and(|(key, _)| key.split_whitespace().count() <= 3)
}

/// What an author needs to see of a target to say when to read it, without opening it.
/// A row of links, such as a language switcher, or a spacer: it says nothing about the page.
fn is_furniture(paragraph: &str) -> bool {
    let menu = paragraph.contains("](")
        && paragraph.contains(['|', '·', '•'])
        && !paragraph.ends_with(['.', '?', '!', '。']);
    let spacer = paragraph
        .split_whitespace()
        .all(|word| word.starts_with('&') && word.ends_with(';'));
    menu || spacer
}

fn about(text: &str) -> String {
    let subject = after_signpost(text);
    let subject = subject.as_deref().unwrap_or(text);
    let blocks = blocks(subject);
    let mut out = Vec::new();
    let described = frontmatter_description(text).map(|d| first_sentence(&d));
    let opening = described.or_else(|| {
        blocks
            .iter()
            .find(|(heading, paragraph)| {
                heading.is_none()
                    && !paragraph.starts_with(['[', '!'])
                    && !is_metadata(paragraph)
                    && !without_header(&paragraph.lines().collect::<Vec<_>>()).is_empty()
                    && !is_furniture(paragraph)
            })
            .map(|(_, paragraph)| {
                first_sentence(&without_header(&paragraph.lines().collect::<Vec<_>>()))
            })
    });
    if let Some(opening) = opening {
        out.push(format!("says: {opening}"));
    }
    // The sections of the shallowest level below the title.
    let level = blocks
        .iter()
        .filter_map(|(heading, _)| heading.as_ref().map(|(level, _)| *level))
        .filter(|&level| level > 1)
        .min();
    let sections: Vec<String> = blocks
        .iter()
        .filter_map(|(heading, _)| heading.as_ref())
        .filter(|(found, _)| Some(*found) == level)
        .map(|(_, title)| strip_md_links_and_code(title))
        .collect();
    if !sections.is_empty() {
        out.push(format!("sections: {}", sections.join("; ")));
    }
    out.join("\n")
}

/// The level-1 heading that titles the page: the first heading in it. A later `#` heading, such as a closing
/// `# License`, names a section.
pub(super) fn page_title(text: &str) -> Option<String> {
    if after_signpost(text).is_some() {
        return None;
    }
    let first = markdown_lines(body_after_frontmatter(text))
        .into_iter()
        .find_map(|line| {
            parse_atx_heading(&line.text).map(|(level, title)| (level, title.to_string()))
        })?;
    let (1, title) = first else {
        return None;
    };
    // An emoji, written out or as a shortcode, is decoration.
    let plain: String = strip_md_links_and_code(&title)
        .chars()
        .filter(|&c| !is_emoji(c))
        .collect();
    let words = plain
        .split_whitespace()
        .filter(|word| !(word.len() > 2 && word.starts_with(':') && word.ends_with(':')))
        .collect::<Vec<_>>()
        .join(" ");
    (!words.is_empty()).then_some(words)
}

pub(super) fn doc_label_and_question(repo_root: &Path, rel: &str) -> (String, String) {
    let stem = Path::new(rel)
        .file_stem()
        .map(|s| s.to_string_lossy().replace(['-', '_'], " "))
        .unwrap_or_else(|| rel.to_string());
    let parent_name = Path::new(rel)
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty() && s != ".");
    let fallback_label = if is_generic_or_numeric_stem(&stem.replace(' ', "_")) {
        match &parent_name {
            Some(parent) => format!("{parent}: {stem}"),
            None => stem.clone(),
        }
    } else {
        stem.clone()
    };
    let text = fs::read_to_string(repo_root.join(rel)).unwrap_or_default();
    let title = page_title(&text).or_else(|| frontmatter_title(&text));
    (
        title.unwrap_or(fallback_label),
        when_to_read(&text).unwrap_or_default(),
    )
}
