//! What the documents say, statement by statement: an inventory before a reorganization, and a check after it that each
//! earlier statement is still present, or that a ledger says where it went or why it was dropped.
//!
//! A statement is one sentence, table row or code line. Two statements are the same when they differ only in the
//! case of their prose, spacing, Markdown emphasis or local relative link targets. In code, case counts. Deleting a link, changing an external URL or rewording a
//! statement requires a ledger line.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use crate::links::link_destination;
use crate::tokens::Fences;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub doc: String,
    pub line: usize,
    pub heading: String,
    pub text: String,
    /// Inside a code fence: accounted for, but not compared between documents.
    pub code: bool,
    key: String,
    /// The key in lower case throughout, for comparing words.
    folded: String,
}

impl Statement {
    /// Stable across moves and edits elsewhere: FNV-1a of the normalized text.
    pub fn id(&self) -> String {
        fingerprint(&self.key)
    }

    /// The names it puts in code spans, in lower case.
    pub(crate) fn names(&self) -> BTreeSet<String> {
        let spans = code_span_pairs(&without_link_targets(&self.text));
        let names = spans.into_iter().map(|(lower, _)| lower);
        names
            .filter(|name| name.chars().any(char::is_alphanumeric))
            .collect()
    }

    /// Its words of three letters or more, in lower case.
    pub(crate) fn words(&self) -> BTreeSet<&str> {
        self.folded
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| word.chars().count() > 2)
            .collect()
    }
}

/// FNV-1a, as ten hexadecimal digits.
pub(crate) fn fingerprint(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{:010x}", hash >> 24)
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
        // `[=](const int x)` is code in prose, not a link.
        if !target_raw.is_empty() && link_destination(target_raw).is_none() {
            out.push_str(&rest[..mid + 2]);
            rest = &rest[mid + 2..];
            continue;
        }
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
    link_destination(target_raw).unwrap_or("")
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

/// Lower case, except in code spans: `YouTubeEmbed` and `YoutubeEmbed` are two names.
fn normalize(text: &str) -> String {
    let text = normalize_links(text);
    let mut folded = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end) in crate::tokens::inline_code_spans(&text) {
        folded.push_str(&text[at..start].to_lowercase());
        folded.push_str(&text[start..end]);
        at = end;
    }
    folded.push_str(&text[at..].to_lowercase());
    plain(&folded)
}

/// Without emphasis, code marks and closing punctuation, in the case it was written in.
fn plain(text: &str) -> String {
    let plain: String = text.chars().filter(|c| !matches!(c, '`' | '*')).collect();
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', ';', ':', ','])
        .to_string()
}

fn normalize_for_plain_local_links(text: &str) -> String {
    let unwrapped = rewrite_links(text, |is_image, label, target_raw, out| {
        if is_image {
            out.push_str("![");
            out.push_str(label);
            out.push_str("](<link>)");
            return;
        }
        let clean = clean_link_target(target_raw);
        if crate::parser::has_external_scheme(clean) {
            out.push('[');
            out.push_str(label);
            out.push_str("](");
            out.push_str(clean);
            out.push(')');
        } else {
            out.push_str(label);
        }
    });
    normalize(&unwrapped)
}

fn ends_with_abbreviation(chunk: &str) -> bool {
    const ABBREVS: &[&str] = &[
        "e.g.", "i.e.", "etc.", "vs.", "cf.", "fig.", "no.", "dr.", "mr.", "ms.",
    ];
    ABBREVS.iter().any(|abbr| {
        if chunk.len() < abbr.len() {
            return false;
        }
        let split_at = chunk.len() - abbr.len();
        chunk.is_char_boundary(split_at)
            && chunk[split_at..].eq_ignore_ascii_case(abbr)
            && chunk[..split_at]
                .chars()
                .next_back()
                .is_none_or(|prev| !prev.is_alphanumeric())
    })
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
            && (*end != '.' || !ends_with_abbreviation(&text[start..*space_at]))
        {
            out.push(text[start..*space_at].trim());
            start = *space_at;
        }
    }
    out.push(text[start..].trim());
    out
}

/// Whether text reads as a requirement: the RFC 2119 keywords and the imperatives that pull-request templates and
/// style guides use. An agent-chosen heuristic: comments and headings without one are not statements, so a
/// table-of-contents marker or a title may change without a ledger line.
fn states_a_rule(text: &str) -> bool {
    const WORDS: &[&str] = &[
        "must",
        "shall",
        "should",
        "required",
        "require",
        "requires",
        "never",
        "always",
        "forbidden",
        "prohibited",
        "mandatory",
        "avoid",
        "ensure",
        "please",
        "remember",
        "don't",
    ];
    const PHRASES: &[&str] = &["do not", "make sure", "not allowed"];
    let lower = text.to_lowercase();
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .any(|word| WORDS.contains(&word))
        || PHRASES.iter().any(|phrase| lower.contains(phrase))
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
            let key = if code {
                plain(&normalize_links(text))
            } else {
                normalize(text)
            };
            if key.chars().any(char::is_alphanumeric) {
                self.out.push(Statement {
                    doc: self.doc.to_string(),
                    line,
                    heading: self.heading.clone(),
                    text: text.to_string(),
                    code,
                    folded: key.to_lowercase(),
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
    let mut fences = Fences::default();
    let mut in_comment = false;
    let mut comment: Option<(usize, String)> = None;
    for (index, raw) in lines.iter().enumerate() {
        let number = index + 1;
        let line = raw.trim_start().trim_start_matches("> ").trim_end();
        if fences.is_open() {
            fences.hold(line);
            if fences.is_open() {
                reader.push(number, line.trim(), true);
            }
            continue;
        }
        if in_comment || line.starts_with("<!--") {
            reader.close();
            let (_, raw) = comment.get_or_insert_with(|| (number, String::new()));
            if !raw.is_empty() {
                raw.push(' ');
            }
            raw.push_str(line);
            in_comment = !line.contains("-->");
            if !in_comment && let Some((start, raw)) = comment.take() {
                let body = raw.trim_start_matches("<!--");
                let body = body.split("-->").next().unwrap_or("").trim();
                if !body.starts_with("jit") && states_a_rule(body) {
                    for sentence in sentences(body) {
                        reader.push(start, sentence, false);
                    }
                }
            }
            continue;
        }
        if fences.hold(line) || line.is_empty() || line == ">" {
            reader.close();
        } else if line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            reader.close();
            reader.heading = line.trim_start_matches('#').trim().to_string();
            if states_a_rule(&reader.heading) {
                let heading = reader.heading.clone();
                reader.push(number, &heading, false);
            }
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

/// Words separated by single spaces, without the `\` that continues a command on the next line.
fn unbroken(text: &str) -> String {
    text.split_whitespace()
        .filter(|word| *word != "\\")
        .collect::<Vec<_>>()
        .join(" ")
}

fn code_span_pairs(text: &str) -> Vec<(String, String)> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|span| {
            let display = unbroken(span);
            (!display.is_empty()).then(|| (display.to_lowercase(), display))
        })
        .collect()
}

/// The parts of a statement that a rewording must carry over: code spans, external URLs, and anything with a digit in it.
fn specifics(statement: &Statement) -> BTreeMap<String, String> {
    let text = without_link_targets(&statement.text);
    let outside_code: String = text.split('`').step_by(2).collect::<Vec<_>>().join(" ");
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (key, display) in code_span_pairs(&text) {
        out.entry(key).or_insert(display);
    }
    for raw_word in
        outside_code.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '|' | '"'))
    {
        let word = raw_word.trim_matches(|c: char| !c.is_alphanumeric());
        if word.bytes().any(|b| b.is_ascii_digit()) {
            out.entry(word.to_lowercase())
                .or_insert_with(|| word.to_string());
        }
    }
    let _ = rewrite_links(&statement.text, |_, _, target_raw, _| {
        let clean = clean_link_target(target_raw);
        if crate::parser::has_external_scheme(clean) {
            out.entry(clean.to_lowercase())
                .or_insert_with(|| clean.to_string());
        }
    });
    out
}

/// A code span that says something by itself: not punctuation, and not one plain lowercase word such as a branch
/// or tool name (`main`, `git`, `npm`).
fn names_something(span: &str) -> bool {
    span.chars().any(char::is_alphanumeric) && !(span.chars().all(|c| c.is_ascii_lowercase()))
}

/// Every statement with its ID, then what more than one document repeats or names. Of the names, only those in an
/// instruction file (`is_instruction_file`) or stated differently in each document are listed, unless `all_names`.
pub fn render_inventory(
    docs: &BTreeMap<String, String>,
    is_instruction_file: impl Fn(&str) -> bool,
    all_names: bool,
) -> String {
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
    out.push_str("statements by document:\n");
    for (doc, text) in docs {
        let _ = writeln!(out, "    {:>5} {doc}", statements(doc, text).len());
    }
    let mut repeated: BTreeMap<&str, Vec<&Statement>> = BTreeMap::new();
    type Mentions<'a> = (String, BTreeSet<&'a str>, BTreeSet<&'a str>);
    let mut named: BTreeMap<String, Mentions> = BTreeMap::new();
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
        for (lower, display) in code_span_pairs(&statement.text) {
            let (_, docs, keys) = named
                .entry(lower)
                .or_insert_with(|| (display, BTreeSet::new(), BTreeSet::new()));
            docs.insert(&statement.doc);
            keys.insert(&statement.key);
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
    named.retain(|_, (_, docs, _)| docs.len() > 1);
    let (mut meaningless, mut identical) = (0usize, 0usize);
    let mut listed = Vec::new();
    for (display, docs, keys) in named.into_values() {
        if !all_names && !names_something(&display) {
            meaningless += 1;
        } else if !all_names && keys.len() < 2 && !docs.iter().any(|doc| is_instruction_file(doc)) {
            identical += 1;
        } else {
            listed.push((display, docs));
        }
    }
    let _ = write!(
        out,
        "\nnamed in more than one document (compare what each says): {}\n",
        listed.len()
    );
    for (span, docs) in listed {
        let _ = writeln!(
            out,
            "    `{span}` ({})",
            docs.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    if meaningless + identical > 0 {
        let _ = writeln!(
            out,
            "left out: {meaningless} names with no meaning alone (punctuation, one lowercase word), {identical} stated identically outside instruction files (listed above under repeated); `--all-names` lists every one\n"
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

fn take_unused_index<K: Ord>(
    index_map: &mut BTreeMap<K, VecDeque<usize>>,
    key: &K,
    used: &mut [bool],
) -> Option<usize> {
    let queue = index_map.get_mut(key)?;
    while let Some(idx) = queue.pop_front() {
        if !used[idx] {
            used[idx] = true;
            return Some(idx);
        }
    }
    None
}

/// The repository paths and anchors a statement's local links name.
fn local_targets(statement: &Statement) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let _ = rewrite_links(&statement.text, |is_image, _, target_raw, _| {
        let target = clean_link_target(target_raw);
        if is_image || target.is_empty() || crate::parser::has_external_scheme(target) {
            return;
        }
        if target.starts_with('#') {
            out.insert(target.to_string());
            return;
        }
        let mut parts: Vec<&str> = if target.starts_with('/') {
            Vec::new()
        } else {
            statement
                .doc
                .split('/')
                .rev()
                .skip(1)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        };
        for part in target.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        out.insert(parts.join("/"));
    });
    out
}

/// A link that follows its document to a new folder keeps its file name and anchor.
fn followed_a_move(old: &str, new: &str, after: &BTreeMap<String, String>) -> bool {
    let path = old.split('#').next().unwrap_or(old);
    path.ends_with(".md")
        && !after.contains_key(path)
        && old.rsplit('/').next() == new.rsplit('/').next()
}

/// The folder whose tasks load a file by itself, as a function of the file's path.
type ScopeOf<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;

/// What agents load without a link, and what a link route from the startup file reaches.
pub struct Startup<'a> {
    /// The folder whose tasks load a file's instructions by themselves (`""` for every task), or `None` when no
    /// client loads the file without a link.
    pub scope: ScopeOf<'a>,
    /// Whether a link route from the startup file reaches the document.
    pub routed: Box<dyn Fn(&str) -> bool + 'a>,
}

impl Startup<'_> {
    /// No file loads by itself and nothing is routed.
    pub fn none() -> Startup<'static> {
        Startup {
            scope: Box::new(|_| None),
            routed: Box::new(|_| false),
        }
    }
}

/// Instructions loaded in folder `new` reach every task that folder `old` serves.
fn covers(new: &str, old: &str) -> bool {
    new.is_empty() || old == new || old.starts_with(&format!("{new}/"))
}

/// A local link whose label is the path it names, such as a code span turned into a link, reads as the path.
fn unwrap_path_links(text: &str) -> String {
    rewrite_links(text, |is_image, label, target_raw, out| {
        let target = clean_link_target(target_raw);
        let target = target.split('#').next().unwrap_or("");
        let target = target.trim_start_matches("./");
        let shown = label.trim().trim_matches('`').trim_start_matches("./");
        let path_like = |path: &str| {
            !path.is_empty() && !path.contains(char::is_whitespace) && path.contains(['.', '/'])
        };
        let same = path_like(target)
            && path_like(shown)
            && (shown.ends_with(target) || target.ends_with(shown));
        if !is_image && same && !crate::parser::has_external_scheme(target) {
            out.push_str(label);
        } else {
            if is_image {
                out.push('!');
            }
            let _ = write!(out, "[{label}]({target_raw})");
        }
    })
}

/// Statements that share one ID, in the order they first appear.
fn by_id(indices: &[usize], statements: &[Statement]) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for &idx in indices {
        let id = statements[idx].id();
        match groups.iter_mut().find(|(known, _)| *known == id) {
            Some((_, found)) => found.push(idx),
            None => groups.push((id, vec![idx])),
        }
    }
    groups
}

/// Account for every statement of `before` in `after`. `read` returns the text of any current repository file.
/// Returns the report and whether everything is accounted for.
/// `startup` names the files agents load without a link and the documents a route from them reaches; it reports rules
/// that left startup. A statement that was repeated and still stands in another document needs no ledger line.
pub fn check_preserved(
    startup: &Startup,
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    ledger: &str,
    read: impl Fn(&str) -> Option<String>,
) -> Result<(String, bool), String> {
    let ledger = parse_ledger(ledger)?;
    let before_all = all_statements(before);
    let after_all = all_statements(after);
    let mut after_by_doc: BTreeMap<(String, String), VecDeque<usize>> = BTreeMap::new();
    let mut after_any: BTreeMap<String, VecDeque<usize>> = BTreeMap::new();
    let mut docs_by_key: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (idx, statement) in after_all.iter().enumerate() {
        after_by_doc
            .entry((statement.doc.clone(), statement.key.clone()))
            .or_default()
            .push_back(idx);
        after_any
            .entry(statement.key.clone())
            .or_default()
            .push_back(idx);
        docs_by_key
            .entry(&statement.key)
            .or_default()
            .insert(&statement.doc);
    }

    let mut after_used = vec![false; after_all.len()];
    let mut matched: Vec<Option<usize>> = vec![None; before_all.len()];
    for (idx, statement) in before_all.iter().enumerate() {
        let doc_key = (statement.doc.clone(), statement.key.clone());
        matched[idx] = take_unused_index(&mut after_by_doc, &doc_key, &mut after_used);
    }
    for (idx, statement) in before_all.iter().enumerate() {
        if matched[idx].is_none() {
            matched[idx] = take_unused_index(&mut after_any, &statement.key, &mut after_used);
        }
    }
    // A name that only gained or lost its code marks still says the same.
    let mut after_exact: BTreeMap<String, VecDeque<usize>> = BTreeMap::new();
    for (idx, statement) in after_all.iter().enumerate() {
        if !after_used[idx] {
            after_exact
                .entry(plain(&normalize_links(&statement.text)))
                .or_default()
                .push_back(idx);
        }
    }
    for (idx, statement) in before_all.iter().enumerate() {
        if matched[idx].is_none() {
            let key = plain(&normalize_links(&statement.text));
            matched[idx] = take_unused_index(&mut after_exact, &key, &mut after_used);
        }
    }
    let mut after_unwrapped: BTreeMap<String, VecDeque<usize>> = BTreeMap::new();
    let mut after_path_links: BTreeMap<String, VecDeque<usize>> = BTreeMap::new();
    for (idx, statement) in after_all.iter().enumerate() {
        if !after_used[idx] {
            after_unwrapped
                .entry(normalize_for_plain_local_links(&statement.text))
                .or_default()
                .push_back(idx);
            after_path_links
                .entry(normalize(&unwrap_path_links(&statement.text)))
                .or_default()
                .push_back(idx);
        }
    }
    for (idx, statement) in before_all.iter().enumerate() {
        if matched[idx].is_none() && !statement.text.contains("](") {
            matched[idx] = take_unused_index(&mut after_unwrapped, &statement.key, &mut after_used);
        }
    }
    for (idx, statement) in before_all.iter().enumerate() {
        if matched[idx].is_none() {
            let key = normalize(&unwrap_path_links(&statement.text));
            matched[idx] = take_unused_index(&mut after_path_links, &key, &mut after_used);
        }
    }
    let kept = matched.iter().flatten().count();
    // A rule still loaded at startup keeps its place when its words became a local link.
    let startup_keys: Vec<(String, String)> = after_all
        .iter()
        .filter_map(|s| (startup.scope)(&s.doc).map(|scope| (scope, s)))
        .flat_map(|(scope, s)| {
            [
                (scope.clone(), s.key.clone()),
                (scope, normalize_for_plain_local_links(&s.text)),
            ]
        })
        .collect();
    let (mut relinked, mut left_startup, mut left_routed) = (Vec::new(), Vec::new(), 0usize);
    let mut check_startup =
        |old: &Statement, still_covered: bool, routed_elsewhere: bool, destination: &str| {
            let Some(old_scope) = (!old.code).then(|| (startup.scope)(&old.doc)).flatten() else {
                return;
            };
            let still_loaded = still_covered
                || startup_keys
                    .iter()
                    .any(|(scope, key)| *key == old.key && covers(scope, &old_scope));
            if still_loaded {
                return;
            }
            if routed_elsewhere {
                left_routed += 1;
            } else {
                left_startup.push(format!(
                    "{}:{} -> {destination} {}",
                    old.doc, old.line, old.text
                ));
            }
        };
    for (old, new) in before_all
        .iter()
        .zip(&matched)
        .filter_map(|(old, to)| to.map(|to| (old, &after_all[to])))
    {
        let place = format!("{}:{} -> {}:{}", old.doc, old.line, new.doc, new.line);
        let (was, now) = (local_targets(old), local_targets(new));
        let gone: Vec<_> = was
            .difference(&now)
            .filter(|w| !now.iter().any(|n| followed_a_move(w, n, after)))
            .cloned()
            .collect();
        let added: Vec<_> = now.difference(&was).cloned().collect();
        // A code span that became a link names its target now: say so, as the words did not change.
        let linked_a_code_span = was.is_empty() && !added.is_empty() && old.text.contains('`');
        if !gone.is_empty() || linked_a_code_span {
            let was = if gone.is_empty() {
                "(no link)".to_string()
            } else {
                gone.join("`, `")
            };
            relinked.push(format!("{place} `{was}` -> `{}`", added.join("`, `")));
        }
        let still_covered = (!old.code)
            .then(|| (startup.scope)(&old.doc))
            .flatten()
            .is_some_and(|old_scope| {
                (startup.scope)(&new.doc).is_some_and(|scope| covers(&scope, &old_scope))
            });
        let destination = format!("{}:{}", new.doc, new.line);
        check_startup(old, still_covered, (startup.routed)(&new.doc), &destination);
    }

    // A statement repeated in several documents that still stands in one other document lost nothing,
    // unless removing this copy caused the rule to leave startup coverage.
    let unmatched: Vec<usize> = (0..before_all.len())
        .filter(|&idx| matched[idx].is_none())
        .collect();
    let (deduped, unmatched): (Vec<usize>, Vec<usize>) = unmatched.into_iter().partition(|&idx| {
        let statement = &before_all[idx];
        docs_by_key
            .get(statement.key.as_str())
            .is_some_and(|docs| docs.iter().any(|doc| *doc != statement.doc))
    });
    for &idx in &deduped {
        let statement = &before_all[idx];
        let remaining: Vec<&str> = docs_by_key
            .get(statement.key.as_str())
            .into_iter()
            .flatten()
            .copied()
            .filter(|doc| *doc != statement.doc)
            .collect();
        let routed_elsewhere = remaining.iter().any(|doc| (startup.routed)(doc));
        let destination = remaining.join(", ");
        check_startup(statement, false, routed_elsewhere, &destination);
    }

    let mut moved = 0usize;
    let (mut corrected, mut dropped, mut problems, mut missing) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut corrected_n, mut dropped_n, mut problems_n, mut missing_n) = (0, 0, 0, 0);
    for (id, copies) in by_id(&unmatched, &before_all) {
        let statement = &before_all[copies[0]];
        let n = copies.len();
        let mut shown = format!(
            "{id} {}:{} {}",
            statement.doc, statement.line, statement.text
        );
        if n > 1 {
            let places: Vec<_> = copies
                .iter()
                .map(|&idx| format!("{}:{}", before_all[idx].doc, before_all[idx].line))
                .collect();
            let _ = write!(shown, " [{n} copies: {}]", places.join(", "));
        }
        match ledger.get(&id) {
            None => {
                missing.push(shown);
                missing_n += n;
            }
            Some(Disposition::Corrected(reason)) => {
                corrected.push(format!("{shown}\n        corrected: {reason}"));
                corrected_n += n;
            }
            Some(Disposition::Dropped(reason)) => {
                dropped.push(format!("{shown}\n        reason: {reason}"));
                dropped_n += n;
            }
            Some(Disposition::Moved { path, anchor }) => match read(path) {
                None => {
                    problems.push(format!(
                        "{shown}\n        moved to {path}, which does not exist"
                    ));
                    problems_n += n;
                }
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
                            problems_n += n;
                            continue;
                        };
                        let lines: Vec<&str> = text.lines().collect();
                        let start = range.start.saturating_sub(1).min(lines.len());
                        let end = range.end.saturating_sub(1).min(lines.len());
                        lines[start..end].join("\n").to_lowercase()
                    } else {
                        text.to_lowercase()
                    };
                    let normalized_haystack = unbroken(&haystack);
                    let lost: Vec<_> = specifics(statement)
                        .into_iter()
                        .filter(|(part, _)| {
                            !haystack.contains(part.as_str())
                                && !normalized_haystack.contains(part.as_str())
                        })
                        .map(|(_, display)| format!("`{display}`"))
                        .collect();
                    if lost.is_empty() {
                        moved += n;
                    } else {
                        problems.push(format!(
                            "{shown}\n        moved to {target_label}, which lacks {}",
                            lost.join(", ")
                        ));
                        problems_n += n;
                    }
                }
            },
        }
    }
    let ok = missing.is_empty() && problems.is_empty();
    let mut out = format!(
        "preserve: {} (statements={}, kept={kept}, moved={moved}, corrected={corrected_n}, dropped={dropped_n}, incomplete={problems_n}, unaccounted={missing_n}, relinked={}, deduped={}, left_startup_routed={left_routed}, left_startup={})\n",
        if ok { "PASS" } else { "FAIL" },
        before_all.len(),
        relinked.len(),
        deduped.len(),
        left_startup.len(),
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
        (
            "Relinked: same words, different target; check that each new target still supports them",
            relinked,
        ),
        (
            "Left startup with no route from startup: kept word for word, but agents do not load it for the same tasks",
            left_startup,
        ),
    ] {
        if !rows.is_empty() {
            let _ = write!(out, "\n{title}\n");
            for row in rows {
                let _ = writeln!(out, "    {row}");
            }
        }
    }
    if left_routed > 0 {
        let _ = write!(
            out,
            "\nLeft startup, still routed: {left_routed} statements now sit in documents that a route from startup reaches (not listed)\n"
        );
    }
    if !deduped.is_empty() {
        let _ = write!(
            out,
            "\nRemoved duplicates: {} statements were repeated, and an identical statement remains in another document (not listed)\n",
            deduped.len()
        );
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
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &after, "", |_| None).unwrap();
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
        let (_, ok) = check_preserved(&Startup::none(), &before, &after, "", read).unwrap();
        assert!(!ok);
        let ledger = format!(
            "# Notes\n- {} moved new.md#go\n- {} dropped replaced in March\n",
            all[0].id(),
            all[1].id()
        );
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &after, &ledger, read).unwrap();
        assert!(!ok && report.contains("lacks `30`"), "{report}");
        let after = docs(&[(
            "new.md",
            "# Go\n\nRun `make go` once 30 minutes have passed.\n",
        )]);
        let (report, ok) = check_preserved(&Startup::none(), &before, &after, &ledger, |p| {
            after.get(p).cloned()
        })
        .unwrap();
        assert!(
            ok && report.contains("reason: replaced in March"),
            "{report}"
        );
    }

    #[test]
    fn case_counts_in_code_and_not_in_prose() {
        let id = |text: &str| all_statements(&docs(&[("a.md", text)]))[0].id();
        assert_eq!(id("Use `fooBar` HERE.\n"), id("use `fooBar` here\n"));
        assert_ne!(id("Use `fooBar`.\n"), id("Use `foobar`.\n"));
        assert_ne!(id("```\nexport A=1\n```\n"), id("```\nexport a=1\n```\n"));
        // Marking a name as code loses nothing.
        let before = docs(&[("a.md", "Use fooBar here.\n")]);
        let after = docs(&[("a.md", "Use `fooBar` here.\n")]);
        let kept = check_preserved(&Startup::none(), &before, &after, "", |_| None).unwrap();
        assert!(kept.1, "{}", kept.0);
        let other = docs(&[("a.md", "Use `foobar` here.\n")]);
        let kept = check_preserved(&Startup::none(), &after, &other, "", |_| None).unwrap();
        assert!(!kept.1, "{}", kept.0);
    }

    #[test]
    fn corrected_verb_accounts_for_statement_separately_from_dropped() {
        let before = docs(&[("old.md", "Run `npm run old-check` before push.\n")]);
        let after = docs(&[("new.md", "Run `cargo test` before push.\n")]);
        let id = all_statements(&before)[0].id();
        let ledger = format!("- {id} corrected package.json defines cargo test\n");
        let (report, ok) = check_preserved(&Startup::none(), &before, &after, &ledger, |p| {
            after.get(p).cloned()
        })
        .unwrap();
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
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &after, &wrong_section, read).unwrap();
        assert!(
            !ok && report.contains("moved to new.md#other, which lacks"),
            "{report}"
        );

        let missing_section = format!("- {id} moved new.md#missing\n");
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &after, &missing_section, read).unwrap();
        assert!(
            !ok && report.contains("has no `#missing` section"),
            "{report}"
        );

        let right_section = format!("- {id} moved new.md#go\n");
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &after, &right_section, read).unwrap();
        assert!(ok && report.contains("moved=1"), "{report}");
    }

    #[test]
    fn a_removed_duplicate_is_accepted_only_while_an_identical_statement_stands_elsewhere() {
        let before = docs(&[("a.md", "Same rule.\n"), ("b.md", "Same rule.\n")]);
        let after = docs(&[("b.md", "Same rule.\n")]);
        let inv = render_inventory(&before, |_| false, false);
        assert!(
            inv.contains("inventory: 2 statements in 2 documents"),
            "{inv}"
        );

        let (report, ok) =
            check_preserved(&Startup::none(), &before, &after, "", |_| None).unwrap();
        assert!(ok, "{report}");
        assert!(
            report.contains("kept=1, moved=0, corrected=0, dropped=0, incomplete=0, unaccounted=0"),
            "{report}"
        );
        assert!(report.contains("deduped=1"), "{report}");
        assert!(report.contains("Removed duplicates: 1"), "{report}");

        // The last copy going is a loss.
        let none = docs(&[("b.md", "Other rule.\n")]);
        let (report, ok) = check_preserved(&Startup::none(), &before, &none, "", |_| None).unwrap();
        assert!(!ok && report.contains("unaccounted=2"), "{report}");
        // Two copies in one document do not stand for each other.
        let twice = docs(&[("a.md", "Same rule.\n\nSame rule.\n")]);
        let once = docs(&[("a.md", "Same rule.\n")]);
        let (report, ok) = check_preserved(&Startup::none(), &twice, &once, "", |_| None).unwrap();
        assert!(!ok && report.contains("unaccounted=1"), "{report}");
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
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &no_link_after, "", |_| None).unwrap();
        assert!(!ok && report.contains("a.md:1"), "{report}");

        // Changing an external URL must fail.
        let changed_url_after = docs(&[
            ("a.md", "See [rules](new/rules.md) before push.\n"),
            ("b.md", "Read [spec](https://a.example/v2) for 2 checks.\n"),
        ]);
        let (report, ok) =
            check_preserved(&Startup::none(), &before, &changed_url_after, "", |_| None).unwrap();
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
        let (report, ok) = check_preserved(
            &Startup::none(),
            &before,
            &moved_dropped_url,
            &ledger,
            |p| moved_dropped_url.get(p).cloned(),
        )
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
        let report = render_inventory(
            &docs(&[
                ("a.md", "Use `x`. Same line.\n"),
                ("b.md", "Avoid `x`. Same line.\n"),
            ]),
            |_| false,
            true,
        );
        assert!(report.contains("repeated word for word: 1"), "{report}");
        assert!(report.contains("`x` (a.md, b.md)"), "{report}");
    }

    #[test]
    fn sentences_keep_abbreviations_and_preserve_handles_wrapped_code_and_added_local_links() {
        let split = sentences(
            "Use tools (e.g. Cargo or pytest, i.e. fast checks, etc.) before push. Next sentence.",
        );
        assert_eq!(split.len(), 2, "{split:?}");

        let before = docs(&[
            (
                "AGENTS.md",
                "Run `cargo test --release` before pushing.\nSee `AUTH_TOKEN` spec.\n",
            ),
            ("a.md", "Keep existing [link](old.md) intact.\n"),
        ]);
        let after = docs(&[
            (
                "AGENTS.md",
                "Run [cargo test --release](docs/TEST.md) before pushing.\nReorganized to [docs/AUTH.md](docs/AUTH.md).\n",
            ),
            ("a.md", "Keep existing [link](new.md) intact.\n"),
            (
                "docs/AUTH.md",
                "# Auth\n\nCheck `AUTH_TOKEN`\nspec with `AUTH_SECRET`\nheader.\n",
            ),
        ]);
        // Only the moved statement needs a ledger line; adding the local link wrapper around
        // `cargo test --release` matches automatically without dropping deletion checks.
        let id_auth = all_statements(&before)
            .into_iter()
            .find(|s| s.text.contains("AUTH_TOKEN"))
            .unwrap()
            .id();
        let ledger = format!("- {id_auth} moved docs/AUTH.md#auth\n");
        let (report, ok) = check_preserved(&Startup::none(), &before, &after, &ledger, |p| {
            after.get(p).cloned()
        })
        .unwrap();
        assert!(ok, "{report}");

        // Wrapped multi-line code span preserves `cargo test\n--all` when split across lines in target.
        let wrapped_before = docs(&[("b.md", "Execute `cargo test --all` cleanly.\n")]);
        let wrapped_stmt_id = all_statements(&wrapped_before)[0].id();
        let wrapped_after = docs(&[(
            "docs/ci.md",
            "# CI\n\nRun `cargo test\n--all` in pipeline.\n",
        )]);
        let wrapped_ledger = format!("- {wrapped_stmt_id} moved docs/ci.md#ci\n");
        let (wrapped_report, wrapped_ok) = check_preserved(
            &Startup::none(),
            &wrapped_before,
            &wrapped_after,
            &wrapped_ledger,
            |p| wrapped_after.get(p).cloned(),
        )
        .unwrap();
        assert!(wrapped_ok, "{wrapped_report}");

        // Missing mixed-case code span reports original casing in `lacks`.
        let missing_after = docs(&[("docs/ci.md", "# CI\n\nUnrelated text.\n")]);
        let (missing_report, missing_ok) = check_preserved(
            &Startup::none(),
            &docs(&[("b.md", "Set `AUTH_TOKEN` first.\n")]),
            &missing_after,
            &format!(
                "- {} moved docs/ci.md#ci\n",
                all_statements(&docs(&[("b.md", "Set `AUTH_TOKEN` first.\n")]))[0].id()
            ),
            |p| missing_after.get(p).cloned(),
        )
        .unwrap();
        assert!(!missing_ok);
        assert!(
            missing_report.contains("lacks `AUTH_TOKEN`"),
            "{missing_report}"
        );
    }
}
