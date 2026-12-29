"""Writes random HTML files, valid and otherwise, for compare.sh.

    python3 oracle/generate_html.py <directory> <seed> <count> [--broken]

With --broken each file has a few characters removed or added. Input on which the
port differs from Okapi on purpose (see okapi-html's documentation) is left out,
such as control characters, `<track>` and encodings other than UTF-8.
"""

import random
import sys
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
broken = "--broken" in sys.argv
rng = random.Random(seed)

BLOCKS = ["p", "p", "div", "div", "h1", "ul", "li", "li", "td", "tr", "table", "dl", "dt", "dd", "pre",
          "blockquote", "form", "center", "section", "address", "title", "optgroup", "option", "custom"]
INLINE = ["b", "b", "i", "i", "a", "a", "em", "span", "span", "font", "code", "button", "label", "select",
          "textarea", "sub", "ruby", "U", "Strong"]
VOID = ["br", "br", "img", "img", "input", "hr", "wbr", "meta", "link", "param", "area", "base"]
WORDS = ["Hello", "world", "a", "x", "zażółć", "日本", "😀", "VAR1", "5 < 6", "a & b", "]]>", ">", "\"q\"", "it's",
         "{0}", "\u00a0", "\u200b", "R&D", "100%"]
REFERENCES = ["&amp;", "&lt;", "&gt;", "&nbsp;", "&copy;", "&copy", "&eacute;", "&#8364;", "&#x20AC;", "&#65", "&#32;",
              "&apos;", "&quot;", "&hellip;", "&unknown;", "&#55357;&#56832;", "&euro x", "&;", "&#;", "&#10;"]
SPACE = [" ", " ", " ", "\n", "  ", "\t", "\r\n", " \n "]
ODD = ["<!-- c -->", "<!-- <b> -->", "<!--x--><!--y-->", "<?php echo 1 ?>", "<%= x %>", "<%-- c --%>", "<![CDATA[ c  <b>d ]]>",
       "<!ENTITY a \"b\">", "<script>if (a<b && c) '</b>';</script>", "<style>p { a: b }</style>", "<script src=x></script>",
       "<", "</", "<3", "< b>", "</p x>", "<!x>", "<!-- open", "<script/>", "<br/ >", "<?xml version='1.0'?>"]
VALUES = ["", "a", "one two", " padded ", "a  b", "&lt;x&gt;", "R&D", "&eacute;t&eacute;", "é", "日", "😀", "yes", "no",
          "x/y.html?a=1&b=2", "it's", "VAR2 x", "a > b", "a\nb"]
NAMES = ["title", "alt", "href", "src", "class", "id", "lang", "dir", "xml:lang", "value", "label", "placeholder",
         "accesskey", "translate", "translate", "type", "name", "content", "http-equiv", "summary", "aria-label", "TITLE",
         "xml:space", "abbr", "checked", "data-x"]


def attribute():
    name = rng.choice(NAMES)
    if name == "translate":
        value = rng.choice(["yes", "no", "no", "NO", "x"])
    elif name in ("lang", "xml:lang"):
        value = rng.choice(["en", "en", "EN-us", "de"])
    elif name == "type":
        value = rng.choice(["text", "hidden", "submit", "image"])
    elif name == "name":
        value = rng.choice(["keywords", "description", "author", "x"])
    elif name == "http-equiv":
        value = rng.choice(["content-language", "keywords", "refresh"])
    elif name == "xml:space":
        value = rng.choice(["preserve", "default"])
    else:
        value = rng.choice(VALUES)
    style = rng.random()
    if style < 0.05:
        return name
    if style < 0.2:
        # Without quotes a value ends at the first space.
        return f"{name}={rng.choice(['', ' '])}" + "".join(c for c in value if c not in " \"'<>\n")
    quote = "'" if style < 0.35 else '"'
    equals = rng.choice(["=", "=", "=", " = "])
    return f"{name}{equals}{quote}{value.replace(quote, '')}{quote}"


def tag(name, closed=False):
    parts = [name, *(attribute() for _ in range(rng.choice([0, 0, 0, 1, 1, 2, 4])))]
    end = "/>" if closed else ">"
    return "<" + " ".join(parts) + rng.choice(["", "", "", " "]) + end


def content(depth):
    parts = []
    for _ in range(rng.randrange(1, 6)):
        kind = rng.random()
        if kind < 0.35 or depth > 5:
            parts.append(rng.choice(WORDS))
        elif kind < 0.42:
            parts.append(rng.choice(REFERENCES))
        elif kind < 0.5:
            parts.append(rng.choice(ODD))
        elif kind < 0.6:
            parts.append(tag(rng.choice(VOID), rng.random() < 0.3))
        elif kind < 0.63:
            parts.append(tag(rng.choice(BLOCKS + INLINE), True))
        else:
            name = rng.choice(BLOCKS if rng.random() < 0.5 else INLINE)
            parts += [tag(name), content(depth + 1)]
            if rng.random() < 0.85:
                parts.append(f"</{name}>")
            if rng.random() < 0.05:
                parts.append(f"</{rng.choice(BLOCKS + INLINE)}>")
        if rng.random() < 0.5:
            parts.append(rng.choice(SPACE))
    return "".join(parts)


def document():
    body = content(0) + content(0)
    if rng.random() < 0.4:
        return body
    namespace = rng.choice(["", "", ' xmlns="http://www.w3.org/1999/xhtml"', ' xmlns="urn:x"', " lang=en dir=ltr"])
    charset = rng.choice(["", "", '<meta charset="utf-8">'])
    doctype = rng.choice(["", "<!DOCTYPE html>\n", '<!DOCTYPE html [ <!ENTITY a "b>"> ]>'])
    return f"{doctype}<html{namespace}><head>{charset}<title>T</title></head>\n<body>{body}</body></html>\n"


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    text = document()
    if broken:
        for _ in range(rng.randrange(1, 4)):
            at = rng.randrange(len(text))
            text = text[:at] + rng.choice(["", "", "<", ">", '"', "'", "/", "=", "&", " "]) + text[at + 1:]
    (directory / f"{seed}-{i:04}.html").write_text(text, "utf-8", newline="")
