//! Plugin discovery depends on one ordered constant from the executor protocol.
use super::{
    context_ids::{inline_protocol, parse},
    inside, links, string,
};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{Expr, Item, Lit};

pub const PACKAGE: &str = "codex-utils-plugins";
const MODEL: &str = include_str!("plugins.rs.in");

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let file = dir.join(format!("{name}.rs"));
    if dir.join(name).join("mod.rs").exists() {
        return Err("ambiguous plugin module".into());
    }
    fs::read_to_string(inside(dir, file.to_str().ok_or("non-UTF8 module")?)?)
        .map_err(|e| e.to_string())
}

fn emit(files: [&str; 6], ns: &str, paths: &str) -> Result<String, String> {
    let mut output = String::new();
    let mut constants = String::new();
    let references: [&str; 6] = MODEL
        .split("// ---")
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "invalid plugin reference set")?;
    for (idx, (src, reference)) in files.into_iter().zip(references).enumerate() {
        let mut file = parse(src)?;
        if idx == 3 {
            file.items.retain(|i| {
                !matches!(i, Item::Mod(m) if m.ident == "tests"
                && m.attrs.len() == 1 && m.attrs[0].path().is_ident("cfg")
                && m.attrs[0].parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
            });
        }
        if idx == 5 {
            file.items.retain(
                |i| matches!(i,Item::Const(c) if c.ident=="DISCOVERABLE_PLUGIN_MANIFEST_PATHS"),
            );
        }
        if file.to_token_stream().to_string() != parse(reference)?.into_token_stream().to_string() {
            return Err(format!(
                "unsupported plugin module or manifest policy at input {idx}"
            ));
        }
        if idx == 1 {
            output = rust2blood::translate_module(&file, ns)?;
        }
        for item in file.items {
            let Item::Const(c) = item else { continue };
            let name = c.ident;
            let vis = if matches!(c.vis, syn::Visibility::Public(_)) {
                "pub"
            } else {
                "priv"
            };
            match *c.expr {
                Expr::Lit(l) => match l.lit {
                    Lit::Str(s) => {
                        constants.push_str(&format!("{vis} const {name}: str = {:?}\n", s.value()))
                    }
                    Lit::Char(s) => constants
                        .push_str(&format!("{vis} const {name}: u32 = {}\n", s.value() as u32)),
                    _ => return Err("unsupported plugin literal".into()),
                },
                Expr::Reference(r) => {
                    let Expr::Array(a) = *r.expr else {
                        return Err("expected array".into());
                    };
                    let mut values = Vec::new();
                    for value in a.elems {
                        values.push(match value {
                            Expr::Path(p) => {
                                p.path.get_ident().ok_or("expected constant")?.to_string()
                            }
                            Expr::Lit(l) if matches!(l.lit, Lit::Str(_)) => {
                                l.to_token_stream().to_string()
                            }
                            _ => return Err("invalid plugin manifest entry".into()),
                        });
                    }
                    constants.push_str(&format!(
                        "pub fn {}() -> Vec<str> {{ [{}] }}\n",
                        name.to_string().to_ascii_lowercase(),
                        values.join(", ")
                    ));
                }
                _ => return Err("invalid plugin constant".into()),
            }
        }
    }
    Ok(format!(
        "{output}\n{constants}\n{}",
        include_str!("plugins.blood").replace("@PATH@", paths)
    ))
}

pub fn translate(
    root: &Path,
    pkg: &Value,
    src: &Path,
    ns: &str,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    if deps.len() != 3
        || deps.iter().any(|d| {
            !d["kind"].is_null()
                || !d["rename"].is_null()
                || !d["target"].is_null()
                || d["optional"] != false
                || d["uses_default_features"] != true
                || d["features"] != serde_json::json!([])
        })
    {
        return Err("unsupported plugin dependencies".into());
    }
    if !deps.iter().any(|d| {
        d["name"] == "serde_json"
            && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            && d["req"] == "^1.0.157"
    }) {
        return Err("unsupported plugin JSON".into());
    }
    let path = deps
        .iter()
        .find(|d| d["name"] == "codex-utils-absolute-path" && d["source"].is_null())
        .and_then(|d| libs.get(d["path"].as_str()?))
        .filter(|l| {
            l.backend == links::Backend::AbsolutePaths && l.name == "codex_utils_absolute_path"
        })
        .ok_or("missing absolute path package")?;
    let dep = deps
        .iter()
        .find(|d| inline_protocol(pkg, d))
        .ok_or("missing plugin paths protocol")?;
    let protocol = Path::new(string(dep, "path")?)
        .join("src")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !protocol.starts_with(root) {
        return Err("executor protocol outside workspace".into());
    }
    let dir = src.parent().ok_or("missing plugin directory")?;
    emit(
        [
            &fs::read_to_string(src).map_err(|e| e.to_string())?,
            &read(dir, "mcp_connector")?,
            &read(dir, "mention_syntax")?,
            &read(dir, "plugin_namespace")?,
            &read(&protocol, "lib")?,
            &read(&protocol, "protocol")?,
        ],
        ns,
        &path.namespace,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_manifest_precedence_and_plugin_contract() {
        let files: [&str; 6] = MODEL
            .split("// ---")
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let code = emit(files, "demo.plugins", "demo.paths").unwrap();
        assert!(
            code.contains("demo.paths.AbsolutePathBuf") && code.contains("pub fn sanitize_slug")
        );
        for (idx, from, to) in [
            (0, "Self::Bundled", "Self::Managed"),
            (1, "\"app\"", "\"unknown\""),
            (2, "'@'", "'#'"),
            (3, "symlink_metadata", "metadata"),
            (
                3,
                "!= AgentPluginSchemaStatus",
                "== AgentPluginSchemaStatus",
            ),
            (4, "pub use protocol::*;", ""),
            (5, ".codex-plugin", "../other"),
        ] {
            let mut changed = files;
            let edit = files[idx].replace(from, to);
            changed[idx] = &edit;
            assert!(
                emit(changed, "demo.plugins", "demo.paths").is_err(),
                "{from}"
            );
        }
    }
}
