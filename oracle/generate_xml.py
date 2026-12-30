"""Writes random XML files, DITA and others, for compare.sh.

    python3 oracle/generate_xml.py <directory> <seed> <count> [--broken]

With --broken each file has a few characters removed or added. Input on which the
port differs from Okapi on purpose (see XmlStreamFilter's documentation) is left out,
such as entities that the document defines.
"""

import random
import sys
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
broken = "--broken" in sys.argv
rng = random.Random(seed)

# Elements of DITA with different rules, and names that only other configurations know.
BLOCKS = ["p", "p", "p", "title", "section", "ul", "li", "li", "entry", "note", "lq", "topicref", "data", "pre", "codeblock",
          "lines", "draft-comment", "shape", "desc", "map", "body", "value", "item", "x:para", "Data", "table", "td"]
INLINE = ["b", "b", "i", "i", "ph", "xref", "keyword", "q", "term", "image", "state", "codeph", "indexterm", "fn", "span", "B"]
WORDS = ["Hello", "world", "a", "x", "zażółć", "日本", "😀", "VAR1", "5 &lt; 6", "a &amp; b", "&gt;", ">", "\"q\"", "it's",
         "{0}", "\u00a0", "\u200b", "R&amp;D", "100%", "${x}", "Text.", "&lt;b&gt;bold&lt;/b&gt;", "&lt;p title=\"t\"&gt;in&lt;/p&gt;"]
REFERENCES = ["&amp;", "&lt;", "&gt;", "&#8364;", "&#x20AC;", "&#32;", "&apos;", "&quot;", "&#10;", "&#160;", "&#xA0;", "&#x1F600;",
              "&#38;lt;"]
SPACE = [" ", " ", " ", "\n", "  ", "\t", "\r\n", " \n "]
CDATA = ["c", "", " ", "a < b & c", "<b>bold</b> text", "<p title='t'>One</p><p>Two</p>", "&amp; &copy;", "\n  <ul><li>x</li>\n</ul> ",
         "<img alt=\"pic\"> after", "zażółć", "]] >", "<script>x</script>y", "a<br/>b"]
ODD = ["<!-- c -->", "<!-- <b> -->", "<!--x--><!--y-->", "<?pi some data?>", "<?xm-replace_text {x}?>"]
VALUES = ["", "a", "one two", " padded ", "a  b", "&lt;x&gt;", "R&amp;D", "é", "日", "😀", "yes", "no", "x/y.dita#a/b", "it's", "VAR2 x",
          "a > b", "a\nb", "&#10;", "&lt;b&gt;x&lt;/b&gt; y"]
NAMES = ["title", "alt", "href", "class", "id", "id", "xml:id", "xml:lang", "xml:space", "translate", "translate", "navtitle", "content",
         "label", "othertype", "reftitle", "value", "placement", "name", "outputclass", "standby", "summary", "x:y", "Title"]


def attribute():
    name = rng.choice(NAMES)
    if name == "translate":
        value = rng.choice(["yes", "no", "no", "NO", "x"])
    elif name == "xml:lang":
        value = rng.choice(["en", "en", "EN-us", "de"])
    elif name == "xml:space":
        value = rng.choice(["preserve", "default"])
    elif name == "placement":
        value = rng.choice(["break", "inline"])
    else:
        value = rng.choice(VALUES)
    quote = "'" if rng.random() < 0.15 else '"'
    equals = rng.choice(["=", "=", "=", " = "])
    return name, f"{name}{equals}{quote}{value.replace(quote, '')}{quote}"


def tag(name, closed=False):
    attributes = dict(attribute() for _ in range(rng.choice([0, 0, 0, 1, 1, 2, 4])))
    space = rng.choice([" ", " ", " ", "\n  "])
    end = "/>" if closed else ">"
    return "<" + space.join([name, *attributes.values()]) + rng.choice(["", "", "", " "]) + end


def content(depth):
    parts = []
    for _ in range(rng.randrange(1, 6)):
        kind = rng.random()
        if kind < 0.35 or depth > 5:
            parts.append(rng.choice(WORDS))
        elif kind < 0.42:
            parts.append(rng.choice(REFERENCES))
        elif kind < 0.46:
            parts.append(rng.choice(ODD))
        elif kind < 0.52:
            parts.append(f"<![CDATA[{rng.choice(CDATA)}]]>")
        elif kind < 0.62:
            parts.append(tag(rng.choice(BLOCKS + INLINE), True))
        else:
            name = rng.choice(BLOCKS if rng.random() < 0.5 else INLINE)
            parts += [tag(name), content(depth + 1), f"</{name}{rng.choice(['', '', '', ' '])}>"]
        if rng.random() < 0.5:
            parts.append(rng.choice(SPACE))
    return "".join(parts)


def document():
    declaration = rng.choice(["", '<?xml version="1.0"?>\n', '<?xml version="1.0" encoding="utf-8"?>\n',
                              "\ufeff<?xml version='1.0' encoding='UTF-8' standalone='yes'?>\r\n"])
    doctype = rng.choice(["", "", '<!DOCTYPE topic PUBLIC "-//OASIS//DTD DITA Topic//EN" "topic.dtd">\n',
                          '<!DOCTYPE topic [\n<!ELEMENT p ANY>\n]>\n'])
    root = rng.choice(["topic", "map", "xml", "x:root", "p"])
    return f"{declaration}{doctype}{tag(root)}{content(0)}{content(0)}</{root}>{rng.choice(['', chr(10)])}"


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    text = document()
    if broken:
        for _ in range(rng.randrange(1, 4)):
            at = rng.randrange(len(text))
            text = text[:at] + rng.choice(["", "", "<", ">", '"', "'", "/", "=", "&", " "]) + text[at + 1:]
    (directory / f"{seed}-{i:04}.xml").write_text(text, "utf-8", newline="")
