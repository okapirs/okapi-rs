"""Writes random Word documents for compare.sh.

    python3 oracle/generate_docx.py <directory> <seed> <count>

The XML is well-formed, but elements are often where Word would not put them. The
characters that Okapi uses for inline codes (U+E101 to U+E103) are left out, since it
loses them, and so are styles based on each other in a circle.
"""

import random
import sys
import zipfile
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
rng = random.Random(seed)

OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
WORD = "application/vnd.openxmlformats-officedocument.wordprocessingml"
NAMESPACES = " ".join(
    f'xmlns:{prefix}="{uri}"'
    for prefix, uri in {
        "w": "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
        "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
        "r": OFFICE,
        "m": "http://schemas.openxmlformats.org/officeDocument/2006/math",
        "mc": "http://schemas.openxmlformats.org/markup-compatibility/2006",
        "v": "urn:schemas-microsoft-com:vml",
        "wp": "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
        "pic": "http://schemas.openxmlformats.org/drawingml/2006/picture",
        "wps": "http://schemas.microsoft.com/office/word/2010/wordprocessingShape",
    }.items()
)
WORDS = ["Hello", "world", "a", "x", " ", " two ", "zażółć", "日本", "かな", "שלום", "مرحبا", "“q”", "it’s", "😀", "5 &lt; 6", "R&amp;D",
         "a\u00b7b", "\u00a0", "\n", "a\nb", "a\nb\nc", "", "&#13;", "&#x20AC;", "<![CDATA[c <b>]]>", "\uf041", "1", "\u3099", "ह", "\u2028",
         "{name}", "Press {0} now", "[b]bold[/b]", "{"]
PARAGRAPH_STYLES = ["P1", "P2", "P3", "Unknown", "C1", "T1"]
CHARACTER_STYLES = ["C1", "C2", "C3", "Unknown", "P1", "P1Char"]
ids = iter(range(10**9))


def some(options, most=3):
    return "".join(rng.choice(options)() for _ in range(rng.randrange(0, most + 1)))


def chance(probability, text):
    return text() if rng.random() < probability else ""


def value():
    return rng.choice(["", "", "", ' w:val="1"', ' w:val="0"', ' w:val="true"', ' w:val="false"', ' w:val="on"'])


def fonts():
    names = ["ascii", "hAnsi", "cs", "eastAsia", "asciiTheme", "hAnsiTheme", "cstheme", "eastAsiaTheme"]
    chosen = rng.sample(names, rng.randrange(0, 5))
    attributes = "".join(f' w:{name}="{rng.choice(["Arial", "Times", "minor"])}"' for name in chosen)
    return f'<w:rFonts{attributes}{rng.choice(["", "", "", *(f" w:hint={chr(34)}{h}{chr(34)}" for h in ("eastAsia", "default", "cs"))])}/>'


PROPERTIES = [
    lambda: f"<w:b{value()}/>", lambda: f"<w:b{value()}/>", lambda: f"<w:bCs{value()}/>", lambda: f"<w:i{value()}/>",
    lambda: f"<w:iCs{value()}/>", lambda: f"<w:caps{value()}/>", lambda: f"<w:strike{value()}/>", lambda: f"<w:rtl{value()}/>",
    fonts, fonts,
    lambda: f'<w:sz w:val="{rng.choice([20, 22, 24])}"/>', lambda: f'<w:szCs w:val="{rng.choice([20, 22, 24])}"/>',
    lambda: f'<w:color w:val="{rng.choice(["FF0000", "ff0000", "000000", "auto", "red"])}"/>',
    lambda: f'<w:highlight w:val="{rng.choice(["yellow", "none", "white", "darkBlue"])}"/>',
    lambda: f'<w:shd w:val="clear" w:fill="{rng.choice(["auto", "FFFF00"])}"/>',
    lambda: f'<w:u w:val="{rng.choice(["single", "none"])}"/>', lambda: f'<w:vertAlign w:val="{rng.choice(["superscript", "baseline"])}"/>',
    lambda: '<w:lang w:val="en-US"/>', lambda: "<w:noProof/>", lambda: f'<w:spacing w:val="{rng.choice([0, 2])}"/>',
    lambda: f'<w:w w:val="{rng.choice([90, 100])}"/>', lambda: f'<w:kern w:val="{rng.choice([0, 2])}"/>',
    lambda: '<w:rPrChange w:id="1" w:author="a"><w:rPr><w:b/></w:rPr></w:rPrChange>',
    lambda: '<w:bdr w:val="single" w:sz="4"/>',
]


def distinct(options, most):
    """Properties with different names."""
    found = {}
    for _ in range(rng.randrange(0, most + 1)):
        element = rng.choice(options)()
        found[element.split("/>")[0].split()[0].split(">")[0]] = element
    return "".join(found.values())


def run_properties(style=True, hidden=0.04):
    chosen = distinct(PROPERTIES, rng.choice([0, 1, 1, 2, 4]))
    if style and rng.random() < 0.25:
        chosen = f'<w:rStyle w:val="{rng.choice(CHARACTER_STYLES)}"/>' + chosen
    if rng.random() < hidden:
        chosen += f"<w:vanish{value()}/>"
    return f"<w:rPr>{chosen}</w:rPr>" if chosen or rng.random() < 0.1 else ""


def text():
    preserve = rng.choice(["", ' xml:space="preserve"'])
    return f"<w:t{preserve}>{''.join(rng.choice(WORDS) for _ in range(rng.choice([1, 1, 1, 2, 0])))}</w:t>"


def picture(depth):
    name = f'name="{rng.choice(["Picture 1", "", "R&amp;D", "a&#10;b"])}" descr="d"'
    picture = f'<pic:pic><pic:nvPicPr><pic:cNvPr id="0" {name}/><pic:cNvPicPr/></pic:nvPicPr></pic:pic>'
    return f'<w:drawing><wp:inline><wp:docPr id="1" {name}/><a:graphic><a:graphicData uri="u">{rng.choice([picture, text_box(depth)])}</a:graphicData></a:graphic></wp:inline></w:drawing>'


def text_box(depth):
    if depth > 2:
        return ""
    if rng.random() < 0.3:
        return f"<wps:txbx>{''.join(drawing_paragraph() for _ in range(rng.randrange(1, 3)))}</wps:txbx>"
    return f"<wps:txbx><w:txbxContent>{''.join(paragraph(depth + 1) for _ in range(rng.randrange(1, 3)))}</w:txbxContent></wps:txbx>"


def drawing_paragraph():
    def properties(name="a:rPr"):
        attributes = "".join(rng.sample([rng.choice([' b="1"', ' b="0"']), ' i="1"', ' sz="1200"', ' lang="en"', ' u="none"', ' dirty="0"'], rng.randrange(0, 4)))
        return f"<{name}{attributes}>{rng.choice(['', '<a:latin typeface=' + chr(34) + 'x' + chr(34) + '/>', '<a:rtl/>'])}</{name}>"

    runs = "".join(f"<a:r>{chance(0.8, properties)}<a:t>{rng.choice(['one', 'two ', ''])}</a:t></a:r>" for _ in range(rng.randrange(0, 4)))
    level = rng.choice(["", '<a:pPr lvl="1"/>', "<a:pPr/>"])
    return f"<a:p>{level}{runs}{chance(0.4, lambda: properties('a:endParaRPr'))}</a:p>"


def shape(depth):
    return f'<w:pict><v:shape><v:textpath string="{rng.choice(["Draft", ""])}"/><v:textbox><w:txbxContent>{paragraph(depth + 1) if depth < 3 else ""}</w:txbxContent></v:textbox></v:shape></w:pict>'


def alternate(depth):
    return f"<mc:AlternateContent><mc:Choice Requires=\"wps\">{picture(depth)}</mc:Choice><mc:Fallback>{shape(depth)}</mc:Fallback></mc:AlternateContent>"


def ruby(depth):
    return f"<w:ruby><w:rubyPr/><w:rt>{run(depth + 1)}</w:rt><w:rubyBase>{run(depth + 1)}</w:rubyBase></w:ruby>" if depth < 3 else ""


def run_content(depth):
    return rng.choice([
        text, text, text, text, text, text, text, text,
        lambda: "<w:tab/>", lambda: "<w:br/>", lambda: '<w:br w:type="page"/>', lambda: "<w:cr/>", lambda: "<w:noBreakHyphen/>",
        lambda: "<w:softHyphen/>", lambda: "<w:lastRenderedPageBreak/>", lambda: '<w:footnoteReference w:id="1"/>', lambda: "\n ",
        lambda: "<w:delText>gone</w:delText>", lambda: "<!-- c -->", lambda: '<w:sym w:font="Wingdings" w:char="F04A"/>',
        lambda: picture(depth), lambda: shape(depth), lambda: alternate(depth), lambda: ruby(depth),
        lambda: field_inside(depth),
    ])()


def run(depth, content=None):
    if content is None:
        content = "".join(run_content(depth) for _ in range(rng.choice([1, 1, 1, 1, 2, 3, 0])))
    return f"<w:r{rng.choice(['', '', ' w:rsidR=' + chr(34) + '00AB' + chr(34)])}>{run_properties()}{content}</w:r>"


def mark(kind):
    return f'<w:fldChar w:fldCharType="{kind}"/>'


def code():
    return "<w:instrText>" + rng.choice([' HYPERLINK "u&amp;v" ', "HYPERLINK", " PAGE ", " TOC \\o ", " ", " REF a "]) + "</w:instrText>"


def field_inside(depth):
    return mark("begin") + code() + mark("separate") + text() + mark("end")


def field(depth):
    """A field over several runs and perhaps paragraphs."""
    parts = [run(depth, mark("begin")), run(depth, code())]
    if rng.random() < 0.2:
        parts.append(run(depth, code()))
    if rng.random() < 0.9:
        parts.append(run(depth, mark("separate")))
    for _ in range(rng.randrange(0, 4)):
        kind = rng.random()
        if kind < 0.6:
            parts.append(run(depth))
        elif kind < 0.7 and depth < 2:
            parts.append(field(depth + 1))
        elif kind < 0.85:
            parts.append(f"</w:p>{rng.choice(['', chr(10)])}<w:p>{paragraph_properties()}")
        else:
            parts.append(inline(depth))
    parts.append(run(depth, rng.choice(["", "", text()]) + mark("end") + rng.choice(["", "", text()])))
    return "".join(parts)


def range_marks(name, content):
    number = next(ids) % 7
    title = "_GoBack" if rng.random() < 0.5 else "x"
    return f'<w:{name}Start w:id="{number}" w:name="{title}"/>{content}<w:{name}End w:id="{rng.choice([number, number, number, 99])}"/>'


def change(name, content):
    return f'<w:{name} w:id="{next(ids)}" w:author="a">{content}</w:{name}>'


def container(depth):
    inner = "".join(rng.choice([run, run, run, inline])(depth + 1) for _ in range(rng.choice([0, 1, 1, 2, 3])))
    return rng.choice([
        lambda: f'<w:hyperlink r:id="rId1">{inner}</w:hyperlink>', lambda: f'<w:hyperlink w:anchor="x">{inner}</w:hyperlink>',
        lambda: f'<w:smartTag w:element="e">{chance(0.4, lambda: "<w:smartTagPr><w:attr/></w:smartTagPr>")}{inner}</w:smartTag>',
        lambda: f"<w:sdt><w:sdtPr>{run_properties()}<w:id/></w:sdtPr>{chance(0.2, lambda: '<w:sdtEndPr/>')}<w:sdtContent>{inner}</w:sdtContent></w:sdt>",
    ])()


def inline(depth=0):
    if depth > 4:
        return run(depth)
    return rng.choice([
        lambda: container(depth), lambda: container(depth),
        lambda: change("ins", run(depth) + chance(0.3, lambda: run(depth))), lambda: change("del", run(depth, "<w:delText>gone</w:delText>")),
        lambda: change("moveTo", run(depth)), lambda: change("moveFrom", run(depth)),
        lambda: range_marks("bookmark", rng.choice(["", run(depth)])), lambda: range_marks("moveToRange", run(depth)),
        lambda: range_marks("moveFromRange", change("moveFrom", run(depth))),
        lambda: '<w:proofErr w:type="spellStart"/>', lambda: "\n  ", lambda: "<!-- c -->", lambda: '<w:commentRangeStart w:id="1"/>',
        lambda: f'<w:fldSimple w:instr="PAGE">{run(depth + 1)}</w:fldSimple>', lambda: field(depth), lambda: field(depth),
        lambda: f"<m:oMath><m:r><w:rPr><w:i/></w:rPr><m:t>x</m:t></m:r>{chance(0.2, lambda: run(depth + 1))}</m:oMath>",
        lambda: f'<w:customXml w:element="e">{run(depth + 1)}</w:customXml>',
    ])()


def list_level(place):
    """Only one kind of place in a document has lists. If a paragraph and its style both have
    one, Okapi takes that of the style, unlike Word."""
    if place != list_place:
        return ""
    level = chance(0.8, lambda: f'<w:ilvl w:val="{rng.randrange(3)}"/>')
    return f'<w:numPr>{level}<w:numId w:val="{rng.randrange(5)}"/></w:numPr>'


def paragraph_properties():
    style = chance(0.4, lambda: f'<w:pStyle w:val="{rng.choice(PARAGRAPH_STYLES)}"/>')
    marks = chance(0.12, lambda: '<w:del w:id="1" w:author="a"/>') + chance(0.1, lambda: '<w:ins w:id="1" w:author="a"/>')
    # What the formatting was before a change can have such marks too.
    marks += chance(0.1, lambda: '<w:rPrChange w:id="1" w:author="a"><w:rPr><w:del w:id="2" w:author="a"/></w:rPr></w:rPrChange>')
    inner = chance(0.3, lambda: f"<w:rPr>{marks}{distinct(PROPERTIES, 2)}</w:rPr>")
    other = chance(0.2, lambda: '<w:jc w:val="center"/>') + chance(0.05, lambda: "<w:sectPr><w:pgSz/><w:sectPrChange><w:sectPr/></w:sectPrChange></w:sectPr>")
    other = chance(0.15, lambda: list_level("paragraph")) + other
    return f"<w:pPr>{style}{other}{inner}</w:pPr>" if style or other or inner or rng.random() < 0.1 else ""


def paragraph(depth=0):
    kinds = [run, run, run, run, run, inline]
    if rng.random() < 0.3:
        # Runs that look alike.
        properties = run_properties()
        content = "".join(f"<w:r>{properties if rng.random() < 0.9 else run_properties()}{text()}</w:r>" for _ in range(rng.randrange(1, 6)))
    else:
        content = "".join(rng.choice(kinds)(depth) for _ in range(rng.choice([0, 1, 1, 2, 3, 5])))
    return f"<w:p>{paragraph_properties()}{content}</w:p>"


def table(depth):
    def row():
        kind = rng.random()
        changes = change("del", "") if kind < 0.15 else change("ins", "") if kind < 0.25 else ""
        properties = f"<w:trPr>{rng.choice(['', '<w:cantSplit/>'])}{changes}{chance(0.1, lambda: '<w:trPrChange><w:trPr/></w:trPrChange>')}</w:trPr>" if changes or rng.random() < 0.3 else ""
        cells = "".join(f"<w:tc><w:tcPr><w:tcW w:w=\"1\"/></w:tcPr>{blocks(depth + 1, 2)}</w:tc>" for _ in range(rng.randrange(1, 3)))
        return f"<w:tr>{properties}{cells}</w:tr>"

    change_of_table = chance(0.1, lambda: "<w:tblPrChange><w:tblPr/></w:tblPrChange>")
    rows = "".join(row() for _ in range(rng.randrange(1, 4)))
    return f'<w:tbl><w:tblPr><w:bidiVisual/>{change_of_table}</w:tblPr><w:tblGrid><w:gridCol/></w:tblGrid>{rows}</w:tbl>'


def moved_block(depth):
    """Paragraphs or a table that were moved away, or a part of that."""
    start = f'<w:moveFromRangeStart w:id="{next(ids)}" w:name="m"/>'
    end = '<w:moveFromRangeEnd w:id="0"/>'
    inner = change("moveFrom", run(depth))
    kind = rng.random()
    if kind < 0.4:
        return f"<w:p>{start}{inner}</w:p><w:p>{end}{run(depth)}</w:p>"
    if kind < 0.6:
        return f"<w:p>{start}{inner}</w:p>{end}{paragraph(depth)}"
    if kind < 0.8:
        return f"<w:tbl><w:tblPr/><w:tr><w:tc><w:p>{start}{inner}</w:p></w:tc></w:tr></w:tbl>{end}{paragraph(depth)}"
    return f"<w:tbl><w:tblPr/><w:tr><w:tc><w:p>{start}{inner}</w:p></w:tc></w:tr>{end}<w:tr><w:tc>{paragraph(depth)}</w:tc></w:tr></w:tbl>"


def blocks(depth=0, most=6):
    if depth > 3:
        return paragraph(depth)
    kinds = [paragraph] * 14 + [
        table, table, moved_block,
        lambda d: f"<w:sdt><w:sdtPr/><w:sdtContent>{blocks(d + 1, 2)}</w:sdtContent></w:sdt>",
        lambda d: range_marks("bookmark", paragraph(d)), lambda d: "\n", lambda d: "<!-- c -->",
        lambda d: change("ins", paragraph(d)), lambda d: "<w:sectPr><w:sectPrChange><w:sectPr/></w:sectPrChange></w:sectPr>",
        lambda d: range_marks("moveToRange", paragraph(d)), lambda d: picture(d),
    ]
    return "".join(rng.choice(kinds)(depth) for _ in range(rng.randrange(1, most + 1)))


def styles():
    def style(kind, name, based_on):
        parent = chance(0.6, lambda: f'<w:basedOn w:val="{rng.choice(based_on)}"/>') if based_on else ""
        link = chance(0.4, lambda: f'<w:link w:val="{rng.choice(["P1Char", "P2", "C1", "Unknown"])}"/>')
        default = rng.choice(["", "", ' w:default="1"', ' w:default="0"'])
        inner = f"<w:pPr>{list_level(name)}{run_properties(False)}</w:pPr>" if kind == "paragraph" and (name == list_place or rng.random() < 0.3) else ""
        return f'<w:style w:type="{kind}"{default} w:styleId="{name}"><w:name w:val="{name}"/>{parent}{link}{inner}{run_properties(False, 0.03)}</w:style>'

    defaults = chance(0.8, lambda: f"<w:docDefaults>{chance(0.9, lambda: f'<w:rPrDefault>{run_properties(False, 0)}</w:rPrDefault>')}{rng.choice(['<w:pPrDefault/>', f'<w:pPrDefault><w:pPr>{list_level("defaults")}</w:pPr></w:pPrDefault>'])}</w:docDefaults>")
    parts = [style("paragraph", "P1", []), style("paragraph", "P2", ["P1", "Unknown"]), style("paragraph", "P3", ["P2", "P1"]),
             style("character", "C1", []), style("character", "C2", ["C1", "P1"]), style("character", "C3", ["C2", "Unknown"]),
             style("character", "P1Char", ["C1"]), style("table", "T1", [])]
    rng.shuffle(parts)
    return f"<w:styles {NAMESPACES}>{defaults}<w:latentStyles/>{''.join(parts)}</w:styles>"


def numbering():
    """Lists 1 to 3, some of which change levels of the definitions 0 to 2."""
    def level(number):
        text = rng.choice(["%1.", "%1.%2)", "Chapter %1", "R&amp;D %1 {x}", "\uf0b7", "", " ", "100% [a] 2"])
        content = chance(0.9, lambda: f'<w:lvlText w:val="{text}"/>')
        return f'<w:lvl w:ilvl="{number}"><w:start w:val="1"/><w:numFmt w:val="decimal"/>{content}{run_properties(False)}</w:lvl>'

    def levels():
        return [number for number in range(3) if rng.random() < 0.8]

    def override(number):
        return f'<w:lvlOverride w:ilvl="{number}">{rng.choice([level(number), '<w:startOverride w:val="2"/>'])}</w:lvlOverride>'

    definitions = "".join(f'<w:abstractNum w:abstractNumId="{i}"><w:multiLevelType w:val="multilevel"/>{"".join(map(level, levels()))}</w:abstractNum>' for i in range(3))
    lists = "".join(
        f'<w:num w:numId="{i}"><w:abstractNumId w:val="{rng.randrange(3)}"/>{"".join(override(number) for number in levels() if rng.random() < 0.4)}</w:num>'
        for i in rng.choice([[1, 2, 3], [2, 1], [3, 1, 2, 1]])
    )
    return f"<w:numbering {NAMESPACES}>{definitions}{lists}</w:numbering>"


def notes():
    return f'<w:footnotes {NAMESPACES}><w:footnote w:id="1">{blocks(1, 3)}</w:footnote></w:footnotes>'


def properties():
    elements = ["dc:title", "dc:subject", "dc:creator", "cp:keywords", "dc:description", "cp:lastModifiedBy", "cp:category"]
    body = "".join(rng.choice([f"<{e}/>", f"<{e}></{e}>", f"<{e}>A &amp; b</{e}>", "", f"<{e}>{rng.choice(['', ' ', 'a'])}<![CDATA[b <c>]]>{rng.choice(['', ' ', 'd'])}</{e}>"]) for e in elements)
    return f'<cp:coreProperties xmlns:cp="{PACKAGE}/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">{body}</cp:coreProperties>'


HEADER = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


def relationships(entries):
    def mode(kind):
        return ' TargetMode="External"' if kind.endswith("/hyperlink") else ""

    items = "".join(f'<Relationship Id="rId{i}" Type="{kind}" Target="{target}"{mode(kind)}/>' for i, (kind, target) in enumerate(entries, 1))
    return f'<Relationships xmlns="{PACKAGE}/relationships">{items}</Relationships>'


def links():
    addresses = ["https://example.com/a?b=1&amp;c={x}", "mailto:a@example.com", "", "it's \u00a0&quot;&lt;1&gt;", "#top"]
    return [(f"{OFFICE}/hyperlink", rng.choice(addresses)) for _ in range(rng.randrange(3))]


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    list_place = rng.choice(["paragraph", "paragraph", "paragraph", "P1", "P2", "P3", "defaults"])
    overrides = {
        "/word/document.xml": f"{WORD}.document.main+xml",
        "/word/styles.xml": f"{WORD}.styles+xml",
        "/word/footnotes.xml": f"{WORD}.footnotes+xml",
        "/word/numbering.xml": f"{WORD}.numbering+xml",
        "/docProps/core.xml": "application/vnd.openxmlformats-package.core-properties+xml",
    }
    types = "".join(f'<Override PartName="{part}" ContentType="{kind}"/>' for part, kind in overrides.items())
    parts = {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{types}</Types>',
        "_rels/.rels": relationships([(f"{OFFICE}/officeDocument", "word/document.xml"), (f"{PACKAGE}/relationships/metadata/core-properties", "docProps/core.xml")]),
        "word/document.xml": f"<w:document {NAMESPACES}><w:body>{blocks()}{blocks()}<w:sectPr/></w:body></w:document>",
        "word/_rels/document.xml.rels": relationships([(f"{OFFICE}/styles", "styles.xml"), (f"{OFFICE}/footnotes", "footnotes.xml"), (f"{OFFICE}/numbering", "numbering.xml"), *links()]),
        "word/styles.xml": styles(),
        "word/footnotes.xml": notes(),
        "word/numbering.xml": numbering(),
        "docProps/core.xml": properties(),
    }
    with zipfile.ZipFile(directory / f"{seed}-{i:04}.docx", "w", zipfile.ZIP_DEFLATED) as archive:
        for name, content in parts.items():
            archive.writestr(zipfile.ZipInfo(name), HEADER + content)
