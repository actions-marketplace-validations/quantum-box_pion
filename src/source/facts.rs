//! Syntax distinguishes writes from reads. The index supplies the identity
//! of a field, so two structs with a field called "id" never share a resource.
use pion::scip::Position;
use quote::ToTokens;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{BinOp, Expr};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Read,
    Write,
    Update,
    BorrowMut,
    Receiver,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub at: Position,
    pub name: String,
    pub mode: Mode,
}

#[derive(Debug)]
pub struct Facts {
    pub identity: String,
    pub body: String,
    pub size: usize,
    pub visibility: Visibility,
    pub accesses: Vec<Field>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Restricted,
    Private,
    Trait,
}

impl Facts {
    pub fn new(vis: Option<&syn::Visibility>, sig: &syn::Signature, block: &syn::Block) -> Self {
        // Ignore the name and source layout, but keep parameter types, patterns,
        // literals and operators. A hash match is evidence, not proof of intent.
        let mut normalized = sig.clone();
        normalized.ident = syn::Ident::new("pion", sig.ident.span());
        let body = block.to_token_stream().to_string();
        let identity = format!(
            "{:x}",
            Sha256::digest(format!("{} {body}", normalized.to_token_stream()))
        );
        let mut fields = Fields::default();
        fields.visit_block(block);
        Self {
            identity,
            body: format!("{:x}", Sha256::digest(&body)),
            size: body.len(),
            visibility: match vis {
                Some(syn::Visibility::Public(_)) => Visibility::Public,
                Some(syn::Visibility::Restricted(_)) => Visibility::Restricted,
                Some(syn::Visibility::Inherited) => Visibility::Private,
                None => Visibility::Trait,
            },
            accesses: fields.0,
        }
    }
}

#[derive(Default)]
struct Fields(Vec<Field>);

impl Fields {
    fn record(&mut self, member: &syn::Member, mode: Mode) {
        let position = member.span().start();
        self.0.push(Field {
            name: member.to_token_stream().to_string(),
            at: Position {
                line: position.line.saturating_sub(1) as u32,
                column: position.column as u32,
            },
            mode,
        });
    }

    fn access(&mut self, expr: &Expr, mode: Mode) {
        match expr {
            Expr::Field(e) => {
                self.record(&e.member, mode);
                self.visit_expr(&e.base);
            }
            Expr::Group(e) => self.access(&e.expr, mode),
            Expr::Paren(e) => self.access(&e.expr, mode),
            Expr::Index(e) => {
                self.access(&e.expr, mode);
                self.visit_expr(&e.index);
            }
            Expr::Tuple(e) => {
                for item in &e.elems {
                    self.access(item, mode);
                }
            }
            Expr::Array(e) => {
                for item in &e.elems {
                    self.access(item, mode);
                }
            }
            _ => self.visit_expr(expr),
        }
    }
}

impl<'ast> Visit<'ast> for Fields {
    // An item inside a function has its own identity.
    fn visit_item(&mut self, _: &'ast syn::Item) {}
    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        self.record(&field.member, Mode::Read);
        self.visit_expr(&field.base);
    }
    fn visit_field_value(&mut self, field: &'ast syn::FieldValue) {
        self.record(&field.member, Mode::Write);
        self.visit_expr(&field.expr);
    }
    fn visit_field_pat(&mut self, field: &'ast syn::FieldPat) {
        self.record(&field.member, Mode::Read);
        self.visit_pat(&field.pat);
    }
    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        self.access(&assign.left, Mode::Write);
        self.visit_expr(&assign.right);
    }
    fn visit_expr_reference(&mut self, expr: &'ast syn::ExprReference) {
        self.access(
            &expr.expr,
            if expr.mutability.is_some() {
                Mode::BorrowMut
            } else {
                Mode::Read
            },
        );
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        // Both v.push() and v.len() are method calls. Do not claim a write.
        self.access(&call.receiver, Mode::Receiver);
        for arg in &call.args {
            self.visit_expr(arg);
        }
    }
    fn visit_expr_binary(&mut self, expr: &'ast syn::ExprBinary) {
        if matches!(
            expr.op,
            BinOp::AddAssign(_)
                | BinOp::SubAssign(_)
                | BinOp::MulAssign(_)
                | BinOp::DivAssign(_)
                | BinOp::RemAssign(_)
                | BinOp::BitXorAssign(_)
                | BinOp::BitAndAssign(_)
                | BinOp::BitOrAssign(_)
                | BinOp::ShlAssign(_)
                | BinOp::ShrAssign(_)
        ) {
            self.access(&expr.left, Mode::Update);
            self.visit_expr(&expr.right);
        } else {
            visit::visit_expr_binary(self, expr);
        }
    }
    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        for arg in super::arguments::macro_arguments(call) {
            self.visit_expr(&arg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn facts(code: &str) -> Facts {
        let item = syn::parse_str::<syn::ItemFn>(code).unwrap();
        Facts::new(Some(&item.vis), &item.sig, &item.block)
    }
    #[test]
    fn names_and_layout_are_ignored_but_types_and_values_matter() {
        let a = facts("pub fn first(x:u32) -> u32 { x + 1 }");
        assert_eq!(
            a.identity,
            facts("fn renamed(x: u32)->u32{/* same */ x+1}").identity
        );
        assert_ne!(a.identity, facts("fn first(x:u64)->u64{x+1}").identity);
        assert_ne!(a.identity, facts("fn first(x:u32)->u32{x+2}").identity);
        assert_eq!(a.visibility, Visibility::Public);
    }
    #[test]
    fn distinguishes_direct_writes_updates_and_potential_mutation() {
        let a = facts(
            "fn run(){ x.total = y.price; x.count += 1; x.list.push(y.id); f(&mut x.flag); x.vec[i.key] = 0; fn nested(){x.unrelated = 0} }",
        );
        use Mode::*;
        let pairs: Vec<_> = a
            .accesses
            .iter()
            .map(|f| (f.name.as_str(), f.mode))
            .collect();
        assert_eq!(
            pairs,
            [
                ("total", Write),
                ("price", Read),
                ("count", Update),
                ("list", Receiver),
                ("id", Read),
                ("flag", BorrowMut),
                ("vec", Write),
                ("key", Read)
            ]
        );
    }
}
