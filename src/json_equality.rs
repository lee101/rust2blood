//! Lower the lossless RawValue comparison idiom. Verify the indexed walk,
//! object matching and decimal rules before replacing them with Blood routines.
use quote::ToTokens;
use serde_json::Value;
use std::collections::BTreeMap;
use syn::{Expr, File, ImplItem, Item, Stmt};

pub fn accepts(deps: &[Value]) -> bool {
    deps.len() == 2
        && deps.iter().all(|d| {
            let feature = match d["name"].as_str() {
                Some("serde") => "derive",
                Some("serde_json") => "raw_value",
                _ => return false,
            };
            d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["kind"].is_null()
                && d["rename"].is_null()
                && d["optional"] == false
                && d["uses_default_features"] == true
                && d["req"]
                    .as_str()
                    .is_some_and(|r| r == "^1" || r.starts_with("^1."))
                && d["features"]
                    .as_array()
                    .is_some_and(|f| f.iter().any(|v| v == feature))
        })
}

const PATTERN: &str = include_str!("json_equality.rs.in");
type Result<T> = std::result::Result<T, String>;

fn arms(file: &mut File) -> Result<Vec<syn::Arm>> {
    for item in &mut file.items {
        if let Item::Impl(block) = item {
            for member in &mut block.items {
                if let ImplItem::Fn(f) = member
                    && f.sig.ident == "compare"
                    && let Some(Stmt::Expr(Expr::Match(m), None)) = f.block.stmts.last_mut()
                {
                    return Ok(std::mem::take(&mut m.arms));
                }
            }
        }
    }
    Err("missing JSON comparison dispatch".into())
}

fn normalize(file: &mut File) -> Result<usize> {
    let docs = |a: &syn::Attribute| !a.path().is_ident("doc");
    file.attrs.retain(docs);
    let mut limit = None;
    for item in &mut file.items {
        match item {
            Item::Struct(s) => s.attrs.retain(docs),
            Item::Fn(f) => f.attrs.retain(docs),
            Item::Impl(i) => {
                for method in &mut i.items {
                    if let ImplItem::Fn(f) = method {
                        f.attrs.retain(docs)
                    }
                }
            }
            Item::Const(c) if limit.is_none() => {
                let Expr::Lit(lit) = &mut *c.expr else {
                    return Err("nonliteral comparison depth".into());
                };
                let syn::Lit::Int(n) = &mut lit.lit else {
                    return Err("noninteger comparison depth".into());
                };
                let depth = n.base10_parse::<usize>().map_err(|e| e.to_string())?;
                if depth > 128 || !matches!(n.suffix(), "" | "usize") {
                    return Err("unsupported comparison depth".into());
                }
                limit = Some(depth);
                *n = syn::parse_quote!(0);
            }
            _ => {}
        }
    }
    limit.ok_or("missing comparison depth".into())
}

pub fn translate(source: &File, ns: &str) -> Result<String> {
    let mut input = source.clone();
    let mut expected = syn::parse_file(PATTERN).map_err(|e| e.to_string())?;
    let limit = normalize(&mut input)?;
    normalize(&mut expected)?;
    let rules = arms(&mut expected)?;
    let cases = arms(&mut input)?;
    let mut names = BTreeMap::new();
    if !crate::pattern::fits(
        expected.into_token_stream(),
        input.into_token_stream(),
        &mut names,
    ) {
        return Err("unsupported RawValue walk or decimal normalization".into());
    }
    let entry = &names["__entry"];
    if !crate::ident(entry) || entry.starts_with("r2b_") {
        return Err("invalid comparator name".into());
    }
    let branches = [
        "if x == 123 && y == 123 { return r2b_fields(a, left, i, b, right, j, depth - 1) }",
        "if x == 91 && y == 91 { return r2b_array(a, left, i, b, right, j, depth - 1) }",
        "if x == 34 && y == 34 { return r2b_string_equal(a, left[i], b, right[j]) }",
        "if r2b_numeric(x) && r2b_numeric(y) { return r2b_number_equal(a, left[i], b, right[j]) }",
        "false",
    ];
    let mut emitted = vec![];
    let mut used = std::collections::BTreeSet::new();
    for case in cases {
        let index = rules
            .iter()
            .position(|rule| {
                crate::pattern::fits(
                    rule.to_token_stream(),
                    case.to_token_stream(),
                    &mut names.clone(),
                )
            })
            .ok_or("unrecognized JSON comparison arm")?;
        if !used.insert(index) || used.contains(&4) && index != 4 {
            return Err("ambiguous comparison dispatch".into());
        }
        emitted.push(branches[index]);
    }
    if !used.contains(&4) {
        return Err("missing JSON fallback arm".into());
    }
    let code = include_str!("json_equality.blood")
        .replace("R2B_DEPTH", &limit.to_string())
        .replace("R2B_CASES", &emitted.join("\n    "))
        .replace("R2B_ENTRY", entry);
    Ok(format!("namespace {ns}\n\n{code}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binds_depth_and_emits_only_selected_comparisons() {
        let src = PATTERN
            .replace("__entry", "same_json")
            .replace("__limit", "MAX_NESTING")
            .replace("usize = 64", "usize = 7");
        let mut file = syn::parse_file(&src).unwrap();
        let code = translate(&file, "demo").unwrap();
        assert!(code.contains("pub fn same_json(") && code.contains("right, 0, 7)"));
        let mut cases = arms(&mut file).unwrap();
        cases.remove(2);
        let Item::Impl(block) = file
            .items
            .iter_mut()
            .find(|i| matches!(i, Item::Impl(_)))
            .unwrap()
        else {
            unreachable!()
        };
        for method in &mut block.items {
            if let ImplItem::Fn(f) = method
                && f.sig.ident == "compare"
                && let Some(Stmt::Expr(Expr::Match(m), None)) = f.block.stmts.last_mut()
            {
                m.arms = cases;
                break;
            }
        }
        assert!(
            !translate(&file, "demo")
                .unwrap()
                .contains("return r2b_string_equal(")
        );
        for (from, to) in [
            ("checked_sub", "wrapping_sub"),
            ("is_some()", "is_none()"),
            ("fields.remove", "fields.get"),
            ("usize = 7", "usize = 900"),
        ] {
            assert!(translate(&syn::parse_file(&src.replace(from, to)).unwrap(), "demo").is_err());
        }
    }
}
