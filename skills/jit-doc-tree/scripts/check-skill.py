#!/usr/bin/env python3
"""Run the command and directive examples shipped in this skill on a small Git tree."""
import argparse
import json
from pathlib import Path
import re
import subprocess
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
    print(f"Verified {len(documented)} commands, the hub role and the guarded restore section.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", required=True, type=Path, help="existing workspace scratch directory")
    check(parser.parse_args().scratch.resolve())
