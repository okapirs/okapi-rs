"""Writes random JSON files that lean on the odd corners of Okapi's grammar.

    python3 oracle/generate.py <directory> <seed> <count> [--broken]

With --broken each file has a few characters removed or added. Input on which the
port differs from Okapi on purpose (see okapi-json's documentation) is left out.
"""

import random
import sys
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
broken = "--broken" in sys.argv
rng = random.Random(seed)

KEYS = ["id", "guid", "title", "description", "name", "url", "width", "text", "body", "a/b",
        "é", "zażółć", "k\\\\n", "\\u00e9t", "type", "$x", "date", "sku", "count"]
TEXT = ["Hello", " ", "<b>", "</b>", "{0}", "%s", "&amp;", "]]>", "\\n", "\\t", "\\r", "\\\\", "\\/", "/",
        "ż", "日本", "😀", "\\u017c", "\\ud83d\\ude00", "'", "\\\"", "a > b", "{name}", "\u00a0", "ａ"]
SPACE = ["", "", "", " ", "\n", "\t", "\r\n", "  ", "\u00a0", "/* c /* n */ d */", "// x\n", "# y\n", "<!-- z -->"]
WORDS = ["true", "false", "null", "-1", "0", "12.5e-3", "1E+9", "007", "sym_1", "trueish", "żółw", "٣"]


def space():
    return rng.choice(SPACE)


def string(parts):
    body = "".join(parts)
    if rng.random() < 0.15 and '\\"' not in body and "'" not in body:
        return f"'{body}'"
    return f'"{body}"'


def key():
    if rng.random() < 0.15:
        return rng.choice(["foo", "$id", "id", "title", "true", "null", "12"])
    if rng.random() < 0.01:
        return '""'  # rare, since it can crash Okapi
    return string([rng.choice(KEYS)])


def value(depth):
    kind = rng.random()
    if depth < 5 and kind < 0.22:
        members = [f"{space()}{key()}{space()}:{space()}{value(depth + 1)}{space()}" for _ in range(rng.randrange(6))]
        return "{" + (",".join(members) or space()) + "}"
    if depth < 5 and kind < 0.36:
        items = [f"{space()}{value(depth + 1)}{space()}" for _ in range(rng.randrange(5))]
        return "[" + (",".join(items) or space()) + "]"
    if kind < 0.5:
        return rng.choice(WORDS)
    return string(rng.choices(TEXT, k=rng.randrange(6)))


def document():
    members = [f"{space()}{key()}{space()}:{space()}{value(1)}{space()}" for _ in range(rng.randrange(1, 9))]
    return space() + "{" + ",".join(members) + "}" + space()


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    text = document()
    if broken:
        for _ in range(rng.randrange(1, 3)):
            at = rng.randrange(len(text))
            text = text[:at] + rng.choice(["", ",", "}", "]", ":", '"', "x", "-"]) + text[at + 1:]
    (directory / f"{seed}-{i:04}.json").write_text(text, "utf-8", newline="")
