"""Writes src/twin: the code of codec/ and of twin/from_rattle as plain Rust, for cargo.

It drops contracts, ghost items and Rattle's own attributes, and renames the crates to modules. Nothing else changes.
"""

############### Imports and constants
import re
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "src" / "twin"
CODEC = ["adler32", "blocks", "crc32", "gunzip", "symbols", "unzlib", "whole", "zdeflate", "zencode", "zinflate"]
FROM_RATTLE = ["bytes", "common"]
SOURCES = {name: ROOT / "codec" / name / "src" for name in CODEC} | {
    name: ROOT / "twin" / "from_rattle" / name / "src" for name in FROM_RATTLE
}
HEADER = "// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.\n"
TOKEN = re.compile(
    r"""(?P<comment>//[^\n]*|/\*.*?\*/)|(?P<string>b?"(?:\\.|[^"\\])*")|(?P<char>b?'(?:\\.[^']*|[^'\\])')"""
    r"""|(?P<life>'\w+)|(?P<word>\w+)|(?P<space>\s+)|(?P<sign>.)""",
    re.S,
)
CLAUSES = {"requires", "ensures", "always", "panics_only_if"}
MARKS = re.compile(r"#!?\[(?:total|never_panics|partial|unconfined|targets\([^)]*\))\]\n?[ ]*")


############### Text
def group_end(text: str, start: int) -> int:
    """The place after the brace that closes the one at start. AnTT has quotes in names, so only braces count."""
    depth = 0
    for at in range(start, len(text)):
        depth += {"{": 1, "}": -1}.get(text[at], 0)
        if depth == 0:
            return at + 1
    raise ValueError(f"no end for the brace at {start}")


def match_end(pattern: str, text: str, at: int) -> int | None:
    found = re.compile(pattern, re.S).match(text, at)
    return found.end() if found else None


def erased_end(word: str, text: str, at: int) -> int | None:
    """Where the erased item that starts with this word at this place ends, or None if it stays."""
    if word in CLAUSES:
        brace = match_end(r"\w+\s+(?:\w+\s+)?(?=\{)", text, at)
        return None if brace is None else group_end(text, brace)
    if word == "ghost":
        brace = match_end(r"ghost\s+(?:\w+\s*[:=]\s*)?(?=\{)", text, at)
        return match_end(r"[;,]?", text, group_end(text, brace))
    if word == "prove":
        brace = match_end(r"prove!\s*(?=\{)", text, at)
        return None if brace is None else match_end(r";?", text, group_end(text, brace))
    if word == "impl":
        brace = match_end(r"impl(?:<[^{]*?>)?\s+Model\s+for\s+[^{]*(?=\{)", text, at)
        return None if brace is None else group_end(text, brace)
    return None


def without_proofs(text: str) -> str:
    kept, at = [], 0
    while at < len(text):
        token = TOKEN.match(text, at)
        end = erased_end(token["word"], text, at) if token["word"] else None
        kept.append("" if end else token[0])
        at = end or token.end()
    return "".join(kept)


def without_marks(text: str) -> str:
    derives = re.sub(
        r"#\[derive\(([^)]*)\)\]",
        lambda m: f"#[derive({', '.join(x for x in re.split(r',\s*', m[1]) if x and x != 'Drop')})]",
        MARKS.sub("", text),
    )
    plain = re.sub(r"[ ]*#\[derive\(\)\]\n", "", derives)
    return re.sub(r"use core::marker::Model;\n", "", plain)


def with_modules(text: str, crate: str) -> str:
    """The paths of crates become those of modules."""
    own = re.sub(r"\bcrate::", f"crate::twin::{crate}::", text)
    others = "|".join(name for name in SOURCES if name != crate)
    moved = re.sub(rf"(?<![\w:])(?:flate2_)?({others})::", r"crate::twin::\1::", own)
    shimmed = re.sub(r"\bcore::simd::(?:prelude::)?|\bcore::slice::(?=chunk_at_mut)|\bstd::vec::(?=Zeroable)", "crate::twin::shim::", moved)
    needs = re.search(r"\bVec::zeroed\(|\.extend_zeroed\(|\.extend_from_bytes\(", shimmed)
    return re.sub(r"(?m)^(?=(?:pub )?(?:use|mod|fn|const|struct) )", "use crate::twin::shim::Zeroed;\n", shimmed, count=1) if needs else shimmed


def tidy(text: str) -> str:
    """No space that only erased text had around it."""
    no_trailing = re.sub(r"[ \t]+\n", "\n", text)
    joined = re.sub(r"\n(?:[ \t]*\n)+(?=[ \t]*[{}])", "\n", no_trailing)
    return re.sub(r"\n{3,}", "\n\n", joined)


def twin(text: str, crate: str) -> str:
    return HEADER + tidy(with_modules(without_marks(without_proofs(text)), crate))


def target(crate: str, path: Path) -> Path:
    inside = path.relative_to(SOURCES[crate]).with_suffix(".rs")
    return OUT / crate / ("mod.rs" if str(inside) == "lib.rs" else inside)


############### Files
FILES = {target(crate, path): twin(path.read_text(), crate) for crate, folder in SOURCES.items() for path in sorted(folder.rglob("*.rt"))}

for crate in SOURCES:
    shutil.rmtree(OUT / crate, ignore_errors=True)
for path, text in FILES.items():
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)

print(f"{len(FILES)} files, {sum(text.count(chr(10)) for text in FILES.values())} lines")
