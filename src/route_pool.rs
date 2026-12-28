use quote::ToTokens;
use std::{fs, path::Path};
use syn::{Expr, ImplItem, Item, Lit, Type};

const MODEL: &str = include_str!("route_pool.rs.in");

fn policy(text: &str) -> Result<(String, usize), String> {
    let mut file = syn::parse_file(text).map_err(|e| e.to_string())?;
    let mut capacity = None;
    for item in &mut file.items {
        if let Item::Const(c) = item
            && c.ident == "MAX_CACHED_ROUTES"
            && let Expr::Lit(l) = &mut *c.expr
            && let Lit::Int(n) = &mut l.lit
            && n.suffix().is_empty()
        {
            capacity = n.base10_parse::<usize>().ok().filter(|v| *v > 0);
            *n = syn::parse_quote!(0);
        }
    }
    file.items.retain_mut(|item| match item {
        Item::Const(c) => c.ident == "MAX_CACHED_ROUTES",
        Item::Enum(e) => e.ident == "CustomCaFallback" || e.ident == "SelectedTlsBackend",
        Item::Struct(s) => s.ident == "ClientBuildState",
        Item::Impl(i) if i.trait_.is_none() && matches!(&*i.self_ty, Type::Path(t) if t.path.is_ident("RouteAwareClientPool")) => {
            i.items.retain(|m| matches!(m, ImplItem::Fn(f) if matches!(f.sig.ident.to_string().as_str(),
                "client_for_url_with_resolver" | "follows_redirects_manually" | "client_builder_for_route" | "rustls_client_for_route")));
            !i.items.is_empty()
        }
        _ => false,
    });
    Ok((
        file.items
            .iter()
            .map(|i| i.to_token_stream().to_string())
            .collect::<Vec<_>>()
            .join("\n"),
        capacity.ok_or("expected positive MAX_CACHED_ROUTES")?,
    ))
}

fn emit(text: &str, ns: &str) -> Result<String, String> {
    let (shape, cap) = policy(text)?;
    if shape != policy(MODEL)?.0 {
        return Err("unsupported route-aware transport selection or cache policy".into());
    }
    let parent = ns.rsplit_once('.').ok_or("missing HTTP namespace")?.0;
    let body = include_str!("route_pool.blood")
        .replace("@PARENT@", parent)
        .replace("@CAP@", &cap.to_string());
    Ok(format!("namespace {ns}\n{body}"))
}

pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let path = root.join("route_aware_client_pool.rs");
    emit(
        &fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        ns,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_capacity_but_rejects_changed_selection() {
        let run = |s: &str| emit(s, "lib.route_pool");
        assert!(
            run(&MODEL.replace("usize = 16", "usize = 7"))
                .unwrap()
                .contains("len() >= 7")
        );
        for (before, after) in [
            ("usize = 16", "usize = 0"),
            ("identity.is_none()", "false"),
            ("clients.len() >=", "clients.len() >"),
            ("self.direct_proxy", "false"),
            ("self.rustls_clients.is_some()", "true"),
            (".with_rustls_tls()", ".with_default_tls()"),
            ("client_builder = client_builder.without_redirects();", ""),
        ] {
            assert!(run(&MODEL.replace(before, after)).is_err(), "{before}");
        }
    }
}
