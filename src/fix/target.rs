//! What a target document says about itself: its title, its opening and the text a row is drafted from.

use super::*;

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

/// The opening of the first paragraph of prose: its first line and the lines that wrap it. A line that continues a
/// list item or table, or sits in a fence or comment, starts no paragraph.
pub(super) fn first_prose_summary(text: &str) -> Option<String> {
    let mut fenced = false;
    let mut in_comment = false;
    let mut starts_block = true;
    let mut lines = body_after_frontmatter(text).lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if in_comment || trimmed.starts_with("<!--") {
            in_comment = !trimmed.contains("-->");
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            starts_block = true;
            continue;
        }
        if fenced {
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
        let clean = first_sentence(&strip_md_links_and_code(&paragraph.join(" ")));
        if clean.chars().count() >= 4 {
            return Some(truncate_clean(&clean, 80));
        }
    }
    None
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
}

pub(super) fn drafted(repo_root: &Path, rel: &str) -> Drafted {
    let (label, question) = doc_label_and_question(repo_root, rel);
    let summary = fs::read_to_string(repo_root.join(rel))
        .ok()
        .and_then(|text| first_prose_summary(&text));
    Drafted {
        label,
        question,
        summary,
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
            let after = &text[at + mark.len()..];
            *mark == "。" || after.is_empty() || after.starts_with(' ')
        })
        .map_or(text.len(), |(at, mark)| at + mark.len());
    text[..end].trim().to_string()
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

    let Ok(text) = fs::read_to_string(repo_root.join(rel)) else {
        let q = match &parent_name {
            Some(parent) => format!("Working in {parent}: TODO summarize {fallback_label}"),
            None => format!("TODO summarize {fallback_label}"),
        };
        return (fallback_label, q);
    };

    let title = page_title(&text).or_else(|| frontmatter_title(&text));
    // Frontmatter `description` is where skills and agent guides say when to read them.
    if let Some(description) = frontmatter_description(&text) {
        let description = first_sentence(&strip_md_links_and_code(&description));
        if !description.is_empty() {
            return (title.unwrap_or(fallback_label), description);
        }
    }
    if let Some(title) = title {
        return (title.clone(), title);
    }

    let subject = after_signpost(&text);
    let question = first_prose_summary(subject.as_deref().unwrap_or(&text)).unwrap_or_else(|| {
        match &parent_name {
            Some(parent) => format!("Working in {parent}: TODO summarize {fallback_label}"),
            None => format!("TODO summarize {fallback_label}"),
        }
    });
    (fallback_label, question)
}
