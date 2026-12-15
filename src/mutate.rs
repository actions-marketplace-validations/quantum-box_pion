//! Small, auditable Rust mutations. Listing is side-effect free. Only
//! --execute runs Cargo, once unmodified and once per proposed edit.
use std::fs;
use std::process::ExitCode;

use clap::ValueEnum;
use pion::RepoPath;
use serde::{Deserialize, Serialize};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::catalog::Catalog;
use crate::cli::{Failure, say};
use crate::experiment::{self, Options, Status, Trial, fingerprint};
use crate::source::test_attributes;

#[derive(clap::Args)]
pub(super) struct Args {
    #[command(flatten)]
    options: Options,
    /// Workspace-relative Rust files, directories or file:line positions
    #[arg(value_name = "PATH[:LINE]")]
    paths: Vec<String>,
    /// Run the workspace tests offline in fresh copies of the checkout
    #[arg(long)]
    execute: bool,
    /// Exit with code 2 when a mutation survives
    #[arg(long, requires = "execute")]
    deny_survivors: bool,
    /// Maximum mutations to list or execute
    #[arg(long, default_value_t=10,value_parser=clap::value_parser!(u32).range(1..=1000))]
    limit: u32,
    /// Human-readable output or a report to pass to --mutations
    #[arg(long,value_enum,default_value_t=Format::Text)]
    format: Format,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Report {
    pub baseline_tests: Option<usize>,
    pub mutations: Vec<Mutation>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Mutation {
    pub path: RepoPath,
    pub line: u32,
    pub column: u32,
    pub original: String,
    pub replacement: String,
    pub fingerprint: String,
    pub outcome: Outcome,
    pub failed_tests: Vec<String>,
    pub elapsed_ms: u64,
    #[serde(skip)]
    offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Listed,
    Killed,
    Survived,
    BuildError,
    Timeout,
    Inconclusive,
}

pub(super) fn run(args: &Args) -> Result<ExitCode, Failure> {
    let catalog = Catalog::load(&args.options.manifest_path)?;
    let root = &catalog.workspace_root;
    let filters = args
        .paths
        .iter()
        .map(|arg| -> Result<_, Failure> {
            let (path, line) = match arg.rsplit_once(':') {
                Some((p, l)) => (p, Some(l.parse::<std::num::NonZeroU32>()?.get())),
                None => (arg.as_str(), None),
            };
            Ok((RepoPath::parse(path)?, line))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let files = experiment::paths(root, args.options.include_untracked)?;
    let tests = catalog.test_targets();
    let mut mutations = Vec::new();
    for (path, package) in catalog.sources(&files) {
        if tests.contains_key(path) {
            continue;
        }
        let full = root.join(path.as_path());
        let relative = full.strip_prefix(package.manifest_path.parent().unwrap())?;
        if ["tests", "benches", "examples"]
            .iter()
            .any(|d| relative.starts_with(d))
        {
            continue;
        }
        let selected = |line: Option<u32>| {
            filters.is_empty()
                || filters.iter().any(|(target, n)| {
                    (target.as_path() == "." || path.as_path().starts_with(target.as_path()))
                        && (line.is_none() || n.is_none() || *n == line)
                })
        };
        if !selected(None) {
            continue;
        }
        let source = fs::read_to_string(&full)?;
        let mut edits = discover(path, &source)?;
        edits.retain(|edit| selected(Some(edit.line)));
        mutations.extend(edits);
        if mutations.len() >= args.limit as usize {
            break;
        }
    }
    mutations.truncate(args.limit as usize);
    if mutations.is_empty() && (args.execute || !filters.is_empty()) {
        return Err("no supported mutations; check paths and --include-untracked".into());
    }
    let mut baseline_tests = None;
    if args.execute {
        let trial = Trial::new(root, files, args.options.timeout)?;
        let control = trial.run(|_| Ok(()))?;
        control.require_pass("the unmodified workspace")?;
        baseline_tests = Some(control.tests.len());
        for edit in &mut mutations {
            let run = trial.run(|work| {
                let file = work.join(edit.path.as_path());
                let mut text = fs::read_to_string(&file)?;
                let range = edit.offset..edit.offset + edit.original.len();
                if fingerprint(&text) != edit.fingerprint
                    || text.get(range.clone()) != Some(&edit.original)
                {
                    return Err(format!("{} changed during mutation discovery", edit.path).into());
                }
                text.replace_range(range, &edit.replacement);
                fs::write(file, text)?;
                Ok(())
            })?;
            edit.outcome = match run.status {
                Status::Passed if run.tests == control.tests => Outcome::Survived,
                Status::Failed if run.tests == control.tests => Outcome::Killed,
                Status::Timeout => Outcome::Timeout,
                Status::BuildError => Outcome::BuildError,
                _ => Outcome::Inconclusive,
            };
            edit.failed_tests = run.failed;
            edit.elapsed_ms = run.elapsed_ms;
        }
    }
    let report = Report {
        baseline_tests,
        mutations,
    };
    match args.format {
        Format::Json => say!("{}", serde_json::to_string_pretty(&report)?),
        Format::Text => {
            if let Some(n) = baseline_tests {
                say!("Baseline: {n} passing tests");
            } else {
                say!("Preview only. Pass --execute to run tests in disposable copies.");
            }
            for m in &report.mutations {
                say!(
                    "{}:{}:{}  {} -> {}  {:?}  {}",
                    m.path,
                    m.line,
                    m.column,
                    m.original,
                    m.replacement,
                    m.outcome,
                    m.failed_tests.join(", ")
                );
            }
        }
    }
    if report.mutations.iter().any(|m| {
        matches!(
            m.outcome,
            Outcome::Inconclusive | Outcome::Timeout | Outcome::BuildError
        )
    }) {
        return Ok(ExitCode::from(3));
    }
    if args.deny_survivors
        && report
            .mutations
            .iter()
            .any(|m| m.outcome == Outcome::Survived)
    {
        return Ok(ExitCode::from(2));
    }
    Ok(ExitCode::SUCCESS)
}

fn discover(path: &RepoPath, text: &str) -> Result<Vec<Mutation>, Failure> {
    let mut scanner = Scanner {
        path,
        text,
        hash: fingerprint(text),
        edits: vec![],
    };
    let file = crate::source::syntax(text).map_err(|e| format!("{path}: {e}"))?;
    if !test_attributes(&file.attrs) {
        scanner.visit_file(&file);
    }
    scanner.edits.sort_by_key(|edit| edit.offset);
    Ok(scanner.edits)
}

struct Scanner<'a> {
    path: &'a RepoPath,
    text: &'a str,
    hash: String,
    edits: Vec<Mutation>,
}

impl Scanner<'_> {
    fn add(&mut self, span: proc_macro2::Span, replacement: &str) {
        let range = span.byte_range();
        let Some(before) = self.text.get(range.clone()) else {
            return;
        };
        if before.is_empty() {
            return;
        }
        self.edits.push(Mutation {
            path: self.path.clone(),
            line: span.start().line as u32,
            column: span.start().column as u32 + 1,
            offset: range.start,
            original: before.to_owned(),
            replacement: replacement.to_owned(),
            fingerprint: self.hash.clone(),
            outcome: Outcome::Listed,
            failed_tests: vec![],
            elapsed_ms: 0,
        });
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !test_attributes(&item.attrs) {
            visit::visit_item_mod(self, item)
        }
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if !test_attributes(&item.attrs) {
            visit::visit_item_impl(self, item)
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !test_attributes(&item.attrs) {
            self.visit_block(&item.block);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !test_attributes(&item.attrs) {
            self.visit_block(&item.block);
        }
    }
    fn visit_expr_binary(&mut self, expr: &'ast syn::ExprBinary) {
        use syn::BinOp::*;
        let replacement = match expr.op {
            Eq(_) => Some("!="),
            Ne(_) => Some("=="),
            Lt(_) => Some("<="),
            Le(_) => Some("<"),
            Gt(_) => Some(">="),
            Ge(_) => Some(">"),
            And(_) => Some("||"),
            Or(_) => Some("&&"),
            Add(_) => Some("-"),
            Sub(_) => Some("+"),
            Mul(_) => Some("/"),
            Div(_) => Some("*"),
            _ => None,
        };
        if let Some(replacement) = replacement {
            self.add(expr.op.span(), replacement);
        }
        visit::visit_expr_binary(self, expr);
    }
    fn visit_expr_lit(&mut self, expr: &'ast syn::ExprLit) {
        if let syn::Lit::Bool(b) = &expr.lit {
            self.add(b.span(), if b.value { "false" } else { "true" });
        }
    }
    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        // Include loss is observable even for interfaces built from HTML.
        if call.path.is_ident("include_bytes") {
            self.add(call.span(), r#"b"""#);
        }
        for expr in crate::source::macro_arguments(call) {
            self.visit_expr(&expr);
        }
        if call.path.is_ident("include_str") {
            self.add(call.span(), r#""""#);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_shebang_and_nested_arguments_do_not_shift_edit_ranges() {
        let text = "\u{feff}#!/bin/tool\r\nfn main(){assert!(値 > 0);}";
        let edits = discover(&RepoPath::parse("src/main.rs").unwrap(), text).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].original, ">");
        assert_eq!(edits[0].line, 2);
        assert_eq!(edits[0].offset, text.find('>').unwrap());
    }

    #[test]
    fn edit_ranges_are_utf8_safe_and_test_bodies_are_excluded() {
        let source = r#"fn f(値:i32)->bool { 値 >= 0 && true }
const JS:&[u8]=include_bytes!("file");
#[test] fn it_works() { let _ = 0 == 1; }
#[cfg(test)] mod tests {fn helper(){let _=false;}}"#;
        let edits = discover(&RepoPath::parse("src/lib.rs").unwrap(), source).unwrap();
        let pairs: Vec<_> = edits
            .iter()
            .map(|edit| (&*edit.original, &*edit.replacement))
            .collect();
        assert_eq!(
            pairs,
            [
                (">=", ">"),
                ("&&", "||"),
                ("true", "false"),
                (r#"include_bytes!("file")"#, r#"b"""#)
            ]
        );
        for edit in edits {
            let mut text = source.to_owned();
            text.replace_range(
                edit.offset..edit.offset + edit.original.len(),
                &edit.replacement,
            );
            syn::parse_file(&text).unwrap();
        }
    }
}
