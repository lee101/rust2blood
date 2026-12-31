//! Linux user-verification contracts. Never substitute the unavailable provider
//! for a target with a native credential implementation.
use super::{context_ids::parse, inside};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-user-verification";
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("verification/lib.rs.in")),
    (
        "credential.rs",
        include_str!("verification/credential.rs.in"),
    ),
    ("error.rs", include_str!("verification/error.rs.in")),
    ("guard.rs", include_str!("verification/guard.rs.in")),
    (
        "key_namespace.rs",
        include_str!("verification/key_namespace.rs.in"),
    ),
    (
        "unsupported.rs",
        include_str!("verification/unsupported.rs.in"),
    ),
];

fn dependencies(entries: &[Value]) -> bool {
    let mut required = BTreeMap::from([
        ("base64", "^0.22.1"),
        ("p256", "^0.13"),
        ("sha2", "^0.10"),
        ("thiserror", "^2.0.17"),
        ("tracing", "^0.1.44"),
    ]);
    for d in entries.iter().filter(|d| d["kind"] != "dev") {
        let Some(name) = d["name"].as_str() else {
            return false;
        };
        let Some(version) = required.remove(name) else {
            return false;
        };
        let features: &[&str] = if name == "p256" {
            &["arithmetic", "pkcs8", "std"]
        } else {
            &[]
        };
        if d["req"] != version
            || !d["kind"].is_null()
            || !d["rename"].is_null()
            || !d["target"].is_null()
            || !d["path"].is_null()
            || d["source"] != "registry+https://github.com/rust-lang/crates.io-index"
            || d["optional"] != false
            || d["uses_default_features"] != (name != "p256")
            || d["features"] != serde_json::json!(features)
        {
            return false;
        }
    }
    required.is_empty()
}

fn check(target: &Target, name: &str, text: &str, expected: &str) -> Result<(), String> {
    let active = |source: &str| -> Result<String, String> {
        let mut file = parse(source)?;
        target.resolve(&mut file)?;
        Ok(file.into_token_stream().to_string())
    };
    if active(text)? != active(expected)? {
        return Err(format!(
            "unsupported user-verification implementation in {name}"
        ));
    }
    Ok(())
}

pub fn translate(
    source: &Path,
    ns: &str,
    target: &Target,
    entries: &[Value],
) -> Result<String, String> {
    if !target.dependency(r#"cfg(all(unix,not(windows),target_os="linux"))"#, "")? {
        return Err("user-verification requires a Linux target".into());
    }
    if !source.ends_with("src/lib.rs") || !dependencies(entries) {
        return Err("unsupported user-verification library or dependencies".into());
    }
    let dir = source
        .parent()
        .ok_or("missing user-verification source directory")?;
    for &(name, expected) in SOURCES {
        let path = inside(
            dir,
            dir.join(name)
                .to_str()
                .ok_or("non-UTF8 user-verification path")?,
        )?;
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        check(target, name, &text, expected)?;
    }
    let body = include_str!("verification.blood");
    if body.trim().is_empty() {
        return Err("missing user-verification backend".into());
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(os: &str) -> Target {
        Target::parse(&format!(
            "unix\ntarget_os=\"{os}\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\""
        ))
        .unwrap()
    }

    #[test]
    fn refuses_non_linux_targets_before_reading_sources() {
        for os in ["macos", "ios", "windows", "freebsd", "android"] {
            let err = translate(Path::new("src/lib.rs"), "test", &target(os), &[]).unwrap_err();
            assert!(err.contains("Linux target"), "{os}: {err}");
        }
    }

    #[test]
    fn validates_every_active_module_and_skips_test_only_code() {
        let linux = target("linux");
        for (&(name, source), (from, to)) in SOURCES.iter().zip([
            ("cfg!(target_os = \"macos\")", "true"),
            (
                "URL_SAFE_NO_PAD.encode(bytes)",
                "URL_SAFE_NO_PAD.encode([])",
            ),
            ("AuthenticationFailed", "ProviderUnavailable"),
            ("Ordering::Release", "Ordering::Relaxed"),
            ("plugin-service.v1", "plugin-service.v2"),
            ("guard.check()?;", ""),
        ]) {
            let with_tests = format!("{source}\n#[cfg(test)] mod tests;");
            check(&linux, name, &with_tests, source).unwrap();
            let changed = source.replacen(from, to, 1);
            assert!(check(&linux, name, &changed, source).is_err(), "{name}");
        }
    }

    #[test]
    fn pins_crypto_configuration_and_rejects_new_dependencies() {
        let mut deps = [
            ("base64", "^0.22.1"),
            ("p256", "^0.13"),
            ("sha2", "^0.10"),
            ("thiserror", "^2.0.17"),
            ("tracing", "^0.1.44"),
        ].map(|(name,req)| json!({
            "name": name, "req": req, "source":"registry+https://github.com/rust-lang/crates.io-index",
            "optional":false, "uses_default_features":true, "features":[]
        }));
        deps[1]["uses_default_features"] = json!(false);
        deps[1]["features"] = json!(["arithmetic", "pkcs8", "std"]);
        assert!(dependencies(&deps));
        assert!(!dependencies(&deps[1..]));
        for (field, value) in [
            ("req", json!("^0.14")),
            ("features", json!(["arithmetic", "std"])),
            ("uses_default_features", json!(true)),
            ("optional", json!(true)),
            ("rename", json!("key")),
            ("source", json!(null)),
            ("path", json!("/other")),
        ] {
            let mut changed = deps.clone();
            changed[1][field] = value;
            assert!(!dependencies(&changed), "{field}");
        }
        let mut extra = deps.to_vec();
        extra.push(deps[1].clone());
        assert!(!dependencies(&extra));
    }
}
