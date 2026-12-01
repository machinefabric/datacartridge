//! Content inspection adapter for structured data formats.
//!
//! Inspects file bytes to tell which kind of data file they are: JSON,
//! NDJSON, YAML and XML, whose extensions each name several kinds (a record,
//! a list, a list of records) that only parsing tells apart.

/// What this cartridge claims a file is: the one kind its bytes are, read
/// complete (a JSON object is `…;record` and neither a list nor bare JSON),
/// as the list of claims the adapter-selection answer carries. Empty when the
/// content is not UTF-8 or the extension is not a data format this adapter
/// reads.
pub fn detect_data_media_urns(content: &[u8], extension: &str) -> Vec<String> {
    let Ok(text) = std::str::from_utf8(content) else {
        return Vec::new();
    };
    let kind = match extension {
        "json" => detect_json(text),
        "ndjson" | "jsonl" => detect_ndjson(text),
        "yaml" | "yml" => detect_yaml(text),
        "xml" => detect_xml(text),
        _ => return Vec::new(),
    };
    vec![kind]
}

// Each detector answers one FILE-shape media URN — `ext=<fmt>;fmt=<fmt>;<markers>`
// — the one kind the bytes are, read complete: a key it does not name the file
// does not have, so `…;record` says the file is a record and bare `…;fmt=json`
// says it is JSON that is neither a list nor a record. It is the type of a file
// READ from disk: it carries both the on-disk file-type (`ext=`) and the
// content serialization format (`fmt=`). The catalog's `_<fmt>-file.toml`
// anchors publish exactly these shapes. Pure inter-cap content (no file) uses
// `fmt=` alone, but that is produced by the converter caps, not by this file
// adapter. An empty list is read as a list of records: it is one, vacuously.

fn detect_json(text: &str) -> String {
    let trimmed = text.trim_start();
    if trimmed.is_empty() {
        return "media:enc=utf8;ext=json;fmt=json".to_string();
    }

    match trimmed.chars().next() {
        Some('{') if is_json_schema(trimmed) => {
            "media:enc=utf8;ext=json;fmt=json;json-schema;record".to_string()
        }
        Some('{') => "media:enc=utf8;ext=json;fmt=json;record".to_string(),
        Some('[') => {
            let after_bracket = trimmed[1..].trim_start();
            if after_bracket.is_empty() {
                // `[` with nothing after it is no list yet, empty or not.
                "media:enc=utf8;ext=json;fmt=json;list".to_string()
            } else if after_bracket.starts_with(']') || after_bracket.starts_with('{') {
                "media:enc=utf8;ext=json;fmt=json;list;record".to_string()
            } else {
                "media:enc=utf8;ext=json;fmt=json;list".to_string()
            }
        }
        _ => "media:enc=utf8;ext=json;fmt=json".to_string(),
    }
}

/// Whether a JSON object is a JSON Schema document: it parses, and its
/// top level names `$schema` as a string. An object that does not parse (or
/// is cut short at the inspection limit) is not shown to be one, and is
/// claimed by its opening character, a record.
fn is_json_schema(object: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(object)
        .ok()
        .is_some_and(|value| value.get("$schema").is_some_and(serde_json::Value::is_string))
}

fn detect_ndjson(text: &str) -> String {
    let has_object = text
        .lines()
        .take(10)
        .any(|line| line.trim().starts_with('{'));
    let empty = text.lines().all(|line| line.trim().is_empty());

    if empty || has_object {
        "media:enc=utf8;ext=ndjson;fmt=ndjson;list;record".to_string()
    } else {
        "media:enc=utf8;ext=ndjson;fmt=ndjson;list".to_string()
    }
}

fn detect_yaml(text: &str) -> String {
    let trimmed = text.trim_start();

    let doc_count = text.matches("\n---").count()
        + if trimmed.starts_with("---") { 1 } else { 0 };

    if doc_count > 1 {
        let first_doc = trimmed.split("\n---").next().unwrap_or("");
        let first_doc = first_doc
            .strip_prefix("---")
            .unwrap_or(first_doc)
            .trim_start();
        if looks_like_yaml_mapping(first_doc) {
            return "media:enc=utf8;ext=yaml;fmt=yaml;list;record".to_string();
        } else {
            return "media:enc=utf8;ext=yaml;fmt=yaml;list".to_string();
        }
    }

    let doc = trimmed.strip_prefix("---").unwrap_or(trimmed).trim_start();

    if doc.is_empty() {
        return "media:enc=utf8;ext=yaml;fmt=yaml".to_string();
    }

    if doc.starts_with('-') {
        let first_item = doc
            .lines()
            .find(|l| l.trim_start().starts_with('-'))
            .map(|l| l.trim_start().strip_prefix('-').unwrap_or("").trim_start())
            .unwrap_or("");

        let is_record = looks_like_yaml_mapping(first_item) || first_item.contains(':');
        if is_record {
            "media:enc=utf8;ext=yaml;fmt=yaml;list;record".to_string()
        } else {
            "media:enc=utf8;ext=yaml;fmt=yaml;list".to_string()
        }
    } else if doc.starts_with('{') {
        "media:enc=utf8;ext=yaml;fmt=yaml;record".to_string()
    } else if doc.starts_with('[') {
        let empty = doc[1..].trim_start().starts_with(']');
        if empty || doc.contains('{') {
            "media:enc=utf8;ext=yaml;fmt=yaml;list;record".to_string()
        } else {
            "media:enc=utf8;ext=yaml;fmt=yaml;list".to_string()
        }
    } else if doc.contains(':') {
        "media:enc=utf8;ext=yaml;fmt=yaml;record".to_string()
    } else {
        "media:enc=utf8;ext=yaml;fmt=yaml".to_string()
    }
}

fn looks_like_yaml_mapping(content: &str) -> bool {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(colon_pos) = trimmed.find(':') {
            let before_colon = &trimmed[..colon_pos];
            if !before_colon.is_empty() && !before_colon.contains(' ') {
                return true;
            }
        }
    }
    false
}

fn detect_xml(text: &str) -> String {
    let body = if let Some(pos) = text.find("?>") {
        &text[pos + 2..]
    } else {
        text
    };

    let trimmed = body.trim();

    if let Some(start) = trimmed.find('<') {
        if let Some(end) = trimmed[start..].find(|c| c == '>' || c == ' ' || c == '/') {
            let tag_name = &trimmed[start + 1..start + end];
            let child_pattern = format!("<{}", tag_name.chars().take(1).collect::<String>());
            let child_count = trimmed.matches(&child_pattern).count();

            if child_count > 2 {
                return "media:enc=utf8;ext=xml;fmt=xml;list;record".to_string();
            }
        }
    }

    if trimmed.contains('=') || (trimmed.matches('<').count() > 2) {
        "media:enc=utf8;ext=xml;fmt=xml;record".to_string()
    } else {
        "media:enc=utf8;ext=xml;fmt=xml".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JSON object is claimed as the one kind it is, a JSON record:
    /// `media:enc=utf8;ext=json;fmt=json;record`. Read complete, the bare
    /// `media:enc=utf8;ext=json;fmt=json` says the file is neither a list nor
    /// a record, so it is not claimed beside it.
    #[test]
    fn test0001_json_object_is_claimed_as_a_record_alone() {
        let urns = detect_data_media_urns(br#"{"key": "value"}"#, "json");
        assert_eq!(urns, vec!["media:enc=utf8;ext=json;fmt=json;record".to_string()]);
    }

    /// A JSON array of objects is claimed as the one kind it is, a list of
    /// records; neither a list of anything nor bare JSON is claimed beside it.
    #[test]
    fn test0002_json_array_of_objects_is_claimed_as_a_list_of_records_alone() {
        let urns = detect_data_media_urns(br#"[{"a": 1}]"#, "json");
        assert_eq!(urns, vec!["media:enc=utf8;ext=json;fmt=json;list;record".to_string()]);
    }

    /// A JSON array of scalars is claimed as the one kind it is, a list,
    /// with no record marker and no bare JSON beside it.
    #[test]
    fn test0003_json_array_of_scalars_is_claimed_as_a_list_alone() {
        let urns = detect_data_media_urns(b"[1, 2, 3]", "json");
        assert_eq!(urns, vec!["media:enc=utf8;ext=json;fmt=json;list".to_string()]);
        assert!(
            !urns.iter().any(|u| u.contains(";record")),
            "list-of-scalars JSON has no record marker — emitting one \
             would claim the items are record-shaped when they aren't"
        );
    }

    /// A YAML file holding one mapping is claimed as the one kind it is, a
    /// YAML record, with no bare YAML beside it. The
    /// `looks_like_yaml_mapping` heuristic detects `key: value` lines.
    #[test]
    fn test0008_yaml_mapping_is_claimed_as_a_record_alone() {
        let urns = detect_data_media_urns(b"key: value\nother: data", "yaml");
        assert_eq!(urns, vec!["media:enc=utf8;ext=yaml;fmt=yaml;record".to_string()]);
    }

    /// A YAML sequence of mappings is claimed as the one kind it is, a list
    /// of records.
    #[test]
    fn test0009_yaml_sequence_of_mappings_is_claimed_as_a_list_of_records_alone() {
        let urns = detect_data_media_urns(b"- name: a\n  v: 1\n- name: b\n  v: 2", "yaml");
        assert_eq!(urns, vec!["media:enc=utf8;ext=yaml;fmt=yaml;list;record".to_string()]);
    }

    /// Non-UTF-8 bytes given to a JSON-extension path return the
    /// empty vec. Text data formats require UTF-8; emitting any
    /// URN for binary content would lie about the bytes.
    #[test]
    fn test0011_binary_returns_empty() {
        let urns = detect_data_media_urns(&[0xFF, 0xFE, 0x00], "json");
        assert!(urns.is_empty());
    }

    /// An extension this adapter doesn't own returns the empty
    /// vec — datacartridge handles only the structured-data
    /// formats (JSON, CSV, etc.); a `.txt` file is not its
    /// concern. Emitting `media:enc=utf8` here would step on
    /// txtcartridge's adapter and would also be wrong (no JSON
    /// detection has happened).
    #[test]
    fn test0012_unknown_extension_returns_empty() {
        let urns = detect_data_media_urns(b"some text", "xyz");
        assert!(urns.is_empty());
    }

    /// **Catalog-presence regression guard.** Every URN this
    /// adapter emits for any of its supported extensions must be
    /// a URN the published catalog actually contains. The earlier
    /// adapter emitted `media:enc=utf8;list;tsv`,
    /// `media:enc=utf8;list;psv`, and other URN forms that did
    /// not exist in the catalog because no anchor declared them.
    /// This test exhaustively enumerates the URN forms the adapter
    /// is allowed to return; validating the fabric against its
    /// published catalog catches any of these strings drifting away
    /// from catalog truth.
    #[test]
    fn test0013_every_emitted_urn_is_in_catalog_form() {
        // Trigger every detect_* branch with carefully-chosen
        // inputs and union the URN strings. Any string emitted
        // outside this allow-list must be added to the dim
        // catalogue or removed from the adapter.
        let mut emitted = std::collections::BTreeSet::new();
        for (bytes, ext) in [
            (br#"{"a":1}"# as &[u8], "json"),
            (br#"{"$schema": "https://json-schema.org/draft/2020-12/schema"}"# as &[u8], "json"),
            (br#"[{"a":1}]"# as &[u8], "json"),
            (br#"[1,2,3]"# as &[u8], "json"),
            (br#"42"# as &[u8], "json"),
            (b"[]" as &[u8], "json"),
            (b"[" as &[u8], "json"),
            (br#"{"a":1}"# as &[u8], "ndjson"),
            (br#"42"# as &[u8], "ndjson"),
            (b"\n\n" as &[u8], "ndjson"),
            (b"[]" as &[u8], "yaml"),
            (b"key: v\nother: d" as &[u8], "yaml"),
            (b"- a\n- b" as &[u8], "yaml"),
            (b"- name: a\n- name: b" as &[u8], "yaml"),
            (b"---\nkey: v\n---\nkey: v2" as &[u8], "yaml"),
            (b"<root><a/><b/><c/></root>" as &[u8], "xml"),
            (b"<root attr=\"v\"/>" as &[u8], "xml"),
            (b"<x/>" as &[u8], "xml"),
        ] {
            for u in detect_data_media_urns(bytes, ext) {
                emitted.insert(u);
            }
        }

        let allowed: std::collections::BTreeSet<String> = [
            // JSON variants
            "media:enc=utf8;ext=json;fmt=json",
            "media:enc=utf8;ext=json;fmt=json;json-schema;record",
            "media:enc=utf8;ext=json;fmt=json;list",
            "media:enc=utf8;ext=json;fmt=json;record",
            "media:enc=utf8;ext=json;fmt=json;list;record",
            // NDJSON variants
            "media:enc=utf8;ext=ndjson;fmt=ndjson",
            "media:enc=utf8;ext=ndjson;fmt=ndjson;list",
            "media:enc=utf8;ext=ndjson;fmt=ndjson;list;record",
            // YAML variants
            "media:enc=utf8;ext=yaml;fmt=yaml",
            "media:enc=utf8;ext=yaml;fmt=yaml;list",
            "media:enc=utf8;ext=yaml;fmt=yaml;record",
            "media:enc=utf8;ext=yaml;fmt=yaml;list;record",
            // XML variants
            "media:enc=utf8;ext=xml;fmt=xml",
            "media:enc=utf8;ext=xml;fmt=xml;record",
            "media:enc=utf8;ext=xml;fmt=xml;list;record",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        let stray: Vec<&String> = emitted.difference(&allowed).collect();
        assert!(
            stray.is_empty(),
            "datacartridge adapter emitted URNs not in the catalog allow-list: \
             {:?}\n— either add them to the dim catalogue (and verify they \
             publish) or fix the adapter to emit only catalog-published forms",
            stray
        );
    }

    // TEST7310: an empty list is read as a list of records — it is one,
    // vacuously — so a list of records saved and read back is what it was
    // saved as, empty or not: a JSON `[]` however spaced, an NDJSON file with
    // no line, and a YAML `[]`. A JSON `[` with nothing after it is no list of
    // records yet.
    #[test]
    fn test7310_an_empty_list_is_read_as_a_list_of_records() {
        let tier = |fmt: &str| vec![format!("media:enc=utf8;ext={fmt};fmt={fmt};list;record")];
        for empty in [b"[]" as &[u8], b"[ ]", b"[\n]"] {
            assert_eq!(detect_data_media_urns(empty, "json"), tier("json"), "{:?}", std::str::from_utf8(empty));
        }
        for empty in [b"" as &[u8], b"\n\n"] {
            assert_eq!(detect_data_media_urns(empty, "ndjson"), tier("ndjson"), "{:?}", std::str::from_utf8(empty));
        }
        assert_eq!(detect_data_media_urns(b"[]", "yaml"), tier("yaml"));
        assert_eq!(
            detect_data_media_urns(b"[", "json"),
            vec!["media:enc=utf8;ext=json;fmt=json;list".to_string()],
            "`[` alone is no list of records"
        );
    }

    // TEST8470: NDJSON and XML files are each claimed as the one kind their
    // bytes are, never beside the wider kinds of their extension: NDJSON lines
    // of objects a list of records, of scalars a list; XML with repeated
    // children a list of records, with attributes a record, and otherwise the
    // bare XML file.
    #[test]
    fn test8470_ndjson_and_xml_are_claimed_as_one_kind() {
        for (bytes, ext, kind) in [
            (b"{\"a\": 1}\n{\"a\": 2}\n" as &[u8], "ndjson", "media:enc=utf8;ext=ndjson;fmt=ndjson;list;record"),
            (b"1\n2\n" as &[u8], "ndjson", "media:enc=utf8;ext=ndjson;fmt=ndjson;list"),
            (b"<rows><row/><row/><row/></rows>" as &[u8], "xml", "media:enc=utf8;ext=xml;fmt=xml;list;record"),
            (b"<root attr=\"v\"/>" as &[u8], "xml", "media:enc=utf8;ext=xml;fmt=xml;record"),
            (b"<x/>" as &[u8], "xml", "media:enc=utf8;ext=xml;fmt=xml"),
        ] {
            assert_eq!(
                detect_data_media_urns(bytes, ext),
                vec![kind.to_string()],
                "{:?}",
                std::str::from_utf8(bytes)
            );
        }
    }

    // TEST8471: a JSON object whose top level names `$schema` as a string is
    // claimed as the one kind it is, a JSON Schema document, wherever the key
    // stands among its keys; an object that names `$schema` with another kind
    // of value, only below its top level, or only as a value, is a JSON record.
    #[test]
    fn test8471_a_json_schema_document_is_claimed_as_json_schema() {
        let schema = "media:enc=utf8;ext=json;fmt=json;json-schema;record".to_string();
        let record = "media:enc=utf8;ext=json;fmt=json;record".to_string();
        for (bytes, kind) in [
            (&br#"{"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object"}"#[..], &schema),
            (&br#"{"type": "object", "$schema": "x"}"#[..], &schema),
            (&br#"{"$schema": 3}"#[..], &record),
            (&br#"{"properties": {"$schema": "x"}}"#[..], &record),
            (&br#"{"name": "$schema"}"#[..], &record),
        ] {
            assert_eq!(detect_data_media_urns(bytes, "json"), vec![kind.clone()], "{:?}", std::str::from_utf8(bytes));
        }
    }

    // TEST8473: CSV, TSV, PSV and TOML files are claimed as nothing: each of
    // those extensions names one kind, which it already presumes, so the
    // cartridge inspects none of them.
    #[test]
    fn test8473_one_kind_extensions_are_not_inspected() {
        for (bytes, ext) in [
            (&b"a,b\n1,2"[..], "csv"),
            (&b"a\tb\n1\t2"[..], "tsv"),
            (&b"a|b\n1|2"[..], "psv"),
            (&b"key = \"v\""[..], "toml"),
        ] {
            assert!(detect_data_media_urns(bytes, ext).is_empty(), ".{ext} is claimed as nothing");
        }
    }
}
