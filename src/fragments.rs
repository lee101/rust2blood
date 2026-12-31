//! Lower the production context modules as a unit, preserving prompt literals.
use super::{context_ids::parse, inside, links, output};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{Expr, File, ImplItem, Item, Lit};

pub const PACKAGE: &str = "codex-context-fragments";
const MODULES: &str = include_str!("fragments.rs.in");
const PROTOCOL: &str = include_str!("fragments_protocol.rs.in");
const WIRE_ID: &str = include_str!("fragments_wire_id.rs.in");
const PLAN: &str = include_str!("fragments_plan.rs.in");

fn tokens(item: &impl ToTokens) -> String {
    item.to_token_stream().to_string()
}

fn message_arm(item: &syn::ItemImpl) -> Option<String> {
    let ImplItem::Fn(f) = item.items.first()? else {
        return None;
    };
    let [syn::Stmt::Expr(Expr::Match(m), None)] = f.block.stmts.as_slice() else {
        return None;
    };
    if tokens(&f.sig) != "fn from (item : ResponseInputItem) -> Self" || tokens(&m.expr) != "item" {
        return None;
    }
    m.arms.first().map(tokens)
}

fn wire_id(mut source: File) -> Result<(), String> {
    // The wire adapter uses Deref rather than the persistence serializer.
    // ID generation and allocation methods are not part of this projection.
    for item in &mut source.items {
        if let Item::Impl(block) = item
            && block.trait_.is_none()
            && tokens(&block.self_ty) == "ResponseItemId"
        {
            block.items.retain(|item| {
                matches!(item, ImplItem::Fn(f) if f.sig.ident == "as_str" || f.sig.ident == "from_server")
            });
        }
    }
    super::context_ids::require(&source, WIRE_ID)
}

fn protocol(models: &File, metadata: &File) -> Result<(), String> {
    for decl in parse(PROTOCOL)?.items {
        let ok = match &decl {
            Item::Enum(e) if e.ident == "ResponseItem" => models.items.iter().any(|item| {
                let Item::Enum(actual) = item else {
                    return false;
                };
                actual.ident == e.ident
                    && actual
                        .attrs
                        .iter()
                        .map(tokens)
                        .eq(e.attrs.iter().map(tokens))
                    && actual
                        .variants
                        .iter()
                        .any(|v| tokens(v) == tokens(&e.variants[0]))
            }),
            Item::Impl(i) if i.trait_.is_some() => models.items.iter().any(|item| {
                let Item::Impl(actual) = item else {
                    return false;
                };
                actual
                    .trait_
                    .as_ref()
                    .is_some_and(|(_, path, _)| tokens(path) == "From < ResponseInputItem >")
                    && tokens(&actual.self_ty) == "ResponseItem"
                    && actual.attrs.is_empty()
                    && message_arm(i).is_some()
                    && message_arm(i) == message_arm(actual)
            }),
            Item::Impl(i) if tokens(&i.self_ty) == "ContentItem" => {
                super::context_ids::contains_decl(models, &decl, &tokens(&decl))
            }
            Item::Impl(i) => metadata.items.iter().any(|item| {
                let Item::Impl(actual) = item else {
                    return false;
                };
                actual.trait_.is_none()
                    && actual.attrs.is_empty()
                    && tokens(&actual.self_ty) == tokens(&i.self_ty)
                    && actual
                        .items
                        .iter()
                        .any(|m| tokens(m) == tokens(&i.items[0]))
            }),
            _ => {
                let expected = tokens(&decl);
                let source = match &decl {
                    Item::Struct(s)
                        if s.ident == "ContentItemMetadata" || s.ident == "ContentItemKind" =>
                    {
                        metadata
                    }
                    Item::Enum(e) if e.ident == "ContentItemProvenance" => metadata,
                    _ => models,
                };
                super::context_ids::contains_decl(source, &decl, &expected)
            }
        };
        if !ok {
            return Err(format!(
                "unsupported context protocol: {}",
                tokens(&decl).chars().take(120).collect::<String>()
            ));
        }
    }
    Ok(())
}

fn literal(expr: &Expr) -> Result<String, String> {
    if let Expr::Lit(l) = expr
        && let Lit::Str(s) = &l.lit
    {
        return Ok(s.value());
    }
    Err("expected context string literal".into())
}

fn lower(
    ns: &str,
    text: &str,
    quote: &str,
    read: impl Fn(&str) -> Result<File, String>,
) -> Result<String, String> {
    let mut strings = BTreeMap::from([("QUESTION_QUOTE_PREFIX".to_string(), quote.to_string())]);
    let mut budget = None;
    for module in parse(MODULES)?.items {
        let Item::Mod(m) = module else {
            return Err("invalid context module template".into());
        };
        let name = m.ident.to_string();
        let mut file = read(&name)?;
        for item in &mut file.items {
            if let Item::Const(c) = item {
                strings.insert(c.ident.to_string(), literal(&c.expr)?);
                *c.expr = syn::parse_quote!("");
            }
            if let Item::Impl(i) = item {
                for member in &mut i.items {
                    if let ImplItem::Const(c) = member
                        && c.ident == "MAX_ESTIMATED_TOKENS"
                    {
                        let Expr::Lit(l) = &c.expr else {
                            return Err("nonliteral recap limit".into());
                        };
                        let Lit::Int(n) = &l.lit else {
                            return Err("noninteger recap limit".into());
                        };
                        budget = Some(n.base10_parse::<u64>().map_err(|e| e.to_string())?);
                        c.expr = syn::parse_quote!(8_192);
                    }
                }
            }
        }
        let expected = m.content.ok_or("missing module body")?.1;
        if !file.attrs.is_empty()
            || file.shebang.is_some()
            || !file
                .items
                .iter()
                .map(tokens)
                .eq(expected.iter().map(tokens))
        {
            return Err(format!("unsupported context fragment module {name}"));
        }
    }
    let limit = budget.ok_or("missing recap budget")?;
    let bytes = limit.saturating_mul(4);
    let history = bytes
        .checked_sub(strings["PROMPT_PREFIX"].len() as u64)
        .ok_or("recap prefix exceeds budget")?;
    let mut out = format!(
        "namespace {ns}\n\npub const MAX_ESTIMATED_TOKENS: u64 = {limit}\npub const MAX_BYTES: u64 = {bytes}\npub const HISTORY_MAX_BYTES: u64 = {history}\n"
    );
    for (key, value) in strings {
        let vis = if matches!(
            key.as_str(),
            "COMPACTION_SUMMARY_KIND"
                | "HOOK_ADDITIONAL_CONTEXT_KIND"
                | "UNAVAILABLE_IMAGE_TEXT"
                | "SIDE_BOUNDARY_TITLE"
        ) {
            "pub"
        } else {
            "priv"
        };
        out.push_str(&format!(
            "{vis} const {key}: str = {:?}\n",
            value.replace('$', "$$")
        ));
    }
    out.push_str(
        &include_str!("fragments.blood").replace("codex_utils_string.", &format!("{text}.")),
    );
    Ok(out)
}

pub fn translate(
    root: &Path,
    pkg: &Value,
    src: &Path,
    ns: &str,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    let (dir, text) = output::bindings(pkg, deps, libs)?;
    // The segmented implementation fuses concatenation and planning, so
    // it must reject changes to the original head/tail calculation.
    let string_dir = deps
        .iter()
        .find(|d| d["name"] == "codex-utils-string")
        .and_then(|d| d["path"].as_str())
        .ok_or("missing string directory")?;
    let plan = Path::new(string_dir).join("src/truncate.rs");
    let plan = inside(root, plan.to_str().ok_or("non UTF8 truncation path")?)?;
    check_plan(&parse(
        &fs::read_to_string(plan).map_err(|e| e.to_string())?,
    )?)?;
    let read = |base: &Path, name: &str| {
        let file = inside(
            base,
            base.join(format!("{name}.rs"))
                .to_str()
                .ok_or("non UTF8 module")?,
        )?;
        parse(&fs::read_to_string(file).map_err(|e| e.to_string())?)
    };
    if !dir
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(root)
    {
        return Err("protocol outside workspace".into());
    }
    let models = read(&dir, "models")?;
    super::context_ids::require(&models, "use crate::response_item_id::OptionalWireItemId;")?;
    super::context_ids::require(&read(&dir, "lib")?, "mod response_item_id;")?;
    wire_id(read(&dir, "response_item_id")?)?;
    protocol(&models, &read(&dir, "models/item_metadata")?)?;
    let module = syn::parse_quote!(
        pub mod models;
    );
    if !super::context_ids::contains_decl(&read(&dir, "lib")?, &module, &tokens(&module)) {
        return Err("missing protocol models export".into());
    }
    let quote = read(&dir, "user_input")?
        .items
        .into_iter()
        .find_map(|item| match item {
            Item::Const(c) if c.ident == "QUESTION_QUOTE_PREFIX" && c.attrs.is_empty() => {
                Some(literal(&c.expr))
            }
            _ => None,
        })
        .ok_or("missing question prefix")??;
    if src.file_name().and_then(|s| s.to_str()) != Some("lib.rs") {
        return Err("unsupported context entry".into());
    }
    let base = src.parent().ok_or("missing context source directory")?;
    lower(ns, text, &quote, |name| read(base, name))
}

fn check_plan(file: &File) -> Result<(), String> {
    for item in parse(PLAN)?.items {
        let expected = tokens(&item);
        if !file.items.iter().any(|actual| tokens(actual) == expected) {
            return Err("unsupported segmented text truncation plan".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(s: &str) -> Result<String, String> {
        let mut modules = BTreeMap::new();
        for module in parse(s)?.items {
            let Item::Mod(m) = module else { unreachable!() };
            modules.insert(
                m.ident.to_string(),
                File {
                    attrs: vec![],
                    shebang: None,
                    items: m.content.unwrap().1,
                },
            );
        }
        lower("sample", "strings", "> ", |name| Ok(modules[name].clone()))
    }

    #[test]
    fn derives_utf8_capacity_and_quotes_literal_dollars() {
        let source = MODULES.replace("8_192", "3").replace(
            "PROMPT_PREFIX: &str = \"\"",
            "PROMPT_PREFIX: &str = \"猫$foo\"",
        );
        let code = fixture(&source).unwrap();
        assert!(code.contains("HISTORY_MAX_BYTES: u64 = 5"));
        assert!(code.contains("猫$$foo"));
        assert!(code.contains("strings.split_budget"));
        assert!(fixture(&source.replace("TOKENS: usize = 3", "TOKENS: usize = 1")).is_err());
    }

    #[test]
    fn rejects_stored_ids_on_the_message_wire() {
        wire_id(parse(WIRE_ID).unwrap()).unwrap();
        for (old, new) in [
            ("id.as_deref().serialize", "id.serialize"),
            ("Option<String>", "Option<ResponseItemId>"),
            ("self.as_str()", "self.other_id()"),
            ("Self::Text(value)", "Self::Text(value.trim().to_owned())"),
        ] {
            assert!(wire_id(parse(&WIRE_ID.replace(old, new)).unwrap()).is_err());
        }
        let code = fixture(MODULES).unwrap();
        assert!(code.contains("pub id: Option<str>"));
        assert!(code.contains(r#"w.field_str("id",v)"#));
    }

    #[test]
    fn rejects_changed_attribution_framing_and_truncation() {
        for (from, to) in [
            ("512", "513"),
            ("metadata.clone()", "metadata.take()"),
            ("side_conversation.policy", "side.changed"),
            ("notice.take()", "notice.clone()"),
        ] {
            assert!(fixture(&MODULES.replace(from, to)).is_err());
        }
        check_plan(&parse(PLAN).unwrap()).unwrap();
        assert!(
            check_plan(&parse(&PLAN.replace("floor_char_boundary", "ceil_char_boundary")).unwrap())
                .is_err()
        );
        let good = parse(PROTOCOL).unwrap();
        protocol(&good, &good).unwrap();
        let changed = parse(&PROTOCOL.replace("=> Some(text)", "=> None")).unwrap();
        assert!(protocol(&changed, &good).is_err());
        let changed = parse(&PROTOCOL.replace("hook: false", "hook: true")).unwrap();
        assert!(protocol(&good, &changed).is_err());
    }
}
