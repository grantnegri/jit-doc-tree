#!/usr/bin/env python3
"""Render an interactive JIT-IR HTML explorer. It reports on --repo as it is now unless --after names a saved report."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time


def load_snapshot(path: Path) -> dict:
    with path.open("r", encoding="utf-8") as fh:
        data = json.load(fh)
    if "summary" not in data or "nodes" not in data or "root_doc" not in data:
        raise ValueError(f"{path} is not a valid jit-doc-tree report JSON payload")
    return data


def current_report(repo: Path, root: str, include_skills: bool) -> dict:
    """Run the analyzer on the repository now."""
    launcher = Path(__file__).resolve().parent / "jit-doc-tree"
    with tempfile.TemporaryDirectory(prefix="jit-doc-tree-") as folder:
        report = Path(folder) / "report.json"
        command = [str(launcher), "report", "--repo", str(repo), "--root", root, "--out-json", str(report)]
        if include_skills:
            command.append("--include-skills")
        subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
        return load_snapshot(report)


def changed_since(data: dict, repo: Path, saved: float) -> int:
    """How many of the report's documents under `repo` were edited after it was saved."""
    documents = (repo / node["path"] for node in data["nodes"])
    return sum(path.is_file() and path.stat().st_mtime > saved for path in documents)


def safe_json_inline(payload: dict) -> str:
    return json.dumps(payload, separators=(",", ":")).replace("</", "<\\/")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Generate standalone interactive HTML flowchart & constraint explorer from jit-doc-tree JSON."
    )
    parser.add_argument("--repo", type=Path, default=Path("."), help="Repository to report on (default: current directory)")
    parser.add_argument("--root", default=None, help="Startup document of a fresh report (default: AGENTS.md)")
    parser.add_argument("--include-skills", action="store_true", help="Include skills in a fresh report")
    parser.add_argument("--after", type=Path, default=None,
                        help="Saved report JSON to draw instead of a fresh report; it can be out of date")
    parser.add_argument("--before", type=Path, default=None, help="Optional baseline report JSON for Before/After diff")
    parser.add_argument("--out", required=True, type=Path, help="Output HTML file path")
    parser.add_argument("--title", default="JIT-IR Documentation Tree Explorer", help="HTML page title and header")
    args = parser.parse_args()
    if args.after is not None and (args.root is not None or args.include_skills):
        parser.error("--root and --include-skills describe a fresh report; drop them or drop --after")

    skill_root = Path(__file__).resolve().parent.parent
    template_path = skill_root / "references" / "explorer-template.html"
    if not template_path.is_file():
        raise FileNotFoundError(f"Missing template: {template_path}")

    if args.after is None:
        after_data, made = current_report(args.repo, args.root or "AGENTS.md", args.include_skills), time.time()
        stale = 0
    else:
        after_data, made = load_snapshot(args.after), args.after.stat().st_mtime
        stale = changed_since(after_data, args.repo, made)
    before_data = load_snapshot(args.before) if args.before is not None else after_data

    html = template_path.read_text(encoding="utf-8")
    styles = (template_path.parent / "explorer.css").read_text(encoding="utf-8")
    for placeholder in ("/*__BEFORE_DATA__*/null", "/*__AFTER_DATA__*/null", "/*__REPORT_SOURCE__*/null", "/*__EXPLORER_STYLES__*/"):
        if placeholder not in html:
            raise ValueError(f"Template {template_path} missing placeholder {placeholder}")

    rendered = (
        html.replace("/*__APP_TITLE__*/\"JIT-IR Documentation Tree Explorer\"", json.dumps(args.title).replace("</", "<\\/"), 1)
        .replace("/*__BEFORE_DATA__*/null", safe_json_inline(before_data), 1)
        .replace("/*__AFTER_DATA__*/null", safe_json_inline(after_data), 1)
        .replace("/*__REPORT_SOURCE__*/null", safe_json_inline({"made": made * 1000, "stale": stale}), 1)
        .replace("/*__EXPLORER_STYLES__*/", styles, 1)
    )

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(rendered, encoding="utf-8")
    print(
        f"wrote {args.out} ({len(rendered)} bytes; before={len(before_data['nodes'])} nodes, after={len(after_data['nodes'])} nodes)"
    )
    if stale:
        print(f"warning: {stale} documents changed after {args.after} was saved; leave out --after to draw the current tree")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
