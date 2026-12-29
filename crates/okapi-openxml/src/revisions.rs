//! The history of a workbook that several people share.

use std::collections::{HashMap, HashSet};

use crate::document::malformed;
use crate::package::{Package, PackageError};
use crate::xml::{attribute, elements};

/// Fails if there are changes that nobody has accepted or refused.
pub(crate) fn refuse_unreviewed(package: &Package<'_>) -> Result<(), PackageError> {
    let relationships = package.relationships(package.main_part())?;
    let mut headers = relationships.of_type(package.namespace(), "/revisionHeaders");
    let headers = headers.next().map(|headers| headers.target.as_str());
    let headers = headers.filter(|headers| package.archive().find(headers).is_some());
    let Some(headers) = headers else {
        return Ok(());
    };
    let xml = package.read(headers)?.text;
    // The part with the changes of each session, and the numbers of those that were looked at.
    let mut sessions: Vec<(String, HashSet<String>)> = Vec::new();
    elements(&xml, |tag| {
        match tag.local_name().as_ref() {
            b"header" => {
                // The identifier of the relationship is the only attribute with this name.
                let mut id = String::new();
                for attribute in tag.attributes().with_checks(false) {
                    let attribute = attribute.map_err(|error| error.to_string())?;
                    if attribute.key.prefix().is_some()
                        && attribute.key.local_name().as_ref() == b"id"
                    {
                        id = String::from_utf8_lossy(&attribute.value).into_owned();
                    }
                }
                sessions.push((id, HashSet::new()));
            }
            b"reviewed" => {
                if let (Some((_, reviewed)), Some(number)) =
                    (sessions.last_mut(), attribute(tag, "rId")?)
                {
                    reviewed.insert(number);
                }
            }
            _ => {}
        }
        Ok(())
    })
    .map_err(|error| malformed(headers, &xml, error))?;

    let logs = package.relationships(headers)?;
    let mut targets: HashMap<&str, &str> = HashMap::new();
    for log in logs.iter() {
        targets.entry(&log.id).or_insert(&log.target);
    }
    // A broken file can have the same changes in many sessions.
    let mut known: HashMap<&str, HashSet<String>> = HashMap::new();
    for (id, reviewed) in sessions {
        let Some(&log) = targets.get(&*id) else {
            continue;
        };
        if let Some(changes) = known.get(log) {
            check(log, changes, &reviewed)?;
            continue;
        }
        let xml = package.read(log)?.text;
        let mut changes = HashSet::new();
        elements(&xml, |tag| {
            let is_change = matches!(
                tag.local_name().as_ref(),
                b"rrc" | b"rm" | b"rsnm" | b"ris" | b"rcc" | b"rcft"
            );
            if is_change {
                changes.extend(attribute(tag, "rId")?);
            }
            Ok(())
        })
        .map_err(|error| malformed(log, &xml, error))?;
        check(log, &changes, &reviewed)?;
        known.insert(log, changes);
    }
    Ok(())
}

fn check(
    log: &str,
    changes: &HashSet<String>,
    reviewed: &HashSet<String>,
) -> Result<(), PackageError> {
    if changes == reviewed {
        return Ok(());
    }
    let message = "the document has tracked changes, which the options do not accept";
    Err(malformed(log, "", (0, message.to_owned())))
}
