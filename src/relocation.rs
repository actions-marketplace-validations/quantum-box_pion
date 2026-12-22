//! Line relocation is allowed only with identical significant source lines
//! and token streams. One additional edit is reference-invariant: replacing a
//! bare integer returned by an ordinary function with an equal-width literal.
use std::collections::BTreeMap;
use syn::{Expr, Item, Lit, ReturnType, Stmt, Type};

fn normalized(text: &str) -> Option<String> {
    let file = crate::source::syntax(text).ok()?;
    let mut result = text.to_owned();
    for item in file.items {
        let Item::Fn(f) = item else { continue };
        if !f.attrs.is_empty() || !f.sig.generics.params.is_empty() {
            continue;
        }
        let ReturnType::Type(_, ty) = &f.sig.output else {
            continue;
        };
        let Type::Path(name) = &**ty else { continue };
        let Some(primitive) = name.path.get_ident() else {
            continue;
        };
        if !matches!(
            primitive.to_string().as_str(),
            "i8" | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
        ) {
            continue;
        }
        let [Stmt::Expr(Expr::Lit(expr), None)] = f.block.stmts.as_slice() else {
            continue;
        };
        let Lit::Int(n) = &expr.lit else { continue };
        let span = n.span().byte_range();
        let raw = text.get(span.clone())?;
        if raw.bytes().all(|c| c.is_ascii_digit()) {
            result.replace_range(span, &"0".repeat(raw.len()));
        }
    }
    Some(result)
}

pub(super) fn map(before: &str, after: &str) -> Option<BTreeMap<u32, u32>> {
    let before = normalized(before)?;
    let after = normalized(after)?;
    // Also check raw and multi-line string literals, block comments and docs.
    let tokens = |text: &str| {
        text.parse::<proc_macro2::TokenStream>()
            .ok()
            .map(|t| t.to_string())
    };
    if tokens(&before)? != tokens(&after)? {
        return None;
    }
    align(&before, &after)
}

fn code_lines(text: &str) -> impl Iterator<Item = (u32, &str)> {
    text.lines().enumerate().filter_map(|(i, s)| {
        let t = s.trim_start();
        if t.is_empty() || (t.starts_with("//") && !t.starts_with("///") && !t.starts_with("//!")) {
            return None;
        }
        Some((i as u32, s.trim_end()))
    })
}
fn align(before: &str, after: &str) -> Option<BTreeMap<u32, u32>> {
    let mut current = code_lines(after);
    let mut mapped = BTreeMap::new();
    for (old, line) in code_lines(before) {
        let (new, now) = current.next()?;
        if line != now {
            return None;
        }
        mapped.insert(old, new);
    }
    if current.next().is_some() || before.ends_with('\n') != after.ends_with('\n') {
        return None;
    }
    // rust-analyzer also records the root module, ending at column zero
    // of the line after the last newline.
    if before.ends_with('\n') {
        mapped.insert(before.lines().count() as u32, after.lines().count() as u32);
    }
    Some(mapped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_line_moves_and_reference_invariant_literals_reuse_positions() {
        assert_eq!(
            map(
                "fn a()->i32 { 1 }\nfn b(){ a(); }",
                "// moved\nfn a()->i32 { 2 }\n\nfn b(){ a(); }"
            ),
            Some(BTreeMap::from([(0, 1), (1, 3)]))
        );
        for (old, new) in [
            ("fn f(){one()}", "fn f(){two()}"),
            ("fn f(){one()}", " fn f(){one()}"),
            ("fn f(){x::<1>()}", "fn f(){x::<2>()}"),
            ("fn f(){log!(1)}", "fn f(){log!(2)}"),
            ("fn f()->i32 {1}", "fn f()->i32 {11}"),
            ("/// old\nfn f(){}", "/// new\nfn f(){}"),
            (
                "fn f(){let _=\"x\n// a\n\";}",
                "fn f(){let _=\"x\n// b\n\";}",
            ),
        ] {
            assert!(map(old, new).is_none(), "{new}");
        }
    }
}
