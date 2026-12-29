/// Whether two tags name the same language, whatever their regions.
pub fn same_language(a: &str, b: &str) -> bool {
    subtags(a).next().is_some_and(|language| {
        subtags(b)
            .next()
            .is_some_and(|other| language.eq_ignore_ascii_case(other))
    })
}

/// Whether a language is written from right to left. A script subtag decides,
/// otherwise the script the language usually has.
pub fn is_right_to_left(tag: &str) -> bool {
    const SCRIPTS: &[&str] = &[
        "adlm", "arab", "aran", "hebr", "mand", "mend", "nkoo", "rohg", "samr", "syrc", "thaa",
    ];
    const LANGUAGES: &[&str] = &[
        "ar", "arc", "arz", "ckb", "dv", "fa", "glk", "he", "iw", "ji", "lrc", "mzn", "nqo", "pnb",
        "prs", "ps", "sd", "syr", "ug", "ur", "yi",
    ];
    let known = |list: &[&str], subtag: &str| list.iter().any(|x| x.eq_ignore_ascii_case(subtag));
    let mut subtags = subtags(tag);
    let language = subtags.next().unwrap_or_default();
    let script = subtags.find(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic()));
    match script {
        Some(script) => known(SCRIPTS, script),
        None => known(LANGUAGES, language),
    }
}

/// A language code in the usual form of a BCP 47 tag, such as `zh-Hans-CN` for `ZH_hans_cn`.
///
/// Okapi does this to all language codes. It also has forms for codes that are no
/// well-formed tags, such as `en_US_POSIX` or `fr_FR@euro`, and newer ones for some old
/// tags, such as `i-klingon`. Those only get the usual case here.
pub fn language_tag(code: &str) -> String {
    // What follows is the character set or the variant of a POSIX locale.
    let code = code.trim().split('.').next().unwrap_or_default();
    let mut tag = String::with_capacity(code.len());
    let mut in_extension = false;
    for (place, subtag) in code.split(['-', '_', '@']).enumerate() {
        if place == 0 {
            tag = match subtag.to_ascii_lowercase().as_str() {
                "iw" => "he".to_owned(),
                "in" => "id".to_owned(),
                "ji" => "yi".to_owned(),
                language => language.to_owned(),
            };
            continue;
        }
        if subtag.is_empty() {
            continue;
        }
        tag.push('-');
        in_extension |= subtag.len() == 1;
        let is_word = subtag.bytes().all(|byte| byte.is_ascii_alphabetic());
        match subtag.len() {
            2 if is_word && !in_extension => tag.push_str(&subtag.to_ascii_uppercase()),
            4 if is_word && !in_extension => {
                tag.push_str(&subtag[..1].to_ascii_uppercase());
                tag.push_str(&subtag[1..].to_ascii_lowercase());
            }
            _ => tag.push_str(&subtag.to_ascii_lowercase()),
        }
    }
    tag
}

fn subtags(tag: &str) -> impl Iterator<Item = &str> {
    tag.trim().split(['-', '_'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_get_the_usual_form() {
        for (code, tag) in [
            ("EN", "en"),
            ("JA-jp", "ja-JP"),
            ("zh_hans_cn", "zh-Hans-CN"),
            ("sr-LATN", "sr-Latn"),
            ("es-419", "es-419"),
            ("de-CH-1996", "de-CH-1996"),
            ("en-us-X-foo", "en-US-x-foo"),
            ("ja-JP-u-CA-japanese", "ja-JP-u-ca-japanese"),
            ("pt_BR.UTF-8", "pt-BR"),
            ("sr@latin", "sr-latin"),
            ("iw", "he"),
            ("en-", "en"),
            ("", ""),
        ] {
            assert_eq!(language_tag(code), tag);
        }
    }

    #[test]
    fn regions_do_not_matter() {
        assert!(same_language("en-US", "EN"));
        assert!(same_language("pt_BR", "pt-PT"));
        assert!(!same_language("en", "de"));
    }

    #[test]
    fn a_script_overrides_the_usual_direction() {
        assert!(is_right_to_left("ar-EG"));
        assert!(is_right_to_left("az-Arab"));
        assert!(!is_right_to_left("ur-Latn"));
        assert!(!is_right_to_left("pl"));
    }
}
