//! Bind the buffered RequestBuilder methods to a Blood draft and the
//! redirect module's request representation. Drivers own transport I/O.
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
                block
                    .items
                    .retain(|i| !matches!(i,ImplItem::Fn(f) if f.sig.ident=="body_stream"));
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
const CLIENT: &str = include_str!("http_client.rs.in");

fn client_shape(source: &str) -> Result<(String, Vec<(String, String)>), String> {
    let mut file = syn::parse_file(source).map_err(|e| e.to_string())?;
    file.items.retain(|item| match item {
        Item::Struct(s) => s.ident == "HttpClient" || s.ident == "TransportClient",
        Item::Enum(e) => e.ident == "HttpClientBackend",
        Item::Impl(i) => {
            let syn::Type::Path(p) = &*i.self_ty else {
                return false;
            };
            p.path.is_ident("HttpClient")
                || (p.path.is_ident("TransportClient") && i.trait_.is_some())
        }
        _ => false,
    });
    let mut verbs = Vec::new();
    Normalize.visit_file_mut(&mut file);
    for item in &mut file.items {
        let Item::Impl(block) = item else { continue };
        for method in &mut block.items {
            let ImplItem::Fn(f) = method else { continue };
            let name = f.sig.ident.to_string();
            if !matches!(name.as_str(), "get" | "head" | "post" | "delete") {
                continue;
            }
            let bad = "unsupported HTTP method wrapper";
            let [syn::Stmt::Expr(syn::Expr::MethodCall(call), None)] = f.block.stmts.as_mut_slice()
            else {
                return Err(bad.into());
            };
            let Some(syn::Expr::Path(path)) = call.args.first_mut() else {
                return Err(bad.into());
            };
            let last = path.path.segments.last_mut().ok_or(bad)?;
            let verb = last.ident.to_string();
            if !matches!(
                verb.as_str(),
                "GET"
                    | "HEAD"
                    | "POST"
                    | "DELETE"
                    | "PUT"
                    | "PATCH"
                    | "OPTIONS"
                    | "CONNECT"
                    | "TRACE"
            ) {
                return Err(bad.into());
            }
            last.ident = syn::parse_quote!(GET);
            verbs.push((name, verb));
        }
    }
    Ok((file.into_token_stream().to_string(), verbs))
}
fn client_api(source: &str, parent: &str) -> Result<String, String> {
    let (shape, verbs) = client_shape(source)?;
    if shape != client_shape(CLIENT)?.0 {
        return Err("unsupported HTTP client dispatch or logging policy".into());
    }
    let mut output = include_str!("http_client.blood").replace("@PARENT@", parent);
    for (name, verb) in verbs {
        output.push_str(&format!("pub fn HttpClient.{name}(c: HttpClient, move url: std.url.Url) -> RequestBuilder {{ c.request(\"{verb}\",move url) }}\n"));
    }
    Ok(output)
}
pub fn translate(path: &Path, ns: &str) -> Result<String, String> {
    let read = |name: &str| fs::read_to_string(path.join(name)).map_err(|e| format!("{name}: {e}"));
    let client = read("client.rs")?;
    check_hops(&read("route_aware_client_pool/execution.rs")?, &client)?;
    let mut code = emit(&read("request_draft.rs")?, &read("request_builder.rs")?, ns)?;
    let (parent, _) = ns.rsplit_once('.').ok_or("missing HTTP parent")?;
    code.push_str(&client_api(&client, parent)?);
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_dispatch_tracks_methods_and_rejects_changed_backends() {
        let code = client_api(&CLIENT.replace("Method::GET", "Method::PATCH"), "demo").unwrap();
        assert!(code.contains("c.request(\"PATCH\""));
        assert!(
            client_api(
                &CLIENT.replace("RequestBuilder::direct", "RequestBuilder::routed"),
                "demo"
            )
            .is_err()
        );
        assert!(client_api(&CLIENT.replace("Method::GET", "other::GET"), "demo").is_err());
        assert!(
            emit(
                DRAFT,
                &BUILDER.replace("pool.send", "pool.replay"),
                "app.draft"
            )
            .is_err()
        );
    }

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
            (".acquire(&current_url)", ".acquire(&original_url)"),
            ("previous_route != &current_route", "false"),
            (
                "redirect_observed.store(/*val*/ true",
                "redirect_observed.store(false",
            ),
            (
                "HttpResponse::new(response, permit)",
                "HttpResponse::unmanaged(response)",
            ),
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
