#!/usr/bin/env python3
"""Run the command and directive examples shipped in this skill on a small Git tree."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def run(*args, cwd):
    return subprocess.run(args, cwd=cwd, text=True, stdout=subprocess.PIPE, check=True).stdout


def check(scratch):
    skill = Path(__file__).resolve().parents[1]
    guide = (skill / "SKILL.md").read_text()
    launcher = skill / "scripts/jit-doc-tree"
    commands = re.search(r"Its commands are (.+?)\.", guide)
    directives = re.search(r"```html\n(<!-- jit-role: [^\n]+\n<!-- jit: [^\n]+)\n```", guide)
    if not commands or not directives:
        raise ValueError("Expected a command list and runnable HTML directive example in SKILL.md")
    documented = set(re.findall(r"`([\w-]+)`", commands[1]))
    help_text = run(launcher, "--help", cwd=scratch)
    command_help = help_text.split("SUBCOMMANDS:\n", 1)[1].split("\nOPTIONS:", 1)[0]
    available = set(re.findall(r"^    ([a-z][\w-]*) +\S", command_help, re.MULTILINE))
    if documented != available:
        raise ValueError(f"SKILL.md lists {sorted(documented)}; the launcher lists {sorted(available)}")

    with tempfile.TemporaryDirectory(dir=scratch) as folder:
        fixture = Path(folder)
        (fixture / "AGENTS.md").write_text("# Startup\n\n| Task | Read |\n|---|---|\n| Recovery | [Operations](ops.md) |\n")
        (fixture / "ops.md").write_text("# Operations\n" + directives[1] + "\n")
        (fixture / "guide.md").write_text("# Guide\n\n## Restore\nUse the verified backup.\n")
        run("git", "init", "--quiet", cwd=fixture)
        run("git", "add", "--", "AGENTS.md", "ops.md", "guide.md", cwd=fixture)
        run("git", "-c", "user.name=Check", "-c", "user.email=check@example.invalid", "commit", "--quiet", "-m", "Fixture", cwd=fixture)
        for command in sorted(documented):
            run(launcher, command, "--repo", str(fixture), "--root", "AGENTS.md", cwd=fixture)
        val_json = json.loads(
            run(
                launcher,
                "validate",
                "--repo",
                str(fixture),
                "--root",
                "AGENTS.md",
                "--max-startup-bytes",
                "24000",
                "--max-instruction-chain-bytes",
                "32768",
                "--json",
                cwd=fixture,
            )
        )
        if not val_json.get("ok") or val_json.get("reachable_docs") != 3:
            raise ValueError(f"Unexpected validate --json payload: {val_json}")
        report = fixture / "report.json"
        run(launcher, "report", "--repo", str(fixture), "--out-json", report, cwd=fixture)
        nodes = {node["path"]: node for node in json.loads(report.read_text())["nodes"]}
        hop = nodes["guide.md"]["hops"][-1]
        if nodes["ops.md"]["role"] != "hub" or hop["mode"] != "section#restore" or "env" not in hop["guard"]:
            raise ValueError(f"The documented directives selected an unexpected role, guard or scope: {hop}")
        # The explorer draws the current tree, and says so when a saved report is older than the documents.
        page = fixture / "explorer.html"
        renderer = skill / "scripts/render-explorer.py"
        os.utime(report, (1, 1))
        saved = run(sys.executable, renderer, "--repo", str(fixture), "--after", str(report), "--out", str(page), cwd=fixture)
        if "warning: 3 documents changed" not in saved or '"stale":3' not in page.read_text():
            raise ValueError(f"The explorer drew an outdated report without saying so: {saved}")
        (fixture / "AGENTS.md").write_text((fixture / "AGENTS.md").read_text() + "| New | [New](new.md) |\n")
        (fixture / "new.md").write_text("# New\n")
        run("git", "add", "--", "new.md", cwd=fixture)
        fresh = run(sys.executable, renderer, "--repo", str(fixture), "--out", str(page), cwd=fixture)
        if "warning" in fresh or "after=4 nodes" not in fresh:
            raise ValueError(f"The explorer did not report on the current tree: {fresh}")

        (fixture / "docs").mkdir()
        (fixture / "docs/README.md").write_text("# Folder index\n\n[Notes](notes.md)\n")
        (fixture / "docs/notes.md").write_text("# Notes\n")
        (fixture / ".jit-doc-tree.toml").write_text('coverage = "entry-points"\n')
        run("git", "add", "--", ".jit-doc-tree.toml", "docs", cwd=fixture)
        validation = json.loads(run(launcher, "validate", "--repo", str(fixture), "--json", cwd=fixture))
        if not validation["ok"] or validation["entry_coverage"]["other_entry"] != 2:
            raise ValueError(f"The entry-point policy missed a folder branch: {validation}")
        run(launcher, "report", "--repo", str(fixture), "--out-json", report, cwd=fixture)
        entry_points = json.loads(report.read_text())["entry_points"]["entries"]
        folder_index = next(entry for entry in entry_points if entry["path"] == "docs/README.md")
        if {doc["path"] for doc in folder_index["documents"]} != {"docs/README.md", "docs/notes.md"}:
            raise ValueError(f"The report did not retain the folder branch: {folder_index}")
    print(f"Verified {len(documented)} commands, scoped routes, entry-point coverage and the explorer.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", required=True, type=Path, help="existing workspace scratch directory")
    check(parser.parse_args().scratch.resolve())
