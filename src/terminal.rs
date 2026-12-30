//! Compile terminal identity and palette selection together. Allow the
//! normalized program alias table to evolve without changing the backend.
use quote::ToTokens;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, File, Item, Lit, Pat, Stmt, visit_mut::VisitMut};

const LIB: &str = include_str!("terminal_lib.rs.in");
const COLOR: &str = include_str!("terminal_color.rs.in");

pub fn accepts(deps: &[Value]) -> bool {
    let active: Vec<_> = deps.iter().filter(|d| d["kind"] != "dev").collect();
    active.len() == 2
        && active.iter().all(|d| {
            matches!(
                (d["name"].as_str(), d["req"].as_str()),
                (Some("supports-color"), Some("^3.0.2")) | (Some("tracing"), Some("^0.1.44"))
            ) && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["rename"].is_null()
                && d["kind"].is_null()
                && d["target"].is_null()
                && d["uses_default_features"] == true
                && d["optional"] == false
                && d["features"].as_array().is_some_and(Vec::is_empty)
        })
}

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn parse(text: &str) -> Result<File, String> {
    syn::parse_file(text).map_err(|e| e.to_string())
}

fn normalize(mut file: File) -> Result<(String, String), String> {
    StripDocs.visit_file_mut(&mut file);
    let mut emitted = String::new();
    let mut seen = BTreeSet::new();
    for item in &mut file.items {
        let Item::Fn(f) = item else { continue };
        if f.sig.ident != "terminal_name_from_term_program" {
            continue;
        }
        let Some(Stmt::Expr(Expr::Match(m), None)) = f.block.stmts.last_mut() else {
            return Err("expected terminal alias match".into());
        };
        for arm in &mut m.arms {
            if matches!(arm.pat, Pat::Wild(_)) {
                continue;
            }
            let Expr::Call(call) = arm.body.as_ref() else {
                return Err("expected terminal name".into());
            };
            let Some(Expr::Path(path)) = call.args.first() else {
                return Err("expected terminal variant".into());
            };
            let variant = &path.path.segments.last().unwrap().ident;
            let patterns: Vec<_> = match &arm.pat {
                Pat::Or(p) if p.attrs.is_empty() => p.cases.iter().collect(),
                p => vec![p],
            };
            for p in patterns {
                let Pat::Lit(l) = p else {
                    return Err("expected terminal alias".into());
                };
                let Lit::Str(s) = &l.lit else {
                    return Err("expected string alias".into());
                };
                let name = s.value();
                if !l.attrs.is_empty()
                    || name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                    || !seen.insert(name.clone())
                {
                    return Err("invalid or duplicate terminal alias".into());
                }
                emitted.push_str(&format!("    if key == {name:?} {{ return .{variant} }}\n"));
            }
            arm.pat = syn::parse_quote!("alias");
        }
    }
    Ok((file.into_token_stream().to_string(), emitted))
}

pub fn translate(
    file: File,
    color: &str,
    ns: &str,
    types: &mut BTreeMap<String, String>,
    exports: &mut BTreeMap<String, usize>,
) -> Result<String, String> {
    let (shape, aliases) = normalize(file)?;
    if shape != normalize(parse(LIB)?)?.0
        || normalize(parse(color)?)?.0 != normalize(parse(COLOR)?)?.0
    {
        return Err("unsupported terminal detection order, sanitization or color policy".into());
    }
    for name in [
        "TerminalInfo",
        "TerminalName",
        "TerminalBackend",
        "Multiplexer",
        "StdoutColorLevel",
    ] {
        types.insert(name.into(), format!("{ns}.{name}"));
    }
    for name in [
        "terminal_info",
        "is_ssh_session",
        "user_agent",
        "terminal_color_level",
        "stdout_color_level",
    ] {
        exports.insert(name.into(), 0);
    }
    let body = include_str!("terminal.blood")
        .replace("@TRIM@", include_str!("trim_view.blood").trim_end())
        .replace("@ALIASES@", aliases.trim_end());
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn emit(lib: &str, color: &str) -> Result<String, String> {
        translate(
            parse(lib)?,
            color,
            "demo",
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
        )
    }
    #[test]
    fn compiles_aliases_and_checks_both_modules() {
        let changed = LIB.replace("\"itermapp\"", "\"itermapp\" | \"iterm3\"");
        assert!(
            emit(&changed, COLOR)
                .unwrap()
                .contains("key == \"iterm3\" { return .Iterm2 }")
        );
        assert!(emit(&LIB.replace("\"rex\" =>", "\"iterm\" =>"), COLOR).is_err());
        assert!(emit(&LIB.replace("is_ascii_alphanumeric", "is_ascii"), COLOR).is_err());
        assert!(emit(LIB, &COLOR.replace("FORCE_COLOR", "OTHER")).is_err());
    }
}
