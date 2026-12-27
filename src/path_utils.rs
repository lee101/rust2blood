//! POSIX regular-file and symlink handling. Compile executable search roots
//! from both Unix targets and reject unrecognized policy changes.
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};
use syn::{Expr, visit_mut::VisitMut};
type Result<T> = std::result::Result<T, String>;
const MODEL: &str = include_str!("path_utils.rs.in");

pub fn accepts(deps: &[Value]) -> bool {
    deps.len() == 4
        && deps.iter().all(|d| {
            if !d["kind"].is_null()
                || !d["rename"].is_null()
                || d["optional"] != false
                || !d["features"].as_array().is_some_and(Vec::is_empty)
            {
                return false;
            }
            let version = match d["name"].as_str() {
                Some("codex-utils-absolute-path") => return d["path"].is_string(),
                Some("dunce") => "^1.",
                Some("libc") => "^0.2.",
                Some("tempfile") => "^3.",
                _ => return false,
            };
            d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["req"].as_str().is_some_and(|s| s.starts_with(version))
        })
}
#[derive(Default)]
struct Dirs(Vec<Vec<String>>);
impl VisitMut for Dirs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"))
    }
    fn visit_expr_array_mut(&mut self, a: &mut syn::ExprArray) {
        let mut paths = Vec::new();
        for value in &mut a.elems {
            let raw = match value {
                Expr::Call(call)
                    if call.func.to_token_stream().to_string() == "PathBuf :: from"
                        && call.args.len() == 1 =>
                {
                    &mut call.args[0]
                }
                e => e,
            };
            if let Expr::Lit(l) = raw
                && let syn::Lit::Str(s) = &mut l.lit
            {
                paths.push(s.value());
                *s = syn::parse_quote!("");
            }
        }
        self.0.push(paths)
    }
}

fn inspect(src: &str, t: &Target) -> Result<(String, Vec<Vec<String>>)> {
    let mut file = syn::parse_file(src).map_err(|e| e.to_string())?;
    t.resolve(&mut file)?;
    let mut dirs = Dirs::default();
    dirs.visit_file_mut(&mut file);
    Ok((file.into_token_stream().to_string(), dirs.0))
}
fn inputs() -> impl Iterator<Item = (&'static str, &'static str)> {
    MODEL
        .split("// FILE ")
        .skip(1)
        .map(|s| s.split_once('\n').unwrap())
}
fn standard(os: &str) -> Result<Target> {
    Target::parse(&format!(
        "unix\ntarget_arch=\"aarch64\"\ntarget_os=\"{os}\"\ntarget_pointer_width=\"64\""
    ))
}

fn compile(name: &str, src: &str, expected: &str, target: &Target) -> Result<String> {
    let mut code = String::new();
    let mut unix_dirs = None;
    let host = inspect(src, target)?;
    for os in ["macos", "linux"] {
        let config = standard(os)?;
        let (shape, dirs) = inspect(src, &config)?;
        if shape != inspect(expected, &config)?.0 {
            return Err(format!("unsupported {os} path policy in {name}"));
        }
        if target.dependency(&format!("cfg(target_os=\"{os}\")"), "")?
            && (host.0 != shape || host.1 != dirs)
        {
            return Err(format!("unsupported architecture-specific {name}"));
        }
        if name != "system_commands" && !dirs.is_empty() {
            return Err("unexpected directory array".into());
        }
        if name != "system_commands" {
            continue;
        }
        if os == "macos" {
            unix_dirs = Some(dirs);
            continue;
        }
        if !unix_dirs
            .as_ref()
            .is_some_and(|v| v.len() == 2 && dirs.starts_with(v))
        {
            return Err("inconsistent Unix executable roots".into());
        }
        if dirs.len() != 3 {
            return Err("expected three directory lists".into());
        }
        for (label, values) in ["installation_roots", "executable_dirs", "windows_dirs"]
            .into_iter()
            .zip(dirs)
        {
            if values.is_empty()
                || values.iter().any(|s| {
                    !s.starts_with('/')
                        || s.split('/').skip(1).any(|p| matches!(p, "" | "." | ".."))
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"/ ._-".contains(&b))
                })
            {
                return Err("invalid executable search directory".into());
            }
            code.push_str(&format!("priv fn {label}() -> Vec<str> {{ {values:?} }}\n"));
        }
    }
    Ok(code)
}
pub fn translate(
    source: &Path,
    dir: &Path,
    target: &Target,
    ns: &str,
    abs: &str,
) -> Result<String> {
    if !target.dependency(
        "cfg(all(unix, any(target_os=\"linux\",target_os=\"macos\")))",
        "",
    )? {
        return Err("unsupported path utilities target".into());
    }
    let base = source.parent().ok_or("missing path source")?;
    let mut code = format!("namespace {ns}\n\n");
    for (name, model) in inputs() {
        let path = if name == "lib" {
            source.to_path_buf()
        } else {
            if base.join(name).join("mod.rs").exists() {
                return Err("ambiguous path utility module".into());
            }
            let f = base.join(format!("{name}.rs"));
            crate::cargo::inside(dir, f.to_str().ok_or("invalid path module")?)?
        };
        let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
        code.push_str(&compile(name, &src, model, target)?);
    }
    code.push_str(
        include_str!("path_utils.blood")
            .replace("@ABS@", abs)
            .as_str(),
    );
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trusts_only_compiled_roots_and_validates_files_before_truncation() {
        let target = standard("macos").unwrap();
        let compile =
            |name: &str, src: &str, model: &str| super::compile(name, src, model, &target);
        for (name, model) in inputs() {
            let code = compile(name, model, model).unwrap();
            let (a, b) = match name {
                "lib" => ("visited.insert", "visited.remove"),
                "env" => ("WSL_DISTRO_NAME", "HOME"),
                "regular_file" => (".truncate(false)", ".truncate(true)"),
                "system_commands" => {
                    assert!(code.contains("/opt/homebrew/bin"));
                    assert!(
                        compile(
                            name,
                            &model.replace("/opt/homebrew/bin", "/tmp/../bin"),
                            model
                        )
                        .is_err()
                    );
                    assert!(
                        compile(
                            name,
                            &model.replace("/opt/homebrew/bin", "/opt/new/bin"),
                            model
                        )
                        .unwrap()
                        .contains("/opt/new/bin")
                    );
                    ("0o111", "0o777")
                }
                _ => panic!(),
            };
            assert!(compile(name, &model.replace(a, b), model).is_err());
        }
    }
}
