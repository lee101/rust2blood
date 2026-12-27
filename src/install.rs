use super::links::{Backend, Library};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::collections::BTreeMap;
use syn::{File, visit_mut::VisitMut};

const POLICY: &str = include_str!("install.rs.in");
pub fn bindings<'a>(
    deps: &[Value],
    libs: &'a BTreeMap<String, Library>,
) -> Option<(&'a str, &'a str)> {
    let mut paths = None;
    let mut home = None;
    for d in deps.iter().filter(|d| d["kind"] != "dev") {
        if !d["kind"].is_null()
            || !d["rename"].is_null()
            || d["optional"] != false
            || !d["target"].is_null()
            || d["uses_default_features"] != true
        {
            return None;
        }
        let name = d["name"].as_str()?;
        let features = d["features"].as_array()?;
        if let Some(path) = d["path"].as_str() {
            let lib = libs.get(path)?;
            if !features.is_empty() || lib.name != name.replace('-', "_") {
                return None;
            }
            match (name, lib.backend) {
                ("codex-utils-absolute-path", Backend::AbsolutePaths) => {
                    paths = Some(lib.namespace.as_str())
                }
                ("codex-utils-home-dir", Backend::Home) => home = Some(lib.namespace.as_str()),
                _ => return None,
            }
        } else {
            let req = d["req"].as_str()?;
            if d["source"] != "registry+https://github.com/rust-lang/crates.io-index"
                || !(req == "^1" || req.starts_with("^1."))
            {
                return None;
            }
            match name {
                "serde"
                    if features.iter().any(|f| f == "derive")
                        && features.iter().all(|f| f == "derive" || f == "rc") => {}
                "semver" if features.len() == 1 && features[0] == "serde" => (),
                "serde_json" if features.is_empty() => (),
                _ => return None,
            }
        }
    }
    Some((paths?, home?))
}
#[derive(Default)]
struct Constants(BTreeMap<String, String>);
impl VisitMut for Constants {
    fn visit_attributes_mut(&mut self, a: &mut Vec<syn::Attribute>) {
        a.retain(|attr| !attr.path().is_ident("doc"))
    }
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        if let syn::Expr::Lit(l) = &mut *c.expr
            && let syn::Lit::Str(s) = &mut l.lit
        {
            self.0.insert(c.ident.to_string(), s.value());
            *s = syn::parse_quote!("");
        }
    }
}
pub fn translate(
    mut file: File,
    t: &Target,
    ns: &str,
    paths: &str,
    home: &str,
) -> Result<String, String> {
    if !t.dependency("cfg(all(unix,not(windows)))", "")? {
        return Err("installation detection requires POSIX".into());
    }
    let mut expected = syn::parse_file(POLICY).map_err(|e| e.to_string())?;
    t.resolve(&mut expected)?;
    let mut constants = Constants::default();
    constants.visit_file_mut(&mut file);
    Constants::default().visit_file_mut(&mut expected);
    if file.into_token_stream().to_string() != expected.into_token_stream().to_string() {
        return Err("unsupported installation detection policy".into());
    }
    let mut body = include_str!("install.blood")
        .replace("@paths@", paths)
        .replace("@home@", home)
        .replace(
            "@mac@",
            if t.dependency("cfg(target_os=\"macos\")", "")? {
                "true"
            } else {
                "false"
            },
        );
    for (name, value) in constants.0 {
        if matches!(value.as_str(), "" | "." | "..")
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("unsafe package component".into());
        }
        body = body.replace(&format!("@{name}@"), &value);
    }
    if body.contains("DIRNAME@") || body.contains("NAME@") {
        return Err("unbound package component".into());
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lower(source: &str, os: &str) -> Result<String, String> {
        let t = Target::parse(&format!(
            "unix\ntarget_arch=\"aarch64\"\ntarget_os=\"{os}\"\ntarget_pointer_width=\"64\""
        ))?;
        let mut file = syn::parse_file(source).unwrap();
        t.resolve(&mut file)?;
        translate(file, &t, "demo", "paths", "home")
    }
    #[test]
    fn resolves_layout_and_target_constants() {
        let source = POLICY
            .replace("\"bin\"", "\"tools\"")
            .replace("\"codex-code-mode-host\"", "\"runner\"");
        let code = lower(&source, "macos").unwrap();
        assert!(
            code.contains("\"tools\"")
                && code.contains("\"runner\"")
                && code.contains("detect(true, exe, manager(), home)")
        );
        assert!(
            lower(&source, "linux")
                .unwrap()
                .contains("detect(false, exe, manager(), home)")
        );
    }
    #[test]
    fn rejects_layout_escape_and_changed_discovery() {
        for (before, after) in [
            ("codex-package.json", "../manifest"),
            ("is_file()", "is_dir()"),
            ("CODEX_MANAGED_BY_NPM", "UNRELATED"),
            ("metadata.len()", "0"),
            ("CodexCLI.app", "Other.app"),
        ] {
            assert!(
                lower(&POLICY.replace(before, after), "macos").is_err(),
                "{before}"
            );
        }
    }
}
