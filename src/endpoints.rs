//! Lower the HTTP destination policy while retaining the Rust domain and
//! exact-origin lists. Unknown policy changes must not widen credential scope.
use quote::{ToTokens, quote};
use std::{fs, path::Path};
use syn::{
    Expr, File, Item, Pat, Token,
    parse::{ParseStream, Parser},
    visit_mut::VisitMut,
};
type Result<T> = std::result::Result<T, String>;
const POLICY: &str = include_str!("endpoints.rs.in");

#[derive(Default)]
struct Hosts {
    domains: Vec<String>,
    exact: Vec<String>,
}
impl VisitMut for Hosts {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !(a.path().is_ident("doc") && matches!(a.meta, syn::Meta::NameValue(_))));
    }
    fn visit_expr_array_mut(&mut self, expr: &mut syn::ExprArray) {
        let Some(values) = expr
            .elems
            .iter()
            .map(|e| match e {
                Expr::Lit(syn::ExprLit {
                    attrs,
                    lit: syn::Lit::Str(s),
                    ..
                }) if attrs.is_empty() => Some(s.value()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        self.domains = values;
        expr.elems.clear();
    }
    fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
        if !m.path.is_ident("matches") {
            return;
        }
        let parse = |input: ParseStream<'_>| {
            let name = input.parse::<syn::Ident>()?;
            input.parse::<Token![,]>()?;
            Ok((name, Pat::parse_multi(input)?))
        };
        let Ok((name, pattern)) = parse.parse2(m.tokens.clone()) else {
            return;
        };
        if name != "host" {
            return;
        }
        let alternatives = match &pattern {
            Pat::Or(p) if p.attrs.is_empty() => p.cases.iter().collect(),
            p => vec![p],
        };
        let Some(values) = alternatives
            .into_iter()
            .map(|p| match p {
                Pat::Lit(syn::ExprLit {
                    attrs,
                    lit: syn::Lit::Str(s),
                    ..
                }) if attrs.is_empty() => Some(s.value()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        self.exact = values;
        m.tokens = quote!(host, "");
    }
}
fn normalized(mut f: File) -> (String, Hosts) {
    let mut hosts = Hosts::default();
    hosts.visit_file_mut(&mut f);
    (f.into_token_stream().to_string(), hosts)
}

fn lower(file: File, hosts: &File, ns: &str) -> Result<String> {
    let (body, lists) = normalized(file);
    if body != normalized(syn::parse_file(POLICY).map_err(|e| e.to_string())?).0 {
        return Err("unsupported URL or HTTP destination policy".into());
    }
    if lists.exact.is_empty()
        || lists.domains.is_empty()
        || lists.domains.iter().chain(&lists.exact).any(|v| {
            v.len() > 253
                || v.split('.').any(|part| {
                    part.is_empty()
                        || part.len() > 63
                        || part.starts_with('-')
                        || part.ends_with('-')
                        || !part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                })
        })
    {
        return Err("invalid HTTP destination hostname".into());
    }
    let mut code = rust2blood::translate_module(hosts, ns)?;
    if !code.contains("pub fn is_allowed_chatgpt_host(") {
        return Err("missing ChatGPT host rule".into());
    }
    let test = |values: &[String], suffix: bool| {
        values
            .iter()
            .map(|s| {
                if suffix {
                    format!(r#"(owned == "{s}" || owned.ends_with(".{s}"))"#)
                } else {
                    format!(r#"host == "{s}""#)
                }
            })
            .collect::<Vec<_>>()
            .join("\n        || ")
    };
    code.push_str(
        &include_str!("endpoints.blood")
            .replace("@domains@", &test(&lists.domains, true))
            .replace("@exact@", &test(&lists.exact, false)),
    );
    Ok(code)
}
pub fn from_dir(root: &Path, ns: &str) -> Result<String> {
    let read = |name: &str| -> Result<File> {
        let text = fs::read_to_string(root.join(name)).map_err(|e| e.to_string())?;
        syn::parse_file(&text).map_err(|e| e.to_string())
    };
    let mut file = read("openai_endpoints.rs")?;
    file.items.retain(|item| {
        let Item::Mod(module) = item else { return true };
        let [attr] = module.attrs.as_slice() else {
            return true;
        };
        !(module.ident == "tests"
            && attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Ident>()
                .is_ok_and(|ident| ident == "test"))
    });
    let validators = read("lib.rs")?.items.into_iter().filter(|item| {
        let Item::Fn(f) = item else { return false };
        f.sig.ident == "validate_endpoint_url" || f.sig.ident == "validate_https_endpoint_url"
    });
    file.items.extend(validators);
    lower(file, &read("chatgpt_hosts.rs")?, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(source: &str) -> Result<String> {
        let hosts = syn::parse_quote! {pub fn is_allowed_chatgpt_host(host:&str)->bool{host=="chatgpt.com"}};
        lower(syn::parse_file(source).unwrap(), &hosts, "demo")
    }
    #[test]
    fn emits_source_host_lists() {
        let code = compile(
            &POLICY
                .replace("api.openai.com", "api.example.net")
                .replace("openai.com", "example.net"),
        )
        .unwrap();
        assert!(
            code.contains("api.example.net")
                && code.contains(".example.net")
                && !code.contains("api.openai.com")
        );
    }
    #[test]
    fn rejects_unsafe_lists_and_semantic_drift() {
        for (a, b) in [
            ("api.openai.com", "*.openai.com"),
            ("443", "80"),
            ("url.password().is_none()", "true"),
            ("is_loopback()", "is_private()"),
            ("fragment().is_some()", "fragment().is_none()"),
            ("host,\n        \"api.openai.com\"", "host,\n        _"),
        ] {
            assert!(compile(&POLICY.replace(a, b)).is_err(), "{a}");
        }
    }
}
