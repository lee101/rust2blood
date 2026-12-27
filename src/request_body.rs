//! Bind the HTTP request representation to owned Blood buffers. Only the
//! compressed frame format is shared with libzstd, not the encoder's byte layout.
use quote::{ToTokens, quote};
use syn::{Expr, ImplItem, Item, Stmt, visit_mut::VisitMut};
type Result<T> = std::result::Result<T, String>;
const REQUEST: &str = include_str!("request_body.rs.in");
struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !(a.path().is_ident("doc") && matches!(a.meta, syn::Meta::NameValue(_))));
    }
}
fn body_source(src: &str) -> Result<String> {
    let mut file = syn::parse_file(src).map_err(|e| e.to_string())?;
    file.items.retain(|item| match item {
        Item::Struct(s) if s.ident == "Response" => false,
        Item::Mod(m)
            if m.ident == "tests"
                && m.attrs.len() == 1
                && m.attrs[0].path().is_ident("cfg")
                && m.attrs[0]
                    .parse_args::<syn::Ident>()
                    .is_ok_and(|i| i == "test") =>
        {
            false
        }
        _ => true,
    });
    StripDocs.visit_file_mut(&mut file);
    Ok(file.into_token_stream().to_string())
}

// Map borrowed client/auth observations to the pure inputs supplied by the
// native transport. Compile the boolean expression with the normal frontend.
fn condition(e: &Expr) -> Result<Expr> {
    if let Expr::Binary(b) = e
        && matches!(b.op, syn::BinOp::And(_))
        && b.attrs.is_empty()
    {
        let left = condition(&b.left)?;
        let right = condition(&b.right)?;
        return Ok(syn::parse_quote!(#left && #right));
    }
    let text = e.to_token_stream().to_string();
    for (source, parameter) in [
        (
            quote!(self.client.state.enable_request_compression),
            syn::parse_quote!(enabled),
        ),
        (
            quote!(auth.is_some_and(CodexAuth::uses_codex_backend)),
            syn::parse_quote!(codex_backend),
        ),
        (
            quote!(self.client.state.provider.info().is_openai()),
            syn::parse_quote!(openai),
        ),
    ] {
        if text == source.to_string() {
            return Ok(parameter);
        }
    }
    Err("unknown authentication or compression test".into())
}

fn selection(src: &str, ns: &str) -> Result<String> {
    let file = syn::parse_file(src).map_err(|e| e.to_string())?;
    let mut policy = None;
    for item in &file.items {
        let Item::Impl(i) = item else { continue };
        if i.self_ty.to_token_stream().to_string() != quote!(ResponsesHttpExecutor<'_>).to_string()
        {
            continue;
        }
        for m in &i.items {
            let ImplItem::Fn(f) = m else { continue };
            if f.sig.ident != "responses_request_compression" {
                continue;
            }
            if policy.is_some() || !i.attrs.is_empty() || i.trait_.is_some() {
                return Err("ambiguous response compression policy".into());
            }
            let [Stmt::Expr(Expr::If(branch), None)] = f.block.stmts.as_slice() else {
                return Err("expected conditional compression".into());
            };
            let cond = &branch.cond;
            let expected = quote! {
                fn responses_request_compression(&self, auth:Option<&CodexAuth>)->Compression {
                    if #cond { Compression::Zstd } else { Compression::None }
                }
            };
            if f.to_token_stream().to_string() != expected.to_string() {
                return Err("unsupported compression policy".into());
            }
            let expr = condition(cond)?;
            // All three gates are mandatory, regardless of their evaluation order.
            let text = expr.to_token_stream().to_string();
            for name in ["enabled", "codex_backend", "openai"] {
                if text.split_whitespace().filter(|word| *word == name).count() != 1 {
                    return Err("missing or duplicate compression gate".into());
                }
            }
            policy = Some(
                syn::parse_quote! {pub fn should_compress(enabled:bool,codex_backend:bool,openai:bool)->bool{#expr}},
            );
        }
    }
    rust2blood::translate_module(&policy.ok_or("missing response compression policy")?, ns)
}

pub fn translate(source: &str, client: &str, ns: &str) -> Result<String> {
    if body_source(source)? != body_source(REQUEST)? {
        return Err("unsupported HTTP body preparation or privacy policy".into());
    }
    let mut code = selection(client, ns)?;
    code.push_str(include_str!("request_body.blood"));
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    const CLIENT: &str = r#"impl ResponsesHttpExecutor<'_>{
        fn responses_request_compression(&self,auth:Option<&CodexAuth>)->Compression{
            if self.client.state.enable_request_compression && auth.is_some_and(CodexAuth::uses_codex_backend) && self.client.state.provider.info().is_openai() {
                Compression::Zstd
            }else{Compression::None}
        }
    }"#;
    #[test]
    fn requires_all_compression_checks() {
        assert!(
            translate(REQUEST, CLIENT, "demo")
                .unwrap()
                .contains("v_codex_backend")
        );
        for change in [
            CLIENT.replace("&&", "||"),
            CLIENT.replace("Compression::Zstd", "Compression::None"),
            CLIENT.replace("self.client.state.enable_request_compression &&", ""),
            CLIENT.replace("is_openai", "is_third_party"),
            CLIENT.repeat(2),
        ] {
            assert!(translate(REQUEST, &change, "demo").is_err())
        }
    }
    #[test]
    fn rejects_drift_in_preparation_or_redaction() {
        for (old, new) in [
            ("<redacted>", "leak"),
            ("!omit_from_logs", "omit_from_logs"),
            ("if body.prepared", "if !body.prepared"),
            ("application/json", "text/plain"),
            ("body.as_bytes()), 3", "body.as_bytes()), 9"),
        ] {
            assert!(
                translate(&REQUEST.replace(old, new), CLIENT, "demo").is_err(),
                "{old}"
            );
        }
    }
}
