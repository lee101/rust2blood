use quote::ToTokens;
use syn::{ImplItem, Item, Type, visit_mut::VisitMut};

const MODEL: &str = include_str!("response_frames.rs.in");

fn shape(text: &str) -> Result<String, String> {
    struct StripDocs;
    impl VisitMut for StripDocs {
        fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
            attrs.retain(|a| !a.path().is_ident("doc"));
        }
    }
    let mut file = syn::parse_file(text).map_err(|e| e.to_string())?;
    file.items.retain_mut(|item| match item {
        Item::Impl(i) if i.trait_.is_none()
            && matches!(&*i.self_ty, Type::Path(p) if p.path.is_ident("HttpResponse")) => {
            i.items.retain(|m| matches!(m, ImplItem::Fn(f) if matches!(f.sig.ident.to_string().as_str(),
                "new" | "codex_headers" | "into_http_response" | "error_for_status" | "error_for_status_ref")));
            true
        }
        Item::Impl(i) => matches!(&*i.self_ty, Type::Path(p)
            if p.path.segments.last().is_some_and(|s| s.ident == "PolicyBody")
                || p.path.is_ident("HttpResponse")),
        _ => true,
    });
    StripDocs.visit_file_mut(&mut file);
    Ok(file.into_token_stream().to_string())
}

pub(super) fn emit(text: &str, package: &str) -> Result<String, String> {
    if shape(text)? != shape(MODEL)? {
        return Err("unsupported response frame, permit or status policy".into());
    }
    Ok(include_str!("response_frames.blood").replace("@HTTP@", package))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_frame_ownership_and_revocation() {
        let code = emit(MODEL, "client").unwrap();
        assert!(code.contains("client.network_policy.NetworkPermit"));
        assert!(!code.contains("@HTTP@"));
        for (old, new) in [
            ("body.body = None;", ""),
            ("|| body.revoked.poll_unpin(cx).is_ready()", ""),
            ("self.permit.check()?;", ""),
            ("body.permit.check().is_err()", "false"),
            ("self.inner.headers()", "other.headers()"),
            ("http_body::Body::size_hint", "wrong_hint"),
            ("acquire(inner.url())", "acquire(other.url())"),
            ("reqwest::Response::from(response)", "other(response)"),
            ("&self.inner", "&other.inner"),
        ] {
            assert!(emit(&MODEL.replace(old, new), "client").is_err(), "{old}");
        }
    }
}
