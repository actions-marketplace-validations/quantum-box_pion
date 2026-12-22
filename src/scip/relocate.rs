//! Rewrite just the packed occurrence ranges affected by whole-line moves.
//! Retain symbol information, language, encodings and unknown fields verbatim.
use super::{Fields, Value, decode_range};
use std::collections::{BTreeMap, BTreeSet};

/// The caller has established identical references and columns. Any line
/// missing from a document map, duplicate document or unsupported encoding
/// makes the entire update ineligible for reuse.
pub fn relocate_lines(
    index: &[u8],
    maps: &BTreeMap<String, BTreeMap<u32, u32>>,
) -> Option<Vec<u8>> {
    let mut seen = BTreeSet::new();
    let bytes = rewrite(index, |number, doc| {
        if number != 2 {
            return Some(None);
        }
        let (path, embedded) = header(doc)?;
        let Some(lines) = maps.get(path) else {
            return Some(None);
        };
        if embedded || !seen.insert(path.to_owned()) {
            return None;
        }
        rewrite(doc, |n, occurrence| match n {
            2 => move_occurrence(occurrence, lines).map(Some),
            _ => Some(None),
        })
        .map(Some)
    })?;
    (seen.len() == maps.len()).then_some(bytes)
}

fn header(doc: &[u8]) -> Option<(&str, bool)> {
    let mut path = None;
    let mut embedded = false;
    for field in Fields::new(doc) {
        match field.ok()? {
            (1, Value::Bytes(bytes)) if path.is_none() => {
                path = Some(std::str::from_utf8(bytes).ok()?)
            }
            (1, _) => return None,
            (5, Value::Bytes(bytes)) => embedded |= !bytes.is_empty(),
            _ => {}
        }
    }
    Some((path?, embedded))
}

fn move_occurrence(occurrence: &[u8], lines: &BTreeMap<u32, u32>) -> Option<Vec<u8>> {
    let module = Fields::new(occurrence)
        .any(|field| matches!(field, Ok((2,Value::Bytes(name))) if name.ends_with(b"/")));
    let mut found = false;
    let bytes = rewrite(occurrence, |number, packed| {
        if !matches!(number, 1 | 7) {
            return Some(None);
        }
        found |= number == 1;
        let range = decode_range(packed).ok()?;
        move_range(range, lines, module).map(Some)
    })?;
    found.then_some(bytes)
}

fn move_range(range: super::Range, lines: &BTreeMap<u32, u32>, module: bool) -> Option<Vec<u8>> {
    // A document-wide module starts at byte zero even if a comment was prepended.
    let whole_file = module
        && range.start == (super::Position { line: 0, column: 0 })
        && lines
            .last_key_value()
            .is_some_and(|(&last, _)| last == range.end.line);
    let start = if whole_file {
        0
    } else {
        *lines.get(&range.start.line)?
    };
    let end = *lines.get(&range.end.line)?;
    if end < start {
        return None;
    }
    let mut moved = Vec::new();
    encode(start.into(), &mut moved);
    encode(range.start.column.into(), &mut moved);
    if start != end {
        encode(end.into(), &mut moved);
    }
    encode(range.end.column.into(), &mut moved);
    Some(moved)
}

// Outer None aborts the update. Inner None copies the original wire field.
fn rewrite(
    bytes: &[u8],
    mut edit: impl FnMut(u64, &[u8]) -> Option<Option<Vec<u8>>>,
) -> Option<Vec<u8>> {
    let mut fields = Fields::new(bytes);
    let mut out = Vec::with_capacity(bytes.len());
    while !fields.rest.is_empty() {
        let original = fields.rest;
        let (number, value) = fields.next_field().ok()?;
        if let Value::Bytes(payload) = value
            && let Some(new) = edit(number, payload)?
        {
            encode(number << 3 | 2, &mut out);
            encode(new.len() as u64, &mut out);
            out.extend(new);
        } else {
            out.extend_from_slice(&original[..original.len() - fields.rest.len()]);
        }
    }
    Some(out)
}

fn encode(mut value: u64, out: &mut Vec<u8>) {
    while value >= 128 {
        out.push((value as u8 & 0x7f) | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scip::Index;
    fn field(n: u8, bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![(n << 3) | 2];
        encode(bytes.len() as u64, &mut out);
        out.extend(bytes);
        out
    }

    #[test]
    fn move_ranges_across_varint_boundaries_and_preserve_unknown_fields() {
        let mut occurrence = field(1, &[1, 4, 6]);
        occurrence.extend(field(7, &[1, 0, 3, 1]));
        occurrence.extend(field(2, b"symbol"));
        occurrence.extend([24, 1]);
        let mut doc = field(1, b"src/lib.rs");
        doc.extend(field(2, &occurrence));
        let extra = field(3, &[5; 180]);
        doc.extend(&extra);
        let bytes = field(2, &doc);
        let lines = BTreeMap::from([(
            "src/lib.rs".to_owned(),
            BTreeMap::from([(1, 132), (3, 135)]),
        )]);
        let moved = relocate_lines(&bytes, &lines).unwrap();
        assert!(moved.ends_with(&extra));
        let decoded = Index::decode(&moved).unwrap();
        let o = &decoded.documents[0].occurrences[0];
        assert_eq!(o.range.start.line, 132);
        assert_eq!(o.enclosing.unwrap().end.line, 135);
        assert_eq!(o.range.end.column, 6);
        assert!(relocate_lines(&moved, &lines).is_none());
        assert!(relocate_lines(&[bytes.clone(), bytes].concat(), &lines).is_none());
    }
}
