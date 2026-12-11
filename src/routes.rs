//! Which handler serves which HTTP route.
//!
//! Routes are read from source text in the shape axum uses:
//!
//! ```text
//! .route("/v1/items/:id", get(show_item).put(update_item))
//! ```
//!
//! The path comes from a string literal or an indexed local constant
//! initialized with one. The handler is the first function mentioned after
//! each method name. A path expression that cannot be resolved is left out,
//! and requests that match no known route are reported as untraced.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use syn::visit::{self, Visit};

use crate::change::RepoPath;
use crate::scip::Position;
use crate::symbols::{ReferenceGraph, SymbolId};

/// The method-router functions of axum's `routing` module.
const METHODS: [&str; 8] = [
    "get", "post", "put", "patch", "delete", "head", "options", "any",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Literal(String),
    /// A path parameter in a route, or a template in a request.
    Any,
}

/// A path split into segments, for routes and for requests alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPattern(Vec<Segment>);

impl PathPattern {
    /// A route path as axum writes it: `:id`, `{id}` and `*rest` are
    /// parameters.
    pub fn route(path: &str) -> Self {
        Self::split(path, |segment| {
            segment.starts_with(':') || segment.starts_with('{') || segment.starts_with('*')
        })
    }

    /// A request URL from a scenario. The scheme, host and query are dropped,
    /// and a segment with a `{{template}}` matches anything.
    pub fn request(url: &str) -> Self {
        Self::split(request_path(url), |segment| segment.contains("{{"))
    }

    fn split(path: &str, is_any: impl Fn(&str) -> bool) -> Self {
        let segments = path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(|segment| {
                if is_any(segment) {
                    Segment::Any
                } else {
                    Segment::Literal(segment.to_owned())
                }
            })
            .collect();
        Self(segments)
    }

    /// Whether a request for `self` can reach the route `route`.
    ///
    /// A router can be nested under a prefix that the route's own literal
    /// does not show, so the route only has to match the end of the request.
    fn reaches(&self, route: &Self) -> bool {
        if route.0.is_empty() || route.0.len() > self.0.len() {
            return false;
        }
        let tail = &self.0[self.0.len() - route.0.len()..];
        tail.iter().zip(&route.0).all(|pair| match pair {
            (Segment::Literal(request), Segment::Literal(route)) => request == route,
            _ => true,
        })
    }
}

pub(crate) fn request_path(url: &str) -> &str {
    let without_query = url.split(['?', '#']).next().unwrap_or("");
    match without_query.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |start| &rest[start..]),
        None => without_query,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Route {
    /// Upper-case HTTP method, or `ANY`.
    method: String,
    path: PathPattern,
    pub(crate) handler: SymbolId,
    pub(crate) path_definitions: BTreeSet<SymbolId>,
}

/// The routes found in a workspace's sources.
#[derive(Debug, Default)]
pub struct RouteTable {
    routes: Vec<Route>,
}

impl RouteTable {
    /// Reads the routes of every indexed file. `read` returns a file's text
    /// as it was when the index was built, or `None` when it cannot be read;
    /// such a file is skipped.
    pub fn from_sources(
        symbols: &ReferenceGraph,
        read: impl Fn(&RepoPath) -> Option<String>,
    ) -> Self {
        let mut table = Self::default();
        for path in symbols.paths() {
            let Some(source) = read(path) else {
                continue;
            };
            if source.contains(".route(") {
                table.scan(path, &source, symbols);
            }
        }
        table
    }

    /// Adds the routes registered in one source file.
    pub fn scan(&mut self, path: &RepoPath, source: &str, symbols: &ReferenceGraph) {
        let lines = LineIndex::new(source);
        let calls = route_calls(source);
        let mut constants = LiteralConstants {
            path,
            symbols,
            values: BTreeMap::new(),
        };
        if calls
            .iter()
            .any(|call| matches!(call.path, RoutePath::Constant(_)))
            && source.contains("const")
            && let Ok(file) = syn::parse_file(source)
        {
            constants.visit_file(&file);
        }
        for call in calls {
            let (literal, path_definitions) = match &call.path {
                RoutePath::Literal(literal) => (literal.as_str(), BTreeSet::new()),
                RoutePath::Constant(range) => {
                    let start = lines.position(range.start);
                    let referenced: BTreeSet<_> = symbols
                        .references_between(path, start, lines.position(range.end))
                        .filter(|reference| !reference.callable)
                        .map(|reference| &reference.symbol)
                        .collect();
                    let Some(symbol) = referenced.first().filter(|_| referenced.len() == 1) else {
                        continue;
                    };
                    let Some(literal) = constants.get(symbol) else {
                        continue;
                    };
                    let mut path_definitions = symbols.definitions_at_line(path, start.line);
                    path_definitions.insert(symbol);
                    (literal, path_definitions.into_iter().cloned().collect())
                }
            };
            let pattern = PathPattern::route(literal);
            for (index, method) in call.methods.iter().enumerate() {
                let end = call
                    .methods
                    .get(index + 1)
                    .map_or(call.end, |next| next.name_start);
                let handler = symbols
                    .references_between(
                        path,
                        lines.position(method.arguments_start),
                        lines.position(end),
                    )
                    .find(|reference| reference.callable);
                if let Some(handler) = handler {
                    self.routes.push(Route {
                        method: method.name.to_uppercase(),
                        path: pattern.clone(),
                        handler: handler.symbol.clone(),
                        path_definitions: path_definitions.clone(),
                    });
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// The handlers a request can reach.
    pub fn handlers(&self, method: &str, request: &PathPattern) -> BTreeSet<&SymbolId> {
        self.matching_routes(method, request)
            .map(|route| &route.handler)
            .collect()
    }

    pub(crate) fn matching_routes<'a>(
        &'a self,
        method: &str,
        request: &PathPattern,
    ) -> impl Iterator<Item = &'a Route> {
        self.routes
            .iter()
            .filter(move |route| route.method == "ANY" || route.method.eq_ignore_ascii_case(method))
            .filter(move |route| request.reaches(&route.path))
    }
}

/// Maps a declaration's resolved symbol to the literal in its initializer.
/// Collect nonliteral declarations too, so ambiguous positions in a
/// line-only compiler index cannot supply a path.
struct LiteralConstants<'a> {
    path: &'a RepoPath,
    symbols: &'a ReferenceGraph,
    values: BTreeMap<&'a SymbolId, BTreeSet<Option<String>>>,
}

impl LiteralConstants<'_> {
    fn get(&self, symbol: &SymbolId) -> Option<&str> {
        let values = self.values.get(symbol)?;
        if values.len() != 1 {
            return None;
        }
        values.first()?.as_deref()
    }

    fn record(&mut self, ident: &syn::Ident, expression: Option<&syn::Expr>) {
        let line = (ident.span().start().line - 1) as u32;
        let name = ident.to_string();
        let scip_name = format!("{name}.");
        let literal = match expression {
            Some(syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(literal),
                ..
            })) => Some(literal.value()).filter(|path| path.starts_with('/')),
            _ => None,
        };
        for symbol in self.symbols.definitions_at_line(self.path, line) {
            let id = symbol.as_str();
            if id.rsplit(['/', ' ']).next() == Some(&scip_name)
                || id.rsplit("::").next() == Some(name.as_str())
            {
                self.values
                    .entry(symbol)
                    .or_default()
                    .insert(literal.clone());
            }
        }
    }
}

impl<'ast> Visit<'ast> for LiteralConstants<'_> {
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.record(&item.ident, Some(&item.expr));
        visit::visit_item_const(self, item);
    }

    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        self.record(&item.ident, None);
        visit::visit_impl_item_const(self, item);
    }

    fn visit_trait_item_const(&mut self, item: &'ast syn::TraitItemConst) {
        self.record(&item.ident, None);
        visit::visit_trait_item_const(self, item);
    }
}

/// Byte offset -> line and column, both zero-based, columns in bytes.
struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(index, _)| index + 1));
        Self { starts }
    }

    fn position(&self, offset: usize) -> Position {
        let line = self.starts.partition_point(|start| *start <= offset) - 1;
        let column = offset - self.starts[line];
        Position {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            column: u32::try_from(column).unwrap_or(u32::MAX),
        }
    }
}

struct MethodCall {
    name: String,
    /// Offset of the method's name.
    name_start: usize,
    /// Offset just past the method's `(`.
    arguments_start: usize,
}

struct RouteCall {
    path: RoutePath,
    methods: Vec<MethodCall>,
    /// Offset of the `)` that closes `.route(`.
    end: usize,
}

enum RoutePath {
    Literal(String),
    /// The byte range of the last identifier, which names the constant.
    Constant(Range<usize>),
}

/// Finds `.route(path, …)` calls with a string literal or Rust path.
fn route_calls(source: &str) -> Vec<RouteCall> {
    let bytes = source.as_bytes();
    let mut calls = Vec::new();
    for (start, _) in source.match_indices(".route(") {
        let mut cursor = start + ".route(".len();
        cursor = skip_whitespace(bytes, cursor);
        let Some((path, after_path)) = route_path(source, cursor) else {
            continue;
        };
        let (methods, end) = scan_arguments(source, after_path);
        calls.push(RouteCall { path, methods, end });
    }
    calls
}

fn route_path(source: &str, start: usize) -> Option<(RoutePath, usize)> {
    if let Some((literal, end)) = string_literal(source, start) {
        return Some((RoutePath::Literal(literal), end));
    }
    let argument = source.get(start..)?.split_once(',')?.0.trim_end();
    let path: syn::Path = syn::parse_str(argument).ok()?;
    if path
        .segments
        .iter()
        .any(|segment| !segment.arguments.is_empty())
    {
        return None;
    }
    let last = path.segments.last()?.ident.to_string();
    if !argument.ends_with(&last) {
        return None;
    }
    let end = start + argument.len();
    Some((RoutePath::Constant(end - last.len()..end), end))
}

fn skip_whitespace(bytes: &[u8], mut cursor: usize) -> usize {
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    cursor
}

/// Reads a plain `"…"` literal at `start`. Returns its content and the
/// offset after the closing quote.
fn string_literal(source: &str, start: usize) -> Option<(String, usize)> {
    let rest = source.get(start..)?.strip_prefix('"')?;
    let mut content = String::new();
    let mut chars = rest.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => return Some((content, start + 1 + index + 1)),
            '\\' => content.push(chars.next()?.1),
            _ => content.push(c),
        }
    }
    None
}

/// Walks the rest of a `.route(` call from `start` to its closing paren,
/// collecting the method-router calls on the way.
fn scan_arguments(source: &str, start: usize) -> (Vec<MethodCall>, usize) {
    let bytes = source.as_bytes();
    let mut methods = Vec::new();
    let mut depth = 1usize;
    let mut cursor = start;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'"' => {
                cursor = string_literal(source, cursor).map_or(bytes.len(), |(_, after)| after);
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return (methods, cursor);
                }
            }
            byte if is_identifier_byte(byte) => {
                let name_start = cursor;
                while bytes.get(cursor).is_some_and(|b| is_identifier_byte(*b)) {
                    cursor += 1;
                }
                let name = &source[name_start..cursor];
                let after = skip_whitespace(bytes, cursor);
                if METHODS.contains(&name) && bytes.get(after) == Some(&b'(') {
                    methods.push(MethodCall {
                        name: name.to_owned(),
                        name_start,
                        arguments_start: after + 1,
                    });
                }
                continue;
            }
            _ => {}
        }
        cursor += 1;
    }
    (methods, bytes.len())
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_reaches_a_route_through_parameters_and_prefixes() {
        let request = PathPattern::request("https://api.example/v1/items/42?verbose=1");

        assert!(request.reaches(&PathPattern::route("/v1/items/:id")));
        assert!(request.reaches(&PathPattern::route("/v1/items/{id}")));
        // The router that owns `/items/:id` may be nested under `/v1`.
        assert!(request.reaches(&PathPattern::route("/items/:id")));
        assert!(!request.reaches(&PathPattern::route("/v1/orders/:id")));
        assert!(!request.reaches(&PathPattern::route("/v0/v1/items/:id")));
        assert!(!request.reaches(&PathPattern::route("/")));
    }

    #[test]
    fn a_templated_request_segment_matches_any_route_segment() {
        let request = PathPattern::request("/v1/items/{{vars.item_id}}/tags");

        assert!(request.reaches(&PathPattern::route("/v1/items/:id/tags")));
        assert!(request.reaches(&PathPattern::route("/v1/items/archived/tags")));
    }

    #[test]
    fn route_calls_are_read_with_chained_methods() {
        let source = r#"
            Router::new()
                .route(
                    "/v1/items/:id",
                    get(show_item).put(update_item),
                )
                .route(DYNAMIC_PATH, post(skipped))
                .route("/v1/health", get(|| async { "ok (fine)" }))
        "#;
        let calls = route_calls(source);

        let summary: Vec<(&str, Vec<&str>)> = calls
            .iter()
            .map(|call| {
                let methods = call.methods.iter().map(|m| m.name.as_str()).collect();
                let path = match &call.path {
                    RoutePath::Literal(literal) => literal.as_str(),
                    RoutePath::Constant(range) => &source[range.clone()],
                };
                (path, methods)
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("/v1/items/:id", vec!["get", "put"]),
                ("DYNAMIC_PATH", vec!["post"]),
                ("/v1/health", vec!["get"]),
            ]
        );
    }
}
