<div align="center">

<img src="assets/icon.svg" width="128" height="128" alt="The okapi-rs logo: the head of an okapi between white stripes">

# okapi-rs

**Localization filters of the [Okapi Framework](https://okapiframework.org/), rewritten in Rust.**<br>
The same XLIFF in a fraction of the time.

[![CI](https://github.com/okapirs/okapi-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/okapirs/okapi-rs/actions/workflows/ci.yml)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache_2.0-f47230)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-6b2f1d)](Cargo.toml)

[Time saved](#time-saved) · [Quick start](#quick-start) · [As a library](#as-a-library) · [Compatibility](#compatibility)

</div>

okapi-rs takes the translatable text out of a document, hands it to translators as XLIFF 1.2, and
puts the translation back without touching anything else.

- **A drop-in for extraction.** It reads Okapi's own filter configurations and writes the XLIFF
  that Tikal, Okapi's command line tool, would write, byte for byte, except
  [where Okapi loses data](#compatibility).
- **Merges that leave the document alone.** Markup, whitespace and quotes are copied from the
  original. Only translated text and the language change, with a
  [few exceptions](#compatibility) for markup inside a text.
- **A small library.** No JVM, no `unsafe` code of its own, and a `Filter` trait for further formats.

> [!NOTE]
> This is an experiment that asks how fast Okapi can be. It covers JSON, HTML, XML with DITA,
> XLIFF 1.2, DOCX, XLSX and PPTX. It is not affiliated with the Okapi Framework.

The story behind it, and what the comparison with Okapi taught me:
[What If Okapi Was Fast?](https://bartosz.blog/articles/what-if-okapi-was-fast-rewriting-localization-s-quietest-step-in-rust)

## Time saved

Extracting and merging 1,000 files each of JSON, HTML, DITA, XLIFF, DOCX, XLSX and PPTX takes Okapi
**6 minutes and 34 seconds** and okapi-rs **one minute**. That is less than a sixth of the time.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/speed-dark.svg">
  <img src="assets/speed-light.svg" width="800" alt="Seconds to process 1,000 files of 25 KB, Okapi and okapi-rs. JSON extract: 7.7 and 0.3. JSON merge: 17.4 and 2.5. HTML extract: 19.6 and 1.3. HTML merge: 31.4 and 3.6. DITA extract: 11.6 and 0.9. DITA merge: 22.0 and 3.5. XLIFF extract: 5.4 and 0.6. XLIFF merge: 11.6 and 3.7. DOCX extract: 38.8 and 3.4. DOCX merge: 70.5 and 14.3. XLSX extract: 28.9 and 3.2. XLSX merge: 65.2 and 12.2. PPTX extract: 22.4 and 2.8. PPTX merge: 41.8 and 7.9.">
</picture>

| | Okapi | okapi-rs | Time saved | |
| --- | ---: | ---: | ---: | ---: |
| Extract 1,000 JSON files | 7.7 s | 0.26 s | 7.5 s | 30× |
| Merge 1,000 JSON files | 17.4 s | 2.5 s | 15.0 s | 7× |
| Extract 1,000 HTML files | 19.6 s | 1.3 s | 18.3 s | 15× |
| Merge 1,000 HTML files | 31.4 s | 3.6 s | 27.8 s | 9× |
| Extract 1,000 DITA files | 11.6 s | 0.94 s | 10.7 s | 12× |
| Merge 1,000 DITA files | 22.0 s | 3.5 s | 18.4 s | 6× |
| Extract 1,000 XLIFF files | 5.4 s | 0.55 s | 4.9 s | 10× |
| Merge 1,000 XLIFF files | 11.6 s | 3.7 s | 7.9 s | 3× |
| Extract 1,000 DOCX files | 38.8 s | 3.4 s | 35.3 s | 11× |
| Merge 1,000 DOCX files | 70.5 s | 14.3 s | 56.2 s | 5× |
| Extract 1,000 XLSX files | 28.9 s | 3.2 s | 25.7 s | 9× |
| Merge 1,000 XLSX files | 65.2 s | 12.2 s | 53.0 s | 5× |
| Extract 1,000 PPTX files | 22.4 s | 2.8 s | 19.6 s | 8× |
| Merge 1,000 PPTX files | 41.8 s | 7.9 s | 33.9 s | 5× |
| Extract a single HTML file | 1.0 s | 0.003 s | 1.0 s | over 300× |

Files of 25 KB, which for DOCX is 230 KB of XML, for XLSX 155 KB and for PPTX 83 KB, from disk to
disk, median of three runs or more on an Intel Core i7-4790 with Okapi 1.49.0-SNAPSHOT and Java 25. Tikal gets all files at once, so it
starts and warms up only once. okapi-rs extracts them in one process and starts a new one for each
merge. For a single file, most of Okapi's time is the start of the JVM.

All 7,000 XLIFF files were identical. The merged files are not, because okapi-rs keeps the formatting
of the original and Okapi does not. To repeat the measurements, run
[`batch.py`](oracle/bench/batch.py), with 1 as the number of files for the single file.

<details>
<summary><b>The filters alone, without disk and startup: 21 to 40 times faster</b></summary>

<br>

To XLIFF in memory, one thread, the original after the JIT has warmed up
(median, Okapi 1.49.0-SNAPSHOT, Java 25):

| JSON | Okapi | okapi-rs | |
| --- | ---: | ---: | ---: |
| 12 KB | 1.58 ms | 0.045 ms | 35× |
| 1 MB | 134 ms | 4.4 ms | 30× |
| 5 MB | 898 ms | 22 ms | 40× |
| 21 MB | 3,695 ms | 115 ms | 32× |

| HTML | Okapi | okapi-rs | |
| --- | ---: | ---: | ---: |
| 13 KB | 7.8 ms | 0.22 ms | 35× |
| 125 KB, a real page | 41.9 ms | 1.8 ms | 23× |
| 822 KB, a real page | 246 ms | 11.9 ms | 21× |
| 1 MB | 379 ms | 15.5 ms | 24× |
| 5 MB | 1,904 ms | 80 ms | 24× |

The benchmark gives Okapi a new filter for every document, because one that is used again
keeps earlier text units. That adds a few milliseconds each time, which shows on the small
page.

As a whole process on the 1 MB files, Tikal takes 1.2 s and 289 MB of memory to extract the
JSON and 2.3 s and 350 MB for the HTML. okapi-rs takes under 10 ms and 7 MB, and about
25 ms and 9 MB.

</details>

Most of this comes from not copying. Okapi stores everything around the text in skeleton
objects; here a text unit only records which bytes of the input it came from, and text
without escapes is a slice of the input.

These are seven formats on one machine, which says nothing about other filters. To repeat the
measurements, see [`oracle/bench`](oracle/bench) and
[`bench.rs`](crates/okapi-cli/examples/bench.rs).

## Quick start

```sh
git clone https://github.com/okapirs/okapi-rs
cd okapi-rs
cargo install --path crates/okapi-cli
```

```sh
okapi-rs extract page.html -sl en -tl pl       # writes page.html.xlf
# ... translate the <target> elements ...
okapi-rs merge page.html page.html.xlf         # writes page.out.html

okapi-rs extract letter.docx -sl en -tl pl     # and the same for Word, Excel and PowerPoint
okapi-rs merge letter.docx letter.docx.xlf
```

| Option | |
| --- | --- |
| `-sl`, `-tl` | Source and target language |
| `-c <config>` | A filter configuration of Okapi (`.fprm`) |
| `-f <format>` | `json`, `html`, `xhtml`, `xml`, `dita`, `xliff`, `sdlxliff`, `docx`, `xlsx` or `pptx`, if the extension does not show it |
| `-ie <encoding>` | For documents that do not name their encoding, UTF-8 by default |
| `-o <output>` | Another output file |

XML files (`.xml`, `.dita` and `.ditamap`) go through Okapi's XML stream filter, `okf_xmlstream`.
For `.xml`, Tikal chooses another one, `okf_xml` with ITS rules, unless it gets `-fc okf_xmlstream`.

XLIFF 1.2 can be the document too (`.xliff`, `.xlf`, `.sdlxliff`, `.mxliff` and `.mqxliff`), with the
targets, segments, notes and matches that are already in it. A merge changes targets only and leaves the
rest of the file as it is.

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/flow-dark.svg">
  <img src="assets/flow-light.svg" width="560" alt="How it works: a filter takes the text units out of the document into XLIFF 1.2. After the translation, the merge puts them back into a copy of everything else in the document, which stays unchanged.">
</picture>

| Crate | What it does |
| --- | --- |
| [`okapi-core`](crates/okapi-core) | Text units with inline codes, the `Filter` trait, merging, `.fprm` configurations |
| [`okapi-json`](crates/okapi-json) | Okapi's JSON filter (`okf_json`) with all its options, and HTML or XML as its subfilter |
| [`okapi-html`](crates/okapi-html) | Okapi's HTML filter (`okf_html`) and XML stream filter (`okf_xmlstream`, also for DITA) with their YAML configurations. XML can have HTML or XML in its CDATA sections, texts and attributes |
| [`okapi-openxml`](crates/okapi-openxml) | Okapi's Office filter (`okf_openxml`), for DOCX, XLSX and PPTX with nearly all options; reads and rewrites the ZIP package |
| [`okapi-xliff`](crates/okapi-xliff) | Writes XLIFF 1.2 the way Okapi does, and reads it back. Also Okapi's XLIFF filter (`okf_xliff`), for documents that are XLIFF themselves, such as those of Trados Studio |
| [`okapi-cli`](crates/okapi-cli) | The `okapi-rs` command |

## As a library

```rust
use okapi_core::{Event, Filter};
use okapi_html::HtmlFilter;

fn main() -> Result<(), okapi_core::FilterError> {
    let page = "<h1>Hello</h1><p>An <b>okapi</b> is not a zebra.</p>";
    HtmlFilter::default().extract(page, &mut |event| {
        if let Event::TextUnit(unit) = event {
            println!("{}: {}", unit.id, unit.source.text);
        }
    })
}
```

```text
tu1: Hello
tu2: An okapi is not a zebra.
```

`okapi_xliff::extract` writes the XLIFF, `okapi_xliff::read` reads the translated one, and
`okapi_core::merge` puts it back into the document.

## Compatibility

`oracle/compare.sh` runs Tikal and okapi-rs on the same files and compares the XLIFF byte
for byte and the merged strings one by one. It covers the files in Okapi's test suite and
random ones, valid and broken, from `oracle/generate.py` (seven configurations),
`oracle/generate_html.py` (ten), `oracle/generate_embedded.py` with one inside the other,
`oracle/generate_xml.py` (two dozen), `oracle/generate_xliff.py` (four),
`oracle/generate_docx.py` (eight), `oracle/generate_xlsx.py` (eight) and
`oracle/generate_pptx.py` (four). `cargo test` needs no Java: it checks against files Tikal
wrote, and includes cases from Okapi's own filter tests.

Of the 136 different HTML files in Okapi's repository, 129 give the same XLIFF in every
configuration. The other seven are not in UTF-8 and say so, which okapi-rs believes and
Tikal does not: told the encoding with `-ie`, it gives the same XLIFF for these too.

All of the 1,700 different XML and DITA files there give the same XLIFF in the four
configurations tried with each of them, and so does a sample of 113 in all others, but for two files
on which a pattern in one configuration never ends in Okapi. The merged strings are the same too,
except where Okapi loses text that is inside another text, tears an element apart that is, or loses
whitespace that `xml:space` asks to keep. All 113 are still well-formed from okapi-rs and say what
the translation does, in every configuration that Okapi can finish. Of 90 random files, valid and broken, every merged one says what the translation does from
okapi-rs, and 40 from Okapi.

Of the 2,293 different XLIFF files there that both programs can read, 2,286 give the same XLIFF with the
default options. Four have
metadata of the Internationalization Tag Set, which okapi-rs leaves out. Two are not in the encoding
that Tikal is told, and in one, Okapi shows empty segments where a unit has no translation yet.
Merged with the same translation, 2,239 say the same from both. In most of the others, Okapi adds segments to
units that have none. okapi-rs changes nothing but targets, and all files but one, whose terms have such metadata, say what
the translation does. Of 500 random files, valid and broken, both reject the same 274, and 224 of the others give the same
XLIFF with the default options. In the last two, Okapi loses the end of a marked term. Merged, all
224 are right from okapi-rs, and 139 are no well-formed XML from Okapi.

Of the 592 different DOCX files there that Tikal can read, 590 give the same XLIFF in every
configuration. The other two have private use characters in their text that Okapi needs for itself
and loses. The same goes for the XLSX files, with those for macros and templates: 258 of 267 give
the same XLIFF in every configuration. Two have such characters, and in one, okapi-rs finds the header
of a column in a merged cell of a hidden worksheet, which Okapi overlooks. Four are
templates, whose names of worksheets Okapi does not extract with the option for them. In the last
two, Okapi leaves out translations in hidden cells that a formula shows somewhere else. There are
three more files that only okapi-rs can read. Of 255 PPTX files, 253 give the same XLIFF in every
configuration, and two have such characters. With the option for texts in charts, Okapi fails on two
others.

For a merge, the script checks for Office documents that the merged document says what the translation
does. All 267 XLSX files are right from okapi-rs in every configuration, and between 264 and 267
from Okapi. For the four templates, the script reports the names of worksheets, which are not in
the XLIFF from Okapi that both merge. For DOCX, the script skips two
of the 592 files, whose names end like those of its own results. Of the other 590, 587 are right from
okapi-rs, and the last three have text inside of other text. From Okapi, 585 are right and three
are no well-formed XML. Of 60 random DOCX files, all are right from okapi-rs and 14 from Okapi.
Of 80 random XLSX files, all are right from okapi-rs in every configuration but one. From Okapi, all
are right with the default options, and 50 to 80 with others. The exception has columns with
translations next to those with the texts: there, Okapi takes a wrong text for the source of a unit in
six files, and both programs merge the XLIFF with these units.
All 255 PPTX files are right from okapi-rs, and between 251 and 253 from Okapi. Of 80 random ones, all
are right from okapi-rs. From Okapi, all are right too with the default options. If
addresses of links are translated, 2 are, and with texts in charts, it fails on 49.

A merge is where the two differ most. Okapi rebuilds the document, which collapses
whitespace, adds quotes and a `<meta>` tag, and can move or drop badly nested tags.
okapi-rs copies everything but the translated text and the language from the input. What
lies inside a text without being part of it ends up after that text once the text has been
translated, or before the next inline code: a CDATA section, a declaration such as `<!ENTITY>`, and for XHTML a block
inside inline text (`one <b>two <address>x</address> three</b>`). In DOCX, tracked changes
are accepted in the paragraphs that are translated. In XLSX, the names of table columns
change with their headers, also in formulas, as Excel would not open the file otherwise. If the
names of worksheets are translated, formulas, charts and links follow them too.

The differences are deliberate, and nearly all are places where Okapi loses data or fails.
They are listed in the documentation of [`okapi-json`](crates/okapi-json/src/lib.rs),
[`okapi-html`](crates/okapi-html/src/lib.rs),
[`okapi-xliff`](crates/okapi-xliff/src/filter/mod.rs) and
[`okapi-openxml`](crates/okapi-openxml/src/lib.rs).

## License

Apache 2.0, like Okapi. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
