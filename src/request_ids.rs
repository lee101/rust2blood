//! Lower request_ids! accessors and lazy fallback on a first-value map.
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, File, Item, Stmt, Token, parse::ParseStream, parse::Parser};

fn fields(input: ParseStream<'_>) -> syn::Result<Vec<(String, String)>> {
    input.parse::<Token![$]>()?;
    input.parse::<Token![;]>()?;
    let mut result = Vec::new();
    while !input.is_empty() {
        let field = input.parse::<syn::Ident>()?;
        input.parse::<Token![=>]>()?;
        let name = input.parse::<syn::LitStr>()?;
        result.push((field.to_string(), name.value()));
        if input.is_empty() {
            break;
        }
        input.parse::<Token![,]>()?;
    }
    Ok(result)
}

fn order(expr: &Expr, out: &mut Vec<String>) -> Result<(), String> {
    let Expr::MethodCall(call) = expr else {
        return Err("expected ID method".into());
    };
    if call.turbofish.is_some() || !call.attrs.is_empty() {
        return Err("unsupported ID call".into());
    }
    if call.method == "or_else" {
        order(&call.receiver, out)?;
        let Some(Expr::Closure(c)) = call.args.first() else {
            return Err("expected lazy fallback".into());
        };
        let body = &c.body;
        let expected: syn::ExprClosure = syn::parse_quote!(|| #body);
        if call.args.len() != 1
            || c.to_token_stream().to_string() != expected.to_token_stream().to_string()
        {
            return Err("unsupported ID closure".into());
        }
        order(body, out)
    } else if call.args.is_empty() && call.receiver.to_token_stream().to_string() == "self" {
        out.push(call.method.to_string());
        Ok(())
    } else {
        Err("unsupported ID receiver".into())
    }
}

pub fn translate(file: &File, ns: &str) -> Result<String, String> {
    let mut table = None;
    let mut definition = false;
    let mut helper = false;
    for item in &file.items {
        match item {
            Item::Macro(m) if m.ident.as_ref().is_some_and(|n| n == "request_ids") => {
                let expected = quote! {
                    ($d:tt; $($field:ident => $header:literal),+ $(,)?) => {
                        const REQUEST_IDS: &[(&str, &str)] = &[$((stringify!($field), $header)),+];
                        impl CodexHeaderMap {
                            $(pub fn $field(&self) -> Option<&str> {
                                request_id_value(self.0.get($header)?)
                            })+
                        }
                    };
                };
                // Ignore only the exported tracing macro after the accessor impl.
                let mut tokens: Vec<_> = m.mac.tokens.clone().into_iter().collect();
                let Some(proc_macro2::TokenTree::Group(g)) = tokens.get(3) else {
                    return Err("invalid ID macro rule".into());
                };
                let mut contents: Vec<_> = g.stream().into_iter().collect();
                let tail = contents
                    .iter()
                    .position(|t| t.to_string() == "#")
                    .ok_or("missing tracing attributes")?;
                let tracing: syn::ItemMacro =
                    syn::parse2(contents.drain(tail..).collect()).map_err(|e| e.to_string())?;
                if tracing.ident.is_none_or(|n| n != "span_with_request_ids")
                    || !tracing.mac.path.is_ident("macro_rules")
                {
                    return Err("unknown tracing macro".into());
                }
                tokens[3] =
                    proc_macro2::Group::new(g.delimiter(), contents.into_iter().collect()).into();
                if definition
                    || !m.attrs.is_empty()
                    || !m.mac.path.is_ident("macro_rules")
                    || !crate::pattern::fits(
                        expected,
                        tokens.into_iter().collect(),
                        &mut BTreeMap::new(),
                    )
                {
                    return Err("unsupported ID macro".into());
                }
                definition = true;
            }
            Item::Macro(m) if m.mac.path.is_ident("request_ids") => {
                if table.is_some() || !m.attrs.is_empty() {
                    return Err("ambiguous ID declarations".into());
                }
                table = Some(
                    fields
                        .parse2(m.mac.tokens.clone())
                        .map_err(|e| e.to_string())?,
                );
            }
            Item::Fn(f) if f.sig.ident == "request_id_value" => {
                let expected: syn::ItemFn = syn::parse_quote! {fn request_id_value(value:&http::HeaderValue)->Option<&str>{value.to_str().ok().filter(|id| !id.is_empty())}};
                if helper
                    || expected.to_token_stream().to_string() != f.to_token_stream().to_string()
                {
                    return Err("unsupported ID filtering".into());
                }
                helper = true;
            }
            _ => {}
        }
    }
    if !definition || !helper {
        return Err("missing ID semantics".into());
    }
    let method = crate::headers::method(file, "CodexHeaderMap", "preferred_request_id")?;
    let signature: syn::Signature = syn::parse_quote!(fn preferred_request_id(&self)->Option<&str>);
    if method.sig.to_token_stream().to_string() != signature.to_token_stream().to_string() {
        return Err("unsupported ID signature".into());
    }
    let [Stmt::Expr(expr, None)] = method.block.stmts.as_slice() else {
        return Err("unsupported ID preference".into());
    };
    let mut priority = Vec::new();
    order(expr, &mut priority)?;
    let mut names = BTreeSet::new();
    let mut methods = BTreeMap::new();
    let mut output = format!("namespace {ns}\n\n{}", include_str!("request_ids.blood"));
    for (field, name) in table.ok_or("missing ID declarations")? {
        if !matches!(
            field.as_str(),
            "request_id" | "oai_request_id" | "openai_request_id" | "ms_request_id" | "cf_ray"
        ) || !matches!(
            name.as_str(),
            "x-request-id"
                | "x-oai-request-id"
                | "x-openai-request-id"
                | "x-ms-request-id"
                | "cf-ray"
        ) || methods.insert(field.clone(), name.clone()).is_some()
            || !names.insert(name.clone())
        {
            return Err("invalid or duplicate ID declaration".into());
        }
        output += &format!(
            "\npub fn {field}(headers: Map<str, str>) -> Option<str> {{\n    read_id(headers, \"{name}\")\n}}\n"
        );
    }
    output += "\npub fn preferred_request_id(headers: Map<str, str>) -> Option<str> {\n";
    let mut preferred_names = Vec::new();
    for method in priority {
        let name = methods.get(&method).ok_or("unknown preferred ID")?;
        preferred_names.push(format!("{name:?}"));
        output += &format!(
            "    if {method}(headers) is .Some(value) {{ return .Some(value.clone()) }}\n"
        );
    }
    output += "    .None\n}\n";
    output += &format!(
        "\npub fn preferred_header_names() -> Vec<str> {{\n    [{}]\n}}\n",
        preferred_names.join(", ")
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
macro_rules! request_ids {
    ($d:tt; $($field:ident => $header:literal),+ $(,)?) => {
        const REQUEST_IDS: &[(&str, &str)] = &[$((stringify!($field), $header)),+];
        impl CodexHeaderMap {
            $(pub fn $field(&self) -> Option<&str> {
                request_id_value(self.0.get($header)?)
            })+
        }
        #[macro_export]
        macro_rules! span_with_request_ids { () => {}; }
    };
}
request_ids! { $; request_id => "x-request-id", ms_request_id => "x-ms-request-id", }
fn request_id_value(value: &http::HeaderValue) -> Option<&str> {
    value.to_str().ok().filter(|id| !id.is_empty())
}
impl CodexHeaderMap {
    pub fn preferred_request_id(&self) -> Option<&str> {
        self.ms_request_id().or_else(|| self.request_id())
    }
}
"#;

    #[test]
    fn preserves_fallback_order_independent_of_declaration_order() {
        let generated = translate(&syn::parse_file(SAMPLE).unwrap(), "demo").unwrap();
        let first = generated.find("if ms_request_id(headers)").unwrap();
        let second = generated.find("if request_id(headers)").unwrap();
        assert!(first < second);
        assert!(generated.contains(r#"["x-ms-request-id", "x-request-id"]"#));
    }

    #[test]
    fn rejects_new_data_sources_and_changes_in_filter_semantics() {
        for (from, to) in [
            ("x-request-id", "authorization"),
            ("x-request-id", "x-ms-request-id"),
            ("self.0.get", "self.0.get_all"),
            ("!id.is_empty()", "true"),
            ("|| self.request_id()", "|| self.unknown()"),
            ("or_else", "or"),
            ("|| self.request_id()", "move || self.request_id()"),
            ("request_ids! {", "#[cfg(unix)] request_ids! {"),
        ] {
            let file = syn::parse_file(&SAMPLE.replace(from, to)).unwrap();
            assert!(translate(&file, "demo").is_err(), "{to}");
        }
    }
}
