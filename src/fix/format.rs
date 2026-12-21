//! Writing entries into an existing router in the format that router already uses: a row in the route table whose rows
//! share the target's folder (padded like its neighbors when the table is aligned), an entry in a bullet-list index, or,
//! when the file has neither, a new section at the end.

use super::{DRAFT_LINK_COMMENT, DRAFT_MARKER, RouteInsertion};
use crate::parser::{already_linked_span, is_table_separator, route_columns};
use crate::tokens::{fence_marker, inline_code_spans, parse_atx_heading};

/// Whether `trimmed` opens, continues or closes a code fence, keeping track of the fence that is open.
fn in_fence(fence: &mut Option<(char, usize)>, trimmed: &str) -> bool {
    let Some((marker, width)) = *fence else {
        *fence = fence_marker(trimmed);
        return fence.is_some();
    };
    if let Some((c, n)) = fence_marker(trimmed)
        && c == marker
        && n >= width
        && trimmed[n..].trim().is_empty()
    {
        *fence = None;
    }
    true
}

/// The line ending that `text` uses.
fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Lines a tool owns between its `BEGIN`/`END` (or `name:start`/`name:end`) comments, and where an unclosed block starts.
/// Delimiters inside code fences are examples. A prose `<!-- Begin … -->` closed by an `End` comment is managed, but an
/// unclosed one is prose; only a structured opener (`BEGIN:`, `START:`, `:begin`, `:start`) owns text to the end.
fn managed_lines(lines: &[&str]) -> (Vec<bool>, Option<usize>) {
    let mut managed = vec![false; lines.len()];
    let mut open = None;
    let mut structured = false;
    let mut fence: Option<(char, usize)> = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if in_fence(&mut fence, trimmed) {
            managed[index] = open.is_some();
            continue;
        }
        if let Some(comment) = trimmed.strip_prefix("<!--") {
            let comment = comment.trim_start().to_ascii_lowercase();
            let leads = |word: &str| {
                comment
                    .strip_prefix(word)
                    .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
            };
            if leads("end") || comment.contains(":end") {
                managed[index] = open.is_some();
                open = None;
                continue;
            }
            let marked = comment.starts_with("begin:")
                || comment.starts_with("start:")
                || comment.contains(":start")
                || comment.contains(":begin");
            if open.is_none() && (marked || leads("begin")) {
                open = Some(index);
                structured = marked;
            }
        }
        managed[index] = open.is_some();
    }
    if let Some(start) = open
        && !structured
    {
        managed[start..].fill(false);
        open = None;
    }
    (managed, open)
}

/// Lines that are code, comments or tool-owned text, where no route may be added.
fn skipped_lines(lines: &[&str]) -> (Vec<bool>, Option<usize>) {
    let (mut skip, unclosed) = managed_lines(lines);
    let mut fence: Option<(char, usize)> = None;
    let mut comment = false;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if comment {
            skip[index] = true;
            comment = !trimmed.contains("-->");
        } else if in_fence(&mut fence, trimmed) {
            skip[index] = true;
        } else if trimmed.starts_with("<!--") && !trimmed.contains("-->") {
            skip[index] = true;
            comment = true;
        }
    }
    (skip, unclosed)
}

pub(super) fn editable_line(text: &str, line: usize) -> bool {
    !skipped_lines(&text.lines().collect::<Vec<_>>()).0[line - 1]
}

/// Terminal columns that `text` takes, counting wide characters twice as Prettier does when it aligns a table.
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| match c as u32 {
            0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF => 2,
            0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
            _ => 1,
        })
        .sum()
}

/// Cells of a table row, with escaped pipes and pipes inside code spans kept in their cell.
fn split_cells(line: &str) -> Vec<String> {
    let text = line.trim();
    let text = text.strip_prefix('|').unwrap_or(text);
    let spans = inline_code_spans(text);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        let inside_code = spans.iter().any(|&(s, e)| at >= s && at < e);
        if c == '|' && !escaped && !inside_code {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    if !current.trim().is_empty() {
        cells.push(current.trim().to_string());
    }
    cells
}

/// The other code spans in the table column that holds the span `named` on `line`, or that lead the items of its
/// list, as `(line, text)`, including the rest of that cell. Nothing for running text.
pub(super) fn column_spans(lines: &[&str], line: usize, named: &str) -> Vec<(usize, String)> {
    let at = line - 1;
    let in_table = |i: usize| lines[i].trim_start().starts_with('|');
    if !in_table(at) {
        return list_spans(lines, at, named);
    }
    let spans_of = |cell: &str| -> Vec<String> {
        inline_code_spans(cell)
            .into_iter()
            .map(|(start, end)| cell[start..end].trim_matches(['`', ' ']).to_string())
            .collect()
    };
    let Some(column) = split_cells(lines[at])
        .iter()
        .position(|cell| spans_of(cell).iter().any(|span| span == named))
    else {
        return Vec::new();
    };
    let first = (0..at)
        .rev()
        .take_while(|&i| in_table(i))
        .last()
        .unwrap_or(at);
    (first..lines.len())
        .take_while(|&i| in_table(i))
        .flat_map(|i| {
            split_cells(lines[i])
                .get(column)
                .map(|cell| spans_of(cell))
                .unwrap_or_default()
                .into_iter()
                .map(move |span| (i + 1, span))
        })
        .collect()
}

/// The code span that leads the item on `line`, when it is a list item that starts with one.
fn leading_span(line: &str) -> Option<String> {
    let (_, item) = top_bullet(line.trim_start())?;
    let item = item.trim_start_matches(['*', '_', ' ']);
    let &(start, end) = inline_code_spans(item).first()?;
    (start == 0).then(|| item[start..end].trim_matches(['`', ' ']).to_string())
}

fn list_spans(lines: &[&str], at: usize, named: &str) -> Vec<(usize, String)> {
    if leading_span(lines[at]).as_deref() != Some(named) {
        return Vec::new();
    }
    let indent = |line: &str| line.len() - line.trim_start().len();
    // Items of one list: same indentation, with only deeper continuation lines and blank lines between them.
    let same_list = |i: &usize| {
        let line = lines[*i];
        line.trim().is_empty()
            || indent(line) > indent(lines[at])
            || indent(line) == indent(lines[at]) && top_bullet(line.trim_start()).is_some()
    };
    let before = (0..at).rev().take_while(same_list);
    let after = (at + 1..lines.len()).take_while(same_list);
    before
        .chain(after)
        .filter(|&i| indent(lines[i]) == indent(lines[at]))
        .filter_map(|i| leading_span(lines[i]).map(|span| (i + 1, span)))
        .collect()
}

/// Local link targets of a line, without anchors, as written.
fn link_targets(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        let mut depth = 1usize;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let raw = rest[..end].trim();
        let raw = raw.strip_prefix('<').map_or(raw, |inner| {
            inner.split_once('>').map_or(inner, |(target, _)| target)
        });
        let target = raw.split_whitespace().next().unwrap_or("");
        let target = target.split('#').next().unwrap_or("");
        if !target.is_empty() && !target.contains("://") && !target.starts_with("mailto:") {
            out.push(percent_decode(target));
        }
        rest = &rest[end.min(rest.len())..];
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The repo-relative path that `target` names from a file in `router_dir`.
fn resolve(router_dir: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        router_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn segments(folder: &str) -> Vec<&str> {
    folder.split('/').filter(|s| !s.is_empty()).collect()
}

fn common_segments(a: &str, b: &str) -> usize {
    segments(a)
        .iter()
        .zip(segments(b))
        .take_while(|(x, y)| **x == *y)
        .count()
}

#[derive(Debug, Clone)]
enum ListStyle {
    /// `- [Title](path) - description`
    LinkFirst {
        bullet: char,
        separator: Option<String>,
    },
    /// `- Question: [Title](path)`
    LabelFirst { bullet: char, separator: String },
}

#[derive(Debug, Clone)]
enum Kind {
    Table {
        header: usize,
        columns: (usize, usize),
        /// A table that lists paths in its first column and describes each in another, which is not read as routes.
        paths: bool,
    },
    List(ListStyle),
}

#[derive(Debug, Clone)]
struct Container {
    kind: Kind,
    /// Last line of the table or list, inclusive.
    end: usize,
    /// Folder of each document a row links.
    folders: Vec<String>,
    /// A table with a header and no rows yet.
    empty: bool,
    /// The section `fix` itself opens for rows that fit nowhere else.
    own_section: bool,
}

const NEW_SECTION: &str = "## More routes";

/// Whether the last text before `start` is the heading of the section `fix` opens.
fn under_new_section(lines: &[&str], start: usize) -> bool {
    lines[..start]
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        == Some(NEW_SECTION)
}

fn top_bullet(line: &str) -> Option<(char, &str)> {
    let mut chars = line.chars();
    let bullet = chars.next().filter(|c| matches!(c, '-' | '*' | '+'))?;
    let rest = line[1..].strip_prefix(' ')?;
    (!rest.trim().is_empty() && !rest.trim().chars().all(|c| c == bullet)).then_some((bullet, rest))
}

fn separator_after_link(item: &str) -> Option<String> {
    let close = item.find("](")?;
    let after = &item[close..];
    let end = after.find(')')? + 1;
    let tail = &after[end..];
    for separator in [" - ", " — ", " – ", ": ", " : ", " -- "] {
        if let Some(text) = tail.strip_prefix(separator)
            && !text.trim().is_empty()
        {
            return Some(separator.to_string());
        }
    }
    None
}

fn list_style(items: &[&str], bullet: char) -> ListStyle {
    let link_first: Vec<&&str> = items.iter().filter(|i| i.starts_with('[')).collect();
    if link_first.len() * 2 >= items.len() {
        let described = link_first
            .iter()
            .filter(|item| separator_after_link(item).is_some())
            .count();
        let separator = (described * 2 >= link_first.len())
            .then(|| {
                link_first
                    .iter()
                    .find_map(|item| separator_after_link(item))
            })
            .flatten();
        return ListStyle::LinkFirst { bullet, separator };
    }
    let separator = items
        .iter()
        .find_map(|item| {
            let before = item.split("](").next()?.rsplit_once('[')?.0.trim_end();
            Some(if before.ends_with(':') {
                ": ".to_string()
            } else if before.ends_with(['-', '—', '–']) {
                " — ".to_string()
            } else {
                " ".to_string()
            })
        })
        .unwrap_or_else(|| ": ".to_string());
    ListStyle::LabelFirst { bullet, separator }
}

fn navigation_list_context(lines: &[&str]) -> bool {
    let Some(previous) = lines
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
    else {
        return true;
    };
    if parse_atx_heading(previous).is_some_and(|(level, _)| level == 1) {
        return true;
    }
    let label = parse_atx_heading(previous)
        .map(|(_, title)| title)
        .or_else(|| previous.strip_suffix(':'));
    label.is_some_and(|label| {
        let label = label.to_ascii_lowercase();
        let mut words = label
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty());
        words.any(|word| {
            matches!(
                word,
                "contents"
                    | "docs"
                    | "documentation"
                    | "guides"
                    | "index"
                    | "links"
                    | "read"
                    | "reading"
                    | "routes"
            )
        })
    })
}

/// A list suitable for new rows consists of items that each are a document link, or a question followed by one,
/// rather than prose bullets that merely cite something. A contextual lead-in has to identify a navigation list.
fn is_navigation_list(items: &[&str], before: &[&str]) -> bool {
    !items.is_empty()
        && navigation_list_context(before)
        && items.iter().all(|&item| {
            let targets = link_targets(item);
            let is_doc = |target: &String| target.to_ascii_lowercase().ends_with(".md");
            // An entry that leads with its link may cite further documents in its description.
            if item.starts_with('[') {
                return targets.first().is_some_and(is_doc)
                    && (targets.len() == 1 || separator_after_link(item).is_some());
            }
            if !matches!(targets.as_slice(), [target] if is_doc(target)) {
                return false;
            }
            item.split_once('[')
                .is_some_and(|(label, _)| label.trim_end().ends_with([':', '-', '—', '–']))
        })
}

fn find_containers(lines: &[&str], skip: &[bool], router_dir: &str) -> Vec<Container> {
    // Links to code or assets say nothing about where documents are listed.
    let folders_of = |text: &str| -> Vec<String> {
        link_targets(text)
            .iter()
            .filter(|target| {
                let lower = target.to_ascii_lowercase();
                lower.ends_with(".md") || lower.ends_with(".mdx") || lower.ends_with('/')
            })
            .filter_map(|target| resolve(router_dir, target))
            .map(|path| folder_of(&path).to_string())
            .collect()
    };
    let mut out = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if skip[index] {
            index += 1;
            continue;
        }
        if index + 1 < lines.len()
            && !skip[index + 1]
            && let Some(columns) = route_columns(lines[index])
            && is_table_separator(lines[index + 1].trim_start())
        {
            let mut end = index + 1;
            let cell_count = split_cells(lines[index]).len();
            while end + 1 < lines.len()
                && !skip[end + 1]
                && lines[end + 1].contains('|')
                && split_cells(lines[end + 1]).len() == cell_count
                && parse_atx_heading(lines[end + 1]).is_none()
            {
                end += 1;
            }
            let folders = (index + 2..=end)
                .filter_map(|row| split_cells(lines[row]).into_iter().nth(columns.1))
                .flat_map(|destination| folders_of(&destination))
                .collect();
            out.push(Container {
                kind: Kind::Table {
                    header: index,
                    columns,
                    paths: false,
                },
                end,
                folders,
                empty: end == index + 1,
                own_section: under_new_section(lines, index),
            });
            index = end + 1;
            continue;
        }
        if index + 1 < lines.len()
            && lines[index].trim_start().starts_with('|')
            && is_table_separator(lines[index + 1].trim_start())
        {
            let end = table_end(lines, index);
            if let Some(folders) = path_table_folders(&lines[index + 2..=end], router_dir) {
                out.push(Container {
                    kind: Kind::Table {
                        header: index,
                        columns: (1, 0),
                        paths: true,
                    },
                    end,
                    folders,
                    empty: false,
                    own_section: false,
                });
            }
            index = end + 1;
            continue;
        }
        if let Some((bullet, _)) = top_bullet(lines[index]) {
            let mut end = index;
            let mut items: Vec<&str> = Vec::new();
            let mut next = index;
            while next < lines.len() && !skip[next] {
                if let Some((_, rest)) = top_bullet(lines[next]) {
                    items.push(rest);
                    end = next;
                } else if lines[next].trim().is_empty() {
                    let upcoming = lines[next + 1..]
                        .iter()
                        .position(|l| !l.trim().is_empty())
                        .map(|offset| lines[next + 1 + offset]);
                    if !upcoming.is_some_and(|l| top_bullet(l).is_some() || l.starts_with("  ")) {
                        break;
                    }
                } else if lines[next].starts_with(' ') || lines[next].starts_with('\t') {
                    end = next;
                } else {
                    break;
                }
                next += 1;
            }
            if is_navigation_list(&items, &lines[..index]) {
                let folders = (index..=end)
                    .flat_map(|row| folders_of(lines[row]))
                    .collect();
                out.push(Container {
                    kind: Kind::List(list_style(&items, bullet)),
                    end,
                    folders,
                    empty: false,
                    own_section: under_new_section(lines, index),
                });
            }
            index = end + 1;
            continue;
        }
        index += 1;
    }
    out
}

/// The last line of the table whose header is at `header`.
fn table_end(lines: &[&str], header: usize) -> usize {
    let mut end = header + 1;
    while lines
        .get(end + 1)
        .is_some_and(|line| line.trim_start().starts_with('|'))
    {
        end += 1;
    }
    end
}

/// The folders of the documents a path table lists, when the first cell of every row names a document or folder in
/// code. Such a table is a folder's own file listing; a map of titled links is left as it is.
fn path_table_folders(rows: &[&str], router_dir: &str) -> Option<Vec<String>> {
    let mut folders = Vec::new();
    for row in rows {
        let first = split_cells(row).into_iter().next()?;
        let spans = inline_code_spans(&first);
        let named: Vec<&str> = spans
            .iter()
            .map(|&(start, end)| first[start..end].trim_matches(['`', ' ']))
            .collect();
        if named.is_empty() || !named.iter().all(|n| n.ends_with('/') || n.ends_with(".md")) {
            return None;
        }
        folders.extend(
            named
                .iter()
                .filter_map(|n| resolve(router_dir, n))
                .map(|path| folder_of(&path).to_string()),
        );
    }
    (!folders.is_empty()).then_some(folders)
}

/// How closely the rows of a container sit to `target_folder`: rows in the same folder, then the longest shared path.
fn closeness(container: &Container, target_folder: &str) -> (usize, usize) {
    let same = container
        .folders
        .iter()
        .filter(|folder| folder.as_str() == target_folder)
        .count();
    let shared = container
        .folders
        .iter()
        .map(|folder| common_segments(folder, target_folder))
        .max()
        .unwrap_or(0);
    (same, shared)
}

/// The container to write `insertion` into, or None for a new section. Related rows share the
/// target's folder or a folder path deeper than the router's own. With none related, the file's one
/// route table or navigation list takes the row, as does the section `fix` opened earlier. A file
/// with several has no way to choose between them, and a table that links no document is not one.
fn choose_container(
    containers: &[Container],
    router_dir: &str,
    insertion: &RouteInsertion,
) -> Option<usize> {
    let folder = folder_of(&insertion.target);
    let floor = segments(router_dir).len();
    let best = containers
        .iter()
        .enumerate()
        .map(|(i, c)| (closeness(c, folder), std::cmp::Reverse(i)))
        .max();
    match best {
        Some(((same, shared), std::cmp::Reverse(i))) if same > 0 || shared > floor => Some(i),
        _ => {
            // A path table takes only its own folder's documents.
            let usable: Vec<usize> = (0..containers.len())
                .filter(|&i| !matches!(containers[i].kind, Kind::Table { paths: true, .. }))
                .filter(|&i| containers[i].empty || !containers[i].folders.is_empty())
                .collect();
            match usable.as_slice() {
                [only] => Some(*only),
                _ => usable.into_iter().find(|&i| containers[i].own_section),
            }
        }
    }
}

/// Whether every row of a table takes the same width, as a formatter leaves it.
fn is_padded(table: &[&str]) -> bool {
    table
        .windows(2)
        .all(|pair| display_width(pair[0].trim_end()) == display_width(pair[1].trim_end()))
}

/// Whether some table in the file is padded to common column widths and no more are compact. A compact table whose
/// header happens to be as wide as its separator counts for one, not for the whole file.
fn pads_tables(lines: &[&str], skip: &[bool]) -> bool {
    let (mut padded, mut compact) = (0, 0);
    let mut index = 0;
    while index + 1 < lines.len() {
        if !skip[index]
            && lines[index].trim_start().starts_with('|')
            && is_table_separator(lines[index + 1].trim_start())
        {
            let end = table_end(lines, index);
            if is_padded(&lines[index..=end]) {
                padded += 1;
            } else {
                compact += 1;
            }
            index = end;
        }
        index += 1;
    }
    padded > 0 && padded >= compact
}

fn is_description_header(header: &str) -> bool {
    let lower = header.to_ascii_lowercase();
    [
        "description",
        "summary",
        "note",
        "purpose",
        "about",
        "detail",
        "what",
        "why",
        "contents",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

pub(super) fn escape_cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// The question as written in the router: marked as a draft unless it came from an existing route.
pub(super) fn question_text(insertion: &RouteInsertion) -> String {
    if insertion.draft {
        format!("{DRAFT_MARKER}{}", insertion.question)
            .trim_end()
            .to_string()
    } else {
        insertion.question.clone()
    }
}

fn link_text(insertion: &RouteInsertion) -> String {
    format!(
        "[{}]({}){}",
        escape_cell(&insertion.label),
        insertion.link_target(),
        if insertion.draft {
            ""
        } else {
            DRAFT_LINK_COMMENT
        },
    )
}

fn table_row_cells(
    header_cells: &[String],
    columns: (usize, usize),
    paths: bool,
    insertion: &RouteInsertion,
) -> Vec<String> {
    (0..header_cells.len())
        .map(|index| {
            if index == columns.0 && paths {
                let summary = insertion.summary.as_deref().unwrap_or(&insertion.label);
                escape_cell(&format!("{DRAFT_MARKER}{summary}"))
            } else if index == columns.0 {
                escape_cell(&question_text(insertion))
            } else if index == columns.1 && paths {
                let path = insertion.link_target();
                format!("[`{}`]({path})", escape_cell(&path))
            } else if index == columns.1 {
                link_text(insertion)
            } else if is_description_header(&header_cells[index]) {
                let summary = insertion.summary.as_deref().unwrap_or(&insertion.label);
                escape_cell(&format!("{DRAFT_MARKER}{summary}"))
            } else {
                escape_cell(&format!("{DRAFT_MARKER}{}", header_cells[index]))
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

fn pad(text: &str, width: usize, align: Align) -> String {
    let gap = width.saturating_sub(display_width(text));
    match align {
        Align::Left => format!("{text}{}", " ".repeat(gap)),
        Align::Right => format!("{}{text}", " ".repeat(gap)),
        Align::Center => format!("{}{text}{}", " ".repeat(gap / 2), " ".repeat(gap - gap / 2)),
    }
}

/// The table's lines with the new rows, padded to common column widths when the table is already aligned. The flag
/// says whether the lines replace the table or follow it.
fn table_edit(
    lines: &[&str],
    header: usize,
    end: usize,
    columns: (usize, usize),
    paths: bool,
    rows: &[&RouteInsertion],
) -> (bool, Vec<String>) {
    let header_cells = split_cells(lines[header]);
    let new_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| table_row_cells(&header_cells, columns, paths, row))
        .collect();
    let table = &lines[header..=end];
    match is_padded(table)
        .then(|| padded_table(table, &new_rows))
        .flatten()
    {
        Some(rebuilt) => (true, rebuilt),
        None => (
            false,
            new_rows
                .iter()
                .map(|cells| format!("| {} |", cells.join(" | ")))
                .collect(),
        ),
    }
}

/// `table` and `new_rows` rendered with common column widths, or None when a row has another number of cells.
fn padded_table(table: &[&str], new_rows: &[Vec<String>]) -> Option<Vec<String>> {
    let parsed: Vec<Vec<String>> = table.iter().map(|l| split_cells(l)).collect();
    let columns = parsed.first()?.len();
    if parsed.iter().any(|cells| cells.len() != columns) {
        return None;
    }
    let alignment: Vec<Align> = parsed[1]
        .iter()
        .map(|cell| match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        })
        .collect();
    let mut body: Vec<&Vec<String>> = vec![&parsed[0]];
    body.extend(parsed.iter().skip(2));
    body.extend(new_rows.iter());
    let widths: Vec<usize> = (0..columns)
        .map(|col| {
            body.iter()
                .map(|cells| display_width(&cells[col]))
                .max()
                .unwrap_or(3)
                .max(3)
        })
        .collect();
    let indent: String = table[0].chars().take_while(|c| c.is_whitespace()).collect();
    let render = |cells: &[String]| {
        let padded: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(col, cell)| pad(cell, widths[col], alignment[col]))
            .collect();
        format!("{indent}| {} |", padded.join(" | "))
    };
    let separator: Vec<String> = (0..columns)
        .map(|col| {
            let dashes = widths[col];
            match alignment[col] {
                Align::Left if parsed[1][col].starts_with(':') => {
                    format!(":{}", "-".repeat(dashes - 1))
                }
                Align::Left => "-".repeat(dashes),
                Align::Right => format!("{}:", "-".repeat(dashes - 1)),
                Align::Center => format!(":{}:", "-".repeat(dashes - 2)),
            }
        })
        .collect();
    let mut out = vec![render(&parsed[0])];
    out.push(format!("{indent}| {} |", separator.join(" | ")));
    out.extend(parsed.iter().skip(2).map(|cells| render(cells)));
    out.extend(new_rows.iter().map(|cells| render(cells)));
    Some(out)
}

/// `after`, an edit of `before` that keeps its lines, with every table that was padded and has changed padded again.
pub(super) fn realign_tables(before: &str, after: &str) -> String {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    if old.len() != new.len() {
        return after.to_string();
    }
    let mut out: Vec<String> = new.iter().map(|line| (*line).to_string()).collect();
    let mut index = 0;
    while index + 1 < old.len() {
        if old[index].trim_start().starts_with('|')
            && is_table_separator(old[index + 1].trim_start())
        {
            let end = table_end(&old, index);
            if old[index..=end] != new[index..=end]
                && is_padded(&old[index..=end])
                && let Some(rebuilt) = padded_table(&new[index..=end], &[])
            {
                out.splice(index..=end, rebuilt);
            }
            index = end;
        }
        index += 1;
    }
    let newline = newline_of(after);
    let mut text = out.join(newline);
    if after.ends_with('\n') {
        text.push_str(newline);
    }
    text
}

fn list_entry(style: &ListStyle, insertion: &RouteInsertion) -> String {
    let link = format!("[{}]({})", insertion.label, insertion.link_target());
    match style {
        ListStyle::LinkFirst { bullet, separator } => match separator {
            Some(separator) => {
                let summary = insertion.summary.as_deref().unwrap_or(&insertion.label);
                format!("{bullet} {link}{separator}{DRAFT_MARKER}{summary}")
            }
            None => format!("{bullet} {link}{DRAFT_LINK_COMMENT}"),
        },
        ListStyle::LabelFirst { bullet, separator } => {
            let marker = if insertion.draft {
                ""
            } else {
                DRAFT_LINK_COMMENT
            };
            let question = question_text(insertion);
            // With nothing to say yet, a separator such as ": " would double the marker's colon.
            let separator = if insertion.question.is_empty() {
                " "
            } else {
                separator
            };
            format!("{bullet} {question}{separator}{link}{marker}")
        }
    }
}

/// Whether `original` has a table or list that `row` joins.
pub(super) fn has_place(original: &str, router: &str, row: &RouteInsertion) -> bool {
    let lines: Vec<&str> = original.lines().collect();
    let router_dir = folder_of(router);
    let containers = find_containers(&lines, &skipped_lines(&lines).0, router_dir);
    choose_container(&containers, router_dir, row).is_some()
}

/// The text with `rows` added to the routes it already holds, or to a new section at its end.
pub(super) fn insert_rows(original: &str, router: &str, rows: &[&RouteInsertion]) -> String {
    let newline = newline_of(original);
    let lines: Vec<&str> = original.lines().collect();
    let (skip, unclosed) = skipped_lines(&lines);
    let router_dir = folder_of(router);
    let containers = find_containers(&lines, &skip, router_dir);
    let mut per_container: Vec<Vec<&RouteInsertion>> = vec![Vec::new(); containers.len()];
    let mut fresh: Vec<&RouteInsertion> = Vec::new();
    for row in rows {
        match choose_container(&containers, router_dir, row) {
            Some(i) => per_container[i].push(row),
            None => fresh.push(row),
        }
    }

    // (first line replaced, one past the last, replacement)
    let mut edits: Vec<(usize, usize, Vec<String>)> = Vec::new();
    for (container, added) in containers.iter().zip(&per_container) {
        if added.is_empty() {
            continue;
        }
        match &container.kind {
            Kind::Table {
                header,
                columns,
                paths,
            } => {
                let (rebuilt_whole, rebuilt) =
                    table_edit(&lines, *header, container.end, *columns, *paths, added);
                if rebuilt_whole {
                    edits.push((*header, container.end + 1, rebuilt));
                } else {
                    edits.push((container.end + 1, container.end + 1, rebuilt));
                }
            }
            Kind::List(style) => {
                let entries = added.iter().map(|row| list_entry(style, row)).collect();
                edits.push((container.end + 1, container.end + 1, entries));
            }
        }
    }

    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
    let mut tool_block: Vec<String> = Vec::new();
    if !fresh.is_empty() {
        let split = unclosed.unwrap_or(out.len());
        tool_block = out.split_off(split);
    }
    edits.sort_by_key(|edit| std::cmp::Reverse((edit.0, edit.1)));
    for (start, end, replacement) in edits {
        if start <= out.len() {
            out.splice(start..end.min(out.len()), replacement);
        }
    }
    if !fresh.is_empty() {
        if out.last().is_some_and(|l| !l.trim().is_empty()) || unclosed.is_none() {
            out.push(String::new());
        }
        out.push(NEW_SECTION.to_string());
        out.push(String::new());
        let lists_only =
            !containers.is_empty() && containers.iter().all(|c| matches!(c.kind, Kind::List(_)));
        if lists_only {
            let style = ListStyle::LabelFirst {
                bullet: '-',
                separator: ": ".to_string(),
            };
            out.extend(fresh.iter().map(|row| list_entry(&style, row)));
        } else if pads_tables(&lines, &skip) {
            // Header and separator of equal width, so the table is read as padded and built that way.
            let empty = ["| Question | Read first |", "| -------- | ---------- |"];
            out.extend(table_edit(&empty, 0, 1, (0, 1), false, &fresh).1);
        } else {
            out.push("| Question | Read first |".to_string());
            out.push("| --- | --- |".to_string());
            for row in &fresh {
                out.push(format!(
                    "| {} | {} |",
                    escape_cell(&question_text(row)),
                    link_text(row)
                ));
            }
        }
        if !tool_block.is_empty() {
            out.push(String::new());
            out.extend(tool_block);
        }
    }
    let mut text = out.join(newline);
    text.push_str(newline);
    text
}

/// `line` of `original` with the code span `named` turned into a link to `link`, or None when that line holds no
/// bare span by that name.
pub(super) fn link_in_place(
    original: &str,
    line: usize,
    named: &str,
    link: &str,
) -> Option<String> {
    let newline = newline_of(original);
    let mut lines: Vec<String> = original.lines().map(str::to_string).collect();
    let text = lines.get(line.checked_sub(1)?)?.clone();
    if !editable_line(original, line) {
        return None;
    }
    for (start, end) in inline_code_spans(&text) {
        if text[start..end].trim_matches(['`', ' ']) != named {
            continue;
        }
        if already_linked_span(&text, start, end) {
            continue;
        }
        lines[line - 1] = format!(
            "{}[{}]({link}){DRAFT_LINK_COMMENT}{}",
            &text[..start],
            &text[start..end],
            &text[end..]
        );
        let mut out = lines.join(newline);
        if original.ends_with('\n') {
            out.push_str(newline);
        }
        return Some(out);
    }
    None
}
