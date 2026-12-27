//! Explicit external rustls ABI. Only accept the Once-based installation
//! pattern, including its existing-host branch and signature capability check.
use quote::{ToTokens, quote};
use syn::{Expr, Item, Stmt, Visibility};
type R<T> = Result<T, String>;

fn eq(actual: &impl ToTokens, expected: proc_macro2::TokenStream) -> bool {
    actual.to_token_stream().to_string() == expected.to_string()
}

pub fn translate(file: &syn::File, ns: &str) -> R<String> {
    let mut scheme = None;
    let mut entry = None;
    let mut query = None;
    let mut once = false;
    if !file.attrs.is_empty() {
        return Err("conditional provider module".into());
    }
    for item in &file.items {
        match item {
            Item::Use(_)
                if !once
                    && eq(
                        item,
                        quote!(
                            use std::sync::Once;
                        ),
                    ) =>
            {
                once = true
            }
            Item::Const(c)
                if scheme.is_none()
                    && c.attrs.is_empty()
                    && matches!(c.vis, Visibility::Inherited)
                    && eq(&c.ty, quote!(rustls::SignatureScheme)) =>
            {
                scheme = Some(c)
            }
            Item::Fn(f) if f.attrs.iter().all(|a| a.path().is_ident("doc")) => match f.vis {
                Visibility::Public(_) if entry.is_none() => entry = Some(f),
                Visibility::Inherited if query.is_none() => query = Some(f),
                _ => return Err("unsupported provider visibility".into()),
            },
            _ => return Err("unsupported provider item".into()),
        }
    }
    let c = scheme.ok_or("missing scheme")?;
    let required = &c.ident;
    let scheme = if eq(
        &c.expr,
        quote!(rustls::SignatureScheme::ECDSA_NISTP521_SHA512),
    ) {
        0x0603_u16
    } else {
        return Err("unbound rustls signature scheme".into());
    };
    let test = query.ok_or("missing provider check")?;
    let check = &test.sig.ident;
    let Some(syn::FnArg::Typed(arg)) = test.sig.inputs.first() else {
        return Err("missing provider argument".into());
    };
    let syn::Pat::Ident(p) = &*arg.pat else {
        return Err("expected provider name".into());
    };
    let provider = &p.ident;
    if !once
        || !eq(
            &test.sig,
            quote!(fn #check(#provider:&rustls::crypto::CryptoProvider)->bool),
        )
        || !eq(
            &test.block,
            quote!({#provider.signature_verification_algorithms.supported_schemes().contains(&#required)}),
        )
    {
        return Err("unrecognized signature check".into());
    }
    let init = entry.ok_or("missing provider initializer")?;
    let name = &init.sig.ident;
    let [
        Stmt::Item(Item::Static(lock)),
        Stmt::Expr(Expr::MethodCall(call), Some(_)),
    ] = init.block.stmts.as_slice()
    else {
        return Err("expected static Once and call".into());
    };
    let id = &lock.ident;
    if !crate::ident(&name.to_string())
        || !crate::ident(&check.to_string())
        || !eq(&init.sig, quote!(fn #name()))
        || !eq(lock, quote!(static #id: Once = Once::new();))
        || !eq(&call.receiver, quote!(#id))
        || call.method != "call_once"
        || !call.attrs.is_empty()
        || call.turbofish.is_some()
        || call.args.len() != 1
    {
        return Err("unsupported Once initialization".into());
    }
    let Expr::Closure(closure) = &call.args[0] else {
        return Err("expected initializer".into());
    };
    let Expr::Block(block) = &*closure.body else {
        return Err("expected initializer block".into());
    };
    if !closure.attrs.is_empty()
        || closure.lifetimes.is_some()
        || closure.constness.is_some()
        || closure.movability.is_some()
        || closure.asyncness.is_some()
        || closure.capture.is_some()
        || !closure.inputs.is_empty()
        || !matches!(closure.output, syn::ReturnType::Default)
        || !block.attrs.is_empty()
        || block.label.is_some()
    {
        return Err("unsupported closure".into());
    }
    let [install, Stmt::Local(local), Stmt::Macro(assertion)] = block.block.stmts.as_slice() else {
        return Err("incomplete provider checks".into());
    };
    if !eq(
        install,
        quote!(if rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .is_err()
        {
            return;
        }),
    ) {
        return Err("expected host provider preservation".into());
    }
    let syn::Pat::TupleStruct(pat) = &local.pat else {
        return Err("expected installed provider".into());
    };
    let Some(syn::Pat::Ident(bound)) = pat.elems.first() else {
        return Err("expected provider binding".into());
    };
    let current = &bound.ident;
    let Some((_, diverge)) = local.init.as_ref().and_then(|i| i.diverge.as_ref()) else {
        return Err("expected missing-provider check".into());
    };
    let Expr::Block(b) = &**diverge else {
        return Err("expected failure block".into());
    };
    let [Stmt::Macro(panic)] = b.block.stmts.as_slice() else {
        return Err("expected panic".into());
    };
    let message = panic
        .mac
        .parse_body::<syn::LitStr>()
        .map_err(|e| e.to_string())?;
    if !eq(
        local,
        quote!(let Some(#current)=rustls::crypto::CryptoProvider::get_default() else{panic!(#message);};),
    ) {
        return Err("unexpected provider lookup".into());
    }
    let args = assertion
        .mac
        .parse_body_with(syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated)
        .map_err(|e| e.to_string())?;
    if !assertion.attrs.is_empty()
        || !assertion.mac.path.is_ident("assert")
        || args.len() != 2
        || !eq(&args[0], quote!(#check(#current)))
        || !matches!(&args[1],Expr::Lit(l) if matches!(l.lit,syn::Lit::Str(_)))
    {
        return Err("expected mandatory scheme assertion".into());
    }
    Ok(format!(
        r#"namespace {ns}

extern service Rustls {{
    fn install_aws_lc_once() -> u8 = "r2b_rustls_install_aws_lc_once"
    fn has_default() -> u8 = "r2b_rustls_has_default"
    fn supports(scheme: u16) -> u8 = "r2b_rustls_supports"
}}

pub enum ProviderError {{ Missing, UnsupportedScheme }}

priv fn {check}() -> bool needs {{ Rustls }} {{
    Rustls.supports(0x{scheme:04x}) != 0
}}

pub fn {name}() needs {{ Rustls }} fails {{ ProviderError }} {{
    if Rustls.install_aws_lc_once() == 0 {{ return }}
    if Rustls.has_default() == 0 {{ fail ProviderError.Missing }}
    if !{check}() {{ fail ProviderError.UnsupportedScheme }}
}}
"#
    ))
}

pub const PACKAGE: &str = "codex-utils-rustls-provider";
const NS: &str = "codex_packages.p_codex_utils_rustls_provider";

pub fn library(
    root: &std::path::Path,
    pkg: &serde_json::Value,
    ns: &str,
    target: &crate::target::Target,
    exports: &mut std::collections::BTreeMap<String, usize>,
) -> R<String> {
    let targets = pkg["targets"].as_array().ok_or("provider targets")?;
    let deps = pkg["dependencies"].as_array().ok_or("provider deps")?;
    let [dep] = deps.as_slice() else {
        return Err("unexpected provider dependencies".into());
    };
    let targets = targets
        .iter()
        .filter(|t| !matches!(t["kind"][0].as_str(), Some("test" | "example" | "bench")))
        .collect::<Vec<_>>();
    let [lib] = targets.as_slice() else {
        return Err("expected one provider library".into());
    };
    if ns != NS
        || lib["kind"] != serde_json::json!(["lib"])
        || dep["name"] != "rustls"
        || dep["source"] != "registry+https://github.com/rust-lang/crates.io-index"
        || !dep["kind"].is_null()
        || !dep["rename"].is_null()
        || dep["optional"] != false
        || dep["uses_default_features"] != false
        || !matches!(dep["req"].as_str(), Some("^0.23.46" | "=0.23.46"))
        || dep["features"] != serde_json::json!(["aws_lc_rs", "std"])
    {
        return Err("unmatched rustls dependency or target".into());
    }
    let manifest = crate::cargo::inside(
        root,
        pkg["manifest_path"]
            .as_str()
            .ok_or("missing provider manifest")?,
    )?;
    let source = crate::cargo::inside(
        manifest.parent().ok_or("missing provider directory")?,
        lib["src_path"].as_str().ok_or("missing provider source")?,
    )?;
    let mut file = syn::parse_file(&std::fs::read_to_string(source).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    target.resolve(&mut file)?;
    let code = translate(&file, ns)?;
    for item in &file.items {
        if let Item::Fn(f) = item
            && matches!(f.vis, Visibility::Public(_))
        {
            exports.insert(f.sig.ident.to_string(), 0);
        }
    }
    Ok(code)
}

// Consume only a direct, unconditional leading call. The original body stays
// in a separate namespace, so normal lowering cannot reorder it with setup.
pub fn program(
    file: &mut syn::File,
    imports: &mut std::collections::BTreeMap<String, (String, usize)>,
) -> R<String> {
    let main = file
        .items
        .iter_mut()
        .find_map(|i| match i {
            Item::Fn(f) if f.sig.ident == "main" => Some(f),
            _ => None,
        })
        .ok_or("missing provider caller")?;
    let Some(Stmt::Expr(Expr::Call(call), _)) = main.block.stmts.first() else {
        return Err("expected provider initialization first".into());
    };
    let Expr::Path(path) = &*call.func else {
        return Err("expected direct initializer".into());
    };
    let key = path.to_token_stream().to_string().replace(' ', "");
    let prefix = format!("{NS}.");
    let (symbol, 0) = imports
        .get(&key)
        .cloned()
        .ok_or("unbound provider initializer")?
    else {
        return Err("provider arguments".into());
    };
    if !call.attrs.is_empty()
        || !call.args.is_empty()
        || !path.attrs.is_empty()
        || !symbol.starts_with(&prefix)
    {
        return Err("unsupported provider call".into());
    }
    main.block.stmts.remove(0);
    imports.retain(|_, (s, _)| !s.starts_with(&prefix));
    let body = rust2blood::translate_program(file, "app_body", imports)?;
    Ok(format!(
        r#"{body}

namespace program

pub fn main() -> u8 needs {{ std.sys.Stdio }} fails {{ std.sys.IoError }} {{
    provide {{ {NS}.Rustls }} {{
        {symbol}() catch {{
            {NS}.ProviderError.Missing => {{ return 2 }},
            {NS}.ProviderError.UnsupportedScheme => {{ return 3 }},
        }}
    }}
    app_body.main()?
}}
"#
    ))
}
