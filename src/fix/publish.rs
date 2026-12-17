//! Folders that a documentation site or a repository docs check treats as published, where `fix` creates no file.

use std::fs;
use std::path::Path;

use crate::json_min::parse_json;

/// Site configuration files and the content folders (below the config's folder) that each one publishes.
const SITES: &[(&[&str], &[&str])] = &[
    (
        &[
            "docusaurus.config.js",
            "docusaurus.config.ts",
            "docusaurus.config.mjs",
            "mkdocs.yml",
            "mkdocs.yaml",
            "source.config.ts",
            "zensical.toml",
            "docfx.json",
        ],
        &["docs", "content"],
    ),
    (&["conf.py"], &[""]),
    (&["book.toml"], &["src"]),
    (&["antora.yml", "antora-playbook.yml"], &["modules", "docs"]),
    (&[".gitbook.yaml"], &["docs", ""]),
    (
        &[
            "astro.config.mjs",
            "astro.config.ts",
            "astro.config.js",
            "theme.config.tsx",
            "theme.config.jsx",
        ],
        &["src/content", "pages", "content", "docs"],
    ),
    (
        &["hugo.toml", "hugo.yaml", "hugo.json"],
        &["content", "docs"],
    ),
    (&["_toc.yml"], &[""]),
];

/// True when a documentation site renders every page in `folder`, so a new page there would be published.
pub(super) fn is_published_folder(repo_root: &Path, folder: &str) -> bool {
    let here = repo_root.join(folder);
    if ["meta.json", "_meta.json", "_meta.js", "_meta.ts"]
        .iter()
        .any(|name| here.join(name).is_file())
    {
        return true;
    }
    let by_ancestor_config = here
        .ancestors()
        .take_while(|dir| dir.starts_with(repo_root))
        .any(|dir| {
            let mintlify = dir.join("mint.json").is_file()
                || fs::read_to_string(dir.join("docs.json"))
                    .is_ok_and(|text| text.contains("\"navigation\""));
            if mintlify || dir.join(".vitepress").is_dir() || dir.join(".vuepress").is_dir() {
                return true;
            }
            SITES.iter().any(|(configs, folders)| {
                configs.iter().any(|name| dir.join(name).is_file())
                    && folders.iter().any(|pages| {
                        if pages.is_empty() {
                            here.starts_with(dir)
                        } else {
                            here.starts_with(dir.join(pages))
                        }
                    })
            })
        });
    by_ancestor_config
        || hosted_docs_folders(repo_root)
            .iter()
            .any(|published| inside(folder, published))
}

fn inside(folder: &str, published: &str) -> bool {
    published.is_empty()
        || folder == published
        || folder
            .strip_prefix(published)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Folders named by a Read the Docs build or by a docs check script in the root `package.json`.
fn hosted_docs_folders(repo_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for name in [".readthedocs.yaml", ".readthedocs.yml"] {
        let Ok(text) = fs::read_to_string(repo_root.join(name)) else {
            continue;
        };
        let mut named = false;
        for line in text.lines() {
            if let Some(path) = line.trim().strip_prefix("configuration:") {
                let path = path.trim().trim_matches(['"', '\'']);
                let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
                out.push(dir.trim_start_matches("./").to_string());
                named = true;
            }
        }
        if !named {
            out.extend(["docs".to_string(), "doc".to_string()]);
        }
    }
    let scripts = fs::read_to_string(repo_root.join("package.json"))
        .ok()
        .and_then(|text| parse_json(&text).ok())
        .and_then(|json| json.get("scripts").and_then(|s| s.as_obj()).cloned());
    for (key, command) in scripts.iter().flatten() {
        let lower = key.to_ascii_lowercase();
        let checks_docs = lower.contains("doc")
            && ["check", "lint", "verify", "validate", "test"]
                .iter()
                .any(|verb| lower.contains(verb));
        let Some(command) = command.as_str().filter(|_| checks_docs) else {
            continue;
        };
        let mut found = Vec::new();
        collect_folders(repo_root, command, &mut found);
        // A script the command runs may hold the folder names.
        for word in command.split_whitespace() {
            let script = repo_root.join(word.trim_matches(['"', '\'']));
            if script.is_file()
                && let Ok(body) = fs::read_to_string(&script)
            {
                collect_folders(repo_root, &body, &mut found);
            }
        }
        if found.is_empty() {
            found.push("docs".to_string());
        }
        out.extend(found);
    }
    out
}

/// Existing folders named as words or quoted strings in `text`.
fn collect_folders(repo_root: &Path, text: &str, out: &mut Vec<String>) {
    for word in
        text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | '[' | ']'))
    {
        let word = word.trim_start_matches("./").trim_end_matches('/');
        if !word.is_empty()
            && !word.starts_with(['-', '/'])
            && !word.contains("..")
            && repo_root.join(word).is_dir()
            && !out.iter().any(|seen| seen == word)
        {
            out.push(word.to_string());
        }
    }
}
