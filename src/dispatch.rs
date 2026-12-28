//! Extract method identities and explicit method gates. Payload blocks stay opaque.
use std::collections::BTreeSet;
use syn::{
    Attribute, Ident, LitStr, Token, braced,
    parse::{Parse, ParseStream},
};

struct Table(Vec<(Ident, String, Option<String>)>);
impl Parse for Table {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut entries = vec![];
        let mut variants = BTreeSet::new();
        let mut methods = BTreeSet::new();
        while !input.is_empty() {
            let mut reason = None;
            for attr in input.call(Attribute::parse_outer)? {
                if attr.path().is_ident("experimental") {
                    if reason
                        .replace(attr.parse_args::<LitStr>()?.value())
                        .is_some()
                    {
                        return Err(input.error("duplicate experimental annotation"));
                    }
                } else if !attr.path().is_ident("doc") {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "unsupported method attribute",
                    ));
                }
            }
            let variant: Ident = input.parse()?;
            input.parse::<Token![=>]>()?;
            let literal: LitStr = input.parse()?;
            let method = literal.value();
            if !super::ident(&variant.to_string())
                || !variants.insert(variant.to_string())
                || method.is_empty()
                || !method
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c))
                || !methods.insert(method.clone())
            {
                return Err(syn::Error::new(
                    literal.span(),
                    "invalid or duplicate method",
                ));
            }
            let body;
            braced!(body in input);
            body.parse::<proc_macro2::TokenStream>()?;
            entries.push((variant, method, reason));
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        if entries.is_empty() {
            return Err(input.error("empty method table"));
        }
        Ok(Self(entries))
    }
}
pub fn generate(
    file: &syn::File,
    ns: &str,
    name: &str,
    macros: Option<&str>,
) -> Result<String, String> {
    let matches: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Macro(m) if m.mac.path.is_ident(name) => Some(m),
            _ => None,
        })
        .collect();
    let [table] = matches.as_slice() else {
        return Err("expected one method table".into());
    };
    if !table.attrs.is_empty() {
        return Err("unsupported attributes on table".into());
    }
    let entries = table
        .mac
        .parse_body::<Table>()
        .map_err(|e| e.to_string())?
        .0;
    let mut out = format!("namespace {ns}\n\n");
    if let Some(m) = macros {
        out += &format!("@derive({m}.ExperimentalApi)\n");
    }
    out += "pub enum Method {\n";
    for (v, _, reason) in &entries {
        if let (Some(m), Some(r)) = (macros, reason) {
            out += &format!(
                "    @{m}.ExperimentalApi(reason: {:?})\n",
                r.replace('$', "$$")
            );
        }
        out += &format!("    V{v},\n");
    }
    out += "}\n\npub fn lookup(method: str) -> Option<Method> {\n    match method {\n";
    for (v, s, _) in entries {
        out += &format!("        \"{s}\" => .Some(Method.V{v}),\n");
    }
    out += "        _ => .None,\n    }\n}";
    Ok(out)
}
#[test]
fn validates_dispatch() {
    let parse = |s: &str| {
        generate(
            &syn::parse_file(&format!("table!{{{s}}}")).unwrap(),
            "a",
            "table",
            Some("gates"),
        )
    };
    assert!(
        parse(r#"#[experimental("test")] A => "foo/read" { params: Vec<(i32,i32)>, },"#)
            .unwrap()
            .contains("@gates.ExperimentalApi(reason: \"test\")\n    VA,")
    );
    for invalid in [
        r#"#[experimental(nested)] A=>"a"{}"#,
        r#"#[experimental("x")] #[experimental("y")] A=>"a"{}"#,
        r#"A=>"a"{},A=>"b"{}"#,
        r#"A=>"a"{},B=>"a"{}"#,
        r#"#[cfg(test)] A=>"a"{}"#,
        r#"A=>"$x"{}"#,
        "",
    ] {
        assert!(parse(invalid).is_err());
    }
}
