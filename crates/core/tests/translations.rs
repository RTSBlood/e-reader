//! The French catalog of the application must translate every string of its interface.

use std::collections::HashMap;
use std::path::Path;

const CATALOG: &str = "../app/lang/fr/LC_MESSAGES/e-reader.po";

/// Reads a `.po` file into `msgid -> msgstr` (plural entries keep their first form).
fn read_catalog(text: &str) -> HashMap<String, String> {
    let mut entries = HashMap::new();
    let (mut id, mut value, mut field) = (String::new(), String::new(), "");
    let mut flush = |id: &mut String, value: &mut String| {
        if !id.is_empty() {
            entries.insert(std::mem::take(id), std::mem::take(value));
        }
        id.clear();
        value.clear();
    };
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("msgid ") {
            flush(&mut id, &mut value);
            id = unquote(rest);
            field = "id";
        } else if line.starts_with("msgid_plural ") {
            field = "plural";
        } else if let Some(rest) = line
            .strip_prefix("msgstr[0] ")
            .or_else(|| line.strip_prefix("msgstr "))
        {
            value = unquote(rest);
            field = "str";
        } else if line.starts_with("msgstr[") {
            field = "other";
        } else if line.starts_with('"') {
            match field {
                "id" => id.push_str(&unquote(line)),
                "str" => value.push_str(&unquote(line)),
                _ => {}
            }
        }
    }
    flush(&mut id, &mut value);
    entries
}

fn unquote(s: &str) -> String {
    let inner = s.trim().trim_start_matches('"').trim_end_matches('"');
    inner
        .replace("\\\"", "\"")
        .replace("\\n", "\n")
        .replace("\\\\", "\\")
}

/// Every `@tr("...")` message of the `.slint` files (the text, not the context).
fn slint_messages(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            slint_messages(&path, out);
        } else if path.extension().is_some_and(|e| e == "slint") {
            let source = std::fs::read_to_string(&path).unwrap();
            let mut rest = source.as_str();
            while let Some(start) = rest.find("@tr(") {
                rest = &rest[start + 4..];
                let (first, after) = string_literal(rest);
                let after = after.trim_start();
                let message = if let Some(next) = after.strip_prefix("=>") {
                    string_literal(next.trim_start()).0
                } else {
                    first
                };
                out.push(message);
            }
        }
    }
}

/// Parses a Slint string literal at the start of `s`.
fn string_literal(s: &str) -> (String, &str) {
    let s = s.strip_prefix('"').expect("@tr takes a string literal");
    let mut text = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((_, escaped)) = chars.next() {
                    text.push(if escaped == 'n' { '\n' } else { escaped });
                }
            }
            '"' => return (text, &s[i + 1..]),
            _ => text.push(c),
        }
    }
    panic!("unterminated string literal");
}

#[test]
fn french_catalog_is_complete() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let catalog = read_catalog(&std::fs::read_to_string(root.join(CATALOG)).unwrap());
    for (id, value) in &catalog {
        assert!(!value.trim().is_empty(), "no French translation for {id:?}");
    }
    let mut messages = Vec::new();
    slint_messages(&root.join("../app/ui"), &mut messages);
    assert!(!messages.is_empty());
    for message in messages {
        assert!(
            catalog.contains_key(&message),
            "{message:?} is missing from {CATALOG}"
        );
    }
}
