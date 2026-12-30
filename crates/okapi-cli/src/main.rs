use std::borrow::Cow;
use std::error::Error;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::{env, fs};

use okapi_core::{
    Encoding, Event, Filter, MergeReport, Params, Translations, decode, decode_as, encode,
    language_tag, merge,
};
use okapi_html::{HtmlFilter, Subfilter, XmlConfig, XmlStreamFilter};
use okapi_json::JsonFilter;
use okapi_openxml::{
    DocumentKind, ExcelConfig, ExcelFilter, Package, PartEvent, PowerPointConfig, PowerPointFilter,
    WordConfig, WordFilter,
};
use okapi_xliff::{Options, TranslatedXliff, Writer, XliffConfig, XliffFilter};

const USAGE: &str = "\
Usage:
  okapi-rs extract <file>... -sl <language> -tl <language> [options]
  okapi-rs merge <file> <file.xlf> [options]

extract writes <file>.xlf, and merge writes <name>.out.<extension>.

Options:
  -f <format>    json, html, xhtml, xml, dita, xliff, sdlxliff, docx, xlsx or pptx, if the file
                 name does not tell
  -c <config>    a filter configuration of Okapi (.fprm)
  -ie <encoding> for documents that do not name their encoding (UTF-8)
  -o <output>    another output file";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Default)]
struct Arguments {
    files: Vec<PathBuf>,
    source_language: Option<String>,
    target_language: Option<String>,
    format: Option<String>,
    encoding: Option<String>,
    config: Option<PathBuf>,
    output: Option<PathBuf>,
}

fn run() -> Result<()> {
    let mut arguments = env::args().skip(1);
    let command = arguments.next().ok_or(USAGE)?;
    let arguments = parse(arguments)?;
    match command.as_str() {
        "extract" => run_extract(&arguments),
        "merge" => run_merge(&arguments),
        _ => Err(USAGE.into()),
    }
}

fn parse(mut raw: impl Iterator<Item = String>) -> Result<Arguments> {
    let mut arguments = Arguments::default();
    while let Some(argument) = raw.next() {
        let mut value = || {
            raw.next()
                .ok_or_else(|| format!("{argument} needs a value"))
        };
        match argument.as_str() {
            "-sl" => arguments.source_language = Some(value()?),
            "-tl" => arguments.target_language = Some(value()?),
            "-f" => arguments.format = Some(value()?),
            "-ie" => arguments.encoding = Some(value()?),
            "-c" => arguments.config = Some(value()?.into()),
            "-o" => arguments.output = Some(value()?.into()),
            option if option.starts_with('-') => {
                return Err(format!("unknown option {option}\n\n{USAGE}").into());
            }
            file => arguments.files.push(file.into()),
        }
    }
    Ok(arguments)
}

/// The format given, or else the extension of the file.
fn format_of(arguments: &Arguments, file: &Path) -> String {
    let extension = || file.extension().map(|e| e.to_string_lossy());
    let format = arguments.format.as_deref().map(Cow::Borrowed);
    format.or_else(extension).unwrap_or_default().to_lowercase()
}

/// Whether this is one of the formats of Office. The document itself says which.
fn is_office(format: &str) -> bool {
    let word = matches!(format, "docx" | "docm" | "dotx" | "dotm");
    let excel = matches!(format, "xlsx" | "xlsm" | "xltx" | "xltm");
    let powerpoint = matches!(format, "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm");
    word || excel || powerpoint
}

fn is_xliff(format: &str) -> bool {
    let general = matches!(format, "xliff" | "xlf" | "xlif");
    general || matches!(format, "sdlxliff" | "mxliff" | "mqxliff")
}

fn xliff_filter(arguments: &Arguments, format: &str) -> Result<XliffFilter> {
    let params = load_params(arguments)?;
    Ok(XliffFilter::new(match params {
        Some(params) => XliffConfig::from_params(&params)?,
        None if format == "sdlxliff" => XliffConfig::sdl(),
        None => XliffConfig::default(),
    }))
}

fn load_filter(arguments: &Arguments, file: &Path) -> Result<Box<dyn Filter>> {
    let format = format_of(arguments, file);
    let config = match &arguments.config {
        Some(path) => Some(fs::read_to_string(path).map_err(at(path))?),
        None => None,
    };
    Ok(match (format.as_str(), config) {
        ("json", None) => Box::new(JsonFilter::new(okapi_json::Config::default())?),
        ("json", Some(config)) => {
            let config = okapi_json::Config::from_params(&Params::parse(&config))?;
            match config.uses_subfilter() {
                true => {
                    let subfilter = load_subfilter(arguments, &config.subfilter)?;
                    Box::new(JsonFilter::with_subfilter(config, subfilter)?)
                }
                false => Box::new(JsonFilter::new(config)?),
            }
        }
        ("html" | "htm", None) => Box::new(HtmlFilter::new(okapi_html::Config::html())),
        ("xhtml", None) => Box::new(HtmlFilter::new(okapi_html::Config::xhtml())),
        ("html" | "htm" | "xhtml", Some(config)) => {
            Box::new(HtmlFilter::new(okapi_html::Config::from_yaml(&config)?))
        }
        ("xml", None) => Box::new(XmlStreamFilter::new(XmlConfig::default())?),
        ("dita" | "ditamap", None) => Box::new(XmlStreamFilter::new(XmlConfig::dita())?),
        ("xml" | "dita" | "ditamap", Some(config)) => {
            Box::new(xml_filter(arguments, XmlConfig::from_yaml(&config)?)?)
        }
        _ => return Err(format!("{}: unknown format, see -f", file.display()).into()),
    })
}

fn xml_filter(arguments: &Arguments, config: XmlConfig) -> Result<XmlStreamFilter> {
    XmlStreamFilter::with_subfilters(config, |name| load_subfilter(arguments, name))
}

/// The filter with one of Okapi's names. Like a configuration of Okapi, `okf_html@name`
/// is in the file `okf_html@name.fprm` beside the one that mentions it.
fn load_subfilter(arguments: &Arguments, name: &str) -> Result<Subfilter> {
    let xml = |config| -> Result<Subfilter> { Ok(Arc::new(XmlStreamFilter::new(config)?)) };
    let html = |config| -> Result<Subfilter> { Ok(Arc::new(HtmlFilter::new(config))) };
    match name {
        "okf_html" => return html(okapi_html::Config::html()),
        "okf_html-wellFormed" => return html(okapi_html::Config::xhtml()),
        "okf_xmlstream" => return xml(XmlConfig::default()),
        "okf_xmlstream-dita" => return xml(XmlConfig::dita()),
        _ => {}
    }
    let (filter, _) = name.split_once('@').unwrap_or_default();
    if !matches!(filter, "okf_html" | "okf_xmlstream") || name.contains(['/', '\\']) {
        return Err(format!("the subfilter {name} is not supported").into());
    }
    let directory = arguments.config.as_deref().and_then(Path::parent);
    let directory = directory.unwrap_or(Path::new(""));
    let path = directory.join(format!("{name}.fprm"));
    let config = fs::read_to_string(&path).map_err(at(&path))?;
    match filter {
        "okf_html" => html(okapi_html::Config::from_yaml(&config)?),
        _ => xml(XmlConfig::from_yaml(&config)?),
    }
}

/// Decodes a document. The last value is the name of the encoding, in the document's
/// own words if it has any.
fn load<'b>(
    arguments: &Arguments,
    declared: Option<String>,
    bytes: &'b [u8],
) -> Result<(Cow<'b, str>, Encoding, String)> {
    let known = declared.as_deref().and_then(Encoding::for_label);
    let given = arguments.encoding.as_deref();
    let label = match known {
        // A document that announces UTF-16 in ASCII cannot be UTF-16.
        Some(encoding) if encoding.is_utf16() => given,
        Some(_) => declared.as_deref(),
        None => given.or(declared.as_deref()),
    };
    let (text, encoding) = decode_as(bytes, label.unwrap_or("UTF-8"))?;
    let name = declared.filter(|_| known.is_some());
    let name = name.unwrap_or_else(|| encoding.name().to_owned());
    Ok((text, encoding, name))
}

fn run_extract(arguments: &Arguments) -> Result<()> {
    let source_language = arguments.source_language.as_deref();
    let source_language = language_tag(source_language.ok_or("extract needs -sl")?);
    let target_language = arguments.target_language.as_deref().map(language_tag);
    if arguments.files.is_empty() || (arguments.files.len() > 1 && arguments.output.is_some()) {
        return Err(USAGE.into());
    }
    let mut params = None;
    let config_id = arguments
        .config
        .as_deref()
        .map(|path| fs::canonicalize(path).map_err(at(path)))
        .transpose()?;
    let config_id = config_id.as_deref().map(Path::to_string_lossy);
    for file in &arguments.files {
        let bytes = fs::read(file).map_err(at(file))?;
        let options = Options {
            original: &file.file_name().unwrap_or_default().to_string_lossy(),
            source_language: &source_language,
            target_language: target_language.as_deref(),
            mime_type: WordFilter::MIME_TYPE,
            encoding: "UTF-8",
            config_id: config_id.as_deref(),
        };
        let format = format_of(arguments, file);
        let xliff = if is_xliff(&format) {
            let filter = xliff_filter(arguments, &format)?;
            let declared = XliffFilter::declared_encoding(&bytes);
            let (input, _, encoding) = load(arguments, declared, &bytes).map_err(at(file))?;
            let options = Options {
                mime_type: XliffFilter::MIME_TYPE,
                encoding: &encoding,
                ..options
            };
            filter.extract(&input, options).map_err(at(file))?
        } else if is_office(&format) {
            if params.is_none() {
                params = load_params(arguments)?;
            }
            extract_office(&bytes, params.as_ref(), options).map_err(at(file))?
        } else {
            let filter = load_filter(arguments, file)?;
            let declared = filter.declared_encoding(&bytes);
            let (input, _, encoding) = load(arguments, declared, &bytes).map_err(at(file))?;
            let options = Options {
                mime_type: filter.mime_type(),
                encoding: &encoding,
                ..options
            };
            okapi_xliff::extract(&*filter, &input, options).map_err(at(file))?
        };
        let output = arguments.output.clone().unwrap_or_else(|| {
            let mut name = file.clone().into_os_string();
            name.push(".xlf");
            name.into()
        });
        fs::write(&output, xliff).map_err(at(&output))?;
    }
    Ok(())
}

/// Extracts an Office document, whose parts become files of their own in the XLIFF.
fn extract_office(bytes: &[u8], params: Option<&Params>, options: Options<'_>) -> Result<String> {
    let package = Package::new(bytes)?;
    let mut writer = Writer::new();
    let mut has_parts = false;
    let mut sink = |event: PartEvent<'_>| match event {
        PartEvent::StartPart(part) => {
            has_parts = true;
            writer.start_file(Options {
                original: part,
                ..options
            });
        }
        PartEvent::TextUnit(unit) => writer.write_unit(&unit),
        PartEvent::StartGroup(group) => writer.write(&Event::StartGroup(group)),
        PartEvent::EndGroup => writer.write(&Event::EndGroup),
    };
    match package.kind() {
        DocumentKind::Excel => excel_filter(params)?.extract(&package, &mut sink)?,
        DocumentKind::PowerPoint => powerpoint_filter(params)?.extract(&package, &mut sink)?,
        _ => {
            let filter = word_filter(options.source_language, params)?;
            filter.extract(&package, &mut sink)?;
        }
    }
    if !has_parts {
        writer.start_file(Options {
            mime_type: "text/xml",
            ..options
        });
    }
    Ok(writer.finish())
}

fn merge_office(
    bytes: &[u8],
    params: Option<&Params>,
    translations: &Translations,
) -> Result<(Vec<u8>, MergeReport)> {
    let package = Package::new(bytes)?;
    Ok(match package.kind() {
        DocumentKind::Excel => excel_filter(params)?.merge(&package, translations)?,
        DocumentKind::PowerPoint => powerpoint_filter(params)?.merge(&package, translations)?,
        _ => {
            let source_language = translations.source_language.as_deref().unwrap_or_default();
            word_filter(source_language, params)?.merge(&package, translations)?
        }
    })
}

/// Reads the configuration, if there is one.
fn load_params(arguments: &Arguments) -> Result<Option<Params>> {
    let Some(path) = &arguments.config else {
        return Ok(None);
    };
    let config = fs::read_to_string(path).map_err(at(path))?;
    Ok(Some(Params::parse(&config)))
}

fn word_filter(source_language: &str, params: Option<&Params>) -> Result<WordFilter> {
    let config = params.map(WordConfig::from_params).transpose()?;
    let config = config.unwrap_or_default();
    Ok(WordFilter::with_config(source_language, config)?)
}

fn excel_filter(params: Option<&Params>) -> Result<ExcelFilter> {
    let config = params.map(ExcelConfig::from_params).transpose()?;
    Ok(ExcelFilter::with_config(config.unwrap_or_default())?)
}

fn powerpoint_filter(params: Option<&Params>) -> Result<PowerPointFilter> {
    let config = params.map(PowerPointConfig::from_params).transpose()?;
    Ok(PowerPointFilter::with_config(config.unwrap_or_default())?)
}

fn run_merge(arguments: &Arguments) -> Result<()> {
    let [original, xliff] = arguments.files.as_slice() else {
        return Err(USAGE.into());
    };
    let bytes = fs::read(original).map_err(at(original))?;
    let format = format_of(arguments, original);
    let translated_bytes = || fs::read(xliff).map_err(at(xliff));
    let read_translations = || {
        let bytes = translated_bytes()?;
        let (translated, _) = decode(&bytes).map_err(at(xliff))?;
        okapi_xliff::read(&translated).map_err(at(xliff))
    };
    let (merged, report) = if is_xliff(&format) {
        let filter = xliff_filter(arguments, &format)?;
        let declared = XliffFilter::declared_encoding(&bytes);
        let (input, encoding, _) = load(arguments, declared, &bytes).map_err(at(original))?;
        let translated = translated_bytes()?;
        let (translated, _) = decode(&translated).map_err(at(xliff))?;
        let translated = TranslatedXliff::read(&translated).map_err(at(xliff))?;
        let (merged, report) = filter.merge(&input, &translated).map_err(at(original))?;
        // It knows how XML has characters that the encoding does not.
        let xml = XmlStreamFilter::new(XmlConfig::default())?;
        (encode(&xml, merged, encoding), report)
    } else if is_office(&format) {
        let params = load_params(arguments)?;
        let translations = read_translations()?;
        merge_office(&bytes, params.as_ref(), &translations).map_err(at(original))?
    } else {
        let filter = load_filter(arguments, original)?;
        let declared = filter.declared_encoding(&bytes);
        let (input, encoding, _) = load(arguments, declared, &bytes).map_err(at(original))?;
        let translations = read_translations()?;
        let (merged, report) = merge(&*filter, &input, &translations).map_err(at(original))?;
        (encode(&*filter, merged, encoding), report)
    };
    for issue in &report.issues {
        eprintln!("warning: {}: {:?}", issue.unit, issue.kind);
    }
    let output = arguments.output.clone().unwrap_or_else(|| {
        original.with_extension(match original.extension() {
            Some(extension) => format!("out.{}", extension.to_string_lossy()),
            None => "out".to_owned(),
        })
    });
    fs::write(&output, merged).map_err(at(&output))?;
    eprintln!(
        "{} units, {} without a translation",
        report.units, report.untranslated
    );
    Ok(())
}

/// Adds the path to an error.
fn at<E: Display>(path: &Path) -> impl FnOnce(E) -> String {
    move |error| format!("{}: {error}", path.display())
}
