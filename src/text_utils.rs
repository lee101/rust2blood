//! Lower a re-exported truncation module with serde writers and fixed-width
//! hexadecimal find_iter searches. Check the complete production module set.
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{File, Item, visit_mut::VisitMut};

type Result<T> = std::result::Result<T, String>;
const ROOT: &str = include_str!("text_lib.rs.in");
const JSON: &str = include_str!("text_json.rs.in");

pub fn accepts(deps: &[Value]) -> bool {
    let active: Vec<_> = deps.iter().filter(|d| d["kind"] != "dev").collect();
    active.len() == 3
        && active.iter().all(|d| {
            let Some(req) = d["req"].as_str() else {
                return false;
            };
            let valid = match d["name"].as_str() {
                Some("regex-lite") => req.starts_with("^0.1."),
                Some("serde" | "serde_json") => req == "^1" || req.starts_with("^1."),
                _ => false,
            };
            valid
                && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["rename"].is_null()
                && d["kind"].is_null()
                && d["optional"] == false
                && d["target"].is_null()
                && d["uses_default_features"] == true
        })
}

#[derive(Default)]
struct Rules {
    width: Vec<syn::LitInt>,
    patterns: Vec<String>,
}
impl VisitMut for Rules {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        if c.ident == "MAX_LEN"
            && let syn::Expr::Lit(l) = &mut *c.expr
            && let syn::Lit::Int(n) = &mut l.lit
        {
            self.width.push(n.clone());
            *n = syn::parse_quote!(0);
        }
    }
    fn visit_expr_call_mut(&mut self, c: &mut syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func
            && p.path.to_token_stream().to_string() == "regex_lite :: Regex :: new"
            && let Some(syn::Expr::Lit(l)) = c.args.first_mut()
            && let syn::Lit::Str(s) = &mut l.lit
        {
            self.patterns.push(s.value());
            *s = syn::parse_quote!("");
        }
        syn::visit_mut::visit_expr_call_mut(self, c);
    }
}

fn verify(mut file: File, pattern: &str) -> Result<Rules> {
    let mut expected = syn::parse_file(pattern).map_err(|e| e.to_string())?;
    let mut rules = Rules::default();
    rules.visit_file_mut(&mut file);
    Rules::default().visit_file_mut(&mut expected);
    if expected.into_token_stream().to_string() != file.into_token_stream().to_string() {
        return Err("unsupported string helper, re-export or JSON serializer".into());
    }
    Ok(rules)
}

fn search_widths(pattern: &str) -> Result<Vec<usize>> {
    let mut total = 0usize;
    let mut widths = Vec::new();
    let mut rest = pattern;
    loop {
        let (count, tail) = rest
            .strip_prefix("[0-9A-Fa-f]{")
            .and_then(|s| s.split_once('}'))
            .ok_or("unsupported search class")?;
        let width = count.parse::<usize>().map_err(|_| "invalid search width")?;
        if width == 0 || width > 1024 || count != width.to_string() || total + width > 1024 {
            return Err("unsupported search width".into());
        }
        widths.push(width);
        total += width;
        if tail.is_empty() {
            return Ok(widths);
        }
        rest = tail.strip_prefix('-').ok_or("unsupported separator")?;
    }
}

fn helpers(root: File, json: File) -> Result<String> {
    let rules = verify(root, ROOT)?;
    verify(json, JSON)?;
    let ([width], [pattern]) = (rules.width.as_slice(), rules.patterns.as_slice()) else {
        return Err("missing string constraints".into());
    };
    if !matches!(width.suffix(), "" | "usize") {
        return Err("invalid metric bound".into());
    }
    let width = width.base10_parse::<u64>().map_err(|e| e.to_string())?;
    let groups = search_widths(pattern)?;
    let size = groups.iter().sum::<usize>() + groups.len() - 1;
    Ok(include_str!("text_utils.blood")
        .replace("R2B_MAX", &width.to_string())
        .replace("R2B_SIZE", &size.to_string())
        .replace("R2B_WIDTHS", &format!("{groups:?}")))
}

pub fn translate(
    root: File,
    source: &Path,
    dir: &Path,
    target: &Target,
    ns: &str,
    exports: &mut BTreeMap<String, usize>,
) -> Result<String> {
    let base = source.parent().ok_or("missing source directory")?;
    let load = |name: &str| -> Result<File> {
        if base.join(name).join("mod.rs").exists() {
            return Err("ambiguous module".into());
        }
        let path = base.join(format!("{name}.rs"));
        let path = crate::cargo::inside(dir, path.to_str().ok_or("invalid module path")?)?;
        let mut file = syn::parse_file(&fs::read_to_string(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        target.resolve(&mut file)?;
        Ok(file)
    };
    let truncate = load("truncate")?;
    let json = load("json")?;
    let mut public = BTreeMap::new();
    for item in &truncate.items {
        if let Item::Fn(f) = item
            && matches!(f.vis, syn::Visibility::Public(_))
        {
            public.insert(f.sig.ident.to_string(), f.sig.inputs.len());
        }
    }
    for item in &root.items {
        if let Item::Use(u) = item
            && let syn::UseTree::Path(p) = &u.tree
            && p.ident == "truncate"
            && let syn::UseTree::Name(n) = &*p.tree
            && n.ident != "TextTruncation"
        {
            let name = n.ident.to_string();
            exports.insert(
                name.clone(),
                *public
                    .get(&name)
                    .ok_or("missing public truncation function")?,
            );
        }
    }
    let runtime = helpers(root, json)?;
    let mut out = rust2blood::translate_module(&truncate, ns)?;
    if !out.contains("pub struct TextTruncation ") || !out.contains("pub fn TextTruncation.apply(")
    {
        return Err("missing truncation type or method".into());
    }
    out.push('\n');
    out.push_str(&runtime);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn generate(root: &str, json: &str) -> Result<String> {
        helpers(
            syn::parse_file(root).unwrap(),
            syn::parse_file(json).unwrap(),
        )
    }
    #[test]
    fn derives_tag_bound_and_regex_groups() {
        let code = generate(&ROOT.replace("256", "77").replace("{12}", "{10}"), JSON).unwrap();
        assert!(code.contains("[8, 4, 4, 4, 10]") && code.contains("77") && code.contains("34"));
    }
    #[test]
    fn rejects_untranslated_changes() {
        for (a, b) in [
            ("{12}", "+"),
            ("find_iter", "captures_iter"),
            ("trim_matches", "trim_end_matches"),
            ("split_once", "rsplit_once"),
        ] {
            assert!(generate(&ROOT.replace(a, b), JSON).is_err());
        }
        for (a, b) in [
            ("saturating_add", "wrapping_add"),
            ("encode_utf16", "encode_utf8"),
            ("saturating_sub", "wrapping_sub"),
        ] {
            assert!(generate(ROOT, &JSON.replace(a, b)).is_err());
        }
    }
}
