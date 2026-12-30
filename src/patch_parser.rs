//! Specialize Codex's streaming patch state machine. Compare the executable
//! syntax before emitting the Blood implementation with source marker values.
use quote::ToTokens;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{Expr, Item, Lit, visit_mut::VisitMut};

const PARSER: &str = include_str!("patch_parser.rs.in");
const STREAM: &str = include_str!("patch_streaming_parser.rs.in");
struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, a: &mut Vec<syn::Attribute>) {
        a.retain(|attr| !attr.path().is_ident("doc"));
    }
}
fn grammar(source: &str, values: &mut BTreeMap<String, String>) -> Result<String, String> {
    let mut file = syn::parse_file(source).map_err(|e| e.to_string())?;
    file.items.retain(|item| !matches!(item, Item::Fn(f) if f.attrs.iter().any(|a| a.path().is_ident("test"))) &&
        !matches!(item, Item::Mod(m) if m.ident=="tests" && m.attrs.iter().any(|a| a.to_token_stream().to_string()=="# [cfg (test)]")));
    StripDocs.visit_file_mut(&mut file);
    for item in &mut file.items {
        let Item::Const(c) = item else { continue };
        let name = c.ident.to_string();
        let Expr::Lit(l) = &mut *c.expr else {
            return Err(format!("nonliteral {name}"));
        };
        let value = match &l.lit {
            Lit::Str(s) if name.ends_with("_MARKER") => {
                let v = s.value();
                if v.is_empty()
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" *:@_-/".contains(&b))
                {
                    return Err(format!("unsupported {name}"));
                }
                l.lit = syn::parse_quote!("");
                format!("{v:?}")
            }
            Lit::Bool(b) if name == "PARSE_IN_STRICT_MODE" => {
                let v = b.value.to_string();
                l.lit = syn::parse_quote!(false);
                v
            }
            _ => return Err(format!("unsupported {name}")),
        };
        if values.insert(name, value).is_some() {
            return Err("duplicate patch constant".into());
        }
    }
    Ok(file.to_token_stream().to_string())
}
fn emit(parser: &str, stream: &str, ns: &str) -> Result<String, String> {
    let mut values = BTreeMap::new();
    for (source, reference) in [(parser, PARSER), (stream, STREAM)] {
        if grammar(source, &mut values)? != grammar(reference, &mut BTreeMap::new())? {
            return Err("unsupported change to Codex patch grammar".into());
        }
    }
    let mut out = include_str!("patch_parser.blood")
        .replace("@TRIM@", include_str!("trim_view.blood").trim_end());
    for (key, value) in values {
        let tag = format!("@{key}@");
        if !out.contains(&tag) {
            return Err(format!("unused patch binding {key}"));
        }
        out = out.replace(&tag, &value);
    }
    Ok(format!("namespace {ns}\n\n{out}"))
}
pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let read = |name: &str| fs::read_to_string(root.join(name)).map_err(|e| format!("{name}: {e}"));
    emit(&read("parser.rs")?, &read("streaming_parser.rs")?, ns)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn specialize_and_reject_drift() {
        let changed = PARSER
            .replace("*** Add File: ", "*** Create: ")
            .replace("bool = false", "bool = true");
        let code = emit(&changed, STREAM, "test").unwrap();
        assert!(code.contains("*** Create: "));
        assert!(!code.contains("_MARKER@"));
        assert!(
            emit(
                PARSER,
                &STREAM.replace("move_path.is_none()", "true"),
                "test"
            )
            .is_err()
        );
        assert!(emit(&PARSER.replace("*** Add File: ", "$x"), STREAM, "test").is_err());
    }
}
