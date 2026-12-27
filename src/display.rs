//! Lower direct std::fmt::Display match arms into owned string methods.
//! Require one write per branch and no custom formatting state.
use quote::ToTokens;
use syn::{Expr, File, ImplItem, Item, Stmt, Token, parse::Parser, punctuated::Punctuated};

pub fn attach(file: &File, selected: &mut File) -> Result<(), String> {
    let mut delegated = std::collections::BTreeSet::new();
    let mut owners = std::collections::BTreeSet::new();
    for item in &file.items {
        let Item::Impl(block) = item else { continue };
        let Some((None, path, _)) = &block.trait_ else {
            continue;
        };
        let syn::Type::Path(owner) = &*block.self_ty else {
            continue;
        };
        let Some(ty) = owner.path.get_ident() else {
            continue;
        };
        if !selected
            .items
            .iter()
            .any(|item| matches!(item,Item::Enum(e) if e.ident==*ty))
        {
            continue;
        }
        if !matches!(
            path.to_token_stream().to_string().replace(' ', "").as_str(),
            "fmt::Display" | "std::fmt::Display"
        ) {
            continue;
        }
        if !owners.insert(ty.clone())
            || !block.attrs.is_empty()
            || block.unsafety.is_some()
            || !block.generics.params.is_empty()
            || block.generics.where_clause.is_some()
        {
            return Err("conditional or ambiguous Display".into());
        }
        let [ImplItem::Fn(f)] = block.items.as_slice() else {
            return Err("expected fmt method".into());
        };
        if !f.attrs.is_empty()
            || f.sig.ident != "fmt"
            || f.sig.inputs.len() != 2
            || !f
                .sig
                .receiver()
                .is_some_and(|r| r.reference.is_some() && r.mutability.is_none())
            || f.sig.asyncness.is_some()
            || f.sig.unsafety.is_some()
            || !f.sig.generics.params.is_empty()
        {
            return Err("unsupported fmt signature".into());
        }
        let syn::FnArg::Typed(writer) = &f.sig.inputs[1] else {
            return Err("expected formatter".into());
        };
        let syn::Pat::Ident(arg) = &*writer.pat else {
            return Err("expected formatter name".into());
        };
        let [Stmt::Expr(Expr::Match(m), None)] = f.block.stmts.as_slice() else {
            return Err("expected one display match".into());
        };
        if !matches!(&*m.expr,Expr::Path(p) if p.path.is_ident("self")) {
            return Err("expected match self".into());
        }
        let mut output = m.clone();
        for arm in &mut output.arms {
            let mut body = &*arm.body;
            if let Expr::Block(b) = body
                && b.label.is_none()
                && b.attrs.is_empty()
                && let [Stmt::Expr(inner, None)] = b.block.stmts.as_slice()
            {
                body = inner
            }
            if let Expr::MethodCall(call) = body
                && call.attrs.is_empty()
                && call.method == "fmt"
                && call.turbofish.is_none()
                && call.args.len() == 1
                && matches!(&call.args[0],Expr::Path(p) if p.attrs.is_empty()&&p.path.is_ident(&arg.ident))
                && let syn::Pat::TupleStruct(pat) = &arm.pat
                && pat.elems.len() == 1
                && pat.path.segments.len() == 2
                && (pat.path.segments[0].ident == "Self" || pat.path.segments[0].ident == *ty)
                && let syn::Pat::Ident(binding) = &pat.elems[0]
                && let Expr::Path(receiver) = &*call.receiver
                && receiver.attrs.is_empty()
                && receiver.path.is_ident(&binding.ident)
            {
                let name = &pat.path.segments[1].ident;
                let field = selected
                    .items
                    .iter()
                    .find_map(|i| match i {
                        Item::Enum(e) if e.ident == *ty => {
                            e.variants.iter().find(|v| v.ident == *name)
                        }
                        _ => None,
                    })
                    .and_then(|v| {
                        if v.fields.len() == 1 {
                            v.fields.iter().next()
                        } else {
                            None
                        }
                    })
                    .ok_or("expected single payload")?;
                let syn::Type::Path(inner) = &field.ty else {
                    return Err("expected display payload".into());
                };
                delegated.insert(
                    inner
                        .path
                        .get_ident()
                        .ok_or("expected local display type")?
                        .clone(),
                );
                *arm.body = syn::parse_quote!(#receiver.display_text());
                continue;
            }
            let Expr::Macro(expr) = body else {
                return Err("expected write!".into());
            };
            if !expr.attrs.is_empty() || !expr.mac.path.is_ident("write") {
                return Err("expected write!".into());
            }
            let mut args = Punctuated::<Expr, Token![,]>::parse_terminated
                .parse2(expr.mac.tokens.clone())
                .map_err(|e| e.to_string())?
                .into_iter();
            if !matches!(args.next(),Some(Expr::Path(p)) if p.path.is_ident(&arg.ident)) {
                return Err("write destination mismatch".into());
            }
            let params = args.collect::<Punctuated<_, Token![,]>>();
            *arm.body = syn::parse_quote!(format!(#params));
        }
        selected
            .items
            .push(syn::parse_quote!(impl #ty {fn display_text(&self)->String {#output}}));
    }
    if !delegated.is_subset(&owners) {
        return Err("missing delegated Display".into());
    }
    if owners.is_empty() {
        return Err("no matching Display implementation".into());
    }
    Ok(())
}

#[test]
fn display_contract() {
    let run = |body: &str| {
        let file=syn::parse_file(&format!("enum E{{A{{id:usize}}}} impl fmt::Display for E{{fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{{match self{{Self::A{{id}}=>{body}}}}}}}")).unwrap();
        let mut unit = crate::slice::Index::new(&file)
            .select(&["E".into()])
            .unwrap();
        attach(&file, &mut unit)?;
        rust2blood::translate_module(&unit, "demo")
    };
    let out = run(r#"write!(f, "{{{id}}}")"#).unwrap();
    assert!(out.contains("E.display_text"));
    assert!(out.contains("{${v_id}}"));
    assert!(run(r#"write!(other, "bad")"#).is_err());
}

#[test]
fn delegated_formatter_requires_payload_impl_and_same_writer() {
    let source = r#"
        enum Cause { Bad }
        enum Outer { Nested(Cause) }
        impl fmt::Display for Outer {fn fmt(&self, f:&mut fmt::Formatter<'_>)->fmt::Result {
            match self { Self::Nested(inner)=>inner.fmt(f) }
        }}
        impl fmt::Display for Cause {fn fmt(&self, f:&mut fmt::Formatter<'_>)->fmt::Result {
            match self { Self::Bad=>write!(f,"bad") }
        }}
    "#;
    let run = |s: &str| {
        let file = syn::parse_file(s).unwrap();
        let mut selected = crate::slice::Index::new(&file).select(&["Outer".into()])?;
        attach(&file, &mut selected)?;
        rust2blood::translate_module(&selected, "demo")
    };
    assert!(run(source).unwrap().contains("v_inner.display_text()"));
    for bad in ["inner.fmt(other)", "wrong.fmt(f)", "inner.fmt(f,f)"] {
        assert!(run(&source.replace("inner.fmt(f)", bad)).is_err());
    }
    assert!(run(source.split("impl fmt::Display for Cause").next().unwrap()).is_err());
}

/// Normalize a local enum's Display and empty Error marker for a module join.
/// Keep every other import and impl for the ordinary strict pass.
pub fn normalize(file: &mut File) -> Result<(), String> {
    let mut names = std::collections::BTreeSet::new();
    for item in &file.items {
        if let Item::Impl(b) = item
            && let Some((None, path, _)) = &b.trait_
            && path.to_token_stream().to_string() == "fmt :: Display"
            && let syn::Type::Path(t) = &*b.self_ty
            && let Some(name) = t.path.get_ident()
            && file
                .items
                .iter()
                .any(|it| matches!(it,Item::Enum(e) if e.ident==*name))
        {
            names.insert(name.to_string());
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    let original = file.clone();
    let fmt = original
        .items
        .iter()
        .any(|it| it.to_token_stream().to_string() == "use std :: fmt ;");
    let error = original
        .items
        .iter()
        .any(|it| it.to_token_stream().to_string() == "use std :: error :: Error ;");
    if !fmt {
        return Err("unresolved fmt import".into());
    }
    file.items.retain(|item| {
        if let Item::Use(_) = item {
            return !matches!(
                item.to_token_stream().to_string().as_str(),
                "use std :: fmt ;" | "use std :: error :: Error ;"
            );
        }
        if let Item::Impl(b) = item
            && let Some((None, path, _)) = &b.trait_
            && let syn::Type::Path(t) = &*b.self_ty
            && let Some(name) = t.path.get_ident()
            && names.contains(&name.to_string())
        {
            if path.to_token_stream().to_string() == "fmt :: Display" {
                return false;
            }
            if error
                && item.to_token_stream().to_string()
                    == quote::quote!(impl Error for #name {}).to_string()
            {
                return false;
            }
        }
        true
    });
    attach(&original, file)
}
