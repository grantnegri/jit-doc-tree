#!/usr/bin/env python3
"""Render an interactive JIT-IR HTML explorer from jit-doc-tree report JSON snapshot(s)."""
import argparse
import json
from pathlib import Path


def load_snapshot(path: Path) -> dict:
    with path.open("r", encoding="utf-8") as fh:
        data = json.load(fh)
    if "summary" not in data or "nodes" not in data or "root_doc" not in data:
        raise ValueError(f"{path} is not a valid jit-doc-tree report JSON payload")
    return data


def safe_json_inline(payload: dict) -> str:
    return json.dumps(payload, separators=(",", ":")).replace("</", "<\\/")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Generate standalone interactive HTML flowchart & constraint explorer from jit-doc-tree JSON."
    )
    parser.add_argument("--after", required=True, type=Path, help="Path to post-reduction (or current) report JSON")
    parser.add_argument("--before", type=Path, default=None, help="Optional baseline report JSON for Before/After diff")
    parser.add_argument("--out", required=True, type=Path, help="Output HTML file path")
    parser.add_argument("--title", default="JIT-IR Documentation Tree Explorer", help="HTML page title and header")
    args = parser.parse_args()

    skill_root = Path(__file__).resolve().parent.parent
    template_path = skill_root / "references" / "explorer-template.html"
    if not template_path.is_file():
        raise FileNotFoundError(f"Missing template: {template_path}")

    after_data = load_snapshot(args.after)
    before_data = load_snapshot(args.before) if args.before is not None else after_data

    html = template_path.read_text(encoding="utf-8")
    styles = (template_path.parent / "explorer.css").read_text(encoding="utf-8")
    for placeholder in ("/*__BEFORE_DATA__*/null", "/*__AFTER_DATA__*/null", "/*__EXPLORER_STYLES__*/"):
        if placeholder not in html:
            raise ValueError(f"Template {template_path} missing placeholder {placeholder}")

    rendered = (
        html.replace("/*__APP_TITLE__*/\"JIT-IR Documentation Tree Explorer\"", json.dumps(args.title).replace("</", "<\\/"), 1)
        .replace("/*__BEFORE_DATA__*/null", safe_json_inline(before_data), 1)
        .replace("/*__AFTER_DATA__*/null", safe_json_inline(after_data), 1)
        .replace("/*__EXPLORER_STYLES__*/", styles, 1)
    )

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(rendered, encoding="utf-8")
    print(
        f"wrote {args.out} ({len(rendered)} bytes; before={len(before_data['nodes'])} nodes, after={len(after_data['nodes'])} nodes)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
