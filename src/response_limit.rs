//! Lower an HTTP try_unfold byte budget to a pull reader. The caller owns
//! the transport, so reading stops at the first rejected chunk or IO error.
use quote::ToTokens;
use std::collections::BTreeMap;
use syn::{Item, ItemFn};

#[path = "response_text.rs"]
mod response_text;

fn functions(file: &syn::File, name: &str) -> Result<ItemFn, String> {
    let mut found = file.items.iter().filter_map(|item| match item {
        Item::Fn(f) if f.sig.ident == name => Some(f.clone()),
        _ => None,
    });
    let mut function = found.next().ok_or_else(|| format!("missing {name}"))?;
    if found.next().is_some() {
        return Err(format!("ambiguous {name}"));
    }
    function.attrs.retain(|a| !a.path().is_ident("doc"));
    Ok(function)
}

// Adapted from OpenAI Codex http-client/src/transport.rs, Apache-2.0.
// Keep both guards independent. Header checks never replace observed lengths.
fn stream_pattern(header: &str, chunk: &str) -> proc_macro2::TokenStream {
    let header: syn::BinOp = syn::parse_str(header).unwrap();
    let chunk: syn::BinOp = syn::parse_str(chunk).unwrap();
    quote::quote! {
        fn bounded_response_stream(__input: HttpResponse, __max: usize,)
            -> Result<ByteStream, TransportError> {
            if __input.content_length().is_some_and(|__length| __length #header __max as u64) {
                return Err(TransportError::ResponseTooLarge { max_bytes: __max });
            }
            let __stream = futures::stream::try_unfold(
                (__input, __max),
                move |(mut __input, __remaining)| async move {
                    match __input.chunk().await.map_err(|__error| ReqwestTransport::map_error(__error.without_url()))? {
                        Some(__chunk) if __chunk.len() #chunk __remaining => {
                            let __remaining = __remaining - __chunk.len();
                            Ok(Some((__chunk, (__input, __remaining))))
                        }
                        Some(_) => Err(TransportError::ResponseTooLarge { max_bytes: __max }),
                        None => Ok(None),
                    }
                },
            );
            Ok(Box::pin(__stream))
        }
    }
}

fn collector_pattern() -> proc_macro2::TokenStream {
    quote::quote! {
        pub async fn bounded_response_bytes(__input: HttpResponse, __max: usize,)
            -> Result<Bytes, TransportError> {
            let mut __stream = bounded_response_stream(__input, __max)?;
            let mut __body = BytesMut::new();
            while let Some(__chunk) = __stream.next().await {
                __body.extend_from_slice(&__chunk?);
            }
            Ok(__body.freeze())
        }
    }
}

fn normalize(mut f: ItemFn) -> proc_macro2::TokenStream {
    // Expand shorthand error fields so a rename cannot change their meaning.
    use syn::visit_mut::VisitMut;
    struct Fields;
    impl VisitMut for Fields {
        fn visit_field_value_mut(&mut self, node: &mut syn::FieldValue) {
            node.colon_token.get_or_insert_with(Default::default);
            syn::visit_mut::visit_field_value_mut(self, node);
        }
    }
    Fields.visit_item_fn_mut(&mut f);
    if !f.sig.inputs.is_empty() && !f.sig.inputs.trailing_punct() {
        f.sig.inputs.push_punct(Default::default());
    }
    f.into_token_stream()
}

pub fn translate(source: &str, ns: &str) -> Result<String, String> {
    lower(source, ns, "std.sys.IoChild", None)
}

const RESPONSE: &str = include_str!("response_policy.rs.in");

fn methods(source: &str, names: &[&str]) -> Result<BTreeMap<String, String>, String> {
    let mut found = BTreeMap::new();
    for item in syn::parse_file(source).map_err(|e| e.to_string())?.items {
        let Item::Impl(i) = item else { continue };
        if i.trait_.is_some() || i.self_ty.to_token_stream().to_string() != "HttpResponse" {
            continue;
        }
        for method in i.items {
            let syn::ImplItem::Fn(mut f) = method else {
                continue;
            };
            let name = f.sig.ident.to_string();
            if !names.contains(&name.as_str()) {
                continue;
            }
            f.attrs.retain(|a| !a.path().is_ident("doc"));
            if !i.attrs.is_empty()
                || !i.generics.params.is_empty()
                || i.generics.where_clause.is_some()
                || found
                    .insert(name.clone(), f.to_token_stream().to_string())
                    .is_some()
            {
                return Err(format!("ambiguous HttpResponse::{name}"));
            }
        }
    }
    Ok(found)
}

fn check_methods(source: &str, names: &[&str]) -> Result<(), String> {
    let expected = methods(RESPONSE, names)?;
    if expected.len() != names.len() || methods(source, names)? != expected {
        return Err(format!(
            "unsupported HttpResponse permit checks: {}",
            names.join(", ")
        ));
    }
    Ok(())
}

pub fn frame_readers(source: &str, package: &str) -> Result<String, String> {
    check_methods(source, &["chunk", "bytes_stream", "bytes", "json", "text"])?;
    let mut code = include_str!("response_readers.blood").replace("@HTTP@", package);
    code.push_str(&response_text::emit(package)?);
    Ok(code)
}

pub fn guarded(source: &str, ns: &str, response: &str, policy: &str) -> Result<String, String> {
    guarded_using(source, ns, response, policy, None)
}

fn guarded_using(
    source: &str,
    ns: &str,
    response: &str,
    policy: &str,
    budget: Option<&str>,
) -> Result<String, String> {
    check_methods(response, &["chunk", "bytes_stream"])?;
    let mut out = lower(source, ns, "PolicyBody", budget)?;
    out.push_str(&include_str!("response_policy.blood").replace("@POLICY@", policy));
    Ok(out)
}

/// An external transport owns the pending transfer. Its read operation
/// borrows the permit so each poll can check for revocation as well.
pub fn with_transport(
    source: &str,
    ns: &str,
    response: &str,
    policy: &str,
    transport: &str,
    budget: Option<&str>,
) -> Result<String, String> {
    let code = guarded_using(source, ns, response, policy, budget)?;
    Ok(code
        .replace("std.sys.IoChild", &format!("{transport}.Transfer"))
        .replace(
            "needs { std.sys.Process }",
            &format!("needs {{ std.sys.Process, {transport}.Driver }}"),
        )
        .replace(
            "body.child.read_stdout_some(mut bytes)",
            "body.child.read_stdout_some(mut bytes,body.permit)",
        ))
}

fn lower(source: &str, ns: &str, reader: &str, budget: Option<&str>) -> Result<String, String> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    let stream = normalize(functions(&file, "bounded_response_stream")?);
    let collect = normalize(functions(&file, "bounded_response_bytes")?);
    if !crate::pattern::fits(collector_pattern(), collect, &mut BTreeMap::new()) {
        return Err("unsupported bounded body collector".into());
    }
    for header in [">", ">="] {
        for chunk in ["<=", "<"] {
            if crate::pattern::fits(
                stream_pattern(header, chunk),
                stream.clone(),
                &mut BTreeMap::new(),
            ) {
                let (definitions, prefix) = match budget {
                    Some(package) => (String::new(), format!("{package}.")),
                    None => (
                        format!(
                            r#"pub struct Budget {{ maximum: u64, remaining: u64 }}

pub fn bounded_response_stream(length: Option<u64>, maximum: u64) -> Option<Budget> {{
    if length is .Some(n) {{ if n {header} maximum {{ return .None }} }}
    .Some(Budget {{ maximum, remaining: maximum }})
}}

pub fn accept_chunk(mut budget: Budget, size: u64) -> bool {{
    if size {chunk} budget.remaining {{
        budget.remaining -= size
        return true
    }}
    false
}}

"#
                        ),
                        String::new(),
                    ),
                };
                return Ok(format!(
                    r#"namespace {ns}

{definitions}pub fn bounded_response_bytes(mut child: {reader}, length: Option<u64>, maximum: u64) -> Option<std.bytes.Bytes> needs {{ std.sys.Process }} fails {{ std.sys.IoError }} {{
    bounded_response_tail(mut child, length, maximum, std.bytes.Bytes.new())?
}}

// The HTTP decoder may already have consumed the start of the body while
// reading the last header line. Charge it against the same response limit.
pub fn bounded_response_tail(mut child: {reader}, length: Option<u64>, maximum: u64, move body: std.bytes.Bytes) -> Option<std.bytes.Bytes> needs {{ std.sys.Process }} fails {{ std.sys.IoError }} {{
    let .Some(budget) = {prefix}bounded_response_stream(length, maximum) else {{ return .None }}
    if !{prefix}accept_chunk(mut budget, body.len()) {{ return .None }}
    let chunk = std.bytes.Bytes.new()
    loop {{
        chunk.clear()
        let n = child.read_stdout_some(mut chunk)?
        if n == 0 {{ return .Some(move body) }}
        if !{prefix}accept_chunk(mut budget, n) {{ return .None }}
        body.push_bytes(chunk.view_of())
    }}
}}
"#
                ));
            }
        }
    }
    Err("unsupported bounded stream, byte accounting or transport error mapping".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_unguarded_response_decoders() {
        let code = frame_readers(RESPONSE, "client").unwrap();
        assert!(code.contains("client.response_limit.accept_chunk"));
        for changed in [
            RESPONSE.replace("self.permit.run(self.inner.json())", "self.inner.json()"),
            RESPONSE.replace("self.inner.bytes()", "other.bytes()"),
            RESPONSE.replace("self.permit.run(self.inner.text())", "self.inner.text()"),
            RESPONSE.replace("permit.run(body.next())", "body.next()"),
            RESPONSE.replace("pub async fn chunk", "#[cfg(test)] pub async fn chunk"),
            RESPONSE.repeat(2),
        ] {
            assert!(frame_readers(&changed, "client").is_err());
        }
    }

    #[test]
    fn require_both_response_guards() {
        let result = guarded(&source(), "demo", RESPONSE, "example.policy").unwrap();
        assert!(result.contains("mut child: PolicyBody"));
        assert!(result.contains("permit: example.policy.NetworkPermit"));
        for changed in [
            RESPONSE.replace("self.permit.run", "other.run"),
            RESPONSE.replace("permit.run(body.next())", "body.next()"),
            RESPONSE.repeat(2),
            RESPONSE.replace("impl HttpResponse", "impl Other"),
        ] {
            assert!(guarded(&source(), "demo", &changed, "policy").is_err());
        }
    }
    #[test]
    fn transport_keeps_revocation_and_byte_guards() {
        let code = with_transport(
            &source(),
            "demo",
            RESPONSE,
            "example.policy",
            "demo.http",
            None,
        )
        .unwrap();
        assert!(code.contains("demo.http.Transfer.abort(move body.child)"));
        assert!(code.contains("body.child.read_stdout_some(mut bytes,body.permit)"));
        assert!(code.contains("std.sys.Process, demo.http.Driver"));
        assert!(code.contains("bytes.clear(); body.ended = true"));
        assert!(code.contains("size <= budget.remaining"));
        assert!(
            with_transport(&source(), "demo", "", "example.policy", "demo.http", None).is_err()
        );
    }

    #[test]
    fn external_budget_reuses_both_guards_and_checks_the_source() {
        let build = |src: &str| {
            with_transport(
                src,
                "demo",
                RESPONSE,
                "example.policy",
                "demo.http",
                Some("network.response"),
            )
        };
        let code = build(&source()).unwrap();
        assert!(!code.contains("struct Budget"));
        assert_eq!(code.matches("network.response.accept_chunk(").count(), 2);
        assert!(code.contains("network.response.bounded_response_stream("));
        assert!(build(&source().replace("<= __remaining", "== __remaining")).is_err());
    }

    fn source() -> String {
        let mut s = stream_pattern(">", "<=").to_string();
        s.push_str(&collector_pattern().to_string());
        s.replace("max_bytes : __max", "max_bytes")
            .replace("__max", "max_bytes")
    }

    #[test]
    fn guard_inclusivity_comes_from_the_source() {
        let code = translate(&source(), "demo").unwrap();
        assert!(code.contains("n > maximum") && code.contains("size <= budget.remaining"));
        let src = source()
            .replace("<= __remaining", "< __remaining")
            .replace("> max_bytes as", ">= max_bytes as");
        let code = translate(&src, "demo").unwrap();
        assert!(code.contains("n >= maximum") && code.contains("size < budget.remaining"));
    }

    #[test]
    fn reject_changed_replay_or_error_semantics() {
        for (from, to) in [
            ("- __chunk", "+ __chunk"),
            ("without_url", "with_url"),
            ("extend_from_slice", "clear"),
            ("__chunk ?", "__chunk . unwrap ()"),
            ("__input , __remaining", "__input , max_bytes"),
            (
                "fn bounded_response_stream",
                "#[cfg(windows)] fn bounded_response_stream",
            ),
        ] {
            let src = source().replace(from, to);
            assert_ne!(src, source());
            assert!(translate(&src, "demo").is_err(), "{from}");
        }
    }
}
