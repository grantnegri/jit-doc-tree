//! JIT-IR guard predicate micro-language, canonicalizer, and SAT contradiction checker.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DocRole {
    Root,
    Hub,
    Guide,
    Reference,
    Evidence,
    Archive,
    Sealed,
}

impl DocRole {
    pub fn parse_role(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "root" => Some(Self::Root),
            "hub" => Some(Self::Hub),
            "guide" => Some(Self::Guide),
            "reference" => Some(Self::Reference),
            "evidence" => Some(Self::Evidence),
            "archive" => Some(Self::Archive),
            "sealed" => Some(Self::Sealed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Hub => "hub",
            Self::Guide => "guide",
            Self::Reference => "reference",
            Self::Evidence => "evidence",
            Self::Archive => "archive",
            Self::Sealed => "sealed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReadMode {
    Full,
    Head9,
    Section(String),
}

impl ReadMode {
    pub fn as_str(&self) -> String {
        match self {
            Self::Full => "full".to_string(),
            Self::Head9 => "head9".to_string(),
            Self::Section(anchor) => format!("section#{anchor}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompareOp {
    Eq,
    Neq,
    Contains,
    Flag,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuardAtom {
    pub key: String,
    pub op: CompareOp,
    pub value: String,
    pub label: String,
}

impl fmt::Display for GuardAtom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.op {
            CompareOp::Flag => write!(f, "{}", self.key),
            CompareOp::Eq => write!(f, "{} == {:?}", self.key, self.value),
            CompareOp::Neq => write!(f, "{} != {:?}", self.key, self.value),
            CompareOp::Contains => write!(f, "{} ~= {:?}", self.key, self.value),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuardExpr {
    True,
    False,
    Atom(GuardAtom),
    Not(Box<GuardExpr>),
    And(Vec<GuardExpr>),
    Or(Vec<GuardExpr>),
}

impl GuardExpr {
    pub fn task(slug: &str, label: &str) -> Self {
        Self::Atom(GuardAtom {
            key: format!("task.{slug}"),
            op: CompareOp::Flag,
            value: "true".to_string(),
            label: label.to_string(),
        })
    }

    pub fn topic(slug: &str, label: &str) -> Self {
        Self::Atom(GuardAtom {
            key: format!("topic.{slug}"),
            op: CompareOp::Flag,
            value: "true".to_string(),
            label: label.to_string(),
        })
    }

    pub fn cross_ref(slug: &str, label: &str) -> Self {
        Self::Atom(GuardAtom {
            key: format!("ref.{slug}"),
            op: CompareOp::Flag,
            value: "true".to_string(),
            label: label.to_string(),
        })
    }

    pub fn eq(key: &str, value: &str, label: &str) -> Self {
        Self::Atom(GuardAtom {
            key: key.to_string(),
            op: CompareOp::Eq,
            value: value.to_string(),
            label: label.to_string(),
        })
    }

    pub fn and(exprs: Vec<GuardExpr>) -> Self {
        Self::And(exprs)
    }

    pub fn format_expr(&self) -> String {
        match self {
            Self::True => "true".to_string(),
            Self::False => "false".to_string(),
            Self::Atom(atom) => atom.to_string(),
            Self::Not(inner) => match inner.as_ref() {
                Self::Atom(a) => format!("!({a})"),
                _ => format!("!({})", inner.format_expr()),
            },
            Self::And(items) => {
                if items.is_empty() {
                    "true".to_string()
                } else {
                    items
                        .iter()
                        .map(Self::format_expr)
                        .collect::<Vec<_>>()
                        .join(" && ")
                }
            }
            Self::Or(items) => {
                if items.is_empty() {
                    "false".to_string()
                } else {
                    format!(
                        "({})",
                        items
                            .iter()
                            .map(Self::format_expr)
                            .collect::<Vec<_>>()
                            .join(" || ")
                    )
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledConstraint {
    pub formula: String,
    pub clauses: Vec<String>,
    pub satisfiable: bool,
    pub contradiction_reason: Option<String>,
}

/// Canonicalize a conjunction of guard expressions along a path and check satisfiability.
pub fn conjoin(guards: &[GuardExpr]) -> CompiledConstraint {
    let mut flat: Vec<GuardExpr> = Vec::new();
    let mut queue: Vec<&GuardExpr> = guards.iter().collect();

    while let Some(item) = queue.pop() {
        match item {
            GuardExpr::True => {}
            GuardExpr::False => {
                return CompiledConstraint {
                    formula: "false".to_string(),
                    clauses: vec!["Unsatisfiable (literal false)".to_string()],
                    satisfiable: false,
                    contradiction_reason: Some("Guard contains literal false".to_string()),
                };
            }
            GuardExpr::And(children) => {
                for c in children.iter().rev() {
                    queue.push(c);
                }
            }
            other => flat.push(other.clone()),
        }
    }

    if flat.is_empty() {
        return CompiledConstraint {
            formula: "always".to_string(),
            clauses: vec!["Always loaded at startup".to_string()],
            satisfiable: true,
            contradiction_reason: None,
        };
    }

    let mut pos_flags: BTreeSet<String> = BTreeSet::new();
    let mut neg_flags: BTreeSet<String> = BTreeSet::new();
    let mut eq_vals: BTreeMap<String, String> = BTreeMap::new();
    let mut neq_vals: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut canonical_terms: BTreeSet<String> = BTreeSet::new();
    let mut clauses: BTreeSet<String> = BTreeSet::new();

    for expr in &flat {
        match expr {
            GuardExpr::Atom(atom) => {
                canonical_terms.insert(atom.to_string());
                if !atom.label.is_empty() {
                    clauses.insert(atom.label.clone());
                } else {
                    clauses.insert(atom.to_string());
                }
                match atom.op {
                    CompareOp::Flag => {
                        if neg_flags.contains(&atom.key) {
                            return CompiledConstraint {
                                formula: "false".to_string(),
                                clauses: clauses.into_iter().collect(),
                                satisfiable: false,
                                contradiction_reason: Some(format!(
                                    "Contradictory flag guard on `{}`",
                                    atom.key
                                )),
                            };
                        }
                        pos_flags.insert(atom.key.clone());
                    }
                    CompareOp::Eq => {
                        if let Some(prev) = eq_vals.get(&atom.key)
                            && prev != &atom.value
                        {
                            return CompiledConstraint {
                                formula: "false".to_string(),
                                clauses: clauses.into_iter().collect(),
                                satisfiable: false,
                                contradiction_reason: Some(format!(
                                    "Key `{}` cannot equal both {:?} and {:?}",
                                    atom.key, prev, atom.value
                                )),
                            };
                        }
                        if neq_vals
                            .get(&atom.key)
                            .is_some_and(|set| set.contains(&atom.value))
                        {
                            return CompiledConstraint {
                                formula: "false".to_string(),
                                clauses: clauses.into_iter().collect(),
                                satisfiable: false,
                                contradiction_reason: Some(format!(
                                    "Key `{}` required both == {:?} and != {:?}",
                                    atom.key, atom.value, atom.value
                                )),
                            };
                        }
                        eq_vals.insert(atom.key.clone(), atom.value.clone());
                    }
                    CompareOp::Neq => {
                        if eq_vals.get(&atom.key).is_some_and(|v| v == &atom.value) {
                            return CompiledConstraint {
                                formula: "false".to_string(),
                                clauses: clauses.into_iter().collect(),
                                satisfiable: false,
                                contradiction_reason: Some(format!(
                                    "Key `{}` required both == {:?} and != {:?}",
                                    atom.key, atom.value, atom.value
                                )),
                            };
                        }
                        neq_vals
                            .entry(atom.key.clone())
                            .or_default()
                            .insert(atom.value.clone());
                    }
                    CompareOp::Contains => {}
                }
            }
            GuardExpr::Not(inner) => {
                let s = expr.format_expr();
                canonical_terms.insert(s.clone());
                clauses.insert(s);
                if let GuardExpr::Atom(atom) = inner.as_ref()
                    && atom.op == CompareOp::Flag
                {
                    if pos_flags.contains(&atom.key) {
                        return CompiledConstraint {
                            formula: "false".to_string(),
                            clauses: clauses.into_iter().collect(),
                            satisfiable: false,
                            contradiction_reason: Some(format!(
                                "Contradictory negated flag guard on `{}`",
                                atom.key
                            )),
                        };
                    }
                    neg_flags.insert(atom.key.clone());
                }
            }
            other => {
                let s = other.format_expr();
                canonical_terms.insert(s.clone());
                clauses.insert(s);
            }
        }
    }

    let formula = canonical_terms.into_iter().collect::<Vec<_>>().join(" && ");
    CompiledConstraint {
        formula,
        clauses: clauses.into_iter().collect(),
        satisfiable: true,
        contradiction_reason: None,
    }
}

/// Parse an embedded `<!-- jit: ... -->` guard predicate expression (`a && b`, `!a`, `(a || b)`, `k == "v"`, `k != "v"`, `k ~= "v"`).
pub fn parse_guard_dsl(input: &str) -> Result<GuardExpr, String> {
    let tokens = tokenize_guard(input)?;
    if tokens.is_empty() {
        return Ok(GuardExpr::True);
    }
    let mut pos = 0usize;
    let expr = parse_or(&tokens, &mut pos)?;
    if pos < tokens.len() {
        return Err(format!("Unexpected token `{}` in guard", tokens[pos]));
    }
    Ok(expr)
}

fn tokenize_guard(input: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if matches!(b, b'(' | b')' | b'!') {
            if b == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                out.push("!=".to_string());
                i += 2;
            } else {
                out.push((b as char).to_string());
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() {
            let pair = &input[i..i + 2];
            if matches!(pair, "&&" | "||" | "==" | "~=") {
                out.push(pair.to_string());
                i += 2;
                continue;
            }
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let mut lit = String::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    lit.push(bytes[i + 1] as char);
                    i += 2;
                } else if bytes[i] == quote {
                    closed = true;
                    i += 1;
                    break;
                } else {
                    lit.push(bytes[i] as char);
                    i += 1;
                }
            }
            if !closed {
                return Err("Unterminated string literal in guard".to_string());
            }
            out.push(format!("\"{lit}\""));
            continue;
        }
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.' | b'-' | b'/'))
        {
            i += 1;
        }
        if i == start {
            return Err(format!("Unexpected character `{}` in guard", b as char));
        }
        out.push(input[start..i].to_string());
    }
    Ok(out)
}

fn parse_or(tokens: &[String], pos: &mut usize) -> Result<GuardExpr, String> {
    let mut items = vec![parse_and(tokens, pos)?];
    while *pos < tokens.len() && tokens[*pos] == "||" {
        *pos += 1;
        items.push(parse_and(tokens, pos)?);
    }
    if items.len() == 1 {
        Ok(items.pop().unwrap_or(GuardExpr::False))
    } else {
        Ok(GuardExpr::Or(items))
    }
}

fn parse_and(tokens: &[String], pos: &mut usize) -> Result<GuardExpr, String> {
    let mut items = vec![parse_unary(tokens, pos)?];
    while *pos < tokens.len() && tokens[*pos] == "&&" {
        *pos += 1;
        items.push(parse_unary(tokens, pos)?);
    }
    if items.len() == 1 {
        Ok(items.pop().unwrap_or(GuardExpr::True))
    } else {
        Ok(GuardExpr::And(items))
    }
}

fn parse_unary(tokens: &[String], pos: &mut usize) -> Result<GuardExpr, String> {
    if *pos < tokens.len() && tokens[*pos] == "!" {
        *pos += 1;
        return Ok(GuardExpr::Not(Box::new(parse_unary(tokens, pos)?)));
    }
    parse_primary(tokens, pos)
}

fn parse_primary(tokens: &[String], pos: &mut usize) -> Result<GuardExpr, String> {
    if *pos >= tokens.len() {
        return Err("Unexpected end of guard expression".to_string());
    }
    if tokens[*pos] == "(" {
        *pos += 1;
        let inner = parse_or(tokens, pos)?;
        if *pos >= tokens.len() || tokens[*pos] != ")" {
            return Err("Missing `)` in guard expression".to_string());
        }
        *pos += 1;
        return Ok(inner);
    }
    let ident = tokens[*pos].clone();
    *pos += 1;
    if ident == "true" {
        return Ok(GuardExpr::True);
    }
    if ident == "false" {
        return Ok(GuardExpr::False);
    }
    if *pos < tokens.len() && matches!(tokens[*pos].as_str(), "==" | "!=" | "~=") {
        let op = match tokens[*pos].as_str() {
            "==" => CompareOp::Eq,
            "!=" => CompareOp::Neq,
            _ => CompareOp::Contains,
        };
        *pos += 1;
        if *pos >= tokens.len() {
            return Err(format!("Missing value after `{ident}`"));
        }
        let raw_val = &tokens[*pos];
        *pos += 1;
        let val = raw_val.trim_matches('"').to_string();
        let op_str = match op {
            CompareOp::Eq => "=",
            CompareOp::Neq => "!=",
            CompareOp::Contains => "~=",
            CompareOp::Flag => "",
        };
        return Ok(GuardExpr::Atom(GuardAtom {
            key: ident.clone(),
            op,
            value: val.clone(),
            label: format!("{ident} {op_str} {val}"),
        }));
    }
    Ok(GuardExpr::Atom(GuardAtom {
        key: ident.clone(),
        op: CompareOp::Flag,
        value: "true".to_string(),
        label: ident,
    }))
}

/// Convert free-form descriptive routing text into a deterministic slug.
pub fn guard_slug(text: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in text.chars() {
        for lc in ch.to_lowercase() {
            if lc.is_ascii_alphanumeric() {
                out.push(lc);
                prev_underscore = false;
            } else if !prev_underscore && !out.is_empty() {
                out.push('_');
                prev_underscore = true;
            }
        }
        if out.len() >= 48 {
            break;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "route".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_and_contradiction_detection() {
        let g1 = parse_guard_dsl(r#"role == "statistician" && task.bayes"#).expect("parse g1");
        let g2 = parse_guard_dsl(r#"role == "historian""#).expect("parse g2");
        let ok = conjoin(std::slice::from_ref(&g1));
        assert!(ok.satisfiable);
        let bad = conjoin(&[g1, g2]);
        assert!(!bad.satisfiable);
        assert!(bad.contradiction_reason.is_some());

        let g3 = parse_guard_dsl("!task.bayes").expect("parse g3");
        let bad2 = conjoin(&[GuardExpr::task("bayes", "Bayes"), g3]);
        assert!(!bad2.satisfiable);
    }
}
