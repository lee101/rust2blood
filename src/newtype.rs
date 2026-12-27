//! String newtypes with transparent serialization. Represent Rust conversion
//! traits by named Blood methods. Accept only direct delegations, with no
//! custom normalization, formatting state or fallible conversion.
use quote::ToTokens;
use std::collections::BTreeSet;
use syn::{Expr, Fields, FnArg, ImplItem, Item, Member, Pat, Stmt};

fn compact(x: &impl ToTokens) -> String {
    x.to_token_stream().to_string().replace(' ', "")
}
fn field(expr: &Expr, ident: &syn::Ident) -> bool {
    matches!(expr,Expr::Field(f) if matches!(&f.member, Member::Unnamed(i) if i.index==0) && matches!(&*f.base,Expr::Path(p) if p.path.is_ident(ident)))
}
fn accessor(expr: &Expr) -> bool {
    matches!(expr,Expr::MethodCall(m) if m.args.is_empty() && m.method=="as_str" && matches!(&*m.receiver,Expr::Path(p) if p.path.is_ident("self")))
}
pub fn translate(file: &syn::File, ns: &str) -> Result<String, String> {
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("newtype file attributes".into());
    }
    let mut declarations = file
        .items
        .iter()
        .filter(|item| matches!(item, Item::Struct(_)));
    let item = declarations.next().ok_or("no newtype")?;
    let Item::Struct(record) = item else {
        unreachable!()
    };
    if declarations.next().is_some()
        || !matches!(record.fields, Fields::Unnamed(_))
        || record.fields.len() != 1
        || compact(&record.fields.iter().next().unwrap().ty) != "String"
        || record.generics.where_clause.is_some()
    {
        return Err("expected one String newtype".into());
    }
    let (ty, decl) = crate::wire::declaration(item).ok_or("unsupported serialized newtype")?;
    if !decl.contains("@std.Json(transparent)") {
        return Err("expected transparent serialization".into());
    }
    for attr in &record.attrs {
        if attr.path().is_ident("derive") {
            let ds = attr
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?;
            if ds.iter().any(|d| {
                !matches!(
                    d.to_string().as_str(),
                    "Debug"
                        | "Clone"
                        | "PartialEq"
                        | "Eq"
                        | "PartialOrd"
                        | "Ord"
                        | "Hash"
                        | "Serialize"
                        | "Deserialize"
                )
            }) {
                return Err("unsupported newtype derive".into());
            }
        } else if !attr.path().is_ident("doc") && !attr.path().is_ident("serde") {
            return Err("unsupported newtype metadata".into());
        }
    }
    let mut out = format!("namespace {ns}\n\n{decl}");
    let mut names = BTreeSet::new();
    let mut needs_accessor = false;
    for item in &file.items {
        let block = match item {
            Item::Struct(_) => continue,
            Item::Use(u)
                if matches!(
                    compact(u).as_str(),
                    "useserde::Serialize;" | "useserde::Deserialize;"
                ) =>
            {
                continue;
            }
            Item::Impl(b)
                if b.attrs.is_empty()
                    && b.unsafety.is_none()
                    && b.generics.params.is_empty()
                    && b.generics.where_clause.is_none() =>
            {
                b
            }
            _ => return Err("unexpected newtype declaration".into()),
        };
        let owner = compact(&block.self_ty);
        let trait_name = match &block.trait_ {
            None => String::new(),
            Some((None, p, _)) => compact(p),
            _ => return Err("negative impl".into()),
        };
        let mut target = false;
        for item in &block.items {
            if trait_name == "std::ops::Deref" && compact(item) == "typeTarget=str;" && !target {
                target = true;
                continue;
            }
            let ImplItem::Fn(f) = item else {
                return Err("unsupported associated item".into());
            };
            if !f.attrs.is_empty()
                || f.sig.unsafety.is_some()
                || f.sig.asyncness.is_some()
                || !f.sig.generics.params.is_empty()
                || f.sig.generics.where_clause.is_some()
                || f.sig.abi.is_some()
            {
                return Err("newtype method attributes or signature".into());
            }
            let [Stmt::Expr(expr, None)] = f.block.stmts.as_slice() else {
                return Err("nontrivial newtype body".into());
            };
            let params = f.sig.inputs.iter().collect::<Vec<_>>();
            let argument = |arg: &FnArg| -> Result<syn::Ident, String> {
                if let FnArg::Typed(p) = arg
                    && let Pat::Ident(i) = &*p.pat
                    && i.subpat.is_none()
                {
                    return Ok(i.ident.clone());
                }
                Err("expected named parameter".into())
            };
            let name = f.sig.ident.to_string();
            let method = if owner == ty
                && trait_name.is_empty()
                && name == "as_str"
                && params.len() == 1
                && matches!(expr,Expr::Reference(r) if r.mutability.is_none() && field(&r.expr,&syn::Ident::new("self",proc_macro2::Span::call_site())))
            {
                "as_str"
            } else if owner == ty
                && name == "from"
                && params.len() == 1
                && matches!(trait_name.as_str(), "From<String>" | "From<&str>")
            {
                let id = argument(params[0])?;
                let Expr::Call(c) = expr else {
                    return Err("expected constructor".into());
                };
                if !matches!(&*c.func,Expr::Path(p) if p.path.is_ident("Self")) || c.args.len() != 1
                {
                    return Err("expected Self(value)".into());
                }
                let input = compact(&c.args[0]);
                if trait_name == "From<String>" && id == input {
                    "from_string"
                } else if trait_name == "From<&str>" && input == format!("{id}.to_owned()") {
                    "from_str"
                } else {
                    return Err("modified newtype value".into());
                }
            } else if owner == "String"
                && name == "from"
                && params.len() == 1
                && trait_name == format!("From<{ty}>")
                && field(expr, &argument(params[0])?)
            {
                "into_string"
            } else if owner == ty && params.len() == 1 && accessor(expr) {
                needs_accessor = true;
                match (trait_name.as_str(), name.as_str()) {
                    ("std::borrow::Borrow<str>", "borrow") => "borrow",
                    ("std::ops::Deref", "deref") => "deref",
                    _ => return Err("unsupported delegation".into()),
                }
            } else if owner == ty
                && name == "fmt"
                && trait_name == "std::fmt::Display"
                && params.len() == 2
                && matches!(expr,Expr::MethodCall(m) if m.method=="write_str" && m.args.len()==1 && accessor(&m.args[0]) && matches!(&*m.receiver,Expr::Path(p) if p.path.is_ident(&argument(params[1])?)))
            {
                needs_accessor = true;
                "display_text"
            } else {
                return Err(format!("unsupported newtype method {name}"));
            };
            if !names.insert(method) {
                return Err("duplicate conversion".into());
            }
            let body = match method {
                "from_str" | "from_string" => {
                    format!("(s: str) -> {ty} {{ {ty} {{ value: s.clone() }} }}")
                }
                "into_string" | "as_str" => format!("(id: {ty}) -> str {{ id.value.clone() }}"),
                _ => format!("(id: {ty}) -> str {{ id.as_str() }}"),
            };
            out.push_str(&format!("\npub fn {ty}.{method}{body}\n"));
        }
        if trait_name == "std::ops::Deref" && !target {
            return Err("missing deref target".into());
        }
    }
    if needs_accessor && !names.contains("as_str") {
        return Err("missing as_str".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_conversions_only() {
        let parse = |body: &str| {
            let src = format!(
                r#"
                use serde::Serialize;
                use serde::Deserialize;
                #[derive(Serialize,Deserialize)] #[serde(transparent)] pub struct Key(String);
                impl Key {{pub fn as_str(&self)->&str{{&self.0}}}}
                impl From<&str> for Key {{fn from(s:&str)->Self{{{body}}}}}
            "#
            );
            translate(&syn::parse_file(&src).unwrap(), "demo")
        };
        assert!(
            parse("Self(s.to_owned())")
                .unwrap()
                .contains("Key.from_str")
        );
        assert!(parse("Self(s.trim().to_owned())").is_err());
        assert!(parse("panic!()").is_err());
    }
}
