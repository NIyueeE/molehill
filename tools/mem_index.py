#!/usr/bin/env python3
"""Local retrieval over this repository's decision record.

The record is big on purpose -- every closed question keeps its reasoning. That
makes it a lookup problem, not a reading problem: a citation is resolved by its
section number (the generated index in HANDOFF-archive.md), and a question that
has no number yet is answered by ranking the corpus. This script is that ranker.

It is deliberately local and derived:

- Derived, never committed. The index is written under
  $HOME/tmp/molehill-mem/<commit>/, one directory per commit, so a stale index
  cannot masquerade as a current one: the commit is in the path.
- Text in, text out. BM25 over word and CJK-bigram tokens; no model, no
  network, no floats in the repository. The parameters that shape a score are
  recorded in the index meta, because a ranker whose parameters are implicit is
  a claim nobody can audit (AGENTS.md section 10, by analogy).
- Cheap. Building takes a second; the index is a JSON next to the commit it
  describes, in the same class as target/ and ~/tmp/bench-peers.

Usage:
    tools/mem_index.py build [--out DIR]
    tools/mem_index.py query WORDS... [--k N]
"""

from __future__ import annotations

import argparse
import json
import math
import pathlib
import re
import subprocess
import sys
from dataclasses import dataclass

ROOT = pathlib.Path(__file__).resolve().parent.parent
CORPUS = (
    "HANDOFF.md",
    "HANDOFF-archive.md",
    "HANDOFF-archive/*.md",
    "AGENTS.md",
    "README.md",
    "README.zh.md",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "docs/*.md",
    "src/**/*.rs",
    "tests/**/*.rs",
    "bench/src/**/*.py",
)
PARAMS: dict[str, float] = {"k1": 1.2, "b": 0.75}
WINDOW = 40
OVERLAP = 8
MIN_WORD = 2
WORD = re.compile(r"[a-z0-9_]+")
CJK = re.compile(r"[\u4e00-\u9fff]")
HEADING = re.compile(r"^#{1,4}\s")


@dataclass
class Chunk:
    path: str
    line: int
    terms: int
    tf: dict[str, int]


@dataclass
class Index:
    commit: str
    df: dict[str, int]
    chunks: list[Chunk]


def commit() -> str:
    return subprocess.run(
        ["git", "-C", str(ROOT), "rev-parse", "--short=12", "HEAD"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


def tokens(text: str) -> list[str]:
    lowered = text.lower()
    found = [word for word in WORD.findall(lowered) if len(word) >= MIN_WORD]
    run = ""
    for char in CJK.findall(lowered) + [""]:
        if char:
            run += char
            continue
        found += [run[i : i + 2] for i in range(len(run) - 1)]
        run = ""
    return found


def chunks_of(path: pathlib.Path) -> list[tuple[int, str]]:
    lines = path.read_text(encoding="utf-8", errors="replace").split("\n")
    pieces: list[tuple[int, str]] = []
    if path.suffix == ".md":
        start = 0
        for index, line in enumerate(lines):
            if index and HEADING.match(line) and index - start > 4:
                pieces.append((start + 1, "\n".join(lines[start:index])))
                start = index
        pieces.append((start + 1, "\n".join(lines[start:])))
    else:
        step = WINDOW - OVERLAP
        for start in range(0, max(len(lines), 1), step):
            block = lines[start : start + WINDOW]
            if block:
                pieces.append((start + 1, "\n".join(block)))
    limit = WINDOW * 8
    return [(line, body[:limit]) for line, body in pieces if body.strip()]


def build(out: pathlib.Path) -> int:
    chunks: list[Chunk] = []
    df: dict[str, int] = {}
    files = 0
    total = 0
    for pattern in CORPUS:
        for path in sorted(ROOT.glob(pattern)):
            if not path.is_file():
                continue
            files += 1
            for line, body in chunks_of(path):
                words = tokens(body)
                if not words:
                    continue
                tf: dict[str, int] = {}
                for word in words:
                    tf[word] = tf.get(word, 0) + 1
                for word in tf:
                    df[word] = df.get(word, 0) + 1
                chunks.append(Chunk(str(path.relative_to(ROOT)), line, len(words), tf))
                total += len(words)
    if not chunks:
        print("nothing to index", file=sys.stderr)
        return 1
    meta = {
        "commit": commit(),
        "params": {**PARAMS, "window": WINDOW, "overlap": OVERLAP, "cjk": "bigram"},
        "chunks": len(chunks),
        "files": files,
        "terms": len(df),
        "tokens": total,
    }
    payload = {
        "meta": meta,
        "df": df,
        "chunks": [
            {"p": c.path, "l": c.line, "n": c.terms, "tf": c.tf} for c in chunks
        ],
    }
    out.mkdir(parents=True, exist_ok=True)
    (out / "index.json").write_text(
        json.dumps(payload, separators=(",", ":")), encoding="utf-8"
    )
    print(
        f"index: {out / 'index.json'} ({len(chunks)} chunks, {files} files, {len(df)} terms)"
    )
    return 0


def int_map(value: object, where: str) -> dict[str, int]:
    if not isinstance(value, dict):
        raise SystemExit(f"{where}: expected an object")
    out: dict[str, int] = {}
    for key, item in value.items():
        if not isinstance(key, str) or not isinstance(item, int):
            raise SystemExit(f"{where}: expected string to integer")
        out[key] = item
    return out


def load() -> Index:
    path = pathlib.Path.home() / "tmp" / "molehill-mem" / commit() / "index.json"
    if not path.exists():
        raise SystemExit(
            f"no index for this commit: run 'just mem-index' (looked for {path})"
        )
    raw: object = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(raw, dict):
        raise SystemExit(f"{path}: expected an object")
    meta = raw.get("meta")
    if not isinstance(meta, dict):
        raise SystemExit(f"{path}: missing meta")
    built = meta.get("commit")
    if not isinstance(built, str):
        raise SystemExit(f"{path}: missing the commit the index was built at")
    rows = raw.get("chunks")
    if not isinstance(rows, list):
        raise SystemExit(f"{path}: missing chunks")
    chunks: list[Chunk] = []
    for row in rows:
        if not isinstance(row, dict):
            raise SystemExit(f"{path}: a chunk is not an object")
        path_value, line_value, terms_value = row.get("p"), row.get("l"), row.get("n")
        if not isinstance(path_value, str) or not isinstance(line_value, int):
            raise SystemExit(f"{path}: a chunk lost its location")
        if not isinstance(terms_value, int):
            raise SystemExit(f"{path}: a chunk lost its length")
        chunks.append(
            Chunk(
                path_value,
                line_value,
                terms_value,
                int_map(row.get("tf"), f"{path}: tf"),
            )
        )
    return Index(built, int_map(raw.get("df"), f"{path}: df"), chunks)


def query(words: list[str], k: int) -> int:
    index = load()
    wanted = tokens(" ".join(words))
    if not wanted:
        print("no searchable words", file=sys.stderr)
        return 1
    average = sum(chunk.terms for chunk in index.chunks) / len(index.chunks)
    k1, b = PARAMS["k1"], PARAMS["b"]
    scored: list[tuple[float, Chunk]] = []
    for chunk in index.chunks:
        score = 0.0
        for term in set(wanted):
            count = chunk.tf.get(term, 0)
            if not count:
                continue
            seen = index.df.get(term, 0)
            idf = math.log(1 + (len(index.chunks) - seen + 0.5) / (seen + 0.5))
            score += (
                idf
                * count
                * (k1 + 1)
                / (count + k1 * (1 - b + b * chunk.terms / average))
            )
        if score:
            scored.append((score, chunk))
    if not scored:
        print("no chunk carries any of those words", file=sys.stderr)
        return 1
    scored.sort(key=lambda pair: pair[0], reverse=True)
    for score, chunk in scored[:k]:
        lines = (
            (ROOT / chunk.path)
            .read_text(encoding="utf-8", errors="replace")
            .split("\n")
        )
        head = " ".join("\n".join(lines[chunk.line - 1 : chunk.line + 2]).split())[:150]
        print(f"{score:6.2f}  {chunk.path}:{chunk.line}")
        print(f"        {head}")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="rank this repository's decision record")
    sub = ap.add_subparsers(dest="command", required=True)
    build_cmd = sub.add_parser("build", help="index the corpus at this commit")
    build_cmd.add_argument("--out", type=pathlib.Path, default=None)
    query_cmd = sub.add_parser("query", help="rank the index for these words")
    query_cmd.add_argument("words", nargs="+")
    query_cmd.add_argument("--k", type=int, default=8)
    args = ap.parse_args()
    if args.command == "build":
        out = args.out or (pathlib.Path.home() / "tmp" / "molehill-mem" / commit())
        return build(out)
    return query(args.words, args.k)


if __name__ == "__main__":
    raise SystemExit(main())
