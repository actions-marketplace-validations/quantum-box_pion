//! Source-level observations that a Rust symbol index cannot supply.
use std::collections::BTreeMap;

use camino::{Utf8Component, Utf8Path};
use pion::RepoPath;
use pion::symbols::insights::Site;
use serde::Serialize;
use syn::parse::{ParseStream, Parser};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{BinOp, Expr, ExprLit, Lit, LitStr, Macro, Token};

use crate::catalog::Package;
mod arguments;
pub use arguments::macro_arguments;
pub mod facts;

#[derive(Debug, Default)]
pub struct Source {
    pub routines: Vec<Routine>,
    pub inputs: Vec<Input>,
    /// Explicit std::process::Command constructors in test code.
    pub commands: Vec<std::ops::Range<usize>>,
}

impl Source {
    /// syn reports character columns. Align with the producer of the reference
    /// records before using a precise position to join a field and its definition.
    pub fn align_fields(mut self, text: &str, byte_columns: bool) -> Self {
        if byte_columns && !text.is_ascii() {
            let lines: Vec<_> = text.lines().collect();
            for field in self.routines.iter_mut().flat_map(|r| &mut r.facts.accesses) {
                if let Some(line) = lines.get(field.at.line as usize) {
                    field.at.column = line
                        .char_indices()
                        .nth(field.at.column as usize)
                        .map_or(line.len(), |(offset, _)| offset)
                        as u32;
                }
            }
        }
        self
    }
}

#[derive(Debug)]
pub struct Routine {
    pub facts: facts::Facts,
    /// Byte offsets inside the two braces, excluding the signature and neighbours.
    pub body: std::ops::Range<usize>,
    pub declaration: std::ops::Range<usize>,
    pub line: u32,
    pub start: u32,
    pub end: u32,
    pub name: String,
    pub complexity: usize,
    pub test_code: bool,
    pub test: bool,
    /// Insertion point after the opening brace of a synchronous function.
    pub probe: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Input {
    pub site: Site,
    pub kind: &'static str,
    pub name: String,
    /// Only statically resolved, workspace-relative paths get a link.
    pub target: Option<RepoPath>,
    pub owner_line: Option<u32>,
}

/// Resolve a literal path without opening the file or escaping the workspace.
pub fn resolve(base: &Utf8Path, raw: &str) -> Option<RepoPath> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let mut result = base.to_owned();
    for part in Utf8Path::new(raw).components() {
        match part {
            Utf8Component::Normal(name) => result.push(name),
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir if result.pop() => {}
            _ => return None,
        }
    }
    RepoPath::parse(result.as_str()).ok()
}

/// syn strips a BOM or shebang, which would shift byte offsets for edits.
/// Replace just that prefix with spaces while preserving the original lines.
pub fn syntax(text: &str) -> syn::Result<syn::File> {
    let file = syn::parse_file(text)?;
    let prefix = text.len() - text.trim_start_matches('\u{feff}').len()
        + file.shebang.as_ref().map_or(0, String::len);
    if prefix == 0 {
        return Ok(file);
    }
    syn::parse_str(&format!("{}{}", " ".repeat(prefix), &text[prefix..]))
}

pub fn parse(
    path: &RepoPath,
    text: &str,
    package: &Package,
    root: &Utf8Path,
) -> syn::Result<Source> {
    let dir = package
        .manifest_path
        .parent()
        .unwrap()
        .strip_prefix(root)
        .unwrap_or(Utf8Path::new(""));
    let binaries = package
        .targets
        .iter()
        .filter_map(|t| {
            if !t.kind.iter().any(|kind| kind == "bin") {
                return None;
            }
            Some((
                t.name.as_str(),
                RepoPath::parse(t.src_path.strip_prefix(root).ok()?.as_str()).ok()?,
            ))
        })
        .collect();
    let file = syntax(text)?;
    let mut visitor = Reader {
        imports_command: file.items.iter().any(uses_command),
        path,
        dir,
        binaries,
        result: Source::default(),
        current: None,
        test_code: path
            .as_path()
            .strip_prefix(dir)
            .is_ok_and(|p| p.starts_with("tests") || p.starts_with("benches")),
    };
    visitor.test_code |= test_attributes(&file.attrs);
    visitor.visit_file(&file);
    Ok(visitor.result)
}

fn imports(tree: &syn::UseTree, parts: &[&str]) -> bool {
    match tree {
        syn::UseTree::Path(p) if parts.first().is_some_and(|s| p.ident == s) => {
            imports(&p.tree, &parts[1..])
        }
        syn::UseTree::Name(n) => parts.len() == 1 && n.ident == parts[0],
        syn::UseTree::Group(g) => g.items.iter().any(|t| imports(t, parts)),
        _ => false,
    }
}

fn uses_command(item: &syn::Item) -> bool {
    matches!(item, syn::Item::Use(u) if imports(&u.tree, &["std", "process", "Command"]))
}

struct Reader<'a> {
    imports_command: bool,
    path: &'a RepoPath,
    dir: &'a Utf8Path,
    binaries: BTreeMap<&'a str, RepoPath>,
    result: Source,
    current: Option<usize>,
    test_code: bool,
}

pub fn test_attributes(attrs: &[syn::Attribute]) -> bool {
    is_test(attrs)
        || attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Meta>().is_ok_and(|m| only_in_test(&m))
        })
}

fn only_in_test(meta: &syn::Meta) -> bool {
    if meta.path().is_ident("test") {
        return true;
    }
    let syn::Meta::List(list) = meta else {
        return false;
    };
    let Ok(conditions) =
        list.parse_args_with(syn::punctuated::Punctuated::<syn::Meta, Token![,]>::parse_terminated)
    else {
        return false;
    };
    list.path.is_ident("all") && conditions.iter().any(only_in_test)
        || list.path.is_ident("any")
            && !conditions.is_empty()
            && conditions.iter().all(only_in_test)
}

fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().segments.last().is_some_and(|s| {
            matches!(
                s.ident.to_string().as_str(),
                "test" | "rstest" | "test_case" | "bench"
            )
        })
    })
}

impl Reader<'_> {
    fn record_command(&mut self, call: &syn::ExprCall) {
        if self.test_code
            && let Expr::Path(function) = &*call.func
        {
            let segments = &function.path.segments;
            let is = |parts: &[&str]| {
                segments.len() == parts.len()
                    && segments.iter().zip(parts).all(|(s, name)| s.ident == *name)
            };
            if is(&["std", "process", "Command", "new"])
                || self.imports_command && is(&["Command", "new"])
            {
                self.result.commands.push(call.span().byte_range());
            }
        }
    }
    fn routine(
        &mut self,
        attrs: &[syn::Attribute],
        vis: Option<&syn::Visibility>,
        sig: &syn::Signature,
        block: &syn::Block,
    ) {
        let outer = self.current;
        let old_test = self.test_code;
        self.test_code |= test_attributes(attrs);
        self.current = Some(self.result.routines.len());
        self.result.routines.push(Routine {
            facts: facts::Facts::new(vis, sig, block),
            declaration: sig.span().byte_range().start
                ..block.brace_token.span.close().byte_range().end,
            body: block.brace_token.span.open().byte_range().end
                ..block.brace_token.span.close().byte_range().start,
            name: sig.ident.to_string(),
            start: attrs
                .first()
                .map(|attr| attr.span())
                .unwrap_or_else(|| sig.span())
                .start()
                .line as u32,
            line: sig.ident.span().start().line as u32,
            end: block.span().end().line as u32,
            complexity: 1,
            test_code: self.test_code,
            test: is_test(attrs),
            probe: (sig.asyncness.is_none()
                && sig.constness.is_none()
                && sig.abi.is_none()
                && sig.unsafety.is_none()
                && !attrs.iter().any(|a| {
                    matches!(a.style, syn::AttrStyle::Inner(_))
                        || a.path().is_ident("naked")
                        || a.path().is_ident("panic_handler")
                }))
            .then(|| block.brace_token.span.open().byte_range().end),
        });
        self.visit_block(block);
        self.current = outer;
        self.test_code = old_test;
    }

    fn record(&mut self, line: u32, kind: &'static str, name: String, target: Option<RepoPath>) {
        self.result.inputs.push(Input {
            site: Site {
                path: self.path.clone(),
                line,
            },
            kind,
            name,
            target,
            owner_line: self.current.map(|i| self.result.routines[i].line),
        });
    }

    fn binary(&mut self, line: u32, name: &str) {
        self.record(
            line,
            "binary",
            name.to_owned(),
            self.binaries.get(name).cloned(),
        );
    }

    fn read_macro(&mut self, call: &Macro) {
        let name = call.path.segments.last().unwrap().ident.to_string();
        let line = call.path.span().start().line as u32;
        let literal = || first_argument(call).and_then(|arg| text_value(&arg));
        let (kind, base) = match name.as_str() {
            "include_str" | "include_bytes" | "include" => {
                ("include", self.path.as_path().parent().unwrap())
            }
            "query_file"
            | "query_file_as"
            | "query_file_unchecked"
            | "query_file_as_unchecked"
            | "query_file_scalar"
            | "query_file_scalar_unchecked"
                if call
                    .path
                    .segments
                    .first()
                    .is_some_and(|s| s.ident == "sqlx") =>
            {
                ("sql", self.dir)
            }
            "env" | "option_env" => {
                if let Some(key) = literal() {
                    if let Some(binary) = key.strip_prefix("CARGO_BIN_EXE_") {
                        self.binary(line, binary);
                    } else {
                        // Record the variable name only. Never read its value.
                        self.record(line, "environment", key, None);
                    }
                }
                return;
            }
            "cargo_bin"
                if call
                    .path
                    .segments
                    .first()
                    .is_some_and(|s| s.ident == "assert_cmd") =>
            {
                if let Some(name) = literal() {
                    self.binary(line, &name);
                }
                return;
            }
            "println" if self.path.file_name() == Some("build.rs") => {
                if let Some(path) = literal().as_deref().and_then(|s| {
                    s.strip_prefix("cargo:rerun-if-changed=")
                        .or_else(|| s.strip_prefix("cargo::rerun-if-changed="))
                }) {
                    let target = (!path.contains('{'))
                        .then(|| resolve(self.dir, path))
                        .flatten();
                    self.record(line, "build", path.into(), target);
                }
                return;
            }
            _ => return,
        };
        let Some(raw) = literal() else {
            self.record(line, kind, format!("{name}!"), None);
            return;
        };
        let (dir, relative) = raw
            .strip_prefix("$CARGO_MANIFEST_DIR/")
            .map_or((base, raw.as_str()), |v| (self.dir, v));
        self.record(line, kind, raw.clone(), resolve(dir, relative));
    }
}

pub(crate) fn first_argument(call: &Macro) -> Option<Expr> {
    let parse = |tokens: ParseStream<'_>| {
        if call
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident.to_string().starts_with("query_file_as"))
        {
            tokens.parse::<syn::Type>()?;
            tokens.parse::<Token![,]>()?;
        }
        let expression = tokens.parse::<Expr>()?;
        tokens.parse::<proc_macro2::TokenStream>()?;
        Ok(expression)
    };
    parse.parse2(call.tokens.clone()).ok()
}

pub(crate) fn text_value(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Str(value),
            ..
        }) => Some(value.value()),
        Expr::Macro(m) if m.mac.path.is_ident("concat") => {
            let args = m
                .mac
                .parse_body_with(syn::punctuated::Punctuated::<Expr, Token![,]>::parse_terminated)
                .ok()?;
            args.iter().map(text_value).collect()
        }
        Expr::Macro(m)
            if m.mac.path.is_ident("env")
                && m.mac
                    .parse_body::<LitStr>()
                    .is_ok_and(|s| s.value() == "CARGO_MANIFEST_DIR") =>
        {
            Some("$CARGO_MANIFEST_DIR".into())
        }
        _ => None,
    }
}

impl<'ast> Visit<'ast> for Reader<'_> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let was = self.test_code;
        let outer_command = self.imports_command;
        self.test_code |= test_attributes(&item.attrs);
        // Imports in the parent module do not automatically enter a module.
        self.imports_command = item
            .content
            .as_ref()
            .is_some_and(|(_, items)| items.iter().any(uses_command));
        visit::visit_item_mod(self, item);
        self.test_code = was;
        self.imports_command = outer_command;
    }
    fn visit_block(&mut self, block: &'ast syn::Block) {
        let outer_command = self.imports_command;
        self.imports_command |= block
            .stmts
            .iter()
            .any(|s| matches!(s, syn::Stmt::Item(item) if uses_command(item)));
        visit::visit_block(self, block);
        self.imports_command = outer_command;
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let was = self.test_code;
        self.test_code |= test_attributes(&item.attrs);
        visit::visit_item_impl(self, item);
        self.test_code = was;
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.routine(&item.attrs, Some(&item.vis), &item.sig, &item.block);
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.routine(&item.attrs, Some(&item.vis), &item.sig, &item.block);
    }
    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.routine(&item.attrs, None, &item.sig, block);
        }
    }
    fn visit_macro(&mut self, call: &'ast Macro) {
        self.read_macro(call);
        for expr in macro_arguments(call) {
            self.visit_expr(&expr);
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.record_command(call);
        if let Expr::Path(function) = &*call.func
            && let Some(raw) = call.args.first().and_then(text_value)
        {
            let path = function
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::");
            let line = function.span().start().line as u32;
            match path.as_str() {
                "assert_cmd::Command::cargo_bin"
                | "assert_cmd::cargo::cargo_bin"
                | "Command::cargo_bin" => self.binary(line, &raw),
                "std::env::var" | "std::env::var_os" | "env::var" | "env::var_os" => {
                    if let Some(name) = raw.strip_prefix("CARGO_BIN_EXE_") {
                        self.binary(line, name);
                    } else {
                        self.record(line, "environment", raw, None);
                    }
                }
                "std::fs::read"
                | "std::fs::read_to_string"
                | "std::fs::File::open"
                | "fs::read"
                | "fs::read_to_string"
                | "fs::File::open" => {
                    // A plain relative path depends on the process working
                    // directory. Only resolve manifest-relative expressions.
                    let target = raw
                        .strip_prefix("$CARGO_MANIFEST_DIR/")
                        .and_then(|p| resolve(self.dir, p));
                    self.record(line, "file", raw, target);
                }
                "std::fs::write" | "std::fs::File::create" | "fs::write" | "fs::File::create" => {
                    let target = raw
                        .strip_prefix("$CARGO_MANIFEST_DIR/")
                        .and_then(|p| resolve(self.dir, p));
                    self.record(line, "file_write", raw, target);
                }
                _ => {}
            }
        }
        visit::visit_expr_call(self, call);
    }
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let Some(i) = self.current {
            self.result.routines[i].complexity += match expr {
                Expr::If(_) | Expr::While(_) | Expr::ForLoop(_) | Expr::Loop(_) | Expr::Try(_) => 1,
                Expr::Match(m) => {
                    m.arms.len().saturating_sub(1)
                        + m.arms.iter().filter(|a| a.guard.is_some()).count()
                }
                Expr::Binary(op) if matches!(op.op, BinOp::And(_) | BinOp::Or(_)) => 1,
                _ => 0,
            };
        }
        visit::visit_expr(self, expr);
    }
}

pub fn match_routine<'a>(items: &'a [Routine], line: u32, name: &str) -> Option<&'a Routine> {
    let bare = name
        .rsplit("::")
        .next()?
        .trim_end_matches("()")
        .trim_start_matches("r#");
    let mut candidates = items
        .iter()
        .filter(|r| r.start <= line && line <= r.line && r.name.trim_start_matches("r#") == bare);
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str, text: &str) -> Source {
        let pkg: Package = serde_json::from_value(serde_json::json!({
            "id":"p","name":"app","manifest_path":"/work/app/Cargo.toml","dependencies":[],
            "targets":[{"name":"tool","kind":["bin"],"src_path":"/work/app/src/bin/tool.rs"}]
        }))
        .unwrap();
        parse(
            &RepoPath::parse(path).unwrap(),
            text,
            &pkg,
            Utf8Path::new("/work"),
        )
        .unwrap()
    }

    #[test]
    fn command_imports_are_scoped_to_their_module_or_block() {
        let code = r#"
#[cfg(test)] mod helpers {
    use std::process::{Output, Command};
    fn invoke() { Command::new("one"); }
}
#[test] fn invokes() {
    { use std::process::Command; Command::new("two"); }
    Command::new("unrelated");
    std::process::Command::new("three");
}
fn outside_tests() { std::process::Command::new("other"); }
"#;
        let parsed = read("app/src/lib.rs", code);
        assert_eq!(
            parsed
                .commands
                .iter()
                .map(|range| &code[range.clone()])
                .collect::<Vec<_>>(),
            [
                r#"Command::new("one")"#,
                r#"Command::new("two")"#,
                r#"std::process::Command::new("three")"#
            ]
        );
    }

    #[test]
    fn resolves_package_inputs_without_assuming_an_execution_directory() {
        let parsed = read(
            "app/src/lib.rs",
            r#"
fn run() {
    let query=sqlx::query_file_as!(Row, "queries/report.sql", id);
    println!("{}", include_str!("../page.html"));
    call(env!("CARGO_BIN_EXE_tool"));
    let _=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/config/app.toml"));
    let _=include_bytes!(concat!(env!("OUT_DIR"),"/generated"));
    let _=include_str!("../../../escape");
    let _=std::fs::read_to_string("local.json");
    let _=std::env::var("HOME");
    let _=assert_cmd::cargo::cargo_bin!("tool");
    quote!(include_str!("not-used"));
}"#,
        );
        let items = parsed
            .inputs
            .iter()
            .map(|i| (i.kind, i.target.as_ref().map(|p| p.as_path().as_str())))
            .collect::<Vec<_>>();
        assert_eq!(
            items,
            [
                ("sql", Some("app/queries/report.sql")),
                ("include", Some("app/page.html")),
                ("binary", Some("app/src/bin/tool.rs")),
                ("include", Some("app/config/app.toml")),
                ("include", None),
                ("include", None),
                ("file", None),
                ("environment", None),
                ("binary", Some("app/src/bin/tool.rs"))
            ]
        );
        assert_eq!(parsed.inputs[7].name, "HOME");
        assert!(parsed.inputs.iter().all(|i| i.owner_line == Some(2)));
        let build = read(
            "app/build.rs",
            r#"fn main(){println!("cargo::rerun-if-changed=assets/view.html");}"#,
        );
        assert_eq!(
            build.inputs[0].target.as_ref().unwrap().as_path(),
            "app/assets/view.html"
        );
    }

    #[test]
    fn branch_complexity_and_test_context_are_local_to_each_routine() {
        let parsed = read(
            "app/src/lib.rs",
            r#"
fn run(ok:bool){
    if ok && ready() { execute()?; }
    fn nested() { while running() {} }
}
#[cfg(all(test,feature="foo"))] mod tests { fn helper(){} }
#[cfg(not(test))] async fn prod(){}
const fn fixed(){}
"#,
        );
        let rows = parsed
            .routines
            .iter()
            .map(|r| (&*r.name, r.complexity, r.test_code, r.probe.is_some()))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("run", 4, false, true),
                ("nested", 2, false, true),
                ("helper", 1, true, true),
                ("prod", 1, false, false),
                ("fixed", 1, false, false)
            ]
        );
        assert!(match_routine(&parsed.routines, 2, "app::run()").is_some());
        assert!(match_routine(&parsed.routines, 4, "app::run()").is_none());
    }
}
