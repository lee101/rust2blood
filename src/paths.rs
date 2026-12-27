//! Checked POSIX PathBuf, path guards and canonicalization. Keep lexical
//! resolution separate from filesystem operations, even for missing leaves.
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};
use syn::{File, visit_mut::VisitMut};

type Result<T> = std::result::Result<T, String>;
const ROOT: &str = include_str!("paths_lib.rs.in");
const LEXICAL: &str = include_str!("paths_absolutize.rs.in");
const ALIASES: &str = include_str!("paths_system_aliases.rs.in");

pub fn accepts(deps: &[Value]) -> bool {
    deps.iter().filter(|d| d["kind"] != "dev").all(|d| {
        let Some(req) = d["req"].as_str() else {
            return false;
        };
        let major = match d["name"].as_str() {
            Some("dirs") => "^6",
            Some("dunce" | "serde") => "^1",
            Some("ts-rs") => "^11",
            Some("schemars") => "^0.8",
            _ => return false,
        };
        d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            && d["rename"].is_null()
            && d["kind"].is_null()
            && d["optional"] == false
            && d["target"].is_null()
            && (req == major || req.strip_prefix(major).is_some_and(|s| s.starts_with('.')))
    })
}

#[derive(Default)]
struct PathRules {
    prefixes: Vec<String>,
    schema: Vec<String>,
}
impl VisitMut for PathRules {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
    fn visit_item_struct_mut(&mut self, s: &mut syn::ItemStruct) {
        if s.ident == "AbsolutePathBuf" {
            for a in &s.attrs {
                if a.path().is_ident("doc")
                    && let syn::Meta::NameValue(m) = &a.meta
                    && let syn::Expr::Lit(l) = &m.value
                    && let syn::Lit::Str(v) = &l.lit
                {
                    self.schema.push(v.value().trim().to_owned());
                }
            }
        }
        syn::visit_mut::visit_item_struct_mut(self, s);
    }
    fn visit_expr_method_call_mut(&mut self, c: &mut syn::ExprMethodCall) {
        if c.method == "strip_prefix"
            && let Some(syn::Expr::Lit(l)) = c.args.first_mut()
            && let syn::Lit::Str(s) = &mut l.lit
        {
            self.prefixes.push(s.value());
            *s = syn::parse_quote!("");
        }
        syn::visit_mut::visit_expr_method_call_mut(self, c);
    }
}

fn verify(mut file: File, pattern: &str, target: &Target) -> Result<PathRules> {
    let mut expected = syn::parse_file(pattern).map_err(|e| e.to_string())?;
    target.resolve(&mut expected)?;
    let mut rules = PathRules::default();
    rules.visit_file_mut(&mut file);
    PathRules::default().visit_file_mut(&mut expected);
    if file.into_token_stream().to_string() != expected.into_token_stream().to_string() {
        return Err("unsupported absolute path operation, conversion or guard".into());
    }
    Ok(rules)
}

fn generate(rules: PathRules, ns: &str) -> Result<String> {
    if rules.prefixes.len() != 4 {
        return Err("unexpected device prefix count".into());
    }
    let mut branches = String::new();
    for (i, prefix) in rules.prefixes.iter().enumerate() {
        if prefix.is_empty()
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'$' | b'#'))
        {
            return Err("unsupported device prefix".into());
        }
        let length = prefix.len();
        branches.push_str(&format!("    if path.starts_with(r#\"{prefix}\"#) {{\n        let tail = path[{length}..path.len()]\n"));
        if i < 2 {
            branches.push_str("        return .Some(\"\\\\\\\\$tail\")\n");
        } else {
            branches.push_str("        if r2b_drive(tail) { return .Some(tail.clone()) }\n");
        }
        branches.push_str("    }\n");
    }
    let mut schema = serde_json::json!({"$schema":"http://json-schema.org/draft-07/schema#","title":"AbsolutePathBuf","type":"string"});
    if !rules.schema.is_empty() {
        schema["description"] = Value::String(
            rules
                .schema
                .split(|line| line.is_empty())
                .map(|p| p.join(" "))
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }
    let schema = schema.to_string();
    if schema.contains("\"####") {
        return Err("unsupported schema text".into());
    }
    let code = include_str!("paths.blood")
        .replace("R2B_PREFIXES", &branches)
        .replace("R2B_SCHEMA", &schema);
    Ok(format!("namespace {ns}\n\n{code}"))
}

pub fn translate(
    file: File,
    source: &Path,
    dir: &Path,
    target: &Target,
    ns: &str,
) -> Result<String> {
    if !target.dependency("cfg(all(unix,not(windows)))", "")? {
        return Err("path library needs a POSIX target".into());
    }
    let base = source.parent().ok_or("missing path source")?;
    let rules = verify(file, ROOT, target)?;
    for (name, pattern) in [("absolutize", LEXICAL), ("system_aliases", ALIASES)] {
        if base.join(name).join("mod.rs").exists() {
            return Err("ambiguous path module".into());
        }
        let path = base.join(format!("{name}.rs"));
        let path = crate::cargo::inside(dir, path.to_str().ok_or("invalid module path")?)?;
        let mut input = syn::parse_file(&fs::read_to_string(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        target.resolve(&mut input)?;
        verify(input, pattern, target).map_err(|e| format!("{name}: {e}"))?;
    }
    generate(rules, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(source: &str, pattern: &str) -> Result<PathRules> {
        let t = Target::parse(
            "unix\ntarget_arch=\"aarch64\"\ntarget_os=\"macos\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let mut f = syn::parse_file(source).unwrap();
        t.resolve(&mut f).unwrap();
        verify(f, pattern, &t)
    }
    #[test]
    fn extracts_prefixes_and_rejects_policy_changes() {
        let code = generate(check(&ROOT.replace("UNC", "NET"), ROOT).unwrap(), "demo").unwrap();
        assert!(code.contains("NET\\") && !code.contains("UNC\\"));
        for (s, from, to) in [
            (ROOT, "symlink_metadata", "metadata"),
            (ROOT, "is_absolute()", "is_relative()"),
            (ROOT, "self.0.take()", "None"),
            (LEXICAL, "normalized.pop()", "normalized.clear()"),
            (ALIASES, "NotFound", "PermissionDenied"),
        ] {
            assert!(check(&s.replace(from, to), s).is_err(), "{from}");
        }
    }
}
