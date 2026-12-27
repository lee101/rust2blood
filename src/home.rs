//! Lower a checked pair of environment overrides and a first-use directory migration.
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use syn::{Expr, File, Lit, visit_mut::VisitMut};

const PATTERN: &str = include_str!("home.rs.in");
type Result<T> = std::result::Result<T, String>;

pub fn accepts(deps: &[Value]) -> bool {
    deps.len() == 2
        && deps.iter().any(|d| {
            d["name"] == "dirs"
                && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["rename"].is_null()
                && d["kind"].is_null()
                && d["optional"] == false
                && d["uses_default_features"] == true
                && d["req"]
                    .as_str()
                    .is_some_and(|v| v == "^6" || v.starts_with("^6."))
        })
}

#[derive(Default)]
struct Inputs {
    directories: Vec<String>,
    auth: Vec<String>,
    variables: Vec<String>,
}
impl VisitMut for Inputs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"))
    }
    fn visit_item_const_mut(&mut self, item: &mut syn::ItemConst) {
        self.visit_attributes_mut(&mut item.attrs);
        if item.ident == "AUTH_FILES"
            && let Expr::Reference(r) = &mut *item.expr
            && let Expr::Array(a) = &mut *r.expr
        {
            if a.elems.iter().all(
                |e| matches!(e,Expr::Lit(l) if matches!(l.lit,Lit::Str(_)) && l.attrs.is_empty()),
            ) {
                for e in &a.elems {
                    if let Expr::Lit(l) = e
                        && let Lit::Str(s) = &l.lit
                    {
                        self.auth.push(s.value());
                    }
                }
                a.elems.clear();
            }
        } else if let Expr::Lit(l) = &mut *item.expr
            && let Lit::Str(s) = &mut l.lit
        {
            self.directories.push(s.value());
            *s = syn::parse_quote!("");
        }
    }
    fn visit_expr_call_mut(&mut self, c: &mut syn::ExprCall) {
        if let Expr::Path(p) = &*c.func
            && p.path.to_token_stream().to_string() == "std :: env :: var"
            && let Some(Expr::Lit(l)) = c.args.first_mut()
            && let Lit::Str(s) = &mut l.lit
        {
            self.variables.push(s.value());
            *s = syn::parse_quote!("");
        }
        syn::visit_mut::visit_expr_call_mut(self, c);
    }
}
fn component(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub fn translate(mut file: File, target: &Target, ns: &str, paths: &str) -> Result<String> {
    if !target.dependency("cfg(all(unix,not(windows)))", "")? {
        return Err("directory migration requires a POSIX target".into());
    }
    let mut expected = syn::parse_file(PATTERN).map_err(|e| e.to_string())?;
    target.resolve(&mut expected)?;
    let mut inputs = Inputs::default();
    inputs.visit_file_mut(&mut file);
    Inputs::default().visit_file_mut(&mut expected);
    if file.into_token_stream().to_string() != expected.into_token_stream().to_string() {
        return Err("unsupported home directory resolution or migration policy".into());
    }
    let ([new, old], [first, second]) =
        (inputs.directories.as_slice(), inputs.variables.as_slice())
    else {
        return Err("incomplete home directory rules".into());
    };
    if !inputs
        .directories
        .iter()
        .chain(&inputs.auth)
        .all(|s| component(s))
        || !inputs
            .variables
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return Err("invalid home directory component or environment variable".into());
    }
    let files = serde_json::to_string(&inputs.auth).map_err(|e| e.to_string())?;
    let body = include_str!("home.blood");
    let mut code = format!("namespace {ns}\n\n");
    for (i, part) in body.split('@').enumerate() {
        code.push_str(if i % 2 == 0 {
            part
        } else {
            match part {
                "paths" => paths,
                "primary" => first,
                "secondary" => second,
                "current" => new,
                "legacy" => old,
                "files" => &files,
                _ => return Err("invalid home template".into()),
            }
        });
    }
    Ok(code)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn lower(source: &str) -> Result<String> {
        let t = Target::parse(
            "unix\ntarget_arch=\"aarch64\"\ntarget_os=\"macos\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let mut f = syn::parse_file(source).unwrap();
        t.resolve(&mut f).unwrap();
        translate(f, &t, "demo", "dep")
    }
    #[test]
    fn binds_environment_and_file_lists() {
        let s = PATTERN
            .replace("\"CODEX_INFINITY_HOME\"", "\"APP_HOME\"")
            .replace(".codexinfinity", ".current")
            .replace("\"auth.json\", ", "");
        let code = lower(&s).unwrap();
        assert!(
            code.contains("APP_HOME")
                && code.contains(".current")
                && code.contains("dep.AbsolutePathBuf")
                && !code.contains("auth.json")
        );
    }
    #[test]
    fn rejects_unsafe_components_and_policy_changes() {
        for (a, b) in [
            ("auth.json", "../file"),
            ("!new_dir.exists()", "new_dir.exists()"),
            ("fs::symlink", "fs::copy"),
            ("is_dir()", "is_file()"),
            ("!val.is_empty()", "val.is_empty()"),
        ] {
            assert!(lower(&PATTERN.replace(a, b)).is_err(), "{a}");
        }
    }
}
