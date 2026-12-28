//! Compile route-scoped fallback. Pin the retry predicates and sensitive
//! error exclusions. Permit additional vetoes but never relax them silently.
use quote::ToTokens;
use std::{fs, path::Path};
use syn::{Expr, ImplItem, Item, Lit, visit_mut::VisitMut};
const PATTERN: &str = include_str!("tls_fallback.rs.in");

#[derive(Default)]
struct Policy {
    cap: Option<usize>,
    veto: Vec<String>,
    alerts: Vec<String>,
}
fn literal(e: &Expr) -> Option<String> {
    if let Expr::Lit(l) = e
        && let Lit::Str(s) = &l.lit
        && l.attrs.is_empty()
    {
        return Some(s.value());
    }
    None
}
impl VisitMut for Policy {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        if c.ident == "MAX_CACHED_RUSTLS_DESTINATIONS"
            && let Expr::Lit(l) = &*c.expr
            && let Lit::Int(v) = &l.lit
            && l.attrs.is_empty()
            && v.suffix().is_empty()
        {
            self.cap = v.base10_parse().ok();
            *c.expr = syn::parse_quote!(0);
        }
        syn::visit_mut::visit_item_const_mut(self, c);
    }
    fn visit_expr_array_mut(&mut self, a: &mut syn::ExprArray) {
        if let Some(markers) = a.elems.iter().map(literal).collect::<Option<Vec<_>>>() {
            self.veto.extend(markers);
            a.elems.clear();
        }
        syn::visit_mut::visit_expr_array_mut(self, a);
    }
    fn visit_expr_method_call_mut(&mut self, m: &mut syn::ExprMethodCall) {
        if m.method == "contains"
            && let Some(value) = m.args.first().and_then(literal)
        {
            self.alerts.push(value);
        }
        syn::visit_mut::visit_expr_method_call_mut(self, m);
    }
}
fn parse(text: &str) -> Result<syn::File, String> {
    syn::parse_file(text).map_err(|e| e.to_string())
}
fn normalize(mut f: syn::File) -> (String, Policy) {
    let mut p = Policy::default();
    p.visit_file_mut(&mut f);
    (f.into_token_stream().to_string(), p)
}
fn emit(f: syn::File, ns: &str) -> Result<String, String> {
    let (parent, _) = ns
        .rsplit_once('.')
        .ok_or("tls-fallback needs a parent namespace")?;
    let (shape, policy) = normalize(f);
    let (expected, required) = normalize(parse(PATTERN)?);
    if shape != expected || !required.veto.iter().all(|s| policy.veto.contains(s)) {
        return Err("unsupported TLS retry, trust, or scope semantics".into());
    }
    let Some(cap @ 1..=4096) = policy.cap else {
        return Err("unsupported TLS cache bound".into());
    };
    let strings = |v: Vec<String>| -> Result<String, String> {
        v.iter()
            .map(|s| {
                if s.is_empty()
                    || !s
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || " -()".contains(c))
                {
                    return Err("unsupported TLS marker".to_string());
                }
                Ok(format!("{s:?}"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|s| s.join(", "))
    };
    let body = include_str!("tls_fallback.blood")
        .replace("@PARENT@", parent)
        .replace("@CAP@", &cap.to_string())
        .replace("@VETO@", &strings(policy.veto)?)
        .replace("@ALERTS@", &strings(policy.alerts)?);
    Ok(format!("namespace {ns}\n{body}"))
}
pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let read = |name: &str| {
        parse(&fs::read_to_string(root.join(name)).map_err(|e| format!("{name}: {e}"))?)
    };
    let mut f = read("tls_backend_fallback.rs")?;
    f.items.retain(|i| {
        !matches!(i, Item::Mod(m) if m.ident == "tests" && m.content.is_none()
            && m.attrs.iter().any(|a| a.path().is_ident("cfg")
                && a.parse_args::<syn::Ident>().is_ok_and(|id| id == "test")))
    });
    f.items.extend(
        read("outbound_proxy.rs")?.items.into_iter().filter(|i| match i {
            Item::Enum(e) => e.ident == "OutboundProxyRoute",
            Item::Impl(b) => b.trait_.is_some()
                && matches!(&*b.self_ty, syn::Type::Path(p) if p.path.is_ident("OutboundProxyRoute")),
            _ => false,
        }),
    );
    f.items.extend(
        read("route_aware_client_pool.rs")?
            .items
            .into_iter()
            .filter(|i| matches!(i,Item::Enum(e) if e.ident=="SelectedTlsBackend")),
    );
    for i in read("route_aware_client_pool/execution.rs")?.items {
        if let Item::Impl(mut b) = i
            && matches!(&*b.self_ty,syn::Type::Path(p) if p.path.is_ident("RouteAwareClientPool"))
        {
            b.items
                .retain(|i| matches!(i,ImplItem::Fn(m) if m.sig.ident=="retry_with_rustls"));
            if !b.items.is_empty() {
                f.items.push(Item::Impl(b));
            }
        }
    }
    emit(f, ns)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_and_additional_veto_are_compiled() {
        let src = PATTERN
            .replace("usize = 16", "usize = 7")
            .replace("\"expired\",", "\"expired\", \"trust failure\",");
        let out = emit(parse(&src).unwrap(), "probe.tls").unwrap();
        assert!(
            out.contains("return 7")
                && out.contains("\"trust failure\"")
                && out.contains("\"bad protocol version\"")
        );
    }
    #[test]
    fn rejects_relaxed_retry_and_cache_conditions() {
        for (a, b) in [
            ("!error.is_timeout()", "true"),
            ("\"expired\",", ""),
            ("bad protocol version", "protocol"),
            ("usize = 16", "usize = 0"),
            ("current_url.scheme() != \"https\"", "false"),
            ("proxy_pipe.is_some()", "false"),
            (
                "selected_tls_backend == SelectedTlsBackend::RustlsFallback",
                "false",
            ),
            (
                "set_remaining_timeout(&mut retry_request, timeout_deadline)?;",
                "",
            ),
        ] {
            assert!(
                emit(parse(&PATTERN.replace(a, b)).unwrap(), "probe.tls").is_err(),
                "{a}"
            );
        }
    }
}
