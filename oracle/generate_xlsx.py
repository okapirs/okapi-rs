"""Writes random Excel documents for compare.sh.

    python3 oracle/generate_xlsx.py <directory> <seed> <count>

The characters that Okapi uses for inline codes (U+E101 to U+E103) are left out, since it
loses them. So are comments without runs, whose text it loses, merged cells in hidden
worksheets, whose text it can take although nobody sees it, and what options for colors and
dates take in another way: black, white, lighter colors and formats with texts.
"""

import random
import sys
import zipfile
from pathlib import Path

directory, seed, count = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
rng = random.Random(seed)

OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
SHEET = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
EXCEL = "application/vnd.openxmlformats-officedocument.spreadsheetml"
DRAWING = "application/vnd.openxmlformats-officedocument"
HEADER = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
WORDS = ["Hello", "world", "a", " ", " two ", "zażółć", "日本", "שלום", "“q”", "it’s", "😀", "5 &lt; 6", "R&amp;D", "\u00a0", "\n",
         "a\nb", "", "&#13;", "&#x20AC;", "<![CDATA[c <b>]]>", "1", "{name}", "_x000D_", "Column1", "Amount"]
NAMES = ["Sheet1", "My sheet", "Zażółć", "R&amp;D", "it's", "sheet-2", "Data", "数据", "Q1!"]
COLUMNS = ["A", "B", "C", "D", "Z", "AA", "AB"]
STYLES = ["Normal", "Heading 1", "Good", "Total"]
FORMATS = 24
# Whether the strings of the workbook are in one part. Okapi mixes up which strings have runs
# otherwise, and with that whether the color of their cell counts.
all_shared = False


def chance(probability, text):
    return text() if rng.random() < probability else ""


def words(most=3):
    return "".join(rng.choice(WORDS) for _ in range(rng.randrange(most + 1)))


def properties():
    options = ["<b/>", '<b val="0"/>', "<i/>", '<sz val="11"/>', '<sz val="12"/>', '<color rgb="FFFF0000"/>', '<color theme="1"/>',
               '<rFont val="Calibri"/>', '<family val="2"/>', '<scheme val="minor"/>', '<vertAlign val="superscript"/>', "<u/>", '<charset val="238"/>']
    chosen = rng.sample(options, rng.randrange(4))
    return f"<rPr>{''.join(chosen)}</rPr>" if chosen or rng.random() < 0.1 else ""


def simple(content):
    """Text in one piece. Okapi fails if there is more in a string without runs."""
    return content.replace("<![CDATA[c <b>]]>", "c")


def text(content):
    space = ' xml:space="preserve"' if rng.random() < 0.5 else ""
    return f"<t{space}>{content}</t>" if content or rng.random() < 0.5 else "<t/>"


def runs(most=4):
    return "".join(f"<r>{properties()}{text(words())}</r>" for _ in range(rng.randrange(1, most + 1)))


def string():
    """The content of a string, with how to pronounce it."""
    sound = chance(0.1, lambda: '<rPh sb="0" eb="1"><t>カ</t></rPh>') + chance(0.1, lambda: '<phoneticPr fontId="1"/>')
    return (text(simple(words())) if rng.random() < 0.6 else runs()) + sound


def area(rows):
    first, last = sorted((rng.choice(rows), rng.choice(rows)))
    left, right = sorted((rng.randrange(4), rng.randrange(4)))
    return COLUMNS[left], first, COLUMNS[right], last


def show(place, absolute=False):
    left, first, right, last = place
    dollar = "$" if absolute else ""
    start = f"{dollar}{left}{dollar}{first}"
    return start if (left, first) == (right, last) else f"{start}:{dollar}{right}{dollar}{last}"


def formula(names, rows):
    """An array formula that shows cells of another worksheet, or another one."""
    name = rng.choice(names)
    quoted = "'" + name.replace("'", "''") + "'"
    plain = name if name in ("Sheet1", "Data", "Zażółć") and rng.random() < 0.5 else quoted
    if rng.random() < 0.2:
        plain = plain.upper().replace("&AMP;", "&amp;")
    what = f"{plain}!{show(area(rows), rng.random() < 0.5)}"
    kind = rng.choice(["array", "array", "array", "dataTable"])
    return f'<f t="{kind}" ref="{show(area(rows))}">{rng.choice([what, what, what, f"TRANSPOSE({what})"])}</f>'


def cell(place, strings, names, rows):
    inline = [] if all_shared else ["inlineStr", "inlineStr", "str"]
    kind = rng.choice(["s"] * 6 + [*inline, "formula", "n", "b", "e", "", "array"])
    start = f'<c r="{place}"{chance(0.4, lambda: " s=" + chr(34) + str(rng.randrange(FORMATS)) + chr(34))}'
    if kind == "s":
        strings.append(None)
        number = rng.randrange(len(strings))
        return f'{start} t="s"><v>{number}</v></c>' if rng.random() < 0.95 else f'{start} t="s"/>'
    if kind == "inlineStr":
        return f'{start} t="inlineStr"><is>{string()}</is></c>'
    if kind in ("str", "formula"):
        return f'{start} t="str">{"<f>A1</f>" if kind == "formula" else ""}<v>{simple(words())}</v></c>'
    if kind == "array":
        return f'{start} t="str">{formula(names, rows)}<v>result</v></c>'
    days = rng.choice(["45000", "12.5", "0.75", "1", "44196.25", "2.5E3", "12"])
    value = {"n": days, "b": rng.choice("10"), "e": "#N/A", "": days}[kind]
    return f"{start}{f' t={chr(34)}{kind}{chr(34)}' if kind else ''}><v>{value}</v></c>"


def worksheet(strings, names, drawing, is_hidden):
    hidden = [f'<col min="{c}" max="{c + rng.randrange(2)}"{chance(0.6, lambda: " hidden=" + chr(34) + "1" + chr(34))}/>' for c in range(1, 5) if rng.random() < 0.15]
    rows = sorted(rng.sample(range(1, 12), rng.randrange(1, 7)))
    data = ""
    for row in rows:
        columns = sorted(rng.sample(COLUMNS, rng.randrange(len(COLUMNS))), key=COLUMNS.index)
        if rng.random() < 0.05:
            rng.shuffle(columns)
        cells = "".join(cell(f"{column}{row}", strings, names, rows) for column in columns)
        data += f'<row r="{row}"{chance(0.2, lambda: " hidden=" + chr(34) + rng.choice("110") + chr(34))}>{cells}</row>'
    merged = []
    for place in (area(rows) for _ in range(rng.randrange(3))):
        overlaps = any(place[0] <= other[2] and other[0] <= place[2] and place[1] <= other[3] and other[1] <= place[3] for other in merged)
        if place[:2] != place[2:] and not is_hidden and not overlaps:
            merged.append(place)
    merged = "".join(f'<mergeCell ref="{show(place)}"/>' for place in merged)
    return (f'<worksheet xmlns="{SHEET}" xmlns:r="{OFFICE}">{f"<cols>{''.join(hidden)}</cols>" if hidden else ""}<sheetData>{data}</sheetData>'
            f'{f"<mergeCells>{merged}</mergeCells>" if merged else ""}{drawing}</worksheet>')


def comments():
    entries = "".join(f'<comment ref="A{row}" authorId="0"><text>{runs()}</text></comment>' for row in range(rng.randrange(1, 4)))
    return f'<comments xmlns="{SHEET}"><authors><author>me</author></authors><commentList>{entries}</commentList></comments>'


def chart():
    paragraphs = "".join(f"<a:p>{''.join(f'<a:r><a:rPr{rng.choice(PLAIN)}/><a:t>{words()}</a:t></a:r>' for _ in range(rng.randrange(3)))}</a:p>" for _ in range(rng.randrange(1, 3)))
    return ('<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">'
            f"<c:chart><c:title><c:tx><c:rich><a:bodyPr/>{paragraphs}</c:rich></c:tx></c:title></c:chart></c:chartSpace>")


PLAIN = ["", ' lang="en-US"', ' b="1"', ' i="1"']


def shapes():
    """A drawing, which can have a shape with text."""
    shape = (f'<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="{simple(words()).strip()}"/></xdr:nvSpPr><xdr:txBody><a:bodyPr/>'
             f'<a:p><a:r><a:rPr{rng.choice(PLAIN)}/><a:t>{words()}</a:t></a:r></a:p></xdr:txBody></xdr:sp>')
    return ('<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">'
            f"{chance(0.7, lambda: f'<xdr:twoCellAnchor>{shape}</xdr:twoCellAnchor>')}</xdr:wsDr>")


def styles():
    """Fonts, backgrounds, formats for numbers and styles with names in all combinations."""
    numbers = [0, 0, 2, 9, 14, 20, 22, 46, 165, 166]
    custom = '<numFmts count="2"><numFmt numFmtId="165" formatCode="yyyy\\-mm\\-dd"/><numFmt numFmtId="166" formatCode="0.000"/></numFmts>'
    colors = ["", '<color rgb="FFFF0000"/>', '<color rgb="FFFFC000"/>', '<color theme="4"/>', '<color indexed="12"/>']
    fonts = "".join(f"<font>{color}</font>" for color in colors)
    fills = '<fill><patternFill patternType="none"/></fill>' + "".join(
        f'<fill><patternFill patternType="solid">{color.replace("color", "fgColor")}</patternFill></fill>' for color in colors[1:])
    formats = "".join(f'<xf numFmtId="{rng.choice(numbers)}" fontId="{rng.choice([0, 0, 1, 2, 3, 4]) if all_shared else 0}" fillId="{rng.choice([0, 0, 1, 2, 3, 4])}" xfId="{rng.choice([0, 0, 1, 2, 3])}"/>' for _ in range(FORMATS - 1))
    names = "".join(f'<cellStyle name="{name}" xfId="{i}"/>' for i, name in enumerate(STYLES))
    return (f'<styleSheet xmlns="{SHEET}">{custom}<fonts>{fonts}</fonts><fills>{fills}</fills><borders count="1"><border/></borders>'
            f'<cellStyleXfs>{"<xf/>" * len(STYLES)}</cellStyleXfs><cellXfs><xf numFmtId="0" fontId="0" fillId="0" xfId="0"/>{formats}</cellXfs><cellStyles>{names}</cellStyles></styleSheet>')


def theme():
    colors = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"]
    colors = "".join(f'<a:{name}><a:srgbClr val="{i:02X}72C4"/></a:{name}>' for i, name in enumerate(colors, 0x40))
    return f'<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="t"><a:themeElements><a:clrScheme name="c">{colors}</a:clrScheme></a:themeElements></a:theme>'


def document_properties():
    return (f'<cp:coreProperties xmlns:cp="{PACKAGE}/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">'
            f"<dc:title>{words()}</dc:title><dc:creator>{words()}</dc:creator><cp:keywords>{words()}</cp:keywords></cp:coreProperties>")


def relationships(entries):
    items = "".join(f'<Relationship Id="rId{i}" Type="{OFFICE}/{kind}" Target="{target}"/>' for i, (kind, target) in enumerate(entries, 1))
    return f'<Relationships xmlns="{PACKAGE}/relationships">{items}</Relationships>'


def workbook():
    global all_shared
    all_shared = rng.random() < 0.5
    strings, parts, types, related, sheets = [], {}, {}, [], ""
    names = rng.sample(NAMES, rng.randrange(1, 5))
    for number, name in enumerate(names, 1):
        entries, drawing = [], ""
        if rng.random() < 0.3:
            entries.append(("comments", f"../comments{number}.xml"))
            parts[f"xl/comments{number}.xml"] = comments()
            types[f"xl/comments{number}.xml"] = f"{EXCEL}.comments+xml"
        if rng.random() < 0.3:
            entries.append(("drawing", f"../drawings/drawing{number}.xml"))
            drawing = f'<drawing r:id="rId{len(entries)}"/>'
            parts[f"xl/drawings/drawing{number}.xml"] = shapes()
            link = f'<Relationship Id="link" Type="{OFFICE}/hyperlink" Target="http://{number}.example/?a&amp;b" TargetMode="External"/>'
            related_to_drawing = relationships([("chart", f"../charts/chart{number}.xml")])
            parts[f"xl/drawings/_rels/drawing{number}.xml.rels"] = related_to_drawing.replace("</R", chance(0.5, lambda: link) + "</R")
            parts[f"xl/charts/chart{number}.xml"] = chart()
            types[f"xl/drawings/drawing{number}.xml"] = f"{DRAWING}.drawing+xml"
            types[f"xl/charts/chart{number}.xml"] = f"{DRAWING}.drawingml.chart+xml"
        path = f"xl/worksheets/sheet{number}.xml"
        state = rng.choice(["", "", "", "", ' state="hidden"', ' state="veryHidden"', ' state="visible"'])
        parts[path] = worksheet(strings, names, drawing, state == ' state="hidden"')
        types[path] = f"{EXCEL}.worksheet+xml"
        if entries:
            parts[f"xl/worksheets/_rels/sheet{number}.xml.rels"] = relationships(entries)
        related.append(("worksheet", f"worksheets/sheet{number}.xml"))
        sheets += f'<sheet name="{name}" sheetId="{number}"{state} r:id="rId{number}"/>'
    if strings:
        related.append(("sharedStrings", "sharedStrings.xml"))
        parts["xl/sharedStrings.xml"] = f'<sst xmlns="{SHEET}">{"".join(f"<si>{string()}</si>" for _ in strings)}</sst>'
        types["xl/sharedStrings.xml"] = f"{EXCEL}.sharedStrings+xml"
    related.append(("styles", "styles.xml"))
    parts["xl/styles.xml"] = styles()
    related.append(("theme", "theme.xml"))
    parts["xl/theme.xml"] = theme()
    types["xl/theme.xml"] = f"{DRAWING}.theme+xml"
    types["xl/styles.xml"] = f"{EXCEL}.styles+xml"
    parts["docProps/core.xml"] = document_properties()
    types["docProps/core.xml"] = "application/vnd.openxmlformats-package.core-properties+xml"
    parts["xl/workbook.xml"] = f'<workbook xmlns="{SHEET}" xmlns:r="{OFFICE}">{chance(0.2, lambda: '<workbookPr date1904="1"/>')}<sheets>{sheets}</sheets></workbook>'
    types["xl/workbook.xml"] = f"{EXCEL}.sheet.main+xml"
    parts["xl/_rels/workbook.xml.rels"] = relationships(related)
    order = list(parts)
    rng.shuffle(order)
    overrides = "".join(f'<Override PartName="/{part}" ContentType="{kind}"/>' for part, kind in types.items())
    return {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{overrides}</Types>',
        "_rels/.rels": relationships([("officeDocument", "xl/workbook.xml")]),
        **{part: parts[part] for part in order},
    }


directory.mkdir(parents=True, exist_ok=True)
for i in range(count):
    with zipfile.ZipFile(directory / f"{seed}-{i:04}.xlsx", "w", zipfile.ZIP_DEFLATED) as archive:
        for name, content in workbook().items():
            archive.writestr(zipfile.ZipInfo(name), HEADER + content)
