"""Writes a localization file, web page or Office document of about the given size.

    make_input.py <file with the extension json, html, dita, xliff, docx, xlsx or pptx> <kilobytes> [seed]
"""

import json
import random
import sys
import zipfile
import zlib

rng = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else 7)
words = "save the file before you leave this page and then try again with another name Wróć później żółty".split()


def sentence():
    text = " ".join(rng.choices(words, k=rng.randrange(2, 18))).capitalize() + "."
    extra = rng.random()
    if extra < 0.1:
        text = f"<b>{text}</b>\n\"{{name}}\""
    elif extra < 0.15:
        text += " https://example.com/help"
    return text


def section_of_page(number):
    paragraphs = "".join(
        f'  <p class="text">{sentence()} <a href="/page/{number}?a=1&amp;b=2" title="{" ".join(rng.choices(words, k=3))}">'
        f"{rng.choice(words)}</a>, {sentence()} <em>{rng.choice(words)}</em>&nbsp;{rng.choice(words)}</p>\n"
        for _ in range(4)
    )
    items = "".join(f"    <li>{sentence()}</li>\n" for _ in range(4))
    return (
        f'<div class="section" id="s{number}">\n  <h2>{sentence()}</h2>\n{paragraphs}'
        f'  <ul>\n{items}  </ul>\n  <img src="{number}.png" alt="{" ".join(rng.choices(words, k=4))}">\n</div>\n'
    )


def section_of_topic(number):
    paragraphs = "".join(
        f'  <p>{sentence()} <xref href="page{number}.dita#page/a?a=1&amp;b=2">{rng.choice(words)}</xref>,'
        f" {sentence()} <i>{rng.choice(words)}</i>&#160;{rng.choice(words)}</p>\n"
        for _ in range(4)
    )
    items = "".join(f"    <li>{sentence()}</li>\n" for _ in range(4))
    return (
        f'<section id="s{number}">\n  <title>{sentence()}</title>\n{paragraphs}'
        f'  <ul>\n{items}  </ul>\n  <note type="other" othertype="{" ".join(rng.choices(words, k=4))}">{sentence()}</note>\n</section>\n'
    )


def unit_of_xliff(number):
    """A unit as a translation tool writes it. Some already have a translation."""
    text = sentence().replace("<b>", '<g id="1" ctype="bold">').replace("</b>", "</g>")
    text = f'{text} <x id="2" equiv-text="{{0}}"/>, {rng.choice(words)} <ph id="3">&lt;br/&gt;</ph> &amp; {sentence().replace("<b>", "").replace("</b>", "")}'
    target = f'\n        <target state="needs-review-translation">{text}</target>' if rng.random() < 0.3 else ""
    note = f"\n        <note>{' '.join(rng.choices(words, k=4))}</note>" if rng.random() < 0.3 else ""
    return f'      <trans-unit id="{number}" resname="text{number}">\n        <source>{text}</source>{target}{note}\n      </trans-unit>\n'


def run(text, properties=""):
    return f'<w:r w:rsidR="00{rng.randrange(1 << 24):06X}"><w:rPr>{properties}<w:lang w:val="en-US"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>'


def section_of_document():
    def paragraph(style, *runs):
        identifier = f'w14:paraId="{rng.randrange(1 << 31):08X}" w:rsidR="00{rng.randrange(1 << 24):06X}"'
        return f'<w:p {identifier}><w:pPr><w:pStyle w:val="{style}"/></w:pPr>{"".join(runs)}</w:p>'

    def text():
        return sentence().replace("<b>", "").replace("</b>", "")

    paragraphs = [
        # Word splits text where it checks the spelling and where somebody edited it.
        paragraph(
            "Normal", run(text() + " "), run(rng.choice(words) + " ", "<w:b/><w:bCs/>"), '<w:proofErr w:type="spellStart"/>',
            run(rng.choice(words)), '<w:proofErr w:type="spellEnd"/>', run(" " + text()),
            f'<w:hyperlink r:id="rId9">{run(rng.choice(words), """<w:rStyle w:val="Hyperlink"/>""")}</w:hyperlink>', run("."),
        )
        for _ in range(4)
    ]
    cells = "".join(f'<w:tc><w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr>{paragraph("Normal", run(text()))}</w:tc>' for _ in range(2))
    table = f'<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid><w:tr>{cells}</w:tr></w:tbl>'
    return paragraph("Heading1", run(text())) + "".join(paragraphs) + table


PACKAGE = "http://schemas.openxmlformats.org/package/2006"
OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"


def relationships(*items):
    items = "".join(f'<Relationship Id="{id}" Type="{OFFICE}/{type}" {rest}/>' for id, type, rest in items)
    return f'<Relationships xmlns="{PACKAGE}/relationships">{items}</Relationships>'


def write_package(path, parts):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, content in parts.items():
            archive.writestr(name, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n' + content)


def write_workbook(path, target):
    """A price list, where products have a text and share the names of categories."""
    names = f'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{OFFICE}"'
    kind = "application/vnd.openxmlformats-officedocument.spreadsheetml"
    strings, rows, count = {}, [], 0

    def cell(column, row, text):
        number = strings.setdefault(text, len(strings))
        return f'<c r="{column}{row}" s="1" t="s"><v>{number}</v></c>'

    def text():
        text = sentence().replace("\n", " ").replace("!", ".")
        plain = text.replace("<b>", "").replace("</b>", "")
        if plain == text:
            return f'<t>{text}</t>'
        # Some have formatting.
        bold, rest = text.removeprefix("<b>").split("</b>")
        return f'<r><rPr><b/><sz val="11"/><rFont val="Calibri"/><family val="2"/></rPr><t>{bold}</t></r><r><rPr><sz val="11"/><rFont val="Calibri"/><family val="2"/></rPr><t xml:space="preserve">{rest} </t></r>'

    categories = [text() for _ in range(12)]
    size = 0
    # The ZIP file is about a sixth of the XML in it.
    while size < target * 6:
        row = len(rows) + 1
        cells = cell("A", row, text()) + cell("B", row, text()) + cell("C", row, rng.choice(categories)) + cell("D", row, rng.choice(categories))
        price = rng.randrange(100, 100000) / 100
        amount = rng.randrange(1, 500)
        cells += f'<c r="E{row}" s="2"><v>{price}</v></c><c r="F{row}"><v>{amount}</v></c><c r="G{row}" s="2"><f>E{row}*F{row}</f><v>{round(price * amount, 2)}</v></c>'
        rows.append(f'<row r="{row}" spans="1:7" x14ac:dyDescent="0.25">{cells}</row>')
        size += len(rows[-1])
        count += 4
        size += sum(len(string.encode()) + 9 for string in list(strings)[-2:])
    shared = "".join(f"<si>{string}</si>" for string in strings)
    overrides = {"workbook": "sheet.main", "worksheets/sheet1": "worksheet", "sharedStrings": "sharedStrings", "styles": "styles"}
    overrides = "".join(f'<Override PartName="/xl/{part}.xml" ContentType="{kind}.{type}+xml"/>' for part, type in overrides.items())
    write_package(path, {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{overrides}</Types>',
        "_rels/.rels": relationships(("rId1", "officeDocument", 'Target="xl/workbook.xml"')),
        "xl/workbook.xml": f'<workbook {names}><sheets><sheet name="Prices" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="191029"/></workbook>',
        "xl/_rels/workbook.xml.rels": relationships(
            ("rId1", "worksheet", 'Target="worksheets/sheet1.xml"'), ("rId2", "styles", 'Target="styles.xml"'), ("rId3", "sharedStrings", 'Target="sharedStrings.xml"')
        ),
        "xl/worksheets/sheet1.xml": f'<worksheet {names} xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x14ac" xmlns:x14ac="http://schemas.microsoft.com/office/spreadsheetml/2009/9/ac">'
        f'<dimension ref="A1:G{len(rows)}"/><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetData>{"".join(rows)}</sheetData></worksheet>',
        "xl/sharedStrings.xml": f'<sst {names} count="{count}" uniqueCount="{len(strings)}">{shared}</sst>',
        "xl/styles.xml": f'<styleSheet {names}><fonts count="1"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills>'
        '<borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="3"><xf xfId="0"/><xf applyAlignment="1" xfId="0"><alignment wrapText="1"/></xf><xf numFmtId="4" xfId="0"/></cellXfs></styleSheet>',
    })


def write_document(path, target):
    word = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
    names = f'xmlns:w="{word}" xmlns:r="{OFFICE}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"'
    kind = "application/vnd.openxmlformats-officedocument.wordprocessingml"

    # The ZIP file is about a ninth of the XML in it.
    body, size = [], 0
    while size < target * 9:
        body.append(section_of_document())
        size += len(body[-1].encode())
    write_package(path, {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        f'<Override PartName="/word/document.xml" ContentType="{kind}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{kind}.styles+xml"/></Types>',
        "_rels/.rels": relationships(("rId1", "officeDocument", 'Target="word/document.xml"')),
        "word/document.xml": f"<w:document {names}><w:body>{''.join(body)}</w:body></w:document>",
        "word/_rels/document.xml.rels": relationships(
            ("rId1", "styles", 'Target="styles.xml"'), ("rId9", "hyperlink", 'Target="https://example.com/" TargetMode="External"')
        ),
        "word/styles.xml": f'<w:styles {names}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>'
        '<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0000FF"/><w:u w:val="single"/></w:rPr></w:style></w:styles>',
    })


def write_presentation(path, target):
    """Slides with a title and lists, some with a table, on a master with five layouts."""
    names = " ".join(
        f'xmlns:{prefix}="{uri}"'
        for prefix, uri in {
            "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
            "r": OFFICE,
            "p": "http://schemas.openxmlformats.org/presentationml/2006/main",
        }.items()
    )
    kind = "application/vnd.openxmlformats-officedocument.presentationml"
    parts, types = {}, {}

    def text():
        return sentence().replace("<b>", "").replace("</b>", "").replace("\n", " ").replace("!", ".")

    def paragraph(level, *runs):
        runs = "".join(f'<a:r><a:rPr lang="en-US"{more} dirty="0"/><a:t>{text}</a:t></a:r>' for text, more in runs)
        return f'<a:p><a:pPr lvl="{level}"/>{runs}<a:endParaRPr lang="en-US" dirty="0"/></a:p>'

    def shape(number, name, placeholder, paragraphs):
        place = f'<a:xfrm><a:off x="{rng.randrange(9000000)}" y="{rng.randrange(6000000)}"/><a:ext cx="10515600" cy="1325563"/></a:xfrm>'
        return (
            f'<p:sp><p:nvSpPr><p:cNvPr id="{number}" name="{name} {number - 1}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr>'
            f"<p:nvPr><p:ph {placeholder}/></p:nvPr></p:nvSpPr><p:spPr>{place}</p:spPr>"
            f'<p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>{"".join(paragraphs)}</p:txBody></p:sp>'
        )

    def table():
        def cell():
            return f"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{paragraph(0, (text(), ''))}</a:txBody><a:tcPr/></a:tc>"

        rows = "".join(f'<a:tr h="370840">{cell()}{cell()}{cell()}</a:tr>' for _ in range(3))
        return (
            '<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="9" name="Table 8"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>'
            '<p:xfrm><a:off x="0" y="0"/><a:ext cx="8128000" cy="741680"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table">'
            f'<a:tbl><a:tblPr firstRow="1" bandRow="1"/><a:tblGrid>{"""<a:gridCol w="2709333"/>""" * 3}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>'
        )

    def add(part, element, shapes, links, more=""):
        head = '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
        parts[f"ppt/{part}.xml"] = f"<p:{element} {names}><p:cSld><p:spTree>{head}{shapes}</p:spTree></p:cSld>{more}</p:{element}>"
        folder, name = part.split("/")
        types[part] = folder.removesuffix("s")
        parts[f"ppt/{folder}/_rels/{name}.xml.rels"] = relationships(*links)

    def placeholders(title):
        levels = ["Click to edit Master text styles", "Second level", "Third level", "Fourth level", "Fifth level"]
        return shape(2, "Title", 'type="title"', [paragraph(0, (title, ""))]) + shape(
            3, "Content Placeholder", 'idx="1"', [paragraph(level, (text, "")) for level, text in enumerate(levels)]
        )

    def style(name, size):
        levels = "".join(
            f'<a:lvl{level}pPr marL="{228600 * level}" indent="-228600" algn="l" defTabSz="914400" rtl="0" eaLnBrk="1" latinLnBrk="0" hangingPunct="1">'
            f'<a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:buFont typeface="Arial"/><a:buChar char="•"/><a:defRPr sz="{size - 200 * level}" kern="1200">'
            '<a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr>'
            f"</a:lvl{level}pPr>"
            for level in range(1, 10)
        )
        return f"<p:{name}>{levels}</p:{name}>"

    layouts = range(1, 6)
    styles = f'<p:txStyles>{style("titleStyle", 4400)}{style("bodyStyle", 2800)}{style("otherStyle", 1800)}</p:txStyles>'
    links = [(f"rId{layout}", "slideLayout", f'Target="../slideLayouts/slideLayout{layout}.xml"') for layout in layouts]
    add("slideMasters/slideMaster1", "sldMaster", placeholders("Click to edit Master title style"), links, styles)
    for layout in layouts:
        link = ("rId1", "slideMaster", 'Target="../slideMasters/slideMaster1.xml"')
        add(f"slideLayouts/slideLayout{layout}", "sldLayout", placeholders("Click to edit Master title style"), [link])
    slides = 0
    # A part also has its name in the package, twice.
    while sum(len(zlib.compress(content.encode())) + 240 for content in parts.values()) < target:
        slides += 1
        bullets = [paragraph(rng.randrange(3), (text() + " ", ""), (rng.choice(words), ' b="1"'), (" " + text(), "")) for _ in range(rng.randrange(4, 9))]
        shapes = shape(2, "Title", 'type="title"', [paragraph(0, (text(), ""))]) + shape(3, "Content Placeholder", 'idx="1"', bullets)
        link = ("rId1", "slideLayout", f'Target="../slideLayouts/slideLayout{rng.choice(layouts)}.xml"')
        add(f"slides/slide{slides}", "sld", shapes + (table() if slides % 4 == 0 else ""), [link])
    overrides = "".join(f'<Override PartName="/ppt/{part}.xml" ContentType="{kind}.{type}+xml"/>' for part, type in types.items())
    numbers = range(1, slides + 1)
    write_package(path, {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        f'<Override PartName="/ppt/presentation.xml" ContentType="{kind}.presentation.main+xml"/>{overrides}</Types>',
        "_rels/.rels": relationships(("rId1", "officeDocument", 'Target="ppt/presentation.xml"')),
        "ppt/presentation.xml": f'<p:presentation {names}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId0"/></p:sldMasterIdLst>'
        f"""<p:sldIdLst>{"".join(f'<p:sldId id="{255 + number}" r:id="rId{number}"/>' for number in numbers)}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>""",
        "ppt/_rels/presentation.xml.rels": relationships(
            ("rId0", "slideMaster", 'Target="slideMasters/slideMaster1.xml"'), *((f"rId{number}", "slide", f'Target="slides/slide{number}.xml"') for number in numbers)
        ),
        **parts,
    })


target = int(sys.argv[2]) * 1024
if sys.argv[1].endswith(".pptx"):
    write_presentation(sys.argv[1], target)
    sys.exit()
if sys.argv[1].endswith(".docx"):
    write_document(sys.argv[1], target)
    sys.exit()
if sys.argv[1].endswith(".xlsx"):
    write_workbook(sys.argv[1], target)
    sys.exit()
if sys.argv[1].endswith(".dita"):
    topic, size = ['<?xml version="1.0" encoding="UTF-8"?>\n<topic id="page" xml:lang="en">\n<title>Page</title>\n<body>\n'], 0
    while size < target:
        topic.append(section_of_topic(len(topic)))
        size += len(topic[-1].encode())
    open(sys.argv[1], "w", encoding="utf-8").write("".join(topic) + "</body>\n</topic>\n")
    sys.exit()
if sys.argv[1].endswith(".xliff"):
    units, size = [], 0
    while size < target:
        units.append(unit_of_xliff(len(units) + 1))
        size += len(units[-1].encode())
    open(sys.argv[1], "w", encoding="utf-8").write(
        '<?xml version="1.0" encoding="UTF-8"?>\n<xliff version="1.2" xmlns="urn:oasis:names:tc:xliff:document:1.2">\n'
        '  <file original="page.html" source-language="en" target-language="pl" datatype="html">\n    <body>\n'
        f"{''.join(units)}    </body>\n  </file>\n</xliff>\n"
    )
    sys.exit()
if sys.argv[1].endswith(".html"):
    page, size = ['<!DOCTYPE html>\n<html lang="en">\n<head><meta charset="utf-8"><title>Page</title></head>\n<body>\n'], 0
    while size < target:
        page.append(section_of_page(len(page)))
        size += len(page[-1].encode())
    open(sys.argv[1], "w", encoding="utf-8").write("".join(page) + "</body>\n</html>\n")
    sys.exit()

sections, size = {}, 0
while size < target:
    section = {f"key_{i}": sentence() for i in range(20)}
    section["nested"] = {"title": sentence(), "enabled": True, "order": rng.randrange(100)}
    sections[f"section_{len(sections)}"] = section
    size += len(json.dumps(section, ensure_ascii=False, indent=2).encode()) + 60
open(sys.argv[1], "w", encoding="utf-8").write(json.dumps(sections, ensure_ascii=False, indent=2))
