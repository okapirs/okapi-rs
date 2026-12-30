"""Builds the website into site/dist. Needs only Python.

    python3 site/build.py

Numbers and formats come from data.json, the text from index.html, and the example
document from demo/, which holds the real output of okapi-rs.
"""

import html
import json
import re
import shutil
import xml.etree.ElementTree as ET
from pathlib import Path

site = Path(__file__).resolve().parent
dist = site / "dist"
data = json.loads((site / "data.json").read_text(encoding="utf-8"))
XLIFF = "{urn:oasis:names:tc:xliff:document:1.2}"


def demo_file(name):
    return (site / "demo" / name).read_text(encoding="utf-8")


def text_runs(tag):
    """The texts of all <source> or <target> elements, split at inline codes."""
    for element in ET.fromstring(demo_file("page.html.xlf")).iter(XLIFF + tag):
        yield from filter(None, [element.text, *(code.tail for code in element)])


def pieces(document, tag):
    """Splits a document into (is it replaced by a merge, content)."""
    ranges = [re.search(r"(?<=lang=)\w+", document).span()]
    for run in text_runs(tag):
        pattern = r"\s+".join(map(re.escape, re.split(r"\s+", run)))
        ranges.append(re.compile(pattern).search(document, ranges[-1][1]).span())
    result, end = [], 0
    for start, stop in ranges:
        result += [(False, document[end:start]), (True, document[start:stop])]
        end = stop
    return [*result, (False, document[end:])]


def stripes(parts):
    """The document as code, with its texts as stripes. A stripe ends with its line."""
    result = ""
    for is_text, content in parts:
        if not is_text:
            result += html.escape(content, quote=False)
            continue
        for part in re.split(r"(\n\s*)", content):
            result += part if not part.strip() else f"<mark>{html.escape(part, quote=False)}</mark>"
    return result


def xliff_excerpt():
    """The unit with inline codes, as it is in the file, with its texts as stripes."""
    unit = re.search(r'<trans-unit id="tu3".*?</trans-unit>', demo_file("page.html.xlf"), re.S)[0]
    unit = html.escape(unit, quote=False)
    for run in {html.escape(run, quote=False) for tag in ("source", "target") for run in text_runs(tag)}:
        unit = re.sub(f"(?<=&gt;){re.escape(run)}(?=&lt;)", lambda match: f"<mark>{match[0]}</mark>", unit)
    return unit


def size(parts):
    return sum(len(content.encode()) for _, content in parts)


def strip(parts, scale, only_text=False):
    """A document as a bar in which every byte has the same width."""
    result = ""
    for is_text, content in parts:
        kind = "text" if is_text else "gap" if only_text else "rest"
        result += f'<i class="{kind}" style="width:{100 * len(content.encode()) / scale:.3f}%"></i>'
    return result


def seconds(value):
    return float(value.removesuffix(" s"))


def duration(series):
    """How long all jobs together take."""
    minutes, rest = divmod(round(sum(seconds(row[series]) for row in data["batch"])), 60)
    parts = [f"{minutes} min" if minutes else "", f"{rest} s" if rest else ""]
    return " ".join(filter(None, parts))


def bars():
    longest = max(seconds(row["okapi"]) for row in data["batch"])
    result = ""
    for row in data["batch"]:
        result += f'<div class="job"><p><b>{row["job"]}</b> <span>{row["factor"]} faster, {row["saved"]} saved</span></p><div>'
        for name, series in (("Okapi", "okapi"), ("okapi-rs", "okapi_rs")):
            value = seconds(row[series])
            result += (
                f'<div class="bar {series}" data-seconds="{value}" style="--part:{value / longest:.4f}">'
                f'<i></i><span><span class="sr">{name}: </span><output>{row[series]}</output></span></div>'
            )
        result += "</div></div>\n"
    return result


def table(head, rows):
    cells = lambda tag, row: "".join(f"<{tag}>{cell}</{tag}>" for cell in row)
    heading = "".join(f'<th scope="col">{cell}</th>' for cell in head)
    body = "".join(f'<tr><th scope="row">{row[0]}</th>{cells("td", row[1:])}</tr>\n' for row in rows)
    return f"<thead><tr>{heading}</tr></thead>\n<tbody>\n{body}</tbody>"


def with_note(name, note):
    return f'{name} <span class="note">{note}</span>' if note else name


def formats():
    def state(value):
        return f'<span class="state {"works" if value == "yes" else "later"}">{value.capitalize()}</span>'

    rows = [
        [with_note(row["name"], row["note"]), state(row["extract"]), state(row["merge"])] for row in data["formats"]
    ]
    return table(["Format", "Extract", "Merge"], rows)


original = pieces(demo_file("page.html"), "source")
translated = pieces(demo_file("page.out.html"), "target")
rest = lambda parts: [content for is_text, content in parts if not is_text]
assert rest(original) == rest(translated), "the merge changed more than the texts"
widest = max(size(original), size(translated))

values = {
    **{key: value for key, value in data.items() if isinstance(value, str)},
    "total_okapi": duration("okapi"),
    "total_okapi_rs": duration("okapi_rs"),
    "total_part": data["total"]["part"],
    "total_saved": data["total"]["saved"],
    "demo_original": stripes(original),
    "demo_xliff": xliff_excerpt(),
    "demo_translated": stripes(translated),
    "original_size": str(size(original)),
    "translated_size": str(size(translated)),
    "copied_size": str(sum(len(content.encode()) for content in rest(original))),
    "strip_original": strip(original, widest),
    "strip_texts": strip(original, widest, only_text=True),
    "strip_translated": strip(translated, widest),
    "bars": bars(),
    "in_memory": table(
        ["Document", "Okapi", "okapi-rs", "Faster"],
        [[row["document"], row["okapi"], row["okapi_rs"], row["factor"]] for row in data["in_memory"]],
    ),
    "formats": formats(),
    "same_xliff": table(
        ["Files", "Same XLIFF"],
        [[with_note(row["files"], row["note"]), row["same"]] for row in data["same_xliff"]],
    ),
}

shutil.rmtree(dist, ignore_errors=True)
shutil.copytree(site / "static", dist)
shutil.copy(site.parent / "assets/icon.svg", dist)
page = re.sub(r"\{\{(\w+)\}\}", lambda match: values[match[1]], (site / "index.html").read_text(encoding="utf-8"))
(dist / "index.html").write_text(page, encoding="utf-8")
print(f"wrote {dist}")
