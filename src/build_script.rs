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
