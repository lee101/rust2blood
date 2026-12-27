use super::{
    build_script::TargetEnv,
    links::{Backend, Library},
};
use quote::ToTokens;
use serde_json::Value;
use std::collections::BTreeMap;
use syn::{File, visit_mut::VisitMut};

const POLICY: &str = include_str!("build_info.rs.in");

pub fn bindings<'a>(deps: &[Value], libs: &'a BTreeMap<String, Library>) -> Option<&'a str> {
    if deps.len() != 4 {
        return None;
    }
    let mut install = None;
    for d in deps {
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
            if name != "codex-install-context"
                || lib.name != "codex_install_context"
                || lib.backend != Backend::Install
                || !features.is_empty()
            {
                return None;
            }
            install = Some(lib.namespace.as_str());
        } else {
            if d["source"] != "registry+https://github.com/rust-lang/crates.io-index" {
                return None;
            }
            let req = d["req"].as_str()?;
            let base = if name == "sha2" { "^0.10" } else { "^1" };
            if req != base && !req.starts_with(&format!("{base}.")) {
                return None;
            }
            match name {
                "serde"
                    if features.iter().any(|f| f == "derive")
                        && features.iter().all(|f| f == "derive" || f == "rc") => {}
                "semver" if features.len() == 1 && features[0] == "serde" => (),
                "sha2" if features.is_empty() => (),
                _ => return None,
            }
        }
    }
    install
}
struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|attr| {
            !(attr.path().is_ident("doc") && matches!(attr.meta, syn::Meta::NameValue(_)))
        })
    }
}
pub fn translate(
    mut file: File,
    ns: &str,
    install: &str,
    env: Option<&TargetEnv<'_>>,
) -> Result<String, String> {
    let env = env
        .filter(|env| {
            env.key == "CODEX_BUILD_TARGET"
                && !env.triple.is_empty()
                && env
                    .triple
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
        .ok_or("missing verified CODEX_BUILD_TARGET")?;
    StripDocs.visit_file_mut(&mut file);
    if file.into_token_stream().to_string()
        != syn::parse_file(POLICY)
            .map_err(|e| e.to_string())?
            .into_token_stream()
            .to_string()
    {
        return Err("unsupported build provenance policy".into());
    }
    let body = include_str!("build_info.blood")
        .replace("@install@", install)
        .replace("@target@", env.triple);
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unstamped_target_and_changed_identity_rules() {
        let file = syn::parse_file(POLICY).unwrap();
        let stamp = TargetEnv {
            key: "CODEX_BUILD_TARGET".into(),
            triple: "aarch64-apple-darwin",
        };
        assert!(translate(file.clone(), "demo", "install", None).is_err());
        assert!(
            translate(file, "demo", "install", Some(&stamp))
                .unwrap()
                .contains(stamp.triple)
        );
        for (old, new) in [
            ("git:", "release:"),
            ("!= 40", "!= 32"),
            ("to_ascii_lowercase", "to_ascii_uppercase"),
            ("STABLE_GIT_COMMIT", "OTHER"),
        ] {
            let changed = syn::parse_file(&POLICY.replace(old, new)).unwrap();
            assert!(translate(changed, "demo", "install", Some(&stamp)).is_err());
        }
    }
}
