//! Attribute a header only when the affected bodies can all be located.
//! A missing consumer, a removal or an ambiguous scope keeps the ordinary fallback.
use crate::cli::Failure;
use pion::git::ChangedLine;
use pion::plan::{Scope, ScopeKind, Scopes};
use pion::{ReferenceGraph, RepoPath, SymbolId};
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use syn::{Item, UseTree, Visibility, spanned::Spanned};

type Ids = BTreeSet<SymbolId>;

fn candidate(line: &ChangedLine) -> bool {
    line.gap_to.is_none()
        && line.text.as_deref().is_some_and(|s| {
            let s = s.trim();
            !s.is_empty() && !s.starts_with("//")
        })
}

pub(super) fn resolve(
    graph: &ReferenceGraph,
    lines: &BTreeMap<RepoPath, Vec<ChangedLine>>,
    read: impl Fn(&RepoPath) -> Option<String>,
    previous: impl Fn(&RepoPath) -> Result<Option<String>, Failure>,
) -> Result<Scopes, Failure> {
    let mut scopes = Scopes::new();
    for (path, changes) in lines {
        if !graph.has_file(path) || path.as_path().extension() != Some("rs") {
            continue;
        }
        let candidates: BTreeSet<u32> = changes
            .iter()
            .filter(|c| candidate(c) && graph.definitions_at_line(path, c.line).is_empty())
            .map(|c| c.line + 1)
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let Some(current) = read(path).and_then(|text| crate::source::syntax(&text).ok()) else {
            continue;
        };
        let Some(before) = previous(path)?.and_then(|text| crate::source::syntax(&text).ok())
        else {
            continue;
        };
        let context = Context {
            graph,
            path,
            read: &read,
        };
        for line in candidates {
            if let Some(scope) = context.resolve(&current.items, &before.items, line) {
                scopes.entry(path.clone()).or_default().insert(line, scope);
            }
        }
    }
    Ok(scopes)
}

struct Context<'a> {
    graph: &'a ReferenceGraph,
    path: &'a RepoPath,
    read: &'a dyn Fn(&RepoPath) -> Option<String>,
}

fn spans(item: &impl Spanned, line: u32) -> bool {
    let span = item.span();
    (span.start().line..=span.end().line).contains(&(line as usize))
}

impl Context<'_> {
    fn resolve(&self, items: &[Item], old: &[Item], line: u32) -> Option<Scope> {
        let mut matches = items.iter().filter(|item| spans(*item, line));
        let item = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        match item {
            Item::Use(import) => self.import(import, items, old),
            Item::Impl(block) => self.implementation(block, items, old, line),
            Item::Mod(module) => self.module(module, items, old, line),
            _ => None,
        }
    }

    fn import(&self, import: &syn::ItemUse, items: &[Item], old: &[Item]) -> Option<Scope> {
        let names = bindings(import)?;
        // A replacement hunk may remove a binding or a whole declaration.
        // The head index alone has no records of its previous consumers.
        if !imports(old)?.is_subset(&imports(items)?)
            || !preserved(items, old, |item| matches!(item, Item::Use(_)))
        {
            return None;
        }
        let mut ids = Ids::new();
        for item in items {
            if !matches!(item,Item::Use(u) if std::ptr::eq(u,import)) {
                self.collect_item(item, Some(&names), &mut ids)?;
            }
        }
        scope(ScopeKind::Import, ids)
    }

    fn implementation(
        &self,
        block: &syn::ItemImpl,
        items: &[Item],
        old: &[Item],
        line: u32,
    ) -> Option<Scope> {
        if !is_impl_header(block, line) {
            return None;
        }
        // Changing the implementing type or trait can remove dispatch paths.
        let prior = corresponding_impl(block, old)?;
        if !prior.attrs.is_empty() || method_names(prior)? != method_names(block)? {
            return None;
        }
        if !preserved(
            items,
            old,
            |item| matches!(item,Item::Impl(b) if identity(b)==identity(block)),
        ) {
            return None;
        }
        let mut ids = Ids::new();
        self.methods(block, None, &mut ids)?;
        scope(ScopeKind::Impl, ids)
    }

    fn module(
        &self,
        module: &syn::ItemMod,
        items: &[Item],
        old: &[Item],
        line: u32,
    ) -> Option<Scope> {
        if !private_module(module)
            || !preserved(
                items,
                old,
                |item| matches!(item,Item::Mod(m) if m.ident==module.ident),
            )
        {
            return None;
        }
        let mut prior = old.iter().filter_map(|i| match i {
            Item::Mod(m) if m.ident == module.ident => Some(m),
            _ => None,
        });
        let previous = prior.next();
        if prior.next().is_some() || previous.is_some_and(|m| !compatible_module(m, module)) {
            return None;
        }
        match &module.content {
            Some((brace, body)) => self.inline_module(previous, *brace, body, line),
            None => {
                let mut ids = Ids::new();
                self.external_module(module, &mut ids)?;
                scope(ScopeKind::Module, ids)
            }
        }
    }

    fn inline_module(
        &self,
        previous: Option<&syn::ItemMod>,
        brace: syn::token::Brace,
        body: &[Item],
        line: u32,
    ) -> Option<Scope> {
        let old = previous.and_then(|m| m.content.as_ref().map(|(_, b)| b.as_slice()));
        if line as usize > brace.span.open().start().line
            && (line as usize) < brace.span.close().start().line
        {
            return self.resolve(body, old?, line);
        }
        if old.is_some_and(|prior| !preserved(body, prior, |_| false)) {
            return None;
        }
        let mut ids = Ids::new();
        self.collect(body, None, &mut ids)?;
        scope(ScopeKind::Module, ids)
    }

    fn external_module(&self, module: &syn::ItemMod, result: &mut Ids) -> Option<()> {
        let file = self.path.as_path();
        let mut dir = file.parent()?.to_owned();
        if !matches!(file.file_name()?, "lib.rs" | "main.rs" | "mod.rs") {
            dir.push(file.file_stem()?);
        }
        let name = &module.ident;
        let mut candidates = [format!("{name}.rs"), format!("{name}/mod.rs")]
            .into_iter()
            .filter_map(|p| RepoPath::parse(dir.join(p).as_str()).ok())
            .filter(|p| self.graph.has_file(p));
        let path = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        let source = crate::source::syntax(&(self.read)(&path)?).ok()?;
        Context {
            path: &path,
            graph: self.graph,
            read: self.read,
        }
        .collect(&source.items, None, result)
    }

    fn collect(
        &self,
        items: &[Item],
        names: Option<&BTreeSet<String>>,
        result: &mut Ids,
    ) -> Option<()> {
        for item in items {
            self.collect_item(item, names, result)?;
        }
        Some(())
    }

    fn collect_item(
        &self,
        item: &Item,
        names: Option<&BTreeSet<String>>,
        result: &mut Ids,
    ) -> Option<()> {
        match item {
            Item::Use(other) => independent_import(other, names),
            Item::Fn(f) => self.function(&f.sig, f, names, result),
            Item::Impl(b) => self.methods(b, names, result),
            // Resolving external children can depend on a parent's imports.
            Item::Mod(m) => self.collect(&m.content.as_ref()?.1, names, result),
            Item::Macro(_) | Item::Verbatim(_) => None,
            _ => names
                .filter(|n| !mentions(item.to_token_stream(), n))
                .map(|_| ()),
        }
    }

    fn methods(
        &self,
        block: &syn::ItemImpl,
        names: Option<&BTreeSet<String>>,
        result: &mut Ids,
    ) -> Option<()> {
        let header = names.is_some_and(|n| {
            mentions(block.self_ty.to_token_stream(), n)
                || mentions(block.generics.to_token_stream(), n)
                || block
                    .trait_
                    .as_ref()
                    .is_some_and(|(_, path, _)| mentions(path.to_token_stream(), n))
        });
        for item in &block.items {
            let syn::ImplItem::Fn(f) = item else {
                return None;
            };
            self.function(&f.sig, f, if header { None } else { names }, result)?;
        }
        Some(())
    }

    fn function(
        &self,
        sig: &syn::Signature,
        item: &impl ToTokens,
        names: Option<&BTreeSet<String>>,
        result: &mut Ids,
    ) -> Option<()> {
        if names.is_some_and(|names| !mentions(item.to_token_stream(), names)) {
            return Some(());
        }
        let ids = self
            .graph
            .definitions_at_line(self.path, sig.ident.span().start().line as u32 - 1);
        if ids.is_empty() {
            return None;
        }
        result.extend(ids.into_iter().cloned());
        Some(())
    }
}

fn scope(kind: ScopeKind, definitions: Ids) -> Option<Scope> {
    (!definitions.is_empty()).then_some(Scope { kind, definitions })
}

fn is_impl_header(block: &syn::ItemImpl, line: u32) -> bool {
    block.attrs.is_empty() && line as usize <= block.brace_token.span.open().start().line
}

fn compatible_module(before: &syn::ItemMod, after: &syn::ItemMod) -> bool {
    private_module(before) && before.content.is_some() == after.content.is_some()
}

fn private_module(module: &syn::ItemMod) -> bool {
    module.attrs.is_empty() && matches!(module.vis, Visibility::Inherited)
}

// Account for other declarations removed in the same hunk. Ordinary function
// bodies can also change; the regular line-based pass attributes those edits.
fn preserved(items: &[Item], old: &[Item], changing: impl Fn(&Item) -> bool) -> bool {
    let signature = |item: &Item| match item {
        Item::Fn(f) => f.sig.to_token_stream().to_string(),
        _ => item.to_token_stream().to_string(),
    };
    let current: BTreeSet<_> = items
        .iter()
        .filter(|i| !changing(i))
        .map(signature)
        .collect();
    old.iter()
        .all(|i| changing(i) || current.contains(&signature(i)))
}

fn identity(block: &syn::ItemImpl) -> (String, Option<String>) {
    (
        block.self_ty.to_token_stream().to_string(),
        block
            .trait_
            .as_ref()
            .map(|(_, p, _)| p.to_token_stream().to_string()),
    )
}

fn corresponding_impl<'a>(block: &syn::ItemImpl, old: &'a [Item]) -> Option<&'a syn::ItemImpl> {
    let mut prior = old.iter().filter_map(|item| match item {
        Item::Impl(b) if identity(b) == identity(block) => Some(b),
        _ => None,
    });
    let first = prior.next()?;
    prior.next().is_none().then_some(first)
}

fn method_names(block: &syn::ItemImpl) -> Option<BTreeSet<String>> {
    block
        .items
        .iter()
        .map(|item| match item {
            syn::ImplItem::Fn(f) => Some(f.sig.ident.to_string()),
            _ => None,
        })
        .collect()
}

fn imports(items: &[Item]) -> Option<BTreeSet<String>> {
    let mut all = BTreeSet::new();
    for item in items {
        if let Item::Use(u) = item {
            all.extend(bindings(u)?);
        }
    }
    Some(all)
}

fn bindings(import: &syn::ItemUse) -> Option<BTreeSet<String>> {
    fn collect(tree: &UseTree, names: &mut BTreeSet<String>) -> Option<()> {
        match tree {
            UseTree::Path(p) => collect(&p.tree, names)?,
            UseTree::Group(g) => {
                for child in &g.items {
                    collect(child, names)?;
                }
            }
            UseTree::Name(n) => {
                names.insert(n.ident.to_string());
            }
            UseTree::Rename(r) => {
                names.insert(r.rename.to_string());
            }
            _ => return None,
        }
        Some(())
    }
    if !import.attrs.is_empty() || !matches!(import.vis, Visibility::Inherited) {
        return None;
    }
    let mut names = BTreeSet::new();
    collect(&import.tree, &mut names)?;
    (!names.contains("_") && !names.contains("self")).then_some(names)
}

// An import can be forwarded under a different name, including in a child
// module. Avoid narrowing if that changes the set of names to look for.
fn independent_import(other: &syn::ItemUse, names: Option<&BTreeSet<String>>) -> Option<()> {
    bindings(other)?;
    if names.is_some_and(|n| references(other.tree.to_token_stream(), n, false)) {
        return None;
    }
    Some(())
}

// A trait can be used through both value.method() and Type::method().

fn mentions(tokens: TokenStream, names: &BTreeSet<String>) -> bool {
    references(tokens, names, true)
}

fn references(tokens: TokenStream, names: &BTreeSet<String>, implicit: bool) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => names.contains(&ident.to_string()),
        TokenTree::Group(group) => references(group.stream(), names, implicit),
        TokenTree::Punct(p) if implicit => {
            p.as_char() == '.' || (p.as_char() == ':' && p.spacing() == proc_macro2::Spacing::Joint)
        }
        _ => false,
    })
}
