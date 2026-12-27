//! Bounded integer constant evaluation shared by the Cargo lowerings.
//! Reject arbitrary Rust expressions, type suffixes and overflow.
use syn::{BinOp, Expr, Lit};

pub(crate) fn integer(expr: &Expr) -> Option<u64> {
    match expr {
        Expr::Lit(l) if l.attrs.is_empty() => {
            let Lit::Int(value) = &l.lit else { return None };
            if !value.suffix().is_empty() {
                return None;
            }
            value.base10_parse().ok()
        }
        Expr::Binary(b) if b.attrs.is_empty() && matches!(b.op, BinOp::Mul(_)) => {
            integer(&b.left)?.checked_mul(integer(&b.right)?)
        }
        _ => None,
    }
}
