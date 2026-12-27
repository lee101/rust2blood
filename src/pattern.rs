//! Compare token trees with one-to-one bindings for __placeholder names.
use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeMap;

pub(crate) fn fits(
    pattern: TokenStream,
    actual: TokenStream,
    names: &mut BTreeMap<String, String>,
) -> bool {
    let mut actual = actual.into_iter();
    for t in pattern {
        match (t, actual.next()) {
            (TokenTree::Group(a), Some(TokenTree::Group(b))) if a.delimiter() == b.delimiter() => {
                if !fits(a.stream(), b.stream(), names) {
                    return false;
                }
            }
            (TokenTree::Ident(a), Some(TokenTree::Ident(b))) if a.to_string().starts_with("__") => {
                let k = a.to_string();
                if let Some(name) = names.get(&k) {
                    if name != &b.to_string() {
                        return false;
                    }
                } else if names.values().any(|v| v == &b.to_string()) {
                    return false;
                } else {
                    names.insert(k, b.to_string());
                }
            }
            (a, Some(b)) if a.to_string() == b.to_string() => {}
            _ => return false,
        }
    }
    actual.next().is_none()
}
