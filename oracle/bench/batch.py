"""Times whole runs of Tikal and okapi-rs on many files, from disk to disk.

    batch.py <okapi checkout> <empty directory> [json|html|dita|xliff|docx|xlsx|pptx] [files] [kilobytes] [runs]

See compare.sh for how to build the checkout. Tikal gets all files at once, which is
the best case for it. Every target gets one more character before the merge, so that
all of them have to be written. Fails if the XLIFF files differ or a translation is
missing from a merged file.
"""

import os
import statistics
import subprocess
import sys
import time
import zipfile
from pathlib import Path

if len(sys.argv) < 3:
    sys.exit(__doc__)
here = Path(__file__).resolve().parent
root = here.parent.parent
okapi, directory = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
extension = sys.argv[3] if len(sys.argv) > 3 else "json"
count, kilobytes, runs = (int(sys.argv[i]) if len(sys.argv) > i else default for i, default in [(4, 1000), (5, 25), (6, 3)])
classpath = f"{okapi}/applications/tikal/target/classes:{(okapi / 'tikal.cp').read_text().strip()}"
tikal = ["java", "-cp", classpath, "net.sf.okapi.applications.tikal.Main"]
port = Path(os.environ.get("CARGO_TARGET_DIR", root / "target")).resolve() / "release/okapi-rs"
languages = ["-sl", "en", "-tl", "pl"]
theirs_only = ["-ie", "UTF-8", *(["-fc", "okf_xmlstream-dita"] if extension == "dita" else [])]


def timed(*commands):
    start = time.perf_counter()
    for command in commands:
        result = subprocess.run(command, cwd=directory, capture_output=True, text=True)
        if result.returncode != 0:
            sys.exit(f"{command[0]} failed: {(result.stdout + result.stderr)[-2000:]}")
    return time.perf_counter() - start


def median(*commands):
    return statistics.median(timed(*commands) for _ in range(runs))


def exclamation_marks(path):
    if extension == "xlsx":
        # Cells can share a string, but each has a unit of its own.
        subprocess.run([port, "extract", path.name, *languages, "-o", "again.xlf"], cwd=directory, check=True, capture_output=True)
        return (directory / "again.xlf").read_bytes().count(b"!</source>")
    if extension not in ("docx", "pptx"):
        return path.read_bytes().count(b"!")
    with zipfile.ZipFile(path) as package:
        return sum(package.read(part).count(b"!") for part in package.namelist())


def merged():
    """Takes the merged files away and counts those with all translations."""
    complete = 0
    for name, xliff in zip(names, xliffs):
        output = directory / f"{name.removesuffix('.' + extension)}.out.{extension}"
        translations = (directory / xliff).read_bytes().count(b"!</target>")
        complete += exclamation_marks(output) == exclamation_marks(directory / name) + translations
        output.unlink()
    return complete


directory.mkdir(parents=True, exist_ok=True)
if any(directory.iterdir()):
    sys.exit(f"{directory} is not empty")
subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=root, check=True)
names = [f"{i:04}.{extension}" for i in range(count)]
for seed, name in enumerate(names):
    subprocess.run([sys.executable, here / "make_input.py", directory / name, str(kilobytes), str(seed)], check=True)
xliffs = [f"{name}.xlf" for name in names]

theirs = median([*tikal, "-x", *names, *languages, *theirs_only])
expected = [(directory / xliff).read_bytes() for xliff in xliffs]
ours = median([port, "extract", *names, *languages])
same = sum((directory / xliff).read_bytes() == content for xliff, content in zip(xliffs, expected))
print(f"extract: Okapi {theirs:.2f} s, okapi-rs {ours:.3f} s, {same} of {count} XLIFF files identical")
if same != count:
    sys.exit("the XLIFF files differ")

for xliff, content in zip(xliffs, expected):
    (directory / xliff).write_bytes(content.replace(b"</target>", b"!</target>"))
theirs = median([*tikal, "-m", *xliffs, *languages, *theirs_only, "-oe", "UTF-8"])
their_files = merged()
ours = median(*([port, "merge", name, xliff] for name, xliff in zip(names, xliffs)))
our_files = merged()
print(f"merge: Okapi {theirs:.2f} s, okapi-rs {ours:.3f} s, {their_files} and {our_files} of {count} files complete")
if our_files != count:
    sys.exit("translations are missing")
