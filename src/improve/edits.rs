//! A reply describes literal substitutions. It cannot specify a command,
//! write a new file, change a signature, or span two adjacent functions.
use crate::cli::Failure;
use camino::{Utf8Path, Utf8PathBuf};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::ops::Range;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    revision: String,
    pub reason: String,
    edits: Vec<Edit>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: Utf8PathBuf,
    before: String,
    after: String,
}

impl Edit {
    fn locate(&self, source: &str) -> Result<Range<usize>, Failure> {
        let before = self.before.as_str();
        let Some(start) = source.find(before) else {
            return Err("original fragment missing".into());
        };
        let next = start + before.chars().next().ok_or("empty fragment")?.len_utf8();
        if before.trim().is_empty() || before == self.after || source[next..].contains(before) {
            return Err("edits must identify a unique, changed fragment".into());
        }
        Ok(start..start + before.len())
    }
}

fn enclosing(
    request: &Value,
    path: &Utf8Path,
    span: &Range<usize>,
) -> Result<Range<usize>, Failure> {
    request["functions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["site"]["path"] == path.as_str())
        .filter_map(|f| serde_json::from_value::<Range<usize>>(f["body_range"].clone()).ok())
        .filter(|r| r.start <= span.start && r.end >= span.end)
        .min_by_key(|r| r.len())
        .ok_or_else(|| "edits must stay inside a selected production function body".into())
}

type Changes<'a> = BTreeMap<(usize, usize), Vec<(usize, usize, &'a String)>>;

fn replace_block(
    source: &str,
    left: usize,
    right: usize,
    mut edits: Vec<(usize, usize, &String)>,
) -> Result<String, Failure> {
    let mut body = source[left..right].to_owned();
    edits.sort_unstable();
    let mut limit = right;
    for (start, end, after) in edits.into_iter().rev() {
        if end > limit {
            return Err("overlapping edits".into());
        }
        body.replace_range(start - left..end - left, after);
        limit = start;
    }
    syn::parse_str::<syn::Block>(&format!("{{{body}}}"))?;
    Ok(body)
}

fn apply_file(file: &Utf8Path, source: &str, blocks: Changes<'_>) -> Result<(), Failure> {
    if file.canonicalize_utf8()? != file || fs::read_to_string(file)? != source {
        return Err("source differs from reviewed candidate".into());
    }
    fs::write(file, replace_bodies(source, blocks)?)?;
    Ok(())
}

fn replace_bodies(source: &str, blocks: Changes<'_>) -> Result<String, Failure> {
    let mut text = source.to_owned();
    let mut limit = source.len();
    for ((left, right), edits) in blocks.into_iter().rev() {
        if right > limit {
            return Err("overlapping function edits".into());
        }
        let body = replace_block(source, left, right, edits)?;
        text.replace_range(left..right, &body);
        limit = left;
    }
    crate::source::syntax(&text)?;
    Ok(text)
}

impl Answer {
    pub fn apply(&self, request: &Value, work: &Utf8Path) -> Result<(), Failure> {
        if self.revision != request["revision"].as_str().unwrap_or("")
            || self.reason.trim().is_empty()
        {
            return Err("proposal needs this revision and a reason".into());
        }
        if self.edits.is_empty() {
            return Err("no edits proposed".into());
        }
        for (path, (source, blocks)) in self.group(request)? {
            apply_file(&work.join(path), source, blocks)?;
        }
        Ok(())
    }

    fn group<'a>(&'a self, request: &'a Value) -> Result<Files<'a>, Failure> {
        let mut files = BTreeMap::new();
        for edit in &self.edits {
            let source = request["sources"]
                .get(edit.path.as_str())
                .and_then(Value::as_str)
                .ok_or("edit outside selected files")?;
            let span = edit.locate(source)?;
            let body = enclosing(request, &edit.path, &span)?;
            let file = files
                .entry(&edit.path)
                .or_insert_with(|| (source, BTreeMap::new()));
            file.1
                .entry((body.start, body.end))
                .or_insert_with(Vec::new)
                .push((span.start, span.end, &edit.after));
        }
        Ok(files)
    }
}

type Files<'a> = BTreeMap<&'a Utf8PathBuf, (&'a str, Changes<'a>)>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const SRC: &str = "pub fn value() -> u32 { 12 + 34 } #[test] fn probe() { value(); }";

    fn rewrite(edits: &[(&str, &str)]) -> Result<String, Failure> {
        let path = "src/lib.rs";
        let request = json!({"sources":{(path):SRC},"functions":[{
            "site":{"path":path},"body_range":(SRC.find('{').unwrap()+1..SRC.find('}').unwrap())
        }]});
        let answer = Answer {
            revision: "r".into(),
            reason: "simplify".into(),
            edits: edits
                .iter()
                .map(|(old, new)| Edit {
                    path: path.into(),
                    before: old.to_string(),
                    after: new.to_string(),
                })
                .collect(),
        };
        let mut files = answer.group(&request)?;
        let (_, (source, changes)) = files.pop_first().unwrap();
        replace_bodies(source, changes)
    }

    #[test]
    fn substitutions_keep_the_original_offsets_and_exclude_nearby_tests() {
        let updated = rewrite(&[("12", "1"), ("34", "456")]).unwrap();
        assert_eq!(updated, SRC.replace("12 + 34", "1 + 456"));
        for change in [
            ("value();", "panic!();"),
            ("12 + 34 } #[test]", "0"),
            ("pub fn value", "fn hidden"),
            ("12", "0 } fn extra() { 1"),
            ("12", "12"),
            ("", "1"),
            ("value", "x"),
        ] {
            assert!(rewrite(&[change]).is_err(), "{change:?}");
        }
        assert!(rewrite(&[("12 +", "13 +"), ("12", "1")]).is_err());
    }

    #[test]
    fn overlapping_matches_and_unique_utf8_fragment_offsets_are_checked() {
        let edit = Edit {
            path: "a.rs".into(),
            before: "ああ".into(),
            after: "a".into(),
        };
        assert!(edit.locate("あああ").is_err());
        assert_eq!(edit.locate("いああ").unwrap(), 3..9);
    }
}
