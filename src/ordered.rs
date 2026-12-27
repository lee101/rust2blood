//! Normalize ordered string collection modules with local Display, Error and
//! tuple conversion implementations. Preserve error identity at conversion sites.
use super::display;
use quote::{ToTokens, quote};
use std::collections::BTreeMap;
use syn::{Expr, File, ImplItem, Item, ItemImpl, Pat, ReturnType, Stmt, Type};
type R<T> = Result<T, String>;
fn key(v: impl ToTokens) -> String {
    v.to_token_stream().to_string().replace(' ', "")
}
fn result(ret: &ReturnType) -> R<(String, String)> {
    if let ReturnType::Type(_, t) = ret
        && let Type::Path(p) = &**t
        && p.path.segments.len() == 1
        && p.path.segments[0].ident == "Result"
        && let syn::PathArguments::AngleBracketed(a) = &p.path.segments[0].arguments
        && a.args.len() == 2
    {
        return Ok((key(&a.args[0]), key(&a.args[1])));
    }
    Err("expected Result signature".into())
}
fn conversion(i: &ItemImpl) -> R<(String, String, String)> {
    let [ImplItem::Fn(f)] = i.items.as_slice() else {
        return Err("expected From method".into());
    };
    let [Stmt::Expr(Expr::Call(c), None)] = f.block.stmts.as_slice() else {
        return Err("expected tuple conversion".into());
    };
    let Some(syn::FnArg::Typed(a)) = f.sig.inputs.first() else {
        return Err("expected From input".into());
    };
    let Pat::Ident(n) = &*a.pat else {
        return Err("expected From binding".into());
    };
    let Expr::Path(path) = &*c.func else {
        return Err("expected enum variant".into());
    };
    let variant = &path.path.segments.last().ok_or("variant")?.ident;
    let name = &n.ident;
    let inner = &a.ty;
    let outer = &i.self_ty;
    if key(i)
        != key(
            quote!(impl From<#inner> for #outer{fn from(#name:#inner)->Self{Self::#variant(#name)}}),
        )
    {
        return Err("unsupported From conversion".into());
    }
    Ok((key(inner), key(outer), variant.to_string()))
}
fn chain(
    f: &syn::ItemFn,
    methods: &BTreeMap<(String, String), (String, String)>,
    conv: &BTreeMap<(String, String), String>,
) -> R<String> {
    let sig = &f.sig;
    let name = &sig.ident;
    let (output, error) = result(&sig.output)?;
    let [Stmt::Expr(Expr::MethodCall(map), None)] = f.block.stmts.as_slice() else {
        return Err("expected chained call".into());
    };
    let Expr::MethodCall(call) = &*map.receiver else {
        return Err("expected render method".into());
    };
    let Expr::Try(t) = &*call.receiver else {
        return Err("expected try".into());
    };
    let Expr::Call(start) = &*t.expr else {
        return Err("expected constructor".into());
    };
    let Expr::Path(path) = &*start.func else {
        return Err("expected constructor path".into());
    };
    if path.path.segments.len() != 2
        || start.args.len() != 1
        || call.args.len() != 1
        || sig.inputs.len() != 2
        || sig.asyncness.is_some()
        || sig.unsafety.is_some()
        || !f.attrs.is_empty()
    {
        return Err("unsupported chain".into());
    }
    let owner = &path.path.segments[0].ident;
    let init = &path.path.segments[1].ident;
    let next = &call.method;
    let mut params = vec![];
    for a in &sig.inputs {
        let syn::FnArg::Typed(a) = a else {
            return Err("unexpected receiver".into());
        };
        let Pat::Ident(n) = &*a.pat else {
            return Err("expected named parameter".into());
        };
        params.push((&n.ident, &a.ty))
    }
    let (text, ty) = params[0];
    let (pairs, _) = params[1];
    if key(ty) != "&str"
        || key(&f.block) != key(quote!({#owner::#init(#text)?.#next(#pairs).map_err(Into::into)}))
        || output != "String"
        || !super::ident(&error)
    {
        return Err("unsupported chain arguments".into());
    }
    let Some(specialized) = rust2blood::specialize_pairs(sig) else {
        return Err("expected string pair iterator".into());
    };
    if key(&specialized.inputs[1]) == key(&sig.inputs[1]) {
        return Err("unsupported iterator".into());
    }
    let (ret, first) = methods
        .get(&(owner.to_string(), init.to_string()))
        .ok_or("unknown initial method")?;
    let (end, second) = methods
        .get(&(owner.to_string(), next.to_string()))
        .ok_or("unknown final method")?;
    if ret != "Self" || end != &output {
        return Err("conversion type mismatch".into());
    }
    let left = conv
        .get(&(first.clone(), error.clone()))
        .ok_or("missing first conversion")?;
    let right = conv
        .get(&(second.clone(), error.clone()))
        .ok_or("missing second conversion")?;
    Ok(format!(
        r#"
pub fn {name}(v_{text}: str, v_{pairs}: Vec<(str, str)>) -> Result<str, {error}> {{
    match {owner}.{init}(v_{text}) {{
        .Err(e) => .Err(.V{left}(move e)),
        .Ok(parsed) => match parsed.{next}(v_{pairs}) {{
            .Err(e) => .Err(.V{right}(move e)),
            .Ok(text) => .Ok(move text),
        }},
    }}
}}
"#
    ))
}
pub fn translate(file: &File, ns: &str) -> R<String> {
    let mut unit = File {
        attrs: file.attrs.clone(),
        shebang: None,
        items: vec![],
    };
    let mut methods = BTreeMap::new();
    let mut conversions = BTreeMap::new();
    let mut extras = vec![];
    let mut source_methods = String::new();
    for item in &file.items {
        match item {
            Item::Use(u)
                if matches!(
                    key(u).as_str(),
                    "usestd::collections::BTreeMap;"
                        | "usestd::collections::BTreeSet;"
                        | "usestd::error::Error;"
                        | "usestd::fmt;"
                ) => {}
            Item::Impl(i)
                if let Some((None, path, _)) = &i.trait_
                    && i.attrs.is_empty()
                    && i.unsafety.is_none()
                    && i.generics.params.is_empty()
                    && i.generics.where_clause.is_none() =>
            {
                let owner = key(&i.self_ty);
                match key(path).as_str() {
                    "fmt::Display" => {}
                    "Error" if i.items.is_empty() => {}
                    "Error" => {
                        let [ImplItem::Fn(f)] = i.items.as_slice() else {
                            return Err("unsupported Error implementation".into());
                        };
                        let [Stmt::Expr(Expr::Match(m), None)] = f.block.stmts.as_slice() else {
                            return Err("expected source match".into());
                        };
                        if key(&f.sig)
                            != key(quote!(fn source(&self)->Option<&(dyn Error+'static)>))
                            || key(&m.expr) != "self"
                            || !f.attrs.is_empty()
                        {
                            return Err("unsupported source method".into());
                        }
                        let mut body = String::new();
                        for arm in &m.arms {
                            let Pat::TupleStruct(p) = &arm.pat else {
                                return Err("expected cause binding".into());
                            };
                            let Some(Pat::Ident(b)) = p.elems.first() else {
                                return Err("expected cause".into());
                            };
                            let n = &b.ident;
                            let v = &p.path.segments.last().ok_or("expected variant")?.ident;
                            if key(&arm.pat) != key(quote!(Self::#v(#n)))
                                || key(&arm.body) != key(quote!(Some(#n)))
                                || arm.guard.is_some()
                                || !arm.attrs.is_empty()
                            {
                                return Err("unexpected error source".into());
                            }
                            body +=
                                &format!("        .V{v}(inner) => .Some(inner.display_text()),\n")
                        }
                        source_methods += &format!(
                            "\npub fn {owner}.source_text(s: {owner}) -> Option<str> {{\n    match s {{\n{body}    }}\n}}\n"
                        )
                    }
                    _ if path.segments.len() == 1 && path.segments[0].ident == "From" => {
                        let (src, dst, v) = conversion(i)?;
                        if conversions.insert((src, dst), v).is_some() {
                            return Err("duplicate conversion".into());
                        }
                    }
                    _ => return Err("unsupported ordered collection trait".into()),
                }
            }
            Item::Fn(f) if matches!(f.block.stmts.as_slice(),[Stmt::Expr(Expr::MethodCall(m),None)] if m.method=="map_err") => {
                extras.push(f)
            }
            Item::Impl(i) if i.trait_.is_none() => {
                for x in &i.items {
                    if let ImplItem::Fn(f) = x
                        && let Ok(ret) = result(&f.sig.output)
                    {
                        methods.insert((key(&i.self_ty), f.sig.ident.to_string()), ret);
                    }
                }
                unit.items.push(item.clone())
            }
            _ => unit.items.push(item.clone()),
        }
    }
    display::attach(file, &mut unit)?;
    let mut code = rust2blood::translate_module(&unit, ns)?;
    for f in extras {
        code += &chain(f, &methods, &conversions)?
    }
    code += &source_methods;
    Ok(code)
}

#[test]
fn require_direct_tuple_conversions() {
    let run = |s: &str| conversion(&syn::parse_str(s).unwrap());
    let text = "impl From<Detail> for Parent {fn from(value:Detail)->Self{Self::Bad(value)}}";
    assert_eq!(
        run(text).unwrap(),
        ("Detail".into(), "Parent".into(), "Bad".into())
    );
    assert!(run(&text.replace("Bad(value)", "Bad(transform(value))")).is_err());
    assert!(run(&text.replace("Self::Bad", "Other::Bad")).is_err());
}
