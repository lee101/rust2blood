//! Lower the URI package after comparing production module syntax. The standalone
//! link reader needs only the five modules that implement URI and owner checks.
use quote::ToTokens;
use std::{collections::BTreeMap, path::Path};
use syn::{Expr, visit_mut::VisitMut};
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
    compile(root, ns, ids, None)
}
pub fn package(root: &Path, ns: &str, ids: &str, abs: &str) -> Result<String> {
    compile(root, ns, ids, Some(abs))
}
pub fn accepts(deps: &[serde_json::Value]) -> bool {
    use serde_json::json;
    let mut expected = BTreeMap::from([
        ("base64", "^0.22.1"),
        ("codex-utils-absolute-path", "*"),
        ("codex-utils-model-facing-id", "*"),
        ("schemars", "^0.8.22"),
        ("serde", "^1"),
        ("thiserror", "^2.0.17"),
        ("ts-rs", "^11"),
        ("url", "^2"),
        ("urlencoding", "^2.1"),
    ]);
    for dep in deps.iter().filter(|d| d["kind"] != "dev") {
        let Some(name) = dep["name"].as_str() else {
            return false;
        };
        let Some(req) = expected.remove(name) else {
            return false;
        };
        let features = match name {
            "serde" => json!(["rc", "derive"]),
            "ts-rs" => json!(["no-serde-warnings"]),
            _ => json!([]),
        };
        if dep["req"] != req
            || dep["features"] != features
            || dep["optional"] != false
            || dep["uses_default_features"] != true
            || !dep["rename"].is_null()
            || !dep["kind"].is_null()
            || !dep["target"].is_null()
        {
            return false;
        }
        if req == "*" {
            if !dep["path"].is_string() {
                return false;
            }
        } else if dep["source"] != "registry+https://github.com/rust-lang/crates.io-index" {
            return false;
        }
    }
    expected.is_empty()
}
fn syntax(text: &str, policy: &mut Policy) -> Result<String> {
    let mut file = syn::parse_file(text).map_err(|e| e.to_string())?;
    policy.visit_file_mut(&mut file);
    Ok(file.into_token_stream().to_string())
}
fn compile(root: &Path, ns: &str, ids: &str, abs: Option<&str>) -> Result<String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut p = Policy::default();
    for (name, shape) in [
        ("lib", include_str!("lib.rs.in")),
        ("api_path_string", include_str!("api_path_string.rs.in")),
        ("platform", include_str!("platform.rs.in")),
        ("config_path", include_str!("config_path.rs.in")),
        ("native_path_bytes", include_str!("native_path_bytes.rs.in")),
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
        if abs.is_none()
            && matches!(
                name,
                "api_path_string" | "config_path" | "platform" | "native_path_bytes"
            )
        {
            continue;
        }
        if name != "lib" && root.join(name).join("mod.rs").exists() {
            return Err(format!("ambiguous path module {name}"));
        }
        let path = root.join(format!("{name}.rs"));
        let path = crate::cargo::inside(&root, path.to_str().ok_or("invalid path source")?)?;
        let actual = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        if syntax(&actual, &mut p)? != syntax(shape, &mut Policy::default())? {
            return Err(format!("unsupported path module {name}"));
        }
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
    if let Some(abs) = abs {
        for template in [
            include_str!("native.blood"),
            include_str!("legacy.blood"),
            include_str!("config.blood"),
            include_str!("host.blood"),
        ] {
            code += &template
                .replace("@ABS@", abs)
                .replace("@OPAQUE@", &p.prefix);
        }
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
        assert_eq!(
            syntax(&source, &mut policy).unwrap(),
            syntax(shape, &mut Policy::default()).unwrap()
        );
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
            (
                include_str!("native_path_bytes.rs.in"),
                "path.contains(&0)",
                "false",
            ),
            (
                include_str!("config_path.rs.in"),
                "bare_windows_drive",
                "ignored",
            ),
            (
                include_str!("platform.rs.in"),
                "Self::Macos",
                "Self::Windows",
            ),
            (
                include_str!("api_path_string.rs.in"),
                "remote && link.is_none()",
                "false",
            ),
            (core, "raw !=", "raw =="),
            (core, "self.0.host_str() != base.0.host_str()", "false"),
            (windows, "is_windows_device_name(last)", "false"),
        ] {
            let changed = shape.replace(old, new);
            assert_ne!(changed, shape);
            assert!(
                syntax(&changed, &mut Policy::default()).unwrap()
                    != syntax(shape, &mut Policy::default()).unwrap(),
                "{old}"
            );
        }
    }
}
