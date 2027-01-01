"""Writes src/twin: the code of codec/ and of twin/from_rattle as plain Rust, for cargo.

It drops contracts, ghost items, machine code and Rattle's own attributes, and renames the crates to modules. HINTS and RENAMED
add lengths that the proofs know, for speed, and CUTS leaves out what nothing calls. src/twin/bytes.rs, shim.rs and mod.rs are
written by hand.
"""

############### Imports and constants
import re
import shutil
from functools import reduce
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "src" / "twin"
CODEC = ["adler32", "blocks", "crc32", "gunzip", "symbols", "unzlib", "whole", "zdeflate", "zencode", "zinflate"]
FROM_RATTLE = ["common", "deflate", "wide_blocks"]
# Rattle's own crate blocks, beside the one in codec/ that has its name in src/twin.
OF_RATTLE = {"deflate": {"blocks": "wide_blocks"}}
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

# What the proofs know and rustc doesn't: lengths, put in after the first line of the text given here. Each is checked when it
# runs, so a wrong one could only panic.
HINTS = {
    "zdeflate/planned.rs": {
        "    let (start, mut i) = (from & 0xffff, 0);\n": """\
    assert!(len <= PART);
    let links = &links[..len];
    let (leads, tags) = leads.split_at_mut(PART);
    let (leads, tags) = (&mut leads[..len], &mut tags[..len]);
""",
        "    let limit = if long < 8 { 1u64 << (8 * long) } else { 0 };\n": """\
    assert!(len <= PART);
    let (Some(window), Some(leads), Some(table)) =
        (window.first_chunk::<WINDOW>(), leads.first_chunk::<{ 4 * PART }>(), table.first_chunk_mut::<TABLE>())
    else {
        panic!("a short table");
    };
""",
    },
    "zdeflate/links.rs": {
        "        let (mask, shift) = (self.mask, self.shift);\n": "        let data = &data[from..][..count + 7];\n",
        "            self.earlier.split_at_mut(from & self.mask).1,\n        );\n": """\
        let earlier = &mut earlier[..count];
        assert!(mask < heads.len());
""",
    },
}
# What `whole` has no use for, since it asks Rattle's `deflate` for level 1 alone. The files for it aren't in twin/from_rattle.
CUTS = {
    "deflate/mod.rs": {
        ("mod lazy;\n", "mod links;\n"): "",
        ("mod planned;\n", "mod prices;\n"): "",
        ("mod two_tables;\n", "mod wide_plan;\n"): "",
        ("use planned::Effort;\n", "use planned::Effort;\n"): "",
        ("    let effort = match level {\n", "    let effort = match level {\n"): "    match level {\n",
        ("        3 => return two_tables::", "    planned::search(data, &effort, is_wide, blocks)\n"): """\
        _ => panic!("the twin has no such level"),
    }
""",
    },
    "wide_blocks/tokens.rs": {
        ("use crate::twin::shim::{ToBytes, ", "u32x8};\n"): "",
        ("    let both: u32x8 = ", ".to_array()\n"): """\
    std::array::from_fn(|i| bytes[2 * i] as u32 + ((bytes[2 * i + 1] as u32) << 23) + 0x8000_0000)
""",
    },
}
# The same things by the names that the hints give them.
RENAMED = {
    "zdeflate/planned.rs": {"        leads[PART + i] = tag(": "        tags[i] = tag("},
    "zdeflate/links.rs": {"(load64(data, from + i).": "(load64(data, i)."},
}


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
    if word == "asm":
        return match_end(r"asm\s+(?=fn\b)", text, at)
    if word == "for":
        code = match_end(r'for\s+"[^"]*"\s+(?=\{)', text, at)
        return None if code is None else group_end(text, code)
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
    others = "|".join(name for name in [*SOURCES, "bytes"] if name != crate)
    moved = re.sub(rf"(?<![\w:])(?:flate2_)?({others})::", r"crate::twin::\1::", own)
    renamed = reduce(lambda t, pair: re.sub(rf"\bcrate::twin::{pair[0]}::", f"crate::twin::{pair[1]}::", t), OF_RATTLE.get(crate, {}).items(), moved)
    shimmed = re.sub(r"\bcore::simd::(?:prelude::)?|\bcore::slice::(?=chunk_at_mut)|\bstd::vec::(?=Zeroable)", "crate::twin::shim::", renamed)
    needs = re.search(r"\bVec::zeroed\(|\.extend_zeroed\(|\.extend_from_bytes\(", shimmed)
    return re.sub(r"(?m)^(?=(?:pub )?(?:use|mod|fn|const|struct) )", "use crate::twin::shim::Zeroed;\n", shimmed, count=1) if needs else shimmed


def tidy(text: str) -> str:
    """No space that only erased text had around it."""
    no_trailing = re.sub(r"[ \t]+\n", "\n", text)
    joined = re.sub(r"\n(?:[ \t]*\n)+(?=[ \t]*[{}])", "\n", no_trailing)
    return re.sub(r"\n{3,}", "\n\n", joined)


def twin(text: str, crate: str) -> str:
    return HEADER + tidy(with_modules(without_marks(without_proofs(text)), crate))


def replaced(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise ValueError(f"{text.count(old)} places for a hint: {old}")
    return text.replace(old, new)


def cut(text: str, start: str, end: str, new: str) -> str:
    if text.count(start) != 1:
        raise ValueError(f"{text.count(start)} places for a cut: {start}")
    at = text.index(start)
    return text[:at] + new + text[text.index(end, at) + len(end) :]


def hinted(text: str, name: str) -> str:
    after = reduce(lambda t, hint: replaced(t, hint[0], hint[0] + hint[1]), HINTS.get(name, {}).items(), text)
    renamed = reduce(lambda t, pair: replaced(t, *pair), RENAMED.get(name, {}).items(), after)
    return reduce(lambda t, item: cut(t, *item[0], item[1]), CUTS.get(name, {}).items(), renamed)


def target(crate: str, path: Path) -> Path:
    inside = path.relative_to(SOURCES[crate]).with_suffix(".rs")
    return OUT / crate / ("mod.rs" if str(inside) == "lib.rs" else inside)


############### Files
PLACES = [(crate, path) for crate, folder in SOURCES.items() for path in sorted(folder.rglob("*.rt"))]
NAMES = {path: str(target(crate, path).relative_to(OUT)) for crate, path in PLACES}
FILES = {
    OUT / NAMES[path]: hinted(twin(path.read_text(), crate), NAMES[path]) for crate, path in PLACES
}

for crate in SOURCES:
    shutil.rmtree(OUT / crate, ignore_errors=True)
for path, text in FILES.items():
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)

print(f"{len(FILES)} files, {sum(text.count(chr(10)) for text in FILES.values())} lines")
