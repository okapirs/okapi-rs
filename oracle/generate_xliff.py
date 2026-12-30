"""Writes random XLIFF 1.2 files, some as Trados Studio does, for compare.sh.

    python3 oracle/generate_xliff.py <directory> <seed> <count> [--broken]

With --broken each file has a few characters removed or added. What the port shows in
another way on purpose (see XliffFilter's documentation) is left out, such as metadata of
ITS, and a <sub> or a comment of Trados Studio in a <seg-source> or <alt-trans>.
"""

import itertools
import random
import re
import sys
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
broken = "--broken" in sys.argv
rng = random.Random(seed)

WORDS = ["Hello", "world", "a", "x", "zażółć", "日本", "😀", "5 &lt; 6", "a &amp; b", "&gt;", ">", "\"q\"", "it's", "{0}", "\u00a0",
         "&#160;", "&#x20AC;", "&#10;", "&quot;", "100%", "Text.", "&lt;b&gt;bold&lt;/b&gt;", "<![CDATA[a < b & c]]>", "<!-- c -->",
         "]]&gt;"]
SPACE = [" ", " ", " ", "\n", "  ", "\t", "\r\n", "\n      "]
TYPES = ["bold", "italic", "link", "x-own", "image", ""]
MARKS = ['mtype="term"', 'mtype="term"', 'mtype="x-own" comment="a &lt; &quot;b&quot;"', 'mtype="phrase"', 'comment="c"',
         'mtype="protected"', 'mtype="x-sdl-location"', 'mtype="abbrev" xml:lang="fr"', 'mid="700"',
         'mtype="x-own" mid="800"']
COMMENT = 'mtype="x-sdl-comment"'
RID = ' rid="{}"'
MARKUP = ["&lt;b>", "&lt;/b>", "&lt;br/>", "{1}", "", "&lt;img alt=\"", "%s"]


def some(probability, text):
    return text if rng.random() < probability else ""


def code_attributes():
    return (some(0.2, f' ctype="{rng.choice(TYPES)}"') + some(0.1, ' equiv-text="{0}"') + some(0.1, ' clone="no"')
            + some(0.1, f' xid="{rng.randrange(9)}"'))


numbers = iter(())


def number():
    """The id of a code, which is another one each time in most of the files."""
    return next(numbers, None) or rng.randrange(1, 7)


def inline(depth=0, subs=False):
    parts = []
    for _ in range(rng.randrange(1, 6)):
        kind, own = rng.random(), number()
        more = code_attributes()
        inner = (lambda: inline(depth + 1, subs)) if depth < 4 else (lambda: "deep")
        if kind < 0.5:
            parts.append(rng.choice(WORDS))
        elif kind < 0.62:
            parts.append(f'<g id="{own}"{more}>{inner()}</g>')
        elif kind < 0.7:
            parts.append(f'<x id="{own}"{more}/>')
        elif kind < 0.78:
            sub = some(0.2 * subs, f"<sub>{inner()}</sub>{rng.choice(MARKUP)}")
            parts.append(f'<ph id="{own}"{more}>{rng.choice(MARKUP)}{sub}</ph>')
        elif kind < 0.88:
            parts.append(f'<bpt id="{own}"{more}>&lt;i></bpt>{inner()}<ept id="{own}">&lt;/i></ept>')
        elif kind < 0.9:
            parts.append(f'<mrk {rng.choice([*MARKS, COMMENT] if subs else MARKS)}>{inner()}</mrk>')
        elif kind < 0.94:
            parts.append(f'<bx id="{own}"{some(0.3, RID.format(own))}/>{inner()}<ex id="{own}"/>')
        else:
            place = rng.choice(["open", "close"])
            parts.append(f'<it id="{own}" pos="{place}"{more}>&lt;u></it>')
        if rng.random() < 0.6:
            parts.append(rng.choice(SPACE))
    return "".join(parts)


def segments(texts, changed=False):
    """The texts as segments, and as they are without them."""
    parts = []
    for number, text in enumerate(texts):
        if changed and rng.random() < 0.5:
            text = inline()
        parts.append(f'<mrk mtype="seg" mid="{number}">{text}</mrk>')
    between = rng.choice(["", " ", " "])
    return between.join(parts), between.join(texts)


def note():
    where = rng.choice(["", "", ' annotates="source"', ' annotates="target"', ' from="dev"', ' priority="1"'])
    return f"<note{where}>{rng.choice(WORDS[:8])} note</note>\n"


def context():
    return ('<context-group purpose="location"><context context-type="sourcefile">a.c</context>'
            '<context context-type="linenumber">7</context></context-group>\n')


def alternative():
    quality = rng.choice(["", ' match-quality="85"', ' match-quality="100%"', ' match-quality="x"'])
    origin = some(0.3, ' origin="tm"')
    return f"<alt-trans{quality}{origin}><source>{inline()}</source><target>{inline()}</target></alt-trans>\n"


def unit(number):
    global numbers
    numbers = itertools.count(1) if has_own_numbers else iter(())
    attributes = some(0.3, f' resname="name{number}"') + some(0.15, ' translate="no"') + some(0.15, ' approved="yes"')
    attributes += some(0.2, ' xml:space="preserve"') + some(0.1, ' restype="x-p"') + some(0.1, ' maxwidth="20" size-unit="char"')
    state = some(0.3, f' state="{rng.choice(["new", "translated", "final", "x-own", "needs-translation"])}"')
    if rng.random() < 0.35:
        texts = [inline() for _ in range(rng.randrange(1, 4))]
        # The two have to have the same text.
        marked, source = segments(texts)
        body = f"<source>{source}</source>\n<seg-source>{marked}</seg-source>\n"
        body += some(0.7, f"<target{state}>{segments(texts, True)[0]}</target>\n")
    else:
        body = f"<source>{inline(subs=True)}</source>\n"
        body += rng.choice(["", "", f"<target{state}>{inline(subs=True)}</target>\n", f"<target{state}/>\n"])
    body += some(0.2, note()) + some(0.1, note()) + some(0.1, context())
    if "<target" in body:
        body += some(0.2, alternative()) + some(0.1, alternative())
    return f'<trans-unit id="{number}"{attributes}>\n{body}</trans-unit>\n'


def body():
    parts = []
    for number in range(1, rng.randrange(2, 7)):
        if rng.random() < 0.2:
            attributes = some(0.5, f' id="g{number}"') + some(0.4, ' resname="group"') + some(0.2, ' restype="x-table"')
            attributes += some(0.1, ' translate="no"')
            parts.append(f"<group{attributes}>\n{some(0.3, context())}{unit(f'{number}a')}{some(0.5, unit(f'{number}b'))}</group>\n")
        else:
            parts.append(unit(number))
    return "".join(parts)


def with_odd_codes(text):
    """Some codes without a number or with a name, and wrong places of half ones."""

    def odd(match):
        return match[1] + rng.choice(["", ' id=""', ' id="a7"', ' id="-3"', match[2]]) if rng.random() < 0.15 else match[0]

    text = re.sub(r'(<(?:g|x|ph|it|bpt|ept|bx|ex))( id="\d+")', odd, text)
    return re.sub(r' pos="\w+"', lambda match: rng.choice([match[0], match[0], ' pos="end"', ' pos="begin"', ' pos="x"', ""]), text)


def document():
    global has_own_numbers
    has_own_numbers = rng.random() < 0.7
    declaration = rng.choice(["", '<?xml version="1.0"?>\n', '<?xml version="1.0" encoding="utf-8"?>\n'])
    files = []
    for number in range(rng.choice([1, 1, 1, 2])):
        target = rng.choice([' target-language="pl"', ' target-language="pl"', "", ' target-language="de"'])
        header = some(0.4, "<header><note>head</note></header>\n")
        kind = rng.choice(["plaintext", "html", "x-own", "xml"])
        files.append(f'<file original="{number}\\doc.x" source-language="en"{target} datatype="{kind}">\n{header}<body>\n{body()}</body>\n</file>\n')
    text = "".join(files)
    if rng.random() < 0.15:
        text = with_odd_codes(text)
    name = "urn:oasis:names:tc:xliff:document:1.2"
    if rng.random() < 0.15:
        # A prefix for all elements but not for what looks like one in a CDATA section.
        for element in ["file", "header", "note", "body", "group", "trans-unit", "source", "seg-source", "target", "mrk", "g", "x", "ph", "sub",
                        "bpt", "ept", "bx", "ex", "it", "alt-trans", "context-group", "context"]:
            for end in " >/":
                text = text.replace(f"<{element}{end}", f"<n:{element}{end}").replace(f"</{element}{end}", f"</n:{element}{end}")
        return f'{declaration}<n:xliff version="1.2" xmlns:n="{name}">\n{text}</n:xliff>\n'
    return f'{declaration}<xliff version="1.2" xmlns="{name}">\n{text}</xliff>\n'


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    text = document()
    if broken:
        for _ in range(rng.randrange(1, 4)):
            at = rng.randrange(len(text))
            text = text[:at] + rng.choice(["", "", "<", ">", '"', "'", "/", "=", "&", " "]) + text[at + 1:]
    (directory / f"{seed}-{i:04}.xliff").write_text(text, "utf-8", newline="")
