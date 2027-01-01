//! Recognize a target-conditional Cargo linker directive without executing build.rs.
//! Never discard a linker flag for a platform where it actually applies.
use crate::target::Target;
use quote::{ToTokens, quote};
use syn::{Expr, Item, Lit, Stmt};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Link {
    #[default]
    Normal,
    MacObjC,
    Bubblewrap,
}

pub fn directive(source: &str, target: &Target) -> Result<Link, String> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    let unsupported = "unsupported custom build script";
    let [Item::Fn(main)] = file.items.as_slice() else {
        return Err(unsupported.into());
    };
    let [Stmt::Expr(Expr::If(branch), None)] = main.block.stmts.as_slice() else {
        return Err(unsupported.into());
    };
    let Expr::Binary(condition) = &*branch.cond else {
        return Err(unsupported.into());
    };
    let Expr::Call(ok) = &*condition.right else {
        return Err(unsupported.into());
    };
    let Some(Expr::Lit(os)) = ok.args.first() else {
        return Err(unsupported.into());
    };
    let Lit::Str(name) = &os.lit else {
        return Err(unsupported.into());
    };
    let [Stmt::Macro(print)] = branch.then_branch.stmts.as_slice() else {
        return Err(unsupported.into());
    };
    let flag = print
        .mac
        .parse_body::<syn::LitStr>()
        .map_err(|_| unsupported)?;
    if !flag.value().starts_with("cargo:rustc-link-arg=")
        || flag.value().contains(['{', '}', '\n', '\r'])
    {
        return Err(unsupported.into());
    }
    let expected = quote! {
        fn main() {
            if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok(#name) {
                println!(#flag);
            }
        }
    };
    if file.to_token_stream().to_string() != expected.to_string() {
        return Err(unsupported.into());
    }
    if target.dependency(&format!("cfg(target_os = {})", name.to_token_stream()), "")? {
        if name.value() == "macos" && flag.value() == "cargo:rustc-link-arg=-ObjC" {
            return Ok(Link::MacObjC);
        }
        return Err(format!(
            "unsupported active linker directive: {}",
            flag.value()
        ));
    }
    Ok(Link::Normal)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linker_effects_are_checked_before_omitting_the_script() {
        let script = r#"fn main(){if std::env::var("CARGO_CFG_TARGET_OS").as_deref()==Ok("macos"){println!("cargo:rustc-link-arg=-ObjC");}}"#;
        let target = |os: &str| {
            Target::parse(&format!(
                "target_pointer_width=\"64\"\ntarget_os=\"{os}\"\ntarget_arch=\"aarch64\""
            ))
            .unwrap()
        };
        assert_eq!(directive(script, &target("linux")).unwrap(), Link::Normal);
        assert_eq!(directive(script, &target("macos")).unwrap(), Link::MacObjC);
        assert!(directive(&script.replace("-ObjC", "-all_load"), &target("macos")).is_err());
        assert!(directive(&script.replace("macos", "linux"), &target("linux")).is_err());
        for changed in [
            script.replace("==", "!="),
            script.replace("fn main(){", "fn main(){extra();"),
            script.replace("CARGO_CFG_TARGET_OS", "OTHER"),
            script.replace("-ObjC", "{env}"),
        ] {
            assert!(directive(&changed, &target("linux")).is_err());
        }
    }
}

/// A Cargo TARGET forwarded by a build script. Never read the translator's
/// ambient variable of the same name or run arbitrary package code.
pub struct TargetEnv<'a> {
    pub key: String,
    pub triple: &'a str,
}
impl<'a> TargetEnv<'a> {
    pub fn parse(source: &str, triple: &'a str) -> Option<Self> {
        let mut file = syn::parse_file(source).ok()?;
        file.attrs.retain(|attr| !attr.path().is_ident("doc"));
        let [Item::Fn(main)] = file.items.as_slice() else {
            return None;
        };
        let [Stmt::Local(local), Stmt::Macro(print), ..] = main.block.stmts.as_slice() else {
            return None;
        };
        let syn::Pat::Ident(binding) = &local.pat else {
            return None;
        };
        let id = &binding.ident;
        let directive = print.mac.parse_body::<syn::LitStr>().ok()?;
        let text = directive.value();
        let key = text
            .strip_prefix("cargo:rustc-env=")?
            .strip_suffix(&format!("={{{id}}}"))?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return None;
        }
        let expected = quote! {
            fn main() -> Result<(), std::env::VarError> {
                let #id = std::env::var("TARGET")?;
                println!(#directive);
                println!("cargo:rerun-if-changed=build.rs");
                Ok(())
            }
        };
        if file.to_token_stream().to_string() != expected.to_string() {
            return None;
        }
        Some(Self {
            key: key.to_owned(),
            triple,
        })
    }
    pub fn expand(&self, file: &mut syn::File) {
        use syn::visit_mut::VisitMut;
        struct Expand<'a>(&'a TargetEnv<'a>);
        impl VisitMut for Expand<'_> {
            fn visit_expr_mut(&mut self, e: &mut Expr) {
                if let Expr::Macro(m) = e
                    && m.attrs.is_empty()
                    && m.mac.path.is_ident("env")
                    && let Ok(key) = m.mac.parse_body::<syn::LitStr>()
                    && key.value() == self.0.key
                {
                    let triple = self.0.triple;
                    *e = syn::parse_quote!(#triple);
                } else {
                    syn::visit_mut::visit_expr_mut(self, e)
                }
            }
        }
        Expand(self).visit_file_mut(file);
    }
}

#[test]
fn forwards_only_exact_target_directives() {
    let script = r#"//! Target
    fn main()->Result<(),std::env::VarError>{
        let architecture=std::env::var("TARGET")?;
        println!("cargo:rustc-env=TOOL_BUILD={architecture}");
        println!("cargo:rerun-if-changed=build.rs");
        Ok(())
    }"#;
    let mut file = syn::parse_quote! {fn x(){let a=env!("TOOL_BUILD");let b=env!("OTHER");}};
    TargetEnv::parse(script, "test-host")
        .unwrap()
        .expand(&mut file);
    let s = quote!(#file).to_string();
    assert!(s.contains("test-host") && s.contains("OTHER") && !s.contains("TOOL_BUILD"));
    for (a, b) in [
        ("TARGET", "HOST"),
        ("Ok(())", "panic!()"),
        ("TOOL_BUILD", "A=B"),
        ("{architecture}", "{other}"),
    ] {
        assert!(TargetEnv::parse(&script.replace(a, b), "host").is_none());
    }
}
