//! Checked lowering for ansi-to-tui text and single-line transcript adapters.
use quote::ToTokens;
use serde_json::Value;
use std::collections::BTreeMap;
use syn::{File, visit_mut::VisitMut};

const INPUT: &str = include_str!("ansi.rs.in");

pub fn accepts(entries: &[Value]) -> bool {
    let deps: Vec<_> = entries.iter().filter(|d| d["kind"] != "dev").collect();
    deps.len() == 3
        && deps.iter().all(|d| {
            let (req, default, features) = match d["name"].as_str() {
                Some("ansi-to-tui") => ("^8.0.1", true, serde_json::json!([])),
                Some("ratatui") => (
                    "^0.30.2",
                    false,
                    serde_json::json!(["crossterm", "layout-cache", "underline-color"]),
                ),
                Some("tracing") => ("^0.1.44", true, serde_json::json!(["log"])),
                _ => return false,
            };
            d["req"] == req
                && d["uses_default_features"] == default
                && d["features"] == features
                && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["kind"].is_null()
                && d["target"].is_null()
                && d["rename"].is_null()
                && d["optional"] == false
        })
}

#[derive(Default)]
struct Tabs(Option<usize>);
impl VisitMut for Tabs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
    fn visit_expr_method_call_mut(&mut self, call: &mut syn::ExprMethodCall) {
        syn::visit_mut::visit_expr_method_call_mut(self, call);
        if call.method == "replace"
            && let Some(syn::Expr::Lit(lit)) = call.args.last_mut()
            && let syn::Lit::Str(s) = &mut lit.lit
            && s.value().bytes().all(|c| c == b' ')
        {
            self.0 = Some(s.value().len());
            *s = syn::LitStr::new("    ", s.span());
        }
    }
}
pub fn translate(
    mut file: File,
    ns: &str,
    exports: &mut BTreeMap<String, usize>,
) -> Result<String, String> {
    let mut tabs = Tabs::default();
    tabs.visit_file_mut(&mut file);
    let original = syn::parse_file(INPUT).map_err(|e| e.to_string())?;
    if file.to_token_stream().to_string() != original.to_token_stream().to_string() {
        return Err("unsupported ANSI adapter or multiline diagnostic".into());
    }
    let spaces = " ".repeat(tabs.0.ok_or("missing tab expansion")?);
    exports.insert("ansi_escape".into(), 1);
    exports.insert("ansi_escape_line".into(), 1);
    let body = include_str!("ansi.blood").replace("@TABS@", &spaces);
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_tab_width_and_rejects_changed_selection() {
        let emit = |s: &str| translate(syn::parse_file(s).unwrap(), "ansi", &mut BTreeMap::new());
        assert!(
            emit(&INPUT.replace("\"    \"", "\"  \""))
                .unwrap()
                .contains(", \"  \")")
        );
        assert!(emit(&INPUT.replace("first.clone()", "rest[0].clone()")).is_err());
        assert!(emit(&INPUT.replace("input_bytes = s.len()", "input = s")).is_err());
    }
}
