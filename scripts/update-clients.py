#!/usr/bin/env python3
"""Add the new stable releases of the emulated BitTorrent clients.

Reads the tags of each client's public repository, keeps the stable versions that are
newer than the newest one already listed in `clients.default.json`, puts them at the
front of `versions` and updates `default_version`. Prints one line per client and, with
`--summary FILE`, writes a short markdown summary (used as the commit message).

Closed-source clients (uTorrent, BitTorrent) have no public tag list and are left alone.
Only the Python standard library is used. GITHUB_TOKEN (optional) raises the API limit.
"""

import argparse
import json
import os
import re
import sys
import urllib.request

CLIENTS_FILE = "rustatio-core/src/torrent/clients.default.json"

# client id -> (repository, tag prefix). The tag must be `<prefix>X.Y.Z` (no rc/beta).
SOURCES = {
    "qbittorrent": ("qbittorrent/qBittorrent", "release-"),
    "transmission": ("transmission/transmission", ""),
    "deluge": ("deluge-torrent/deluge", "deluge-"),
    "rtorrent": ("rakshasa/rtorrent", "v"),
}

README_FILE = "README.md"
README_NAMES = {
    "utorrent": "uTorrent",
    "qbittorrent": "qBittorrent",
    "transmission": "Transmission",
    "deluge": "Deluge",
    "bittorrent": "BitTorrent",
    "rtorrent": "rTorrent",
}

PAGES = 3  # 300 tags are far more than needed to find the recent stable versions


def parse(version):
    return tuple(int(part) for part in version.split("."))


def fetch_tags(repo):
    """Names of the tags of `repo` (most recent pages only)."""
    names = []
    for page in range(1, PAGES + 1):
        url = f"https://api.github.com/repos/{repo}/tags?per_page=100&page={page}"
        request = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json"})
        token = os.environ.get("GITHUB_TOKEN")
        if token:
            request.add_header("Authorization", f"Bearer {token}")
        with urllib.request.urlopen(request, timeout=30) as response:
            batch = json.load(response)
        names += [tag["name"] for tag in batch]
        if len(batch) < 100:
            break
    return names


def stable_versions(tags, prefix):
    pattern = re.compile(rf"^{re.escape(prefix)}(\d+\.\d+\.\d+)$")
    return sorted({m.group(1) for tag in tags if (m := pattern.match(tag))}, key=parse, reverse=True)


def update(clients, get_tags):
    """Update `clients` in place and return {id: [new versions, newest first]}."""
    added = {}
    for client in clients:
        source = SOURCES.get(client["id"])
        if source is None:
            continue
        repo, prefix = source
        try:
            tags = get_tags(repo)
        except Exception as error:  # one unreachable repository must not block the others
            print(f"{client['id']}: skipped ({error})", file=sys.stderr)
            continue
        current = max(parse(v) for v in client["versions"])
        new = [v for v in stable_versions(tags, prefix) if parse(v) > current]
        if new:
            client["versions"] = new + client["versions"]
            client["default_version"] = new[0]
            added[client["id"]] = new
    return added


def sync_readme(clients, path):
    """Align the "Supported Clients" table of the README. Returns True when it changed."""
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
    original = text
    for client in clients:
        name = README_NAMES.get(client["id"])
        if name:
            text = re.sub(
                rf"^(\| {re.escape(name)} \| )[0-9][0-9.]*( \|)$",
                rf"\g<1>{client['default_version']}\g<2>",
                text,
                flags=re.MULTILINE,
            )
    if text == original:
        return False
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)
    return True


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--summary", help="write a markdown summary of the changes to this file")
    parser.add_argument("--file", default=CLIENTS_FILE)
    parser.add_argument("--readme", default=README_FILE)
    args = parser.parse_args()

    with open(args.file, encoding="utf-8") as handle:
        clients = json.load(handle)

    added = update(clients, fetch_tags)
    if added:
        with open(args.file, "w", encoding="utf-8") as handle:
            json.dump(clients, handle, indent=2, ensure_ascii=False)
            handle.write("\n")
    readme_changed = sync_readme(clients, args.readme)
    if not added and not readme_changed:
        print("No new client version.")
        return

    lines = [f"{client_id}: {', '.join(versions)}" for client_id, versions in added.items()]
    if not lines:
        lines = ["README table aligned with the catalog"]
    print("\n".join(lines))
    if args.summary:
        with open(args.summary, "w", encoding="utf-8") as handle:
            handle.write("Add new client versions\n\n" + "\n".join(f"- {line}" for line in lines) + "\n")


if __name__ == "__main__":
    main()
