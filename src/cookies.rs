//! Compile the two cookie policies together. A change in scope, expiry,
//! sensitivity or the allowlists requires an explicit security review.
use quote::ToTokens;
use std::{fs, path::Path};
use syn::{Expr, Item, Lit, visit_mut::VisitMut};

const STORE: &str = include_str!("cookie_store.rs.in");
const PIN: &str = include_str!("cookie_pin.rs.in");

struct Normalize;
impl VisitMut for Normalize {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn checked(source: &str, expected: &str) -> Result<syn::File, String> {
    let parse = |s: &str| syn::parse_file(s).map_err(|e| e.to_string());
    let mut file = parse(source)?;
    file.items.retain(|i|!matches!(i,Item::Mod(m) if m.ident=="tests" && m.attrs.iter().any(|a|a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|id|id=="test"))));
    Normalize.visit_file_mut(&mut file);
    if file.to_token_stream().to_string() != parse(expected)?.to_token_stream().to_string() {
        return Err("unsupported ChatGPT cookie storage, routing or scope policy".into());
    }
    Ok(file)
}

fn emit(store: &str, pin: &str, ns: &str) -> Result<String, String> {
    let (parent, _) = ns
        .rsplit_once('.')
        .ok_or("cookie module needs sibling hosts")?;
    let f = checked(store, STORE)?;
    let p = checked(pin, PIN)?;
    let names = p
        .items
        .iter()
        .find_map(|i| match i {
            Item::Const(c) if c.ident == "ROUTING_COOKIE_NAMES" => Some(&*c.expr),
            _ => None,
        })
        .ok_or("missing pin names")?;
    let Expr::Array(array) = names else {
        return Err("expected routing cookie list".into());
    };
    let mut pins = Vec::new();
    for e in &array.elems {
        let Expr::Lit(l) = e else {
            return Err("expected literal cookie name".into());
        };
        let Lit::Str(s) = &l.lit else {
            return Err("expected string cookie name".into());
        };
        pins.push(format!("{:?}", s.value()));
    }
    let mut allow = f
        .items
        .into_iter()
        .find_map(|i| match i {
            Item::Fn(fun) if fun.sig.ident == "is_allowed_cloudflare_cookie_name" => Some(fun),
            _ => None,
        })
        .ok_or("missing infrastructure cookie allowlist")?;
    allow.vis = syn::parse_quote!(pub);
    let module: syn::File = syn::parse_quote!(#allow);
    let mut output = rust2blood::translate_module(&module, ns)?;
    output.push_str(
        &include_str!("cookies.blood")
            .replace("@PINS@", &pins.join(", "))
            .replace("@PARENT@", parent),
    );
    Ok(output)
}
pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let read = |name: &str| fs::read_to_string(root.join(name)).map_err(|e| e.to_string());
    emit(
        &read("chatgpt_cloudflare_cookies.rs")?,
        &read("chatgpt_routing_affinity.rs")?,
        ns,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_allowlists_and_scope_are_checked() {
        let code = emit(STORE, PIN, "demo.cookies").unwrap();
        assert!(!code.contains("v_name.clone()"));
        assert!(
            code.contains("cf_clearance")
                && code.contains("__oailb")
                && code.contains("demo.hosts.")
        );
        for edit in [
            "__oailb",
            "8192",
            "matches.next().is_some()",
            "url.path() != self.url.path()",
            "set_sensitive(true)",
        ] {
            assert!(
                emit(STORE, &PIN.replace(edit, "false"), "demo.cookies").is_err(),
                "{edit}"
            );
        }
        for edit in [
            "cf_chl_",
            "cf_clearance",
            "is_allowed_chatgpt_host(host)",
            "set_sensitive(true)",
        ] {
            assert!(
                emit(&STORE.replace(edit, "false"), PIN, "demo.cookies").is_err(),
                "{edit}"
            );
        }
    }
}
