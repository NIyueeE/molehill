#!/usr/bin/env python3
"""Rewrite a release archive's READMEs to the tag's absolute URLs.

A release archive carries the binary, LICENSE and both READMEs, but no docs/
or assets/ beside them: the READMEs' relative links would dead-end. This
rewrites them in place for the tag: pages to the GitHub blob view, images
(assets/) to the raw view, leaving absolute links and same-file #anchors
alone.

Usage:
    tools/release_readme.py TAG [README.md README.zh.md ...]
"""

from __future__ import annotations

import pathlib
import re
import sys

BLOB = "https://github.com/NIyueEe/molehill/blob/{tag}/"
RAW = "https://raw.githubusercontent.com/NIyueEe/molehill/{tag}/"
ABSOLUTE = re.compile(r"^(?:[a-z][a-z0-9+.-]*:|#)")
MD_LINK = re.compile(r"\]\(([^)\s]+)\)")
HTML_LINK = re.compile(r'(src|href)="([^"]+)"')
DEFAULT_FILES = ("README.md", "README.zh.md")
USAGE = "usage: tools/release_readme.py TAG [README.md README.zh.md ...]"


def absolute_target(target: str, tag: str) -> str:
    """Return the tag's absolute URL for a relative README link."""
    if ABSOLUTE.match(target):
        return target
    target = target.removeprefix("./")
    base = RAW if target.startswith("assets/") else BLOB
    return base.format(tag=tag) + target


def rewrite(text: str, tag: str) -> str:
    """Rewrite every relative Markdown and HTML link in one README."""

    def md(match: re.Match[str]) -> str:
        return f"]({absolute_target(match.group(1), tag)})"

    def html(match: re.Match[str]) -> str:
        return f'{match.group(1)}="{absolute_target(match.group(2), tag)}"'

    text = MD_LINK.sub(md, text)
    return HTML_LINK.sub(html, text)


def main(argv: list[str]) -> int:
    """Rewrite the named READMEs (default: both landing pages) for TAG."""
    if len(argv) < 2:
        print(USAGE, file=sys.stderr)
        return 2
    tag = argv[1]
    files = [pathlib.Path(name) for name in (argv[2:] or DEFAULT_FILES)]
    for path in files:
        text = path.read_text(encoding="utf-8")
        path.write_text(rewrite(text, tag), encoding="utf-8")
    print(f"rewrote {', '.join(str(path) for path in files)} for {tag}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
