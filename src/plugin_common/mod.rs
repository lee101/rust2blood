//! Combine identity, segment validation, persisted metadata and version selection.
use crate::target::Target;
use quote::ToTokens;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
use syn::{File, Item, visit_mut::VisitMut};
type Result<T> = std::result::Result<T, String>;
pub fn accepts(deps: &[Value]) -> bool {
    let mut versions = BTreeMap::from([
        ("codex-utils-absolute-path", "*"),
        ("codex-utils-path", "*"),
        ("semver", "^1.0"),
        ("serde", "^1"),
        ("serde_json", "^1.0.157"),
        ("thiserror", "^2.0.17"),
    ]);
    for dep in deps.iter().filter(|d| d["kind"] != "dev") {
        let Some(name) = dep["name"].as_str() else {
            return false;
        };
        let Some(version) = versions.remove(name) else {
            return false;
        };
        let features = if name == "serde" {
            json!(["rc", "derive"])
        } else {
            json!([])
        };
        if dep["req"] != version
            || dep["features"] != features
            || !dep["kind"].is_null()
            || !dep["target"].is_null()
            || !dep["rename"].is_null()
            || dep["optional"] != false
            || dep["uses_default_features"] != true
        {
            return false;
        }
        if version == "*" {
            if !dep["path"].is_string() {
                return false;
            }
        } else if dep["source"] != "registry+https://github.com/rust-lang/crates.io-index" {
            return false;
        }
    }
    versions.is_empty()
}

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}
fn parse(s: &str) -> Result<File> {
    syn::parse_file(s).map_err(|e| e.to_string())
}
fn checked(mut file: File, reference: &str) -> Result<File> {
    StripDocs.visit_file_mut(&mut file);
    if file.to_token_stream().to_string() != parse(reference)?.to_token_stream().to_string() {
        return Err("unsupported plugin identity, selection or file handling".into());
    }
    Ok(file)
}

fn installed(mut file: File) -> Result<(File, String)> {
    fn extract(f: &mut File) -> Result<String> {
        let mut constants = String::new();
        for item in &mut f.items {
            if let Item::Const(c) = item {
                match c.ident.to_string().as_str() {
                    "MAX_REMOTE_INSTALL_METADATA_BYTES"
                    | "MAX_REMOTE_PLUGIN_ID_BYTES"
                    | "REMOTE_PLUGIN_INSTALL_METADATA_SCHEMA_VERSION" => {
                        let value =
                            crate::constants::integer(&c.expr).ok_or("invalid plugin bound")?;
                        let ty = if c.ident == "REMOTE_PLUGIN_INSTALL_METADATA_SCHEMA_VERSION" {
                            "u8"
                        } else {
                            "u64"
                        };
                        if value == 0 || (ty == "u8" && value > 255) || value > i64::MAX as u64 {
                            return Err("unsupported plugin bound".into());
                        }
                        constants.push_str(&format!("pub const {}: {ty} = {value}\n", c.ident));
                        *c.expr = syn::parse_quote!(0);
                    }
                    _ => {
                        let syn::Expr::Lit(l) = &*c.expr else {
                            return Err("invalid plugin constant".into());
                        };
                        let syn::Lit::Str(s) = &l.lit else {
                            return Err("invalid plugin string".into());
                        };
                        constants.push_str(&format!(
                            "pub const {}: str = {:?}\n",
                            c.ident,
                            s.value()
                        ));
                    }
                }
            }
        }
        Ok(constants)
    }
    let mut model = parse(include_str!("installed.rs.in"))?;
    extract(&mut model)?;
    let constants = extract(&mut file)?;
    Ok((
        checked(file, &model.to_token_stream().to_string())?,
        constants,
    ))
}

pub fn translate(
    lib: File,
    source: &Path,
    target: &Target,
    ns: &str,
    abs: &str,
    paths: &str,
    types: &mut BTreeMap<String, String>,
) -> Result<String> {
    checked(lib, include_str!("lib.rs.in"))?;
    let dir = source.parent().ok_or("missing plugin source directory")?;
    let read = |name: &str| -> Result<File> {
        let path = dir.join(name);
        let path = crate::cargo::inside(dir, path.to_str().ok_or("invalid module path")?)?;
        let mut file = parse(&fs::read_to_string(path).map_err(|e| e.to_string())?)?;
        target.resolve(&mut file)?;
        Ok(file)
    };
    let mut unit = checked(read("identity.rs")?, include_str!("identity.rs.in"))?;
    let ids = checked(read("plugin_id.rs")?, include_str!("plugin_id.rs.in"))?;
    let (installed, constants) = installed(read("installed.rs")?)?;
    let schema = installed
        .items
        .iter()
        .filter_map(|item| crate::wire::schema(&installed, item))
        .find(|s| s.name == "RemotePluginInstallMetadata")
        .ok_or("unsupported plugin metadata")?;
    for (file, name) in [
        (&ids, "validate_plugin_segment"),
        (&installed, "validate_plugin_version_segment"),
    ] {
        unit.items.extend(
            crate::slice::Index::new(file)
                .select(&[name.to_owned()])?
                .items,
        );
    }
    unit.items.extend(parse(r#"
        pub fn local(plugin_id:String)->PluginIdentity{PluginIdentity::Local{plugin_id}}
        pub fn remote(remote_plugin_id:String)->PluginIdentity{PluginIdentity::Remote{remote_plugin_id}}
        pub fn normalized_id(id:&str)->String{id.trim().to_string()}
    "#)?.items);
    let mut code = rust2blood::translate_module(&unit, ns)?.replace(
        "pub enum PluginIdentity",
        "@derive(std.Eq, std.Hash)\npub enum PluginIdentity",
    );
    code.push_str("\n\n");
    code.push_str(&schema.code);
    code.push_str(&constants);
    code.push_str(
        &include_str!("runtime.blood")
            .replace("@SEMVER@", include_str!("../semver.blood").trim_end())
            .replace("@ABS@", abs)
            .replace("@PATH@", paths),
    );
    types.insert("PluginIdentity".into(), format!("{ns}.PluginIdentity"));
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_following_links_or_changing_order() {
        let src = include_str!("installed.rs.in");
        for (a, b) in [
            ("ReadNoFollow", "Read"),
            ("left.cmp(&right)", "right.cmp(&left)"),
            ("is_dir", "is_file"),
            ("16 * 1024", "usize::MAX"),
        ] {
            assert!(src.contains(a));
            assert!(installed(parse(&src.replace(a, b)).unwrap()).is_err());
        }
        let (_, c) = installed(parse(&src.replace("16 * 1024", "2 * 512")).unwrap()).unwrap();
        assert!(c.contains("MAX_REMOTE_INSTALL_METADATA_BYTES: u64 = 1024"));
    }
}
