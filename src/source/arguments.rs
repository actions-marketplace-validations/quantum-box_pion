use syn::{Expr, Macro, Token};
/// Visit ordinary arguments in known expression wrappers without mistaking
/// quoted tokens or macro definitions for code that actually uses an input.
pub fn macro_arguments(call: &Macro) -> Vec<Expr> {
    let Some(segment) = call.path.segments.last() else {
        return Vec::new();
    };
    if !matches!(
        segment.ident.to_string().as_str(),
        "assert"
            | "assert_eq"
            | "assert_ne"
            | "format"
            | "format_args"
            | "println"
            | "print"
            | "write"
            | "writeln"
            | "eprint"
            | "eprintln"
            | "dbg"
            | "panic"
            | "vec"
    ) {
        return Vec::new();
    }
    call.parse_body_with(syn::punctuated::Punctuated::<Expr, Token![,]>::parse_terminated)
        .unwrap_or_default()
        .into_iter()
        .collect()
}
