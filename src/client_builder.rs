//! Lower the value-only HTTP builder before a host selects a transport.
use quote::ToTokens;
use syn::{Expr, FnArg, ImplItem, Item, Pat, Stmt, Type, visit_mut::VisitMut};

const MODEL: &str = include_str!("client_builder.rs.in");

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn project(src: &str, model: &syn::File) -> Result<syn::File, String> {
    let methods = model
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(i) if i.trait_.is_none() => Some(&i.items),
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            ImplItem::Fn(f) => Some(&f.sig.ident),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut file = syn::parse_file(src).map_err(|e| e.to_string())?;
    file.items.retain_mut(|item| match item {
        Item::Struct(s) => s.ident == "HttpClientBuilder",
        Item::Enum(e) => e.ident == "TlsBackend",
        Item::Impl(i) if matches!(&*i.self_ty, Type::Path(t) if t.path.is_ident("HttpClientBuilder")) => {
            if let Some((_,path,_)) = &i.trait_ { return path.is_ident("Default"); }
            i.items.retain(|item| matches!(item, ImplItem::Fn(f) if methods.contains(&&f.sig.ident)));
            !i.items.is_empty()
        }
        _=>false
    });
    StripDocs.visit_file_mut(&mut file);
    Ok(file)
}

fn value(expr: &Expr) -> Result<String, String> {
    match expr {
        Expr::Lit(l) if matches!(l.lit, syn::Lit::Bool(_)) => Ok(l.to_token_stream().to_string()),
        Expr::Path(p) => match p.to_token_stream().to_string().as_str() {
            "TlsBackend :: Rustls" => Ok(".Rustls".into()),
            "RequestLogging :: Disabled" => Ok("false".into()),
            "headers" => Ok("move headers".into()),
            "redirect_observed" => Ok("redirect_observed.share()".into()),
            "key" => Ok("key.share()".into()),
            "interval" | "timeout" => Ok(p.path.segments[0].ident.to_string()),
            _ => Err("unknown builder value".into()),
        },
        Expr::Tuple(t) => {
            let args = t.elems.iter().map(value).collect::<Result<Vec<_>, _>>()?;
            Ok(format!("({})", args.join(", ")))
        }
        Expr::Call(c)
            if matches!(&*c.func,Expr::Path(p) if p.path.is_ident("Some")) && c.args.len() == 1 =>
        {
            Ok(format!(".Some({})", value(&c.args[0])?))
        }
        _ => Err("unsupported setter expression".into()),
    }
}

pub fn emit(src: &str, package: &str) -> Result<String, String> {
    let model = syn::parse_file(MODEL).map_err(|e| e.to_string())?;
    let file = project(src, &model)?;
    if file.to_token_stream().to_string() != model.into_token_stream().to_string() {
        return Err("unsupported HTTP builder defaults or updates".into());
    }
    let mut code = format!(
        "namespace {package}.client_builder\n\n{}",
        include_str!("client_builder.blood").replace("@HTTP@", package)
    );
    for item in file.items {
        let Item::Impl(i) = item else { continue };
        for member in i.items {
            let ImplItem::Fn(f) = member else { continue };
            let Some(Stmt::Expr(Expr::Path(last), None)) = f.block.stmts.last() else {
                continue;
            };
            if !last.path.is_ident("self") {
                continue;
            }
            let mut args = vec!["move b: HttpClientBuilder".to_owned()];
            for arg in f.sig.inputs.iter().skip(1) {
                let FnArg::Typed(a) = arg else {
                    return Err("expected typed argument".into());
                };
                let Pat::Ident(name) = &*a.pat else {
                    return Err("expected parameter name".into());
                };
                let id = &name.ident;
                args.push(match a.ty.to_token_stream().to_string().as_str() {
                    "HeaderMap" => format!("move {id}: Vec<{package}.redirect.Header>"),
                    "Duration" => format!("{id}: u64"),
                    "Arc < AtomicBool >" => format!("{id}: std.sync.Shared<std.sync.Atomic<bool>>"),
                    "Arc < HttpClientReuseKey >" => {
                        format!("{id}: {package}.proxy.HttpClientReuseKey")
                    }
                    _ => return Err("unsupported builder argument".into()),
                });
            }
            code.push_str(&format!(
                "\npub fn HttpClientBuilder.{}({}) -> HttpClientBuilder {{\n",
                f.sig.ident,
                args.join(", ")
            ));
            for stmt in &f.block.stmts[..f.block.stmts.len() - 1] {
                let Stmt::Expr(Expr::Assign(assign), Some(_)) = stmt else {
                    return Err("expected assignment".into());
                };
                let Expr::Field(field) = &*assign.left else {
                    return Err("expected field".into());
                };
                let name = field.member.to_token_stream();
                if name.to_string() == "redirect_observed" {
                    code.push_str("    release_observer(move b.redirect_observed)\n");
                } else if name.to_string() == "reuse_key" {
                    code.push_str("    release_key(move b.reuse_key)\n");
                }
                code.push_str(&format!("    b.{name} = {}\n", value(&assign.right)?));
            }
            code.push_str("    move b\n}\n");
        }
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_builder_policy_and_ownership() {
        let code = emit(MODEL, "sample").unwrap();
        assert!(code.contains("b.default_headers = .Some(move headers)"));
        assert!(code.contains("b.http2_keep_alive = .Some((interval, timeout))"));
        assert!(code.contains("sample.redirect.Header"));
        assert!(
            code.contains("release_key(move b.reuse_key)\n    b.reuse_key = .Some(key.share())")
        );
        assert!(code.contains("release_observer(move b.redirect_observed)\n    b.redirect_observed = .Some(redirect_observed.share())"));
        for (from, to) in [
            ("follow_redirects: true", "follow_redirects: false"),
            ("Some(redirect_observed)", "None"),
            (".with_tls_backend_fallback()", ""),
            ("if explicit_roots", "if !explicit_roots"),
            ("https_only(true)", "https_only(false)"),
            (
                "tls_built_in_root_certs(false)",
                "tls_built_in_root_certs(true)",
            ),
            ("self.reuse_key = Some(key)", "self.reuse_key = None"),
            ("key.fallback.set(())", "key.fallback.get()"),
            (
                "key.proxy == ProxyRouting::Direct",
                "key.proxy != ProxyRouting::Direct",
            ),
            (
                "ProxyRouting::Direct => builder.no_proxy()",
                "ProxyRouting::Direct => builder",
            ),
            ("Ordering::Relaxed", "Ordering::Acquire"),
            ("if !self.follow_redirects", "if self.follow_redirects"),
            (
                "self.follow_redirects = false",
                "self.follow_redirects = true",
            ),
            ("TlsBackend::Rustls", "TlsBackend::TransportDefault"),
            ("RequestLogging::Disabled", "RequestLogging::Enabled"),
            ("(interval, timeout)", "(timeout, interval)"),
            (
                "self.default_headers.take()",
                "self.default_headers.clone()",
            ),
        ] {
            assert!(emit(&MODEL.replace(from, to), "sample").is_err(), "{from}");
        }
    }
}
