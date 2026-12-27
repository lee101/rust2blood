//! Project the fields used by the model instruction loader. The legacy
//! fallback and the personality section boundaries are executable Rust,
//! so reject changes to either algorithm rather than guessing.
use quote::ToTokens;
use std::{fs, path::Path};
use syn::{Item, visit_mut::VisitMut};

const PATTERN: &str = include_str!("model_instructions.rs.in");
struct RemoveDocs;
impl VisitMut for RemoveDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}
fn parse(src: &str) -> Result<syn::File, String> {
    let mut f = syn::parse_file(src).map_err(|e| e.to_string())?;
    RemoveDocs.visit_file_mut(&mut f);
    Ok(f)
}

fn select(file: &syn::File, record: &str, field: &str, expected: &str) -> Result<(), String> {
    let records = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(s) if s.ident == record => Some(s),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [s] = records.as_slice() else {
        return Err(format!("missing or ambiguous {record}"));
    };
    if s.attrs.iter().any(|a| {
        !a.path().is_ident("derive")
            && a.path().to_token_stream().to_string() != "serde_with :: serde_as"
    }) {
        return Err(format!("unsupported record attributes: {record}"));
    }
    let fields = s
        .fields
        .iter()
        .filter(|f| f.ident.as_ref().is_some_and(|id| id == field))
        .collect::<Vec<_>>();
    let [f] = fields.as_slice() else {
        return Err(format!("missing or ambiguous {record}.{field}"));
    };
    let expected = syn::parse::Parser::parse_str(syn::Field::parse_named, expected)
        .map_err(|e| e.to_string())?;
    if f.to_token_stream().to_string() != expected.to_token_stream().to_string() {
        return Err(format!("unsupported wire field: {record}.{field}"));
    }
    Ok(())
}

fn emit(src: &str, manager: &str, ns: &str) -> Result<String, String> {
    let p = parse(src)?;
    let m = parse(manager)?;
    select(
        &p,
        "ModelsResponse",
        "models",
        r#"#[serde(serialize_with = "serialize_model_infos_with_legacy_base", deserialize_with = "deserialize_model_infos_with_legacy_base")] pub models: Vec<ModelInfo>"#,
    )?;
    select(&p, "ModelInfo", "slug", "pub slug: String")?;
    select(
        &p,
        "ModelInfo",
        "model_messages",
        r#"#[serde(default,skip_serializing_if = "Option::is_none")] pub model_messages: Option<ModelMessages>"#,
    )?;
    select(
        &p,
        "ModelMessages",
        "instructions_template",
        "pub instructions_template: Option<CodexCachedStr>",
    )?;
    let legacy = p.items.iter().filter(|item| match item {
        Item::Struct(s) => s.ident == "ModelInfoWithLegacyBaseInstructions",
        Item::Fn(f) => f.sig.ident == "deserialize_model_infos_with_legacy_base",
        _ => false,
    });
    let personality = m.items.iter().filter(|item| {
        matches!(item, Item::Fn(f) if f.sig.ident == "strip_personality_section" || f.sig.ident == "is_h1_heading")
    });
    let selected = legacy
        .chain(personality)
        .map(ToTokens::to_token_stream)
        .collect::<proc_macro2::TokenStream>();
    if selected.to_string() != parse(PATTERN)?.to_token_stream().to_string() {
        return Err("unsupported legacy instruction or personality semantics".into());
    }
    let constants = m
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Const(c) if c.ident == "PERSONALITY_SECTION_HEADER" => Some(c),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [header] = constants.as_slice() else {
        return Err("missing or ambiguous personality header".into());
    };
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(lit),
        ..
    }) = header.expr.as_ref()
    else {
        return Err("expected literal header".into());
    };
    if !header.attrs.is_empty()
        || !lit.value().starts_with("# ")
        || !lit
            .value()
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '#' | '-'))
    {
        return Err("unsupported personality header".into());
    }
    let body = include_str!("model_instructions.blood").replace("@HEADER@", &lit.value());
    Ok(format!("namespace {ns}\n{body}"))
}
pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let read = |path: &str| fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"));
    emit(
        &read("protocol/src/openai_models.rs")?,
        &read("models-manager/src/model_info.rs")?,
        ns,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_wire_and_behavior_before_specializing_header() {
        let (legacy, strip) = PATTERN.split_once("fn strip_personality_section").unwrap();
        let protocol = format!(
            r#"
            struct ModelsResponse {{ #[serde(serialize_with="serialize_model_infos_with_legacy_base",deserialize_with="deserialize_model_infos_with_legacy_base")] pub models: Vec<ModelInfo> }}
            struct ModelInfo {{ pub slug:String, #[serde(default,skip_serializing_if="Option::is_none")] pub model_messages: Option<ModelMessages> }}
            struct ModelMessages {{ pub instructions_template:Option<CodexCachedStr> }}
            {legacy}"#
        );
        let manager = format!(
            "const PERSONALITY_SECTION_HEADER:&str=\"# Style\"; fn strip_personality_section{strip}"
        );
        assert!(
            emit(&protocol, &manager, "probe")
                .unwrap()
                .contains("\"# Style\"")
        );
        for bad in [
            protocol.replace("slug:String", "slug:u32"),
            protocol.replace("serde(flatten)", "serde(default)"),
        ] {
            assert!(emit(&bad, &manager, "probe").is_err());
        }
        for bad in [
            manager.replace("rest.is_empty()", "false"),
            manager.replace("# Style", "# $text"),
        ] {
            assert!(emit(&protocol, &bad, "probe").is_err());
        }
    }
}
