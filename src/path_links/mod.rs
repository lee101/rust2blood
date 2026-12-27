//! Compile the URI and environment reference subset independently of host
//! filesystem operations. Unrelated inherent methods remain outside this slice.
use quote::ToTokens;
use std::{collections::BTreeMap, path::Path};
use syn::{Expr, Item, visit_mut::VisitMut};
type Result<T> = std::result::Result<T, String>;

#[derive(Default)]
struct Policy {
    choices: BTreeMap<String, Vec<String>>,
    prefix: String,
}
impl VisitMut for Policy {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"))
    }
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        syn::visit_mut::visit_item_const_mut(self, c);
        if c.ident == "BAD_PATH_URI_PREFIX"
            && let Expr::Lit(l) = c.expr.as_mut()
            && let syn::Lit::Str(v) = &l.lit
        {
            self.prefix = v.value();
            l.lit = syn::parse_quote!("");
        }
    }
    fn visit_expr_call_mut(&mut self, call: &mut syn::ExprCall) {
        syn::visit_mut::visit_expr_call_mut(self, call);
        if call.func.to_token_stream().to_string() != "matches_any" {
            return;
        }
        let Some(Expr::Path(arg)) = call.args.first() else {
            return;
        };
        let key = arg.to_token_stream().to_string();
        if self.choices.contains_key(&key) {
            return;
        }
        if let Some(Expr::Reference(r)) = call.args.last_mut()
            && let Expr::Array(a) = r.expr.as_mut()
        {
            let Some(names) = a
                .elems
                .iter()
                .map(|e| match e {
                    Expr::Lit(l) if l.attrs.is_empty() => match &l.lit {
                        syn::Lit::Str(s) => Some(s.value()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
            else {
                return;
            };
            self.choices.insert(key, names);
            a.elems.clear();
        }
    }
}
fn select(text: &str, policy: &mut Policy) -> Result<BTreeMap<String, String>> {
    let mut parsed = syn::parse_file(text).map_err(|e| e.to_string())?;
    policy.visit_file_mut(&mut parsed);
    if !parsed.attrs.is_empty() {
        return Err("unexpected module attributes".into());
    }
    let mut out = BTreeMap::<String, String>::new();
    for item in parsed.items {
        let key = match &item {
            Item::Fn(f) => f.sig.ident.to_string(),
            Item::Struct(s) => s.ident.to_string(),
            Item::Enum(e) => e.ident.to_string(),
            Item::Const(c) => c.ident.to_string(),
            Item::Use(u) => format!("use {}", u.tree.to_token_stream()),
            Item::Impl(i) if i.trait_.is_none() => {
                let owner = i.self_ty.to_token_stream().to_string();
                for m in &i.items {
                    if let syn::ImplItem::Fn(f) = m {
                        let key = format!("{owner}::{}", f.sig.ident);
                        let mut single = i.clone();
                        single.items = vec![m.clone()];
                        // Multiple cfg alternatives outside the selected slice are legal.
                        // A second definition of a selected method makes the tokens differ.
                        out.entry(key)
                            .or_default()
                            .push_str(&single.into_token_stream().to_string());
                    }
                }
                continue;
            }
            Item::Impl(i) => format!(
                "{} for {}",
                i.trait_.as_ref().unwrap().1.to_token_stream(),
                i.self_ty.to_token_stream()
            ),
            _ => continue,
        };
        if out
            .insert(key, item.into_token_stream().to_string())
            .is_some()
        {
            return Err("ambiguous path symbol".into());
        }
    }
    Ok(out)
}
fn validate(src: &str, shape: &str, p: &mut Policy) -> Result<()> {
    let actual = select(src, p)?;
    for (key, code) in select(shape, &mut Policy::default())? {
        if actual.get(&key) != Some(&code) {
            return Err(format!("unsupported path link semantics in {key}"));
        }
    }
    Ok(())
}
fn predicate(names: &[String]) -> Result<String> {
    if names.is_empty()
        || names
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'$'))
    {
        return Err("unsupported device name".into());
    }
    Ok(names
        .iter()
        .map(|s| format!("std.text.eq_ignore_ascii_case(name, \"{s}\")"))
        .collect::<Vec<_>>()
        .join(" || "))
}
pub fn translate(root: &Path, ns: &str, ids: &str) -> Result<String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut p = Policy::default();
    for (name, shape) in [
        ("lib", include_str!("lib.rs.in")),
        ("windows", include_str!("windows.rs.in")),
        (
            "absolute_path_normalization",
            include_str!("absolute_path_normalization.rs.in"),
        ),
        ("registered_path", include_str!("registered_path.rs.in")),
        (
            "environment_path_uri",
            include_str!("environment_path_uri.rs.in"),
        ),
    ] {
        let path = root.join(format!("{name}.rs"));
        let path = crate::cargo::inside(&root, path.to_str().ok_or("invalid path source")?)?;
        validate(
            &std::fs::read_to_string(path).map_err(|e| e.to_string())?,
            shape,
            &mut p,
        )
        .map_err(|e| format!("{name}: {e}"))?;
    }
    let choices = |key: &str| predicate(p.choices.get(key).ok_or("missing device policy")?);
    if !p.prefix.starts_with("file:///%00/")
        || !p.prefix.ends_with('/')
        || !p.prefix["file:///%00/".len()..]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'/')
    {
        return Err("invalid opaque path namespace".into());
    }
    let mut code = format!(
        "namespace {ns}\n\n{}",
        include_str!("links.blood")
            .replace("@IDS@", ids)
            .replace("@OPAQUE@", &p.prefix)
            .replace("@SHARES@", &choices("root")?)
            .replace("@DEVICES@", &choices("stem")?)
            .replace("@PORTS@", &choices("prefix")?)
    );
    for (name, parse) in [
        ("PathUri", "PathUri.parse"),
        ("EnvironmentPathUri", "EnvironmentPathUri.parse"),
    ] {
        code += &include_str!("serde.blood")
            .replace("@TYPE@", name)
            .replace("@PARSE@", parse);
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_policy_comes_from_the_correct_rust_argument() {
        let shape = include_str!("windows.rs.in");
        let source = shape
            .replace("\"PRN\"", "\"EXTRA\"")
            .replace("\"pipe\"", "\"hidden\"");
        let mut policy = Policy::default();
        validate(&source, shape, &mut policy).unwrap();
        assert!(
            predicate(&policy.choices["stem"])
                .unwrap()
                .contains("\"EXTRA\"")
        );
        assert!(
            predicate(&policy.choices["root"])
                .unwrap()
                .contains("\"hidden\"")
        );
        assert_eq!(policy.choices["prefix"], ["COM", "LPT"]);
        assert!(predicate(&["bad\"value".into()]).is_err());
    }

    #[test]
    fn rejects_changes_to_reader_and_containment_guards() {
        let link = include_str!("environment_path_uri.rs.in");
        let core = include_str!("lib.rs.in");
        let windows = include_str!("windows.rs.in");
        for (shape, old, new) in [
            (link, "path.check_file_link_target()?;", ""),
            (link, "require_model_path(&uri)?;", ""),
            (link, "!alias", "alias"),
            (core, "raw !=", "raw =="),
            (core, "self.0.host_str() != base.0.host_str()", "false"),
            (windows, "is_windows_device_name(last)", "false"),
        ] {
            let changed = shape.replace(old, new);
            assert_ne!(changed, shape);
            assert!(
                validate(&changed, shape, &mut Policy::default()).is_err(),
                "{old}"
            );
        }
    }
}
