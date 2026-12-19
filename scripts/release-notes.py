#!/usr/bin/env python3
"""Write the release notes of a version from the commits since the previous release.

Usage: gh api repos/OWNER/REPO/compare/PREV...TAG | release-notes.py OWNER/REPO PREV TAG

Same layout as the hand-written notes of the earlier releases:
  - "New Features": commits that start with Add/Introduce/Embed/Support... and have a
    description (bold title + description);
  - "Improvements & Bug Fixes": every other commit, one line each;
  - "Automatic updates": commits made by the update workflows or by Dependabot.
Only the Python standard library is used.
"""

import json
import re
import sys

FEATURE = re.compile(r"^(add|introduce|embed|support|implement|create|allow|replace|enable)\b", re.I)
BOT = re.compile(r"\[bot\]$")
SKIP = re.compile(r"^(merge|revert)\b", re.I)


def clean_subject(subject):
    subject = re.sub(r"\s*\(#\d+\)$", "", subject.strip())
    return re.sub(r"^build\(deps(-dev)?\):\s*", "", subject)


def description(body):
    """First paragraph of the commit body on one line (empty when there is none)."""
    paragraph = body.strip().split("\n\n")[0] if body.strip() else ""
    if paragraph.lstrip().startswith("-"):  # a list is not a description
        return ""
    return " ".join(line.strip() for line in paragraph.splitlines())


def bot_line(subject, body):
    items = [line.lstrip("- ").strip() for line in body.splitlines() if line.startswith("- ")]
    return f"{subject} ({', '.join(items)})" if items else subject


def build(commits, repo, prev, tag):
    features, improvements, automatic = [], [], []
    seen = set()
    for item in reversed(commits):  # newest first
        message = item["commit"]["message"]
        subject, _, body = message.partition("\n")
        subject = clean_subject(subject)
        author = (item["commit"].get("author") or {}).get("name", "")
        if not subject or SKIP.match(subject) or subject in seen:
            continue
        seen.add(subject)
        if BOT.search(author):
            automatic.append(f"- {bot_line(subject, body.strip())}")
        elif FEATURE.match(subject) and description(body):
            features.append(f"* **{subject}**\n  {description(body)}")
        else:
            improvements.append(f"- {subject}")

    parts = ["## 🚀 What's Changed"]
    if features:
        parts.append("### 🌟 New Features\n\n" + "\n\n".join(features))
    if improvements:
        parts.append("### 🛡️ Improvements & Bug Fixes\n" + "\n".join(improvements))
    if automatic:
        parts.append("### 📦 Automatic updates\n" + "\n".join(automatic))
    parts.append(f"**Full Changelog**: https://github.com/{repo}/compare/{prev}...{tag}")
    return "\n\n".join(parts) + "\n"


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    repo, prev, tag = sys.argv[1:]
    data = json.load(sys.stdin)
    commits = data.get("commits", [])
    if not commits:
        sys.exit("no commit between the two tags")
    sys.stdout.write(build(commits, repo, prev, tag))


if __name__ == "__main__":
    main()
