//! Cargo input declarations are deliberately limited to package-relative paths.
//! They never replace a check's declared inputs or make an uncovered file disappear.
use crate::{cli::Failure, experiment};
use camino::Utf8Path;
use pion::git::{self, Revision};
use pion::plan::InputRoles;
use pion::workspace::TestTarget;
use pion::{ChangeSet, FileKind, PackageName, RepoPath, WorkspaceGraph};
use quote::ToTokens;
use serde_json::Value;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use syn::visit::Visit;

pub(crate) fn detect(
    graph: &WorkspaceGraph,
    root: &Utf8Path,
    changes: &ChangeSet,
    head: Option<&Revision>,
) -> Result<InputRoles, Failure> {
    let mut roles = declarations(graph, changes);
    if roles.documentation.is_empty() && roles.integrations.is_empty() {
        return Ok(roles);
    }
    // Metadata and the cross-file checks below describe the checkout only.
    if let Some(rev) = head
        && !git::changed_paths(root, rev, None)?.is_empty()
    {
        return Ok(InputRoles::default());
    }
    let Ok(files) = experiment::paths(root, true) else {
        return Ok(InputRoles::default());
    };
    for path in files
        .iter()
        .filter(|p| p.as_path().extension() == Some("rs"))
    {
        let Ok(text) = std::fs::read_to_string(root.join(path.as_path())) else {
            return Ok(InputRoles::default());
        };
        check_consumers(&mut roles, path, &text);
    }
    Ok(roles)
}

fn check_consumers(roles: &mut InputRoles, path: &RepoPath, text: &str) {
    let source = Source {
        path,
        text,
        inputs: OnceCell::new(),
    };
    roles.documentation.retain(|doc| !source.reads(doc));
    roles.integrations.retain(|test, _| {
        if test != path && test.as_path().extension() == Some("rs") && source.shared(test) {
            roles.shared_roots.insert(test.clone());
            return false;
        }
        true
    });
}

type Targets = BTreeMap<(PackageName, RepoPath), TestTarget>;

fn declarations(graph: &WorkspaceGraph, changes: &ChangeSet) -> InputRoles {
    let mut roles = InputRoles::default();
    let targets = graph.test_targets();
    for file in changes.files() {
        let path = &file.path;
        match &file.kind {
            FileKind::RustSource { package } => {
                if let Some(name) = test_root(&targets, package, path) {
                    roles
                        .integrations
                        .insert(path.clone(), BTreeSet::from([name]));
                }
            }
            FileKind::CrateData { package } => {
                if let Some((dir, config)) = graph.input_metadata(package)
                    && let Ok(relative) = path.as_path().strip_prefix(&dir)
                {
                    declare_input(&mut roles, &targets, package, path, relative, config);
                }
            }
            _ => {}
        }
    }
    roles
}

fn declare_input(
    roles: &mut InputRoles,
    targets: &Targets,
    package: &PackageName,
    path: &RepoPath,
    relative: &Utf8Path,
    config: &Value,
) {
    if let Some(list) = config["test-inputs"].get(relative.as_str()) {
        if let Some(names) = configured_targets(targets, package, list) {
            roles.integrations.insert(path.clone(), names);
        }
    } else if declared_doc(config, relative) {
        roles.documentation.insert(path.clone());
    }
}

fn test_root(targets: &Targets, package: &PackageName, path: &RepoPath) -> Option<String> {
    let TestTarget::Integration(name) = targets.get(&(package.clone(), path.clone()))? else {
        return None;
    };
    (valid(name) && path.as_path().parent()?.file_name()? == "tests").then(|| name.clone())
}

fn configured_targets(
    targets: &Targets,
    package: &PackageName,
    list: &Value,
) -> Option<BTreeSet<String>> {
    let names = list
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(String::from))
        .collect::<Option<BTreeSet<_>>>()?;
    let known = |name: &String| {
        valid(name)
            && targets.iter().any(|((owner, _), target)| {
                owner == package && matches!(target,TestTarget::Integration(test) if test == name)
            })
    };
    (!names.is_empty() && names.iter().all(known)).then_some(names)
}

fn declared_doc(config: &Value, relative: &Utf8Path) -> bool {
    relative.extension() == Some("md")
        && config["documentation"].as_array().is_some_and(|docs| {
            docs.iter().any(|s| {
                s.as_str()
                    .and_then(|p| RepoPath::parse(p).ok())
                    .is_some_and(|p| relative.starts_with(p.as_path()))
            })
        })
}

// Keep names literal in Cargo arguments and nextest filtersets.
fn valid(target: &str) -> bool {
    !target.is_empty()
        && !target.starts_with('-')
        && target
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

// A large change can touch many documents and test roots. Parse each
// potential consumer at most once, even when it refers to several inputs.
struct Source<'a> {
    path: &'a RepoPath,
    text: &'a str,
    inputs: OnceCell<Option<Inputs>>,
}

impl Source<'_> {
    fn inputs(&self) -> Option<&Inputs> {
        self.inputs
            .get_or_init(|| {
                let file = crate::source::syntax(self.text).ok()?;
                let mut inputs = Inputs::default();
                inputs.visit_file(&file);
                Some(inputs)
            })
            .as_ref()
    }

    fn shared(&self, test: &RepoPath) -> bool {
        let Some(stem) = test.as_path().file_stem() else {
            return true;
        };
        // Explicit paths and includes can cross directory boundaries.
        self.reads(test)
            || (self.path.as_path().parent() == test.as_path().parent()
                && self.text.contains(stem)
                && self.inputs().is_none_or(|i| i.modules.contains(stem)))
    }

    fn reads(&self, input: &RepoPath) -> bool {
        let Some(name) = input.file_name() else {
            return true;
        };
        if self.path.file_name() == Some("build.rs") && self.build_dependency(input, name) {
            return true;
        }
        if !self.text.contains(name) && !self.text.contains("concat") {
            return false;
        }
        self.inputs()
            .is_none_or(|i| i.references.iter().any(|s| s.contains(name)))
    }

    fn build_dependency(&self, input: &RepoPath, name: &str) -> bool {
        self.text.contains(name)
            || input
                .as_path()
                .ancestors()
                .skip(1)
                .filter_map(Utf8Path::file_name)
                .any(|dir| self.text.contains(&format!("rerun-if-changed={dir}")))
    }
}

#[derive(Default)]
struct Inputs {
    references: Vec<String>,
    modules: BTreeSet<String>,
}

// Assertions often compare a displayed file name or JSON value. Descend
// into their expressions so a nested include or file read still counts,
// while a literal used only as expected data does not.
fn expressions(
    item: &syn::Macro,
) -> Option<syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>> {
    let name = item.path.segments.last()?.ident.to_string();
    if !matches!(
        name.as_str(),
        "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "json"
    ) {
        return None;
    }
    item.parse_body_with(syn::punctuated::Punctuated::parse_terminated)
        .ok()
}

impl<'ast> Visit<'ast> for Inputs {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if item.content.is_none() {
            self.modules.insert(item.ident.to_string());
        }
        syn::visit::visit_item_mod(self, item);
    }

    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        if let Some(args) = expressions(item) {
            for arg in &args {
                self.visit_expr(arg);
            }
            return;
        }
        self.references.push(item.tokens.to_string());
        if let Some(value) =
            crate::source::first_argument(item).and_then(|e| crate::source::text_value(&e))
        {
            self.references.push(value);
        }
    }

    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if attr.path().is_ident("path") {
            self.references.push(attr.to_token_stream().to_string());
        }
        syn::visit::visit_attribute(self, attr);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if matches!(
            call.method.to_string().as_str(),
            "read"
                | "read_to_string"
                | "open"
                | "exists"
                | "try_exists"
                | "is_file"
                | "metadata"
                | "canonicalize"
        ) {
            self.references.push(call.to_token_stream().to_string());
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func
            && path.path.segments.last().is_some_and(|s| {
                matches!(
                    s.ident.to_string().as_str(),
                    "read" | "read_to_string" | "open" | "include"
                )
            })
        {
            self.references
                .push(call.args.to_token_stream().to_string());
        }
        syn::visit::visit_expr_call(self, call);
    }
}
