//! Resolve factory methods against the checked proxy, policy and cookie bindings.
use quote::ToTokens;
use syn::{ImplItem, Item, Type, visit_mut::VisitMut};

const MODEL: &str = include_str!("http_factory.rs.in");

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn project(src: &str, pool: bool) -> Result<Vec<Item>, String> {
    let mut f = syn::parse_file(src).map_err(|e| e.to_string())?;
    StripDocs.visit_file_mut(&mut f);
    f.items.retain_mut(|item| match item {
        Item::Enum(e) => !pool && e.ident == "OutboundProxyPolicy",
        Item::Struct(s) => !pool && (s.ident == "HttpClientFactory" || s.ident == "RequestOrigin"),
        Item::Static(s) => {
            !pool
                && (s.ident == "ASYNC_SYSTEM_PROXY_RESOLUTION_PERMIT"
                    || s.ident == "SYSTEM_PROXY_CACHE")
        }
        Item::Fn(f) => {
            !pool
                && (f.sig.ident == "resolve_proxy_route"
                    || f.sig.ident == "cached_system_proxy_decision")
        }
        Item::Impl(i) if i.trait_.is_none() => {
            let Type::Path(t) = &*i.self_ty else {
                return false;
            };
            if !pool && t.path.is_ident("RequestOrigin") {
                return true;
            }
            if !t.path.is_ident(if pool {
                "RouteAwareClientPool"
            } else {
                "HttpClientFactory"
            }) {
                return false;
            }
            i.items.retain(|member| {
                let ImplItem::Fn(method) = member else {
                    return false;
                };
                if pool {
                    return method.sig.ident == "with_builder";
                }
                matches!(
                    method.sig.ident.to_string().as_str(),
                    "new"
                        | "with_sensitive_header_protection"
                        | "protects_sensitive_headers"
                        | "with_network_policy"
                        | "network_policy"
                        | "with_outbound_proxy_policy"
                        | "with_system_proxy_fallback"
                        | "allows_system_proxy_fallback"
                        | "with_chatgpt_cookies"
                        | "chatgpt_cookie_store"
                        | "outbound_proxy_policy"
                        | "resolve_proxy_route"
                        | "resolve_proxy_route_async"
                        | "cached_proxy_route"
                )
            });
            !i.items.is_empty()
        }
        _ => false,
    });
    Ok(f.items)
}

pub fn emit(src: &str, pool: &str, package: &str) -> Result<String, String> {
    let mut items = project(src, false)?;
    items.extend(project(pool, true)?);
    let expected = syn::parse_file(MODEL).map_err(|e| e.to_string())?;
    let tokens = |i: &Item| i.to_token_stream().to_string();
    if !items
        .iter()
        .map(tokens)
        .eq(expected.items.iter().map(tokens))
    {
        return Err("unsupported HTTP factory, origin, or initial pool policy".into());
    }
    let Item::Enum(policy) = &items[1] else {
        return Err("missing proxy policy".into());
    };
    let variants = policy
        .variants
        .iter()
        .map(|v| v.ident.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(include_str!("http_factory.blood")
        .replace("@POLICY@", &variants)
        .replace("@HTTP@", package))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_factory_state_and_policy_boundaries() {
        let code = emit(MODEL, MODEL, "demo").unwrap();
        assert!(code.contains("ReqwestDefault, RespectSystemProxy"));
        assert!(code.contains("demo.proxy.route("));
        assert!(code.contains("fork {"));
        for (old, new) in [
            ("Semaphore::const_new(1)", "Semaphore::const_new(2)"),
            ("cache.try_lock()", "cache.lock()"),
            ("let _permit = permit;", "drop(permit);"),
            ("self.cached_proxy_route(&request_url)", "None"),
            ("tokio::task::spawn_blocking", "tokio::task::spawn"),
            (
                "system_proxy_fallback: false",
                "system_proxy_fallback: true",
            ),
            (
                "self.protect_sensitive_headers = true",
                "self.protect_sensitive_headers = false",
            ),
            (
                "self.network_policy = policy",
                "self.network_policy = NetworkPolicy::unmanaged()",
            ),
            (
                "== OutboundProxyPolicy::ReqwestDefault",
                "!= OutboundProxyPolicy::ReqwestDefault",
            ),
            ("!cookies.is_empty()", "cookies.is_empty()"),
            ("proxy_resolution_url(request_url)", "request_url"),
            (
                "OutboundProxyRoute::Direct",
                "OutboundProxyRoute::TransportDefault",
            ),
            ("Some(443)", "Some(80)"),
            ("direct_proxy: false", "direct_proxy: true"),
            (
                "CustomCaFallback::Disabled",
                "CustomCaFallback::LegacyDirect",
            ),
        ] {
            let changed = MODEL.replace(old, new);
            assert!(emit(&changed, &changed, "demo").is_err(), "{old}");
        }
    }
}
