"""Writes random PowerPoint documents for compare.sh.

    python3 oracle/generate_pptx.py <directory> <seed> <count>

The XML is well-formed, but elements are often where PowerPoint would not put them. The
characters that Okapi uses for inline codes (U+E101 to U+E103) are left out, since it loses
them. So are hidden groups with others in them, whose texts Okapi mixes up.
"""

import random
import sys
import zipfile
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
rng = random.Random(seed)

OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
SLIDES = "application/vnd.openxmlformats-officedocument.presentationml"
DRAWING = "application/vnd.openxmlformats-officedocument.drawingml"
NAMESPACES = " ".join(
    f'xmlns:{prefix}="{uri}"'
    for prefix, uri in {
        "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
        "r": OFFICE,
        "p": "http://schemas.openxmlformats.org/presentationml/2006/main",
        "c": "http://schemas.openxmlformats.org/drawingml/2006/chart",
        "dgm": "http://schemas.openxmlformats.org/drawingml/2006/diagram",
        "mc": "http://schemas.openxmlformats.org/markup-compatibility/2006",
        "a14": "http://schemas.microsoft.com/office/drawing/2010/main",
        "m": "http://schemas.openxmlformats.org/officeDocument/2006/math",
    }.items()
)
WORDS = ["Hello", "world", "a", "x", " ", " two ", "zażółć", "日本", "שלום", "“q”", "it’s", "😀", "5 &lt; 6", "R&amp;D", "\u00a0",
         "\n", "a\nb", "", "&#x20AC;", "<![CDATA[c <b>]]>", "1", "{name}", "Click to edit"]
PLACEHOLDERS = ["title", "ctrTitle", "subTitle", "body", "obj", "dt", "ftr", "sldNum", "pic", None]


def some(options, most=3):
    return "".join(rng.choice(options)() for _ in range(rng.randrange(0, most + 1)))


def chance(probability, text):
    return text() if rng.random() < probability else ""


def flag(name):
    return rng.choice(["", "", "", f' {name}="1"', f' {name}="0"', f' {name}="true"'])


def color():
    return rng.choice(['<a:srgbClr val="FF0000"/>', '<a:schemeClr val="tx1"/>', '<a:schemeClr val="tx1"><a:tint val="75000"/></a:schemeClr>'])


def formatting(name):
    """The properties of text."""
    attributes = "".join(flag(name) for name in ("b", "i", "dirty", "noProof", "err"))
    attributes += rng.choice(["", "", ' lang="en-US"', ' lang="de-DE"']) + rng.choice(["", "", ' sz="1800"', ' sz="2400"'])
    attributes += rng.choice(["", "", "", ' u="sng"', ' baseline="30000"', ' cap="all"', ' spc="-1"', ' kern="1200"'])
    children = chance(0.3, lambda: f"<a:solidFill>{color()}</a:solidFill>")
    children += chance(0.1, lambda: "<a:effectLst/>")
    children += chance(0.3, lambda: f'<a:latin typeface="{rng.choice(["Arial", "+mn-lt"])}"/>')
    children += chance(0.1, lambda: '<a:cs typeface="Arial"/>')
    children += chance(0.1, lambda: f'<a:hlinkClick r:id="rIdLink{rng.randrange(2)}"/>')
    return f"<a:{name}{attributes}>{children}</a:{name}>" if children else f"<a:{name}{attributes}/>"


def text():
    return f"<a:t>{rng.choice(WORDS)}{chance(0.4, lambda: rng.choice(WORDS))}</a:t>"


def run():
    return f'<a:r>{chance(0.7, lambda: formatting("rPr"))}{text()}</a:r>'


def line_break():
    return f'<a:br>{chance(0.5, lambda: formatting("rPr"))}</a:br>'


def field():
    kind = rng.choice(["slidenum", "datetime1", "datetimeFigureOut"])
    return (f'<a:fld id="{{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}}" type="{kind}">{chance(0.7, lambda: formatting("rPr"))}'
            f'{chance(0.2, lambda: "<a:pPr/>")}{text()}</a:fld>')


def math():
    formula = "<m:oMathPara><m:oMath><m:r><m:t>x+1</m:t></m:r></m:oMath></m:oMathPara>"
    return (f'<mc:AlternateContent><mc:Choice Requires="a14"><a14:m>{formula}</a14:m></mc:Choice>'
            f'<mc:Fallback><a:r><a:t>y</a:t></a:r></mc:Fallback></mc:AlternateContent>')


def paragraph_properties(name="pPr"):
    attributes = rng.choice(["", "", ' algn="ctr"', ' algn="r"', ' algn="l" rtl="0"'])
    if name == "pPr":
        attributes += rng.choice(["", "", ' lvl="0"', ' lvl="1"', ' lvl="2"'])
    children = chance(0.2, lambda: '<a:lnSpc><a:spcPct val="90000"/></a:lnSpc>')
    children += chance(0.2, lambda: rng.choice(["<a:buNone/>", '<a:buChar char="•"/>']))
    children += chance(0.7 if name != "pPr" else 0.2, lambda: formatting("defRPr"))
    return f"<a:{name}{attributes}>{children}</a:{name}>"


def paragraph():
    content = some([run, run, run, run, line_break, field], 5)
    content += chance(0.03, math)
    end = chance(0.4, lambda: formatting("endParaRPr"))
    return f'<a:p>{chance(0.5, paragraph_properties)}{content}{end}</a:p>'


def levels():
    names = [name for name in ["defPPr", "lvl1pPr", "lvl2pPr", "lvl3pPr"] if rng.random() < 0.6]
    return "".join(paragraph_properties(name) for name in names)


def list_style(probability=0.4):
    return chance(0.9, lambda: f"<a:lstStyle>{chance(probability, levels)}</a:lstStyle>")


def body(name="p:txBody"):
    paragraphs = "".join(paragraph() for _ in range(rng.randrange(1, 4)))
    return f'<{name}><a:bodyPr{rng.choice(["", " numCol=" + chr(34) + "2" + chr(34)])}/>{list_style()}{paragraphs}</{name}>'


class Part:
    """A slide or a part like one."""

    def __init__(self, names):
        self.id = 1
        # Shapes of layouts and masters have texts that go into those of slides.
        self.names = names

    def next_id(self):
        self.id += 1
        return self.id

    def properties(self, kind, more=""):
        hidden = rng.choice([""] * 8 + [' hidden="1"', ' hidden="0"'])
        if kind == "GrpSp":
            hidden = ""
        description = rng.choice(["", "", ' descr="Some picture"', ' descr=""', ' title="A title"'])
        name = rng.choice(["Shape 1", "Picture 2", "", "R&amp;D"])
        prefix = "nv" + kind
        inner = rng.choice(["", "<p:cNvSpPr/>"]) if kind == "Sp" else f"<p:cNv{kind}/>"
        return (f'<p:{prefix}Pr><p:cNvPr id="{self.next_id()}" name="{name}"{description}{hidden}/>{inner}'
                f"<p:nvPr>{more}</p:nvPr></p:{prefix}Pr>")

    def shape(self):
        more = ""
        if rng.random() < 0.6:
            kind = rng.choice(PLACEHOLDERS)
            index = rng.choice(["", "", ' idx="1"', ' idx="2"', ' idx="10"'])
            more = "<p:ph" + (f' type="{kind}"' if kind else "") + index + "/>"
        return f'<p:sp>{self.properties("Sp", more)}<p:spPr/>{chance(0.9, body)}</p:sp>'

    def picture(self):
        return f'<p:pic>{self.properties("Pic")}<p:blipFill/><p:spPr/></p:pic>'

    def connector(self):
        return f'<p:cxnSp>{self.properties("CxnSp")}<p:spPr/></p:cxnSp>'

    def group(self):
        shapes = some([self.shape, self.picture], 3)
        return f'<p:grpSp>{self.properties("GrpSp")}<p:grpSpPr/>{shapes}</p:grpSp>'

    def table(self):
        def cell():
            return f'<a:tc{rng.choice(["", "", " gridSpan=" + chr(34) + "2" + chr(34)])}>{body("a:txBody")}<a:tcPr/></a:tc>'

        columns = rng.randrange(1, 4)
        rows = "".join(f'<a:tr h="1">{"".join(cell() for _ in range(columns))}</a:tr>' for _ in range(rng.randrange(1, 3)))
        grid = '<a:gridCol w="1"/>' * columns
        table = f'<a:tbl><a:tblPr firstRow="1"/><a:tblGrid>{grid}</a:tblGrid>{rows}</a:tbl>'
        return self.frame(table)

    def frame(self, content):
        return f'<p:graphicFrame>{self.properties("GraphicFramePr").replace("PrPr", "Pr")}<p:xfrm/><a:graphic><a:graphicData uri="x">{content}</a:graphicData></a:graphic></p:graphicFrame>'

    def tree(self, frames=(), most=5):
        shapes = [self.shape, self.shape, self.shape, self.picture, self.connector, self.group]
        # At most one table, as Okapi goes on counting the cells in the next one.
        content = some(shapes, most) + chance(0.4, self.table)
        content += "".join(self.frame(frame) for frame in frames)
        return (f'<p:cSld{self.names}><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
                f"<p:grpSpPr/>{content}</p:spTree></p:cSld>")


def cache(kind):
    points = "".join(f'<c:pt idx="{i}"><c:v>{rng.choice(["1.5", "2", ""] if kind == "num" else ["East", " ", "R&amp;D"])}</c:v></c:pt>' for i in range(rng.randrange(3)))
    code = chance(0.7, lambda: f'<c:formatCode>{rng.choice(["General", "0.00%"])}</c:formatCode>') if kind == "num" else ""
    return f"<c:{kind}Ref><c:f>Sheet1!A1</c:f><c:{kind}Cache>{code}<c:ptCount val={chr(34)}2{chr(34)}/>{points}</c:{kind}Cache></c:{kind}Ref>"


def chart():
    title = f'<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/>{paragraph()}{chance(0.3, paragraph)}</c:rich></c:tx></c:title>'
    series = f'<c:ser><c:tx>{cache("str")}</c:tx><c:cat>{cache("str")}</c:cat><c:val>{cache("num")}</c:val></c:ser>'
    text = f"<c:txPr><a:bodyPr/><a:lstStyle/><a:p>{paragraph_properties()}<a:endParaRPr lang={chr(34)}en-US{chr(34)}/></a:p></c:txPr>"
    data = chance(0.7, lambda: '<c:externalData r:id="rIdBook"><c:autoUpdate val="0"/></c:externalData>')
    return f"<c:chartSpace {NAMESPACES}><c:chart>{chance(0.8, lambda: title)}<c:plotArea>{series}</c:plotArea></c:chart>{chance(0.4, lambda: text)}{data}</c:chartSpace>"


def diagram():
    points = "".join(f'<dgm:pt modelId="{i}"><dgm:prSet/><dgm:spPr/>{body("dgm:t")}</dgm:pt>' for i in range(rng.randrange(1, 4)))
    return f"<dgm:dataModel {NAMESPACES}><dgm:ptLst>{points}</dgm:ptLst><dgm:cxnLst/></dgm:dataModel>"


def comments():
    def comment(number):
        return f'<p:cm authorId="0" dt="2020-01-01T00:00:00" idx="{number}"><p:pos x="1" y="1"/><p:text>{rng.choice(["Hello", "a &lt; b", "R&amp;D", "two words"])}</p:text></p:cm>'

    return f'<p:cmLst {NAMESPACES}>{"".join(comment(i) for i in range(rng.randrange(1, 4)))}</p:cmLst>'


def styles(name):
    kinds = {"sldMaster": ["titleStyle", "bodyStyle", "otherStyle"], "notesMaster": ["notesStyle"]}[name]
    inner = "".join(f"<p:{kind}>{levels()}</p:{kind}>" for kind in kinds)
    return f"<p:txStyles>{inner}</p:txStyles>" if name == "sldMaster" else inner


class Document:
    def __init__(self):
        self.parts, self.types, self.links = {}, {}, {}

    def add(self, path, content_type, content):
        self.parts[path], self.types[path] = content, content_type
        self.links.setdefault(path, [])

    def link(self, source, kind, target, identifier=None):
        links = self.links.setdefault(source, [])
        identifier = identifier or f"rId{len(links) + 1}"
        links.append((identifier, f"{OFFICE}/{kind}", target, ""))
        return identifier

    def add_slide(self, path, kind, name, more="", frames=True):
        found = []
        if frames and rng.random() < 0.3:
            found.append(("chart", f"ppt/charts/chart{len(self.parts)}.xml", chart(), f"{DRAWING}.chart+xml"))
        if frames and rng.random() < 0.3:
            found.append(("diagramData", f"ppt/diagrams/data{len(self.parts)}.xml", diagram(), f"{DRAWING}.diagramData+xml"))
        show = rng.choice(["", "", "", "", ' show="0"', ' show="1"']) if name == "sld" else ""
        elements = []
        for relation, target, content, content_type in found:
            self.add(target, content_type, content)
            identifier = self.link(path, relation, "/" + target)
            elements.append(f'<c:chart r:id="{identifier}"/>' if relation == "chart" else f'<dgm:relIds r:dm="{identifier}"/>')
            if relation == "chart":
                self.links[target].append(("rIdBook", f"{OFFICE}/package", "../embeddings/book.xlsx", ""))
        tree = Part(rng.choice(["", ' name="Title Slide"'])).tree(elements)
        self.add(path, f"{SLIDES}.{kind}+xml", f"<p:{name} {NAMESPACES}{show}>{tree}{more}</p:{name}>")
        for number in range(2):
            address = f"https://example.com/{number}?a=1&amp;b={rng.randrange(9)}"
            self.links[path].append((f"rIdLink{number}", f"{OFFICE}/hyperlink", address, ' TargetMode="External"'))

    def write(self, path):
        head = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
        overrides = "".join(f'<Override PartName="/{name}" ContentType="{kind}"/>' for name, kind in self.types.items())
        types = (f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                 f'<Default Extension="xlsx" ContentType="application/x"/><Default Extension="xml" ContentType="application/xml"/>{overrides}</Types>')
        files = {"[Content_Types].xml": types, **self.parts}
        for source, links in self.links.items():
            folder, _, name = source.rpartition("/")
            rows = "".join(f'<Relationship Id="{i}" Type="{t}" Target="{target}"{mode}/>' for i, t, target, mode in links)
            if links:
                files[f"{folder}/_rels/{name}.rels".lstrip("/")] = f'<Relationships xmlns="{PACKAGE}/relationships">{rows}</Relationships>'
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            names = list(files)
            head_names, rest = names[:1], names[1:]
            rng.shuffle(rest)
            for name in head_names + rest:
                archive.writestr(name, head + files[name])


def document():
    result = Document()
    main = "ppt/presentation.xml"
    masters = [f"ppt/slideMasters/slideMaster{i + 1}.xml" for i in range(rng.choice([1, 1, 2]))]
    layouts, lists = [], {"sldMasterIdLst": [], "notesMasterIdLst": [], "sldIdLst": []}
    for master in masters:
        result.add_slide(master, "slideMaster", "sldMaster", styles("sldMaster"))
        for _ in range(rng.randrange(1, 3)):
            layout = f"ppt/slideLayouts/slideLayout{len(layouts) + 1}.xml"
            result.add_slide(layout, "slideLayout", "sldLayout")
            result.link(master, "slideLayout", "/" + layout)
            result.link(layout, "slideMaster", "/" + master)
            layouts.append(layout)
        lists["sldMasterIdLst"].append(result.link(main, "slideMaster", "/" + master))
    notes_master = "ppt/notesMasters/notesMaster1.xml" if rng.random() < 0.6 else None
    if notes_master:
        result.add_slide(notes_master, "notesMaster", "notesMaster", styles("notesMaster"), frames=False)
        lists["notesMasterIdLst"].append(result.link(main, "notesMaster", "/" + notes_master))
    numbers = list(range(1, rng.randrange(2, 6)))
    rng.shuffle(numbers)
    for number in numbers:
        slide = f"ppt/slides/slide{number}.xml"
        result.add_slide(slide, "slide", "sld")
        result.link(slide, "slideLayout", "/" + rng.choice(layouts))
        lists["sldIdLst"].append(result.link(main, "slide", "/" + slide))
        if notes_master and rng.random() < 0.5:
            notes = f"ppt/notesSlides/notesSlide{number}.xml"
            result.add_slide(notes, "notesSlide", "notes", frames=False)
            result.link(slide, "notesSlide", "/" + notes)
            result.link(notes, "notesMaster", "/" + notes_master)
        if rng.random() < 0.3:
            path = f"ppt/comments/comment{number}.xml"
            result.add(path, f"{SLIDES}.comments+xml", comments())
            result.link(slide, "comments", "/" + path)
    names = {"sldMasterIdLst": "sldMasterId", "notesMasterIdLst": "notesMasterId", "sldIdLst": "sldId"}
    content = "".join(f"<p:{name}>{''.join(f'<p:{names[name]} id={chr(34)}{256 + i}{chr(34)} r:id={chr(34)}{r}{chr(34)}/>' for i, r in enumerate(found))}</p:{name}>" for name, found in lists.items() if found)
    text_style = f"<p:defaultTextStyle>{levels()}</p:defaultTextStyle>"
    result.add(main, f"{SLIDES}.presentation.main+xml", f"<p:presentation {NAMESPACES}>{content}{text_style}</p:presentation>")
    result.link("", "officeDocument", main)
    if rng.random() < 0.5:
        title = f'<cp:coreProperties xmlns:cp="{PACKAGE}/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{rng.choice(["Title", "R&amp;D", ""])}</dc:title><dc:creator>Me</dc:creator></cp:coreProperties>'
        result.add("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml", title)
        result.links[""].append(("rIdCore", f"{PACKAGE}/relationships/metadata/core-properties", "docProps/core.xml", ""))
    return result


directory.mkdir(parents=True, exist_ok=True)
for number in range(count):
    document().write(directory / f"{seed}-{number:04}.pptx")
