"""Writes JSON files with documents from another directory in their strings.

    python3 oracle/generate_embedded.py <documents> <directory> <seed> <count>

The strings are escaped in different ways. The documents can come from generate_html.py.
"""

import random
import sys
from pathlib import Path

source, directory, seed, count = Path(sys.argv[1]), Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
rng = random.Random(seed)
documents = [path.read_bytes().decode("utf-8") for path in sorted(source.glob("*.html"))]

KEYS = ["body", "text", "html", "id", "title", "description", "url", "width", "é", ""]
ESCAPES = {"\n": "\\n", "\r": "\\r", "\t": "\\t", "\\": "\\\\"}


def string():
    quote = "'" if rng.random() < 0.1 else '"'
    slash, extended = rng.choice(["/", "\\/"]), rng.random() < 0.2
    result = []
    for c in rng.choice(documents) if rng.random() < 0.8 else rng.choice(["", "plain", "a & b"]):
        if c == quote:
            # Tikal does not understand an escaped apostrophe.
            result.append('\\"' if c == '"' else "\\u2019")
        elif c == "/":
            result.append(slash)
        elif c in ESCAPES:
            result.append(ESCAPES[c])
        elif c < " " or (c > "~" and extended):
            units = c.encode("utf-16-be")
            result += [f"\\u{units[i]:02x}{units[i + 1]:02x}" for i in range(0, len(units), 2)]
        else:
            result.append(c)
    return quote + "".join(result) + quote


def value(depth):
    kind = rng.random()
    if depth < 3 and kind < 0.2:
        return "[" + ", ".join(value(depth + 1) for _ in range(rng.randrange(4))) + "]"
    if depth < 3 and kind < 0.45:
        return members(depth + 1)
    return string()


def members(depth):
    keys = rng.sample(KEYS, rng.randrange(1, 6))
    return "{" + ",\n".join(f'"{key}": {value(depth)}' for key in keys) + "}"


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    text = members(0) if rng.random() < 0.95 else string()
    (directory / f"{seed}-{i:04}.json").write_text(text, "utf-8", newline="")
