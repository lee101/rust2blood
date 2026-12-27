//! Bind the buffered RequestBuilder methods to a Blood draft and the
//! redirect module's request representation. Transport dispatch and
//! async streams have their own ownership and are not emitted here.
use quote::ToTokens;
use std::{fs, path::Path};
use syn::{ImplItem, Item, visit_mut::VisitMut};

const DRAFT: &str = include_str!("request_draft.rs.in");
const BUILDER: &str = include_str!("request_builder.rs.in");
struct Normalize;
impl VisitMut for Normalize {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn shape(src: &str, builder: bool) -> Result<String, String> {
    let mut file = syn::parse_file(src).map_err(|e| e.to_string())?;
    if builder {
        file.items.retain(|item| {
            !matches!(item, Item::Mod(m) if m.ident=="tests" && m.content.is_none()
                && m.attrs.iter().any(|a|a.path().is_ident("cfg")
                    && a.parse_args::<syn::Ident>().is_ok_and(|id|id=="test")))
        });
        for item in &mut file.items {
            if let Item::Impl(block) = item
                && block.trait_.is_none()
                && matches!(&*block.self_ty,syn::Type::Path(p) if p.path.is_ident("RequestBuilder"))
            {
                block.items.retain(|i| !matches!(i,ImplItem::Fn(f) if f.sig.ident=="body_stream" || f.sig.ident=="send"));
            }
        }
    }
    Normalize.visit_file_mut(&mut file);
    Ok(file.into_token_stream().to_string())
}

const HOPS: &str = include_str!("request_hops.rs.in");

fn check_hops(execution: &str, client: &str) -> Result<(), String> {
    let mut file = syn::parse_file(execution).map_err(|e| e.to_string())?;
    let defaults = syn::parse_file(client).map_err(|e| e.to_string())?;
    file.items.retain_mut(|item| match item {
        Item::Impl(block) if block.trait_.is_none()
            && matches!(&*block.self_ty,syn::Type::Path(p) if p.path.is_ident("RouteAwareClientPool")) => {
                block.items.retain(|i| matches!(i,ImplItem::Fn(f) if f.sig.ident=="send_authorized"));
                !block.items.is_empty()
            }
        Item::Fn(f) => f.sig.ident=="set_remaining_timeout",
        _ => false,
    });
    file.items.extend(
        defaults
            .items
            .into_iter()
            .filter(|item| matches!(item,Item::Fn(f) if f.sig.ident=="apply_default_headers")),
    );
    Normalize.visit_file_mut(&mut file);
    if file.to_token_stream().to_string() != shape(HOPS, false)? {
        return Err("unsupported route-aware header, replay or timeout policy".into());
    }
    Ok(())
}

fn emit(draft: &str, builder: &str, ns: &str) -> Result<String, String> {
    let (parent, _) = ns
        .rsplit_once('.')
        .ok_or("request-draft needs a parent namespace")?;
    for (src, pattern, is_builder) in [(draft, DRAFT, false), (builder, BUILDER, true)] {
        if shape(src, is_builder)? != shape(pattern, is_builder)? {
            return Err(format!(
                "unsupported HTTP {} semantics",
                if is_builder { "builder" } else { "draft" }
            ));
        }
    }
    let body = include_str!("request_draft.blood").replace("@PARENT@", parent);
    Ok(format!("namespace {ns}\n{body}"))
}
pub fn translate(path: &Path, ns: &str) -> Result<String, String> {
    let read = |name: &str| fs::read_to_string(path.join(name)).map_err(|e| format!("{name}: {e}"));
    check_hops(
        &read("route_aware_client_pool/execution.rs")?,
        &read("client.rs")?,
    )?;
    emit(&read("request_draft.rs")?, &read("request_builder.rs")?, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_checked_replay_and_deadline_policy() {
        let (execution, defaults) = HOPS
            .split_once("pub(crate) fn apply_default_headers")
            .unwrap();
        let defaults = format!("pub(crate) fn apply_default_headers{defaults}");
        check_hops(execution, &defaults).unwrap();
        for (a, b) in [
            ("!private_body", "true"),
            ("!remaining.is_zero()", "true"),
            ("redirects >= MAX_REDIRECTS", "false"),
        ] {
            assert!(check_hops(&execution.replace(a, b), &defaults).is_err());
        }
        assert!(
            check_hops(
                execution,
                &defaults.replace("!headers.contains_key", "headers.contains_key")
            )
            .is_err()
        );
    }

    #[test]
    fn preserves_request_and_header_semantics() {
        assert!(
            emit(DRAFT, BUILDER, "app.draft")
                .unwrap()
                .contains("app.redirect.Request")
        );
        for (a, b) in [
            ("builder.headers(headers)", "builder"),
            ("request.timeout().copied()", "None"),
            ("private_body: false", "private_body: true"),
        ] {
            assert!(emit(&DRAFT.replace(a, b), BUILDER, "app.draft").is_err());
        }
        for (a, b) in [
            ("set_sensitive(true)", "set_sensitive(false)"),
            ("if !protected", "if protected"),
            ("application/json", "text/plain"),
            ("request.headers.push", "request.headers.clear"),
        ] {
            assert!(emit(DRAFT, &BUILDER.replace(a, b), "app.draft").is_err());
        }
    }
}
