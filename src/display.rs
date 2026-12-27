//! Lower direct std::fmt::Display match arms into owned string methods.
//! Require one write per branch and no custom formatting state.
use quote::ToTokens;
use syn::{Expr, File, ImplItem, Item, Stmt, Token, parse::Parser, punctuated::Punctuated};

pub fn attach(file: &File, selected: &mut File) -> Result<(), String> {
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
