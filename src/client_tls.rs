//! Check the PEM constructors and project the redacted transport route label.
use quote::ToTokens;
use syn::{Expr, ImplItem, Item, Lit, Pat, Stmt, Type, visit_mut::VisitMut};

const REFERENCE: &str = include_str!("client_tls.rs.in");

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

pub fn emit(source: &str, proxy: &str, package: &str) -> Result<String, String> {
    let parse = |text: &str| {
        let mut f = syn::parse_file(text).map_err(|e| e.to_string())?;
        StripDocs.visit_file_mut(&mut f);
        Ok::<_, String>(f)
    };
    let mut file = parse(source)?;
    let routes = parse(proxy)?;
    file.items
        .extend(routes.items.into_iter().filter(|i| match i {
            Item::Enum(e) => e.ident == "ClientRouteClass",
            Item::Impl(i) => {
                matches!(&*i.self_ty,Type::Path(p) if p.path.is_ident("ClientRouteClass"))
                    && i.trait_.as_ref().is_some_and(|(_, path, _)| {
                        path.segments.last().is_some_and(|s| s.ident == "Display")
                    })
            }
            _ => false,
        }));
    if file.to_token_stream().to_string() != parse(REFERENCE)?.into_token_stream().to_string() {
        return Err("unsupported strict TLS material, identity or route class".into());
    }
    let invalid = "missing route labels";
    let Some(Item::Impl(display)) = file.items.last() else {
        return Err(invalid.into());
    };
    let [ImplItem::Fn(fmt)] = display.items.as_slice() else {
        return Err(invalid.into());
    };
    let [Stmt::Expr(Expr::MethodCall(call), None)] = fmt.block.stmts.as_slice() else {
        return Err(invalid.into());
    };
    let Some(Expr::Match(m)) = call.args.first() else {
        return Err(invalid.into());
    };
    let mut names = Vec::new();
    let mut labels = Vec::new();
    for arm in &m.arms {
        let (Pat::Path(p), Expr::Lit(l)) = (&arm.pat, &*arm.body) else {
            return Err(invalid.into());
        };
        let Lit::Str(label) = &l.lit else {
            return Err(invalid.into());
        };
        let name = p.path.segments.last().ok_or(invalid)?.ident.to_string();
        labels.push(format!(".{name} => \"{}\"", label.value()));
        names.push(name);
    }
    Ok(include_str!("client_tls.blood")
        .replace("@HTTP@", package)
        .replace("@CLASSES@", &names.join(", "))
        .replace("@LABELS@", &labels.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_tls_material_and_route_diagnostics() {
        let emit_model = |s: &str| {
            let (src, classes) = s
                .split_once("#[derive(Debug, Clone, Copy, PartialEq, Eq)]")
                .unwrap();
            emit(
                src,
                &format!("#[derive(Debug, Clone, Copy, PartialEq, Eq)]{classes}"),
                "demo",
            )
        };
        let code = emit_model(REFERENCE).unwrap();
        assert!(code.contains(".WebSocket => \"wss\""));
        assert!(code.contains("demo.route_pool.Pool"));
        for (a, b) in [
            (
                "reqwest::Identity::from_pem",
                "reqwest::Certificate::from_pem",
            ),
            ("roots = RootCertStore::empty()", "roots = default_roots()"),
            ("key = PrivateKeyDer", "key = PublicKeyDer"),
            (
                "self.client_identity.is_some()",
                "self.client_identity.is_none()",
            ),
            ("Self::Api => \"api\"", "Self::Api => \"auth\""),
        ] {
            assert!(emit_model(&REFERENCE.replace(a, b)).is_err(), "{a}");
        }
    }
}
