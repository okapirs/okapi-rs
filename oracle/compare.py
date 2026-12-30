"""The comparison behind compare.sh, which documents it."""

import difflib
import hashlib
import html
import os
import re
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from xml.parsers import expat

port, classpath, okapi, corpus, format, configs, work = sys.argv[1:]
# The programs run in other directories.
okapi, corpus, configs, work = (Path(path).resolve() for path in (okapi, corpus, configs, work))
work /= format

XML_TESTS = okapi / "okapi/filters/xmlstream/src/test/resources"

# Okapi's own test configurations are used as well.
CONFIGS = {
    "json": sorted(configs.glob("okf_json@*.fprm")),
    "html": sorted(configs.glob("okf_html@*.fprm"))
    + sorted((okapi / "okapi/filters/html/src/test/resources").glob("*.yml"))
    + sorted((okapi / "okapi/filters/html/src/main/resources").rglob("wellformedConfiguration.yml")),
    "xml": [
        *sorted(configs.glob("okf_xmlstream@*.fprm")),
        *sorted((okapi / "okapi/filters/xmlstream/src/main/resources").rglob("*.yml")),
        # JSON as a subfilter is not supported.
        *(p for p in sorted(XML_TESTS.glob("*.yml")) if "json" not in p.name),
        *sorted(XML_TESTS.glob("okf_xmlstream@*.fprm")),
    ],
    "xliff": sorted(configs.glob("okf_xliff@*.fprm")),
    "docx": sorted(set(configs.glob("okf_openxml@*.fprm")) - set(configs.glob("okf_openxml@*-*.fprm"))),
    "xlsx": sorted(configs.glob("okf_openxml@excel-*.fprm")),
    "pptx": sorted(configs.glob("okf_openxml@powerpoint-*.fprm")),
}[format]
SUFFIXES = {
    "html": [".html", ".htm", ".xhtml"],
    "xml": [".xml", ".dita", ".ditamap"],
    "xliff": [".xliff", ".xlf", ".xlif", ".sdlxliff", ".mxliff", ".mqxliff"],
    "xlsx": [".xlsx", ".xlsm", ".xltx", ".xltm"],
    "pptx": [".pptx", ".pptm", ".potx", ".potm", ".ppsx", ".ppsm"],
}.get(format, [f".{format}"])
FILTER = {"json": "okf_json", "html": "okf_html", "xml": "okf_xmlstream", "xliff": "okf_xliff"}.get(format, "okf_openxml")
# How many programs run at once, and on how many files each.
JOBS = max(2, (os.cpu_count() or 2) - 1)
BATCH = 60
# Seconds for a run of Tikal. A pattern in one of Okapi's configurations for XML takes forever
# on some texts.
PATIENCE = 60 if format == "xml" else None

# Only the configurations whose name matches this.
ONLY = os.environ.get("OKAPI_ONLY", "")
# Okapi always does the same with the same files, so what it wrote can be used again.
REUSE = "OKAPI_REUSE" in os.environ

jobs = ThreadPoolExecutor(JOBS)


def tikal(*arguments, cwd):
    # Short runs: starting fast matters more than running fast. Two files in Okapi need 2 GB,
    # and the larger one more than that.
    java = ["java", "-XX:TieredStopAtLevel=1", "-XX:+UseSerialGC", "-Xmx5g"]
    command = [*java, "-cp", classpath, "net.sf.okapi.applications.tikal.Main", *arguments]
    try:
        subprocess.run(command, cwd=cwd, capture_output=True, timeout=PATIENCE)
    except subprocess.TimeoutExpired:
        return False
    return True


def build_of_okapi():
    """Which files Okapi consists of. Another build can write something else."""
    parts = [Path(part) for part in classpath.split(os.pathsep)]
    found = [file for part in parts for file in (sorted(part.rglob("*")) if part.is_dir() else [part])]
    stats = [(str(file), file.stat()) for file in found if file.is_file()]
    return repr([(name, stat.st_size, stat.st_mtime_ns) for name, stat in stats]).encode()


def rust(*arguments, cwd):
    return subprocess.run([port, *arguments], cwd=cwd, capture_output=True, text=True)


def read(path):
    """The text of a file with its line ends as they are."""
    return path.read_bytes().decode("utf-8", errors="replace")


def escaped_once(xliff):
    """Okapi escapes the notes with the metadata of an Excel row twice."""

    def note(match):
        return re.sub(r"&amp;(amp|lt|gt|#x?\w+);", r"&\1;", match[0])

    return re.sub(r"<note>.*?</note>", note, xliff, flags=re.S)


TARGET = r"(<target[^>]*>)(.*?)(</target>)"


def languages(path):
    """The languages of an XLIFF file, as targets in another one do not count."""
    if format != "xliff":
        return "en", "pl"
    text = path.read_bytes().replace(b"\0", b"").decode("utf-8", errors="replace")
    found = [re.search(rf"""\b{which}-language\s*=\s*["']([\w-]+)""", text) for which in ("source", "target")]
    source, target = (match and match[1] for match in found)
    return source or "en", target or "pl"


def write(path, text):
    path.write_bytes(text.encode("utf-8"))


def pseudo_translate(xliff):
    """Changes the text of every target, leaving markup and entities alone."""

    def target(match):
        # The addresses in DOCX files have escapes of their own.
        code = r"(<(ph|it|bpt|ept)\b.*?</\2>|</?mrk\b[^>]*>|&amp;#?\w+;|&[^;]+;)"
        parts, position = [], 0
        for protected in re.finditer(code, match[2], flags=re.S):
            parts += [change(match[2][position:protected.start()]), protected[0]]
            position = protected.end()
        return match[1] + "".join(parts) + change(match[2][position:]) + match[3]

    def change(text):
        return text.replace("a", "ą/").replace("e", '"ę')

    def first_target(match):
        # Alternatives do not go back into a document, and neither do these units.
        if 'translate="no"' in match[1]:
            return match[0]
        return match[1] + re.sub(TARGET, target, match[2], count=1, flags=re.S) + match[3]

    def sheet_names(match):
        # Excel does not allow each character in them, nor more than 31.
        return match[0].replace("ą/", "ą").replace('"ę', "ę")

    if format == "xliff":
        return re.sub(r"(<trans-unit[^>]*>)(.*?)(</trans-unit>)", first_target, xliff, flags=re.S)
    translated = re.sub(TARGET, target, xliff, flags=re.S)
    return re.sub(r'<file original="xl/workbook.xml".*?</file>', sheet_names, translated, flags=re.S)


def batches(names):
    """Files with the same languages that one run of Tikal gets."""
    groups = {}
    for name in names:
        groups.setdefault(LANGUAGES[name], []).append(name)
    return [group[i : i + BATCH] for group in groups.values() for i in range(0, len(group), BATCH)]


def options_for(names, options):
    source, target = LANGUAGES[names[0].removesuffix(".xlf")]
    return [*options, "-sl", source, "-tl", target]


def slow(path):
    """Notes that Tikal did not finish `path`, which says nothing about the file itself."""
    return path.with_name(f"{path.name}.slow")


def tikal_each(command, names, result, options, directory):
    """Works on some files, going on after the ones that make Tikal stop."""
    while names:
        is_done = tikal(command, *names, *options, cwd=directory)
        done = [(directory / result(name)).exists() for name in names]
        # The file Tikal stopped at may have been started, so the next one tells.
        stopped = done.index(False) if False in done else len(names)
        if not is_done:
            # It can have been the turn of the file before that, or just too many files.
            for name in names[max(stopped - 1, 0) : stopped + 1]:
                output = directory / result(name)
                output.unlink(missing_ok=True)
                if not tikal(command, name, *options, cwd=directory):
                    output.unlink(missing_ok=True)
                    slow(output).touch()
            stopped += 1
        names = names[max(stopped, 1) :]


def tikal_extract(names, options, directory):
    tikal_each("-x", names, "{}.xlf".format, options_for(names, options), directory)


def tikal_merge(names, options, directory):
    names = [f"{name}.xlf" for name in names]
    options = [*options_for(names, options), "-oe", "UTF-8"]
    tikal_each("-m", names, lambda name: merged_name(name[: -len(".xlf")]), options, directory)


def merged_name(name):
    return Path(name).with_suffix(f".out.{format}")


def content(path, subfilter, option):
    """Every string of a merged file with its place, or None if it is not readable.

    Okapi changes whitespace, comments and tags even around texts it did not change,
    so the files themselves cannot be compared.
    """
    if format in ("html", "xml", "xliff") and path.parent.name == "okapi":
        # Tikal writes UTF-8, but does not always change what the document says.
        # In XLIFF, a text can be a tag that says it.
        names, limit = ("encoding", 1) if format == "xliff" else ("charset|encoding", 0)
        write(path, re.sub(rf"(?i)((?:{names})=[\"']?)[\w-]+", r"\1utf-8", read(path), count=limit))
    output = path.with_suffix(".strings")
    if format == "json":
        option = ["-c", str(subfilter or configs / "okf_json@path.fprm")]
    source, target = LANGUAGES[f"{path.name.split('.')[0]}.{format}"]
    target = ["-tl", target] if format == "xliff" else []
    result = rust("extract", str(path), "-sl", source, *target, *option, "-o", str(output), cwd=work)
    if result.returncode:
        return None
    text = read(output)
    if format in ("html", "xml") or subfilter:
        # Okapi may add a tag, which takes a number, and removes whitespace.
        text = re.sub(r"\[#\$\w*dp\d+\]|okp:inputEncoding=\"[^\"]*\"|[ \t]+", "", text)
    if format == "xliff":
        # Only the port says of a changed segment that it is.
        text = re.sub(r' state="x-sdl-[^"]*"| okp:inputEncoding="[^"]*"', "", text)
    if subfilter:
        text = re.sub(r"(resname=\"[^\"]*)_\d+\"", r"\1\"", text)
    return text


def texts(xliff, element):
    """The texts of all units without their codes, as Okapi can split codes on a merge."""
    found = re.findall(rf"<{element}[^>]*>(.*?)</{element}>", xliff, flags=re.S)
    plain = (re.sub(r"<(bpt|ept|ph)\b.*?</\1>", "", text, flags=re.S) for text in found)
    return [text for text in plain if text.strip()]


def is_well_formed(path):
    try:
        expat.ParserCreate().Parse(path.read_bytes(), True)
    except expat.ExpatError:
        return False
    return True


def add_markup(xliff):
    """Adds characters that have to be escaped to every target with a text, but not the end
    of a CDATA section, which would make two texts of one."""

    def add(target):
        start, text, end = target.groups()
        return target[0] if not words(target[0], "target") else f"{start}{text} &lt;b&gt; &amp;lt; &amp; '{end}"

    return re.sub(r"(<target[^>]*>)(.+?)(</target>)", add, xliff, flags=re.S)


def words(xliff, element):
    """The texts of all units in any order, without codes, marks and whitespace."""
    result = []
    for text in re.findall(rf"<{element}\b[^>]*>(.*?)</{element}>", xliff, flags=re.S):
        text = re.sub(r"<(bpt|ept|ph|it)\b.*?</\1>", "", text, flags=re.S)
        text = re.sub(r"\[#\$\w+\]", "", html.unescape(text))
        result.append("".join(text.split()))
    return sorted(filter(None, result))


def without_targets(path):
    """An XLIFF file without what a merge may change."""
    text = path.read_bytes()
    text = re.sub(rb"\s*<(?:[\w.-]+:)?target\b(?:[^>]*/>|.*?</(?:[\w.-]+:)?target\s*>)", b"", text, flags=re.S)
    return re.sub(rb"""\s*\b(?:conf|target-language)\s*=\s*("[^"]*"|'[^']*')""", b"", text)


def targets(xliff, is_joined=False):
    """The targets of the units in an XLIFF file that a merge reads, without their states. Codes
    of joined segments can get other numbers, and other elements with them, when a merge writes
    the text without its segments."""
    if is_joined:
        xliff = re.sub(r"<(/?)(?:bpt|ept|it|ph)\b[^>]*>", r"<\1code>", xliff)
    found = re.findall(r"(<trans-unit[^>]*>)(.*?)</trans-unit>", xliff, flags=re.S)
    targets = [re.search(TARGET, unit, flags=re.S) for tag, unit in found if 'translate="no"' not in tag]
    # The numbers of codes that the document does not have as such are only in order.
    return [target and re.sub(r'id="-?\d{10}"', "", target[2]) for target in targets]


class Comparison:
    def __init__(self, config):
        self.title = config.name if config else "default configuration"
        # One of Okapi's configurations is called "default".
        name = config.stem if config else "none"
        self.directory = work / name
        self.theirs, self.ours = self.directory / "okapi", self.directory / "rust"
        self.names = [f"{i:04}.{format}" for i in range(len(files))]
        # Written when Okapi is done, and names all that its results depend on.
        self.done = self.directory / "done"
        others = [*configs.glob("*.fprm"), *XML_TESTS.glob("okf_html@*.fprm")]
        inputs = [path.read_bytes() for path in [*files, *([config] if config else []), *sorted(others)]]
        inputs.append(BUILD)
        self.key = hashlib.sha256(b"".join(hashlib.sha256(data).digest() for data in inputs)).hexdigest()
        self.reused = REUSE and self.done.exists() and read(self.done) == self.key
        shutil.rmtree(self.ours if self.reused else self.directory, ignore_errors=True)
        self.theirs.mkdir(parents=True, exist_ok=True)
        self.ours.mkdir()
        for file, name in zip(files, self.names):
            shutil.copy(file, self.theirs / name)
            shutil.copy(file, self.ours / name)
        # Tikal finds a configuration by name in the current directory.
        filter_id, self.option = FILTER, []
        if config:
            filter_id = config.stem if "@" in config.stem else f"{filter_id}@{config.stem}"
            copy = self.theirs / f"{filter_id}.fprm"
            shutil.copy(config, copy)
            self.option = ["-c", str(copy)]
        for other in others:
            # A configuration can name another one as its subfilter.
            shutil.copy(other, self.theirs)
        self.subfilter = config if config and re.search(r"(?m)^(subfilter=|global_)", read(config)) else None
        self.options = ["-fc", filter_id, "-ie", "UTF-8"]
        self.reading = self.option if FILTER == "okf_openxml" else []
        columns = [".sourceColumns=", ".targetColumns="]
        self.has_pairs = bool(config) and all(key in read(config) for key in columns)
        if self.has_pairs:
            # In a merged file, the source columns are not to go over the target columns again.
            text = read(config).replace(".sourceColumns=", ".excludedColumns=")
            text = re.sub(r"(ColumnsJoined|ExplicitlySpecified)\.b=true", r"\1.b=false", text)
            write(self.directory / "reading.fprm", text)
            self.reading = ["-c", str(self.directory / "reading.fprm")]
        self.lines, self.counts = [], {}

    def count(self, what):
        self.counts[what] = self.counts.get(what, 0) + 1

    def start_extracting(self):
        """Runs the port and starts Tikal, which skips files that the port rejects."""

        def run(name):
            source, target = LANGUAGES[name]
            return rust("extract", name, "-sl", source, "-tl", target, *self.option, cwd=self.ours)

        self.results = list(jobs.map(run, self.names))
        accepted = [r.returncode == 0 for r in self.results]
        self.good = [name for name, good in zip(self.names, accepted) if good]
        rest = [name for name, good in zip(self.names, accepted) if not good]
        groups = [*batches(self.good), *([name] for name in rest)]
        if self.reused:
            # The computer may have been busy the last time.
            groups = [[name] for name in self.names if self.is_slow(f"{name}.xlf")]
        return [jobs.submit(tikal_extract, group, self.options, self.theirs) for group in groups]

    def compare_xliff(self):
        for file, name, result in zip(files, self.names, self.results):
            theirs = self.extracted(name)
            # A failed run can leave the start of a file behind.
            accepted = theirs.exists() and "</xliff>" in read(theirs)
            if not accepted and slow(self.theirs / f"{name}.xlf").exists():
                self.count("too slow in Okapi")
                self.lines.append(f"  Okapi takes too long for {file.name} ({name})")
                continue
            if result.returncode or not accepted:
                both = result.returncode and not accepted
                who = "both" if both else "the port" if result.returncode else "Okapi"
                self.count(f"rejected by {who}")
                if not both:
                    reason = result.stderr.strip().removeprefix("error: ")
                    self.lines.append(f"  only {who} rejects {file.name} ({name}) {reason}")
                continue
            expected = escaped_once(read(theirs))
            actual = read((self.ours / f"{name}.xlf"))
            if expected == actual:
                self.count("identical XLIFF")
                continue
            self.count("different XLIFF")
            sides = expected.splitlines(), actual.splitlines()
            diff = list(difflib.unified_diff(*sides, "okapi", "port", n=0, lineterm=""))[2:8]
            shown = "\n    ".join(line[:300] for line in diff)
            self.lines.append(f"  XLIFF differs for {file.name} ({name})\n    {shown}")

    def start_merging(self):
        """Both merge the same translated file, the one that Tikal wrote."""
        self.mergeable = []
        for name in self.good:
            theirs = self.extracted(name)
            text = read(theirs) if theirs.exists() else ""
            if "</xliff>" not in text:
                continue
            self.mergeable.append(name)
            for side in (self.theirs, self.ours):
                write(side / f"{name}.xlf", pseudo_translate(text))
        # The port may have rejected a file at the time.
        merged = {name for name in self.mergeable if (self.theirs / merged_name(name)).exists()}
        merged -= {name for name in self.mergeable if self.is_slow(merged_name(name))}
        groups = batches([name for name in self.mergeable if not (self.reused and name in merged)])
        return [jobs.submit(tikal_merge, group, self.options, self.theirs) for group in groups]

    def is_slow(self, name):
        """Whether Okapi did not finish it the last time. Forgets that, to try again."""
        mark = slow(self.theirs / name)
        was_slow = mark.exists()
        mark.unlink(missing_ok=True)
        return was_slow

    def extracted(self, name):
        """What Tikal wrote. A copy, as it is translated in its place."""
        written, copy = self.theirs / f"{name}.xlf", self.theirs / f"{name}.extracted"
        if written.exists() and not copy.exists():
            shutil.copy(written, copy)
        return copy

    def compare_merged(self):
        write(self.done, self.key)

        def run(name):
            result = rust("merge", name, f"{name}.xlf", *self.option, cwd=self.ours)
            same = ["-sl", LANGUAGES[name][0], "-tl", LANGUAGES[name][0 if format != "xliff" else 1]]
            same += ["-o", f"{name}.same.xlf"]
            rust("extract", name, *same, *self.option, cwd=self.ours)
            same = ["-o", f"{name}.same"]
            rust("merge", name, f"{name}.same.xlf", *same, *self.option, cwd=self.ours)
            merged = merged_name(name)
            outputs = [side / merged for side in (self.theirs, self.ours)]
            strings = [content(path, self.subfilter, self.reading) if path.exists() else None for path in outputs]
            return result, [path.exists() for path in outputs], strings

        for name, (result, exist, (expected, actual)) in zip(
            self.mergeable, jobs.map(run, self.mergeable)
        ):
            source = files[self.names.index(name)].name
            unchanged = self.ours / f"{name}.same"
            is_same = unchanged.exists() and unchanged.read_bytes() == (self.ours / name).read_bytes()
            # With pairs of columns, the texts go into the target columns in any case, and an XLIFF
            # file gets the targets that it does not have.
            adds_targets = self.has_pairs or format == "xliff"
            if not is_same and not (adds_targets and unchanged.exists()):
                self.lines.append(f"  an empty translation changes {source} ({name})")
            if format == "xml" and exist[1]:
                self.check_xml(name, source)
            if format == "xliff" and exist[1]:
                self.check_xliff(name, source)
            if format == "xml" and slow(self.theirs / merged_name(name)).exists():
                self.count("too slow to merge in Okapi")
            elif FILTER == "okf_openxml":
                self.compare_document(name, source, exist, (expected, actual), result)
            elif not all(exist):
                who = "both" if not any(exist) else "the port" if exist[0] else "Okapi"
                self.count(f"where the merge by {who} fails")
                self.lines.append(f"  the merge by {who} fails for {source} ({name}) {result.stderr[-200:]}")
            elif expected is None:
                self.count("merged unreadably by " + ("both" if actual is None else "Okapi"))
            elif expected == actual:
                self.count("equal after merging")
            else:
                self.count("different after merging")
                self.lines.append(f"  merged strings differ for {source} ({name})")

    def check_xml(self, name, source):
        """Whether a merged file of the port says exactly what the translation does. Read
        without rules, as in the comparison with Okapi, some differences are not seen."""
        merged = self.ours / f"{name}.marked.{format}"
        translated = add_markup(read(self.ours / f"{name}.xlf"))
        write(merged.with_suffix(".xlf"), translated)
        arguments = [name, merged.with_suffix(".xlf").name, *self.option, "-o", merged.name]
        rust("merge", *arguments, cwd=self.ours)
        if is_well_formed(self.ours / name) and not (merged.exists() and is_well_formed(merged)):
            self.count("no longer well-formed")
            self.lines.append(f"  the merge breaks {source} ({name})")
        output = merged.with_suffix(".again")
        rust("extract", merged.name, "-sl", "en", *self.option, "-o", output.name, cwd=self.ours)
        found = words(read(output), "source") if output.exists() else []
        if output.exists() and found == words(translated, "target"):
            self.count("translated by the port")
        else:
            self.lines.append(f"  the merged {source} ({name}) says something else")

    def check_xliff(self, name, source):
        """Whether the port changes nothing but targets, and those as the translation does."""
        merged = self.ours / merged_name(name)
        if is_well_formed(self.ours / name) and not is_well_formed(merged):
            self.count("no longer well-formed")
            self.lines.append(f"  the merge breaks {source} ({name})")
        if without_targets(self.ours / name) != without_targets(merged):
            self.lines.append(f"  the merge changes more than targets in {source} ({name})")
        languages = ["-sl", LANGUAGES[name][0], "-tl", LANGUAGES[name][1]]
        output = merged.with_suffix(".again")
        rust("extract", merged.name, *languages, *self.option, "-o", output.name, cwd=self.ours)
        is_joined = self.title.endswith("@joined.fprm")
        again = targets(read(output), is_joined) if output.exists() else None
        if again == targets(read(self.ours / f"{name}.xlf"), is_joined):
            self.count("translated by the port")
        else:
            self.lines.append(f"  the merged {source} ({name}) says something else")

    def compare_document(self, name, source, exist, strings, result):
        """Okapi writes some documents that nobody can read, so the merged files of both
        have to say what the translation does."""
        translated = texts(read(self.ours / f"{name}.xlf"), "target")
        # An address in a DOCX file can be translated without its escapes.
        translated = [text.replace("&amp;quot;", '"') for text in translated]
        for who, exists, merged in zip(("Okapi", "the port"), exist, strings):
            found = [text.replace("&amp;quot;", '"') for text in texts(merged or "", "source")]
            if self.has_pairs:
                # Target columns can have other texts, which the port leaves as they are. Two
                # headers of a table with the same text get a number from the port.
                rest = iter(found)
                is_translated = all(
                    any(re.fullmatch(re.escape(text) + r"\d*", other) for other in rest)
                    for text in translated
                )
            else:
                is_translated = found == translated
            if exists and merged is not None and is_translated:
                self.count(f"translated by {who}")
                continue
            how = "failed" if not exists else "is unreadable" if merged is None else "differs"
            self.count(f"where the merge by {who} {how}")
            if who != "Okapi":
                as_okapi = ", as by Okapi" if merged is not None and merged == strings[0] else ""
                self.lines.append(f"  the merge {how} for {source} ({name}){as_okapi} {result.stderr[-200:]}")

    def report(self):
        counts = ", ".join(f"{number} {what}" for what, number in sorted(self.counts.items()))
        return "\n".join([f"{self.title}: {len(files)} files, {counts}", *self.lines])


unique = {}
for path in sorted(corpus.rglob("*")):
    if path.suffix.lower() in SUFFIXES and path.is_file() and path.stat().st_size:
        unique.setdefault(path.read_bytes(), path)
files = list(unique.values())
LANGUAGES = {f"{i:04}.{format}": languages(file) for i, file in enumerate(files)}

BUILD = build_of_okapi()
chosen = [config for config in [None, *CONFIGS] if re.search(ONLY, config.name if config else "default")]
comparisons = [Comparison(config) for config in chosen]
steps = [("start_extracting", "compare_xliff"), ("start_merging", "compare_merged")]
for step, compare in steps:
    running = [getattr(comparison, step)() for comparison in comparisons]
    for comparison, tasks in zip(comparisons, running):
        for task in tasks:
            task.result()
        getattr(comparison, compare)()
for comparison in comparisons:
    print(comparison.report())
