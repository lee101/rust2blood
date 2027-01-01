//! Bind HttpTransport to the generated draft, driver callbacks and response readers.
use quote::ToTokens;
use syn::{ImplItem, Item};

const MODEL: &str = include_str!("transport_response.rs.in");

fn response_policy(src: &str) -> Result<String, String> {
    let mut file = syn::parse_file(src).map_err(|e| e.to_string())?;
    file.attrs.retain(|a| !a.path().is_ident("doc"));
    file.items.retain_mut(|item| match item {
        Item::Type(t) => t.ident == "ByteStream",
        Item::Struct(s) => s.ident == "StreamResponse" || s.ident == "ReqwestTransport",
        Item::Trait(t) => t.ident == "HttpTransport",
        Item::Enum(e) => e.ident == "TransportClient",
        Item::Fn(f) => f.sig.ident == "before_deadline",
        Item::Impl(i) if i.trait_.is_none()
            && matches!(&*i.self_ty, syn::Type::Path(p) if p.path.is_ident("ReqwestTransport")) => {
            i.items.retain(|m| matches!(m, ImplItem::Fn(f) if matches!(f.sig.ident.to_string().as_str(),
                "new" | "from_http_client" | "from_route_aware_client_pool" | "send")));
            !i.items.is_empty()
        }
        Item::Impl(i) if i.trait_.as_ref().is_some_and(|(_, path, _)| path.is_ident("HttpTransport"))
            && matches!(&*i.self_ty, syn::Type::Path(p) if p.path.is_ident("ReqwestTransport")) => {
            true
        }
        _ => false,
    });
    Ok(file.into_token_stream().to_string())
}

pub(super) fn emit(src: &str, request: &str, package: &str) -> Result<String, String> {
    let file = syn::parse_file(request).map_err(|e| e.to_string())?;
    let mut responses = file
        .items
        .iter()
        .filter(|item| matches!(item,Item::Struct(s) if s.ident == "Response"));
    let expected = quote::quote! {
        #[derive(Debug, Clone)]
        pub struct Response {
            pub status: http::StatusCode,
            pub headers: HeaderMap,
            pub body: Bytes,
        }
    };
    if responses.next().map(|s| s.to_token_stream().to_string()) != Some(expected.to_string())
        || responses.next().is_some()
    {
        return Err("unsupported buffered HTTP response fields".into());
    }
    if response_policy(src)? != response_policy(MODEL)? {
        return Err(
            "unsupported HTTP dispatch, response delivery, deadline or diagnostic policy".into(),
        );
    }
    Ok(concat!(
        include_str!("transport_response.blood"),
        include_str!("transport_send.blood"),
        include_str!("live_transport.blood")
    )
    .replace("@HTTP@", package))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_changes_in_status_precedence_and_stream_limits() {
        let request = "#[derive(Debug, Clone)] pub struct Response {pub status:http::StatusCode,pub headers:HeaderMap,pub body:Bytes,}";
        let code = emit(MODEL, request, "probe").unwrap();
        assert!(emit(MODEL, &request.replace("Bytes", "String"), "probe").is_err());
        assert!(code.starts_with("namespace probe.transport"));
        for (old, new) in [
            ("trait HttpTransport: Send + Sync", "trait HttpTransport: Send"),
            ("RequestLogging::Disabled", "RequestLogging::Enabled"),
            ("Fixed(HttpClient)", "Fixed(Option<HttpClient>)"),
            ("req.has_private_body()", "false"),
            ("prevent_body_redirects(&mut request);", ""),
            ("request.private_body = private;", ""),
            ("req.prepare_wire_body()", "req.prepare_body_for_send()"),
            ("timeout_mut() = timeout", "timeout_mut() = None"),
            ("Self::map_route_aware_error", "Self::map_error"),
            ("!status.is_success()", "status.is_success()"),
            ("RetryAfter::from_headers(&headers)", "None"),
            ("response_body_limit_bytes.is_some()", "true"),
            ("TransportError::Policy(_)", "TransportError::Timeout"),
            (
                "bounded_response_stream(resp, max_bytes)",
                "bounded_response_stream(resp, 0)",
            ),
            ("before_deadline(deadline,", "before_deadline(None,"),
            ("String::from_utf8", "String::from_utf8_lossy"),
        ] {
            assert!(
                emit(&MODEL.replace(old, new), request, "probe").is_err(),
                "{old}"
            );
        }
    }
}
