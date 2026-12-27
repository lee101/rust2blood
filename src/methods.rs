//! Isolate inherent record and unit-enum queries and produce a callable test adapter.
use syn::{File, ImplItem, ImplItemFn, Item, ItemFn, ItemImpl, ReturnType, Type};

pub fn isolate(
    file: &File,
    block: &ItemImpl,
    method: &ImplItemFn,
) -> Result<(File, ItemFn), String> {
    if block.trait_.is_some()
        || block.unsafety.is_some()
        || block.generics.where_clause.is_some()
        || !block.generics.params.is_empty()
        || method.sig.inputs.len() != 1
        || method.sig.receiver().is_none_or(|r| r.mutability.is_some())
        || matches!(method.sig.output, ReturnType::Default)
    {
        return Err("expected a unary inherent method".into());
    }
    let Type::Path(p) = &*block.self_ty else {
        return Err("unsupported receiver".into());
    };
    let ty = p.path.get_ident().ok_or("qualified receiver")?;
    let mut candidates = file.items.iter().filter(|it| match it {
        Item::Enum(e) => e.ident == *ty,
        Item::Struct(s) => s.ident == *ty,
        _ => false,
    });
    let mut owner = candidates.next().ok_or("no local receiver")?.clone();
    if candidates.next().is_some() {
        return Err("ambiguous receiver".into());
    }
    match &mut owner {
        Item::Struct(s) => {
            if !s.generics.params.is_empty()
                || !matches!(s.fields, syn::Fields::Named(_))
                || s.fields.is_empty()
                || s.fields.iter().any(|f| {
                    !f.attrs
                        .iter()
                        .all(|a| a.path().is_ident("doc") || a.path().is_ident("serde"))
                        || crate::probes::sample(&f.ty, 0).is_none()
                        || matches!(f.ty, Type::Reference(_))
                })
            {
                return Err("unsupported record probe".into());
            }
            for field in &mut s.fields {
                field.attrs.retain(|a| !a.path().is_ident("serde"));
            }
            s.attrs.retain(|a| !a.path().is_ident("serde"));
            let copy = s
                .attrs
                .iter()
                .filter(|a| a.path().is_ident("derive"))
                .any(|a| {
                    a.parse_args_with(
                        syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                    )
                    .is_ok_and(|paths| paths.iter().any(|p| p.is_ident("Copy")))
                });
            s.attrs.retain(|a| !a.path().is_ident("derive"));
            if copy {
                s.attrs.push(syn::parse_quote!(#[derive(Clone, Copy)]));
            }
        }
        Item::Enum(owner) => {
            if owner
                .variants
                .iter()
                .any(|v| !matches!(v.fields, syn::Fields::Unit))
            {
                return Err("payload requires a separate oracle".into());
            }

            // The isolated oracle and Blood code only exercise variant identities.
            // Never strip cfg, custom attributes or variant data.
            let mut traits = Vec::new();
            for attr in owner.attrs.iter().filter(|a| a.path().is_ident("derive")) {
                let paths = attr
                    .parse_args_with(
                        syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                    )
                    .map_err(|e| e.to_string())?;
                traits.extend(paths.into_iter().filter(|p| {
                    p.get_ident().is_some_and(|n| {
                        matches!(
                            n.to_string().as_str(),
                            "Debug"
                                | "Clone"
                                | "Copy"
                                | "PartialEq"
                                | "Eq"
                                | "Ord"
                                | "PartialOrd"
                                | "Hash"
                        )
                    })
                }));
            }
            owner
                .attrs
                .retain(|a| !a.path().is_ident("derive") && !a.path().is_ident("serde"));
            for v in &mut owner.variants {
                v.attrs
                    .retain(|a| !a.path().is_ident("serde") && !a.path().is_ident("default"));
            }
            if !traits.is_empty() {
                owner.attrs.push(syn::parse_quote!(#[derive(#(#traits),*)]));
            }
        }
        _ => unreachable!(),
    }
    let mut selected = block.clone();
    selected.items = vec![ImplItem::Fn(method.clone())];
    let name = &method.sig.ident;
    let output = &method.sig.output;
    let adapter: ItemFn = if matches!(owner, Item::Struct(_)) {
        syn::parse_quote!(fn query(value:&#ty) #output {value.#name()})
    } else {
        syn::parse_quote!(fn query(value:#ty) #output {value.#name()})
    };
    Ok((
        File {
            attrs: file.attrs.clone(),
            shebang: None,
            items: vec![owner, Item::Impl(selected), Item::Fn(adapter.clone())],
        },
        adapter,
    ))
}

pub fn select(file: &File, ns: &str, owner: &str, name: &str) -> Result<String, String> {
    let mut selected = None;
    for item in &file.items {
        let Item::Impl(block) = item else { continue };
        if block.trait_.is_some()
            || !matches!(&*block.self_ty,Type::Path(path) if path.path.is_ident(owner))
        {
            continue;
        }
        for member in &block.items {
            if let ImplItem::Fn(method) = member
                && method.sig.ident == name
            {
                if selected.is_some() {
                    return Err("ambiguous inherent method".into());
                }
                let (mut unit, _) = match isolate(file, block, method) {
                    Ok(unit) => unit,
                    Err(error) => {
                        selected = Some(
                            crate::keyed_max::translate(file, ns, block, method)
                                .map_err(|_| error)?,
                        );
                        continue;
                    }
                };
                unit.items.pop(); // probe adapter
                selected = Some(rust2blood::translate_module(&unit, ns)?);
            }
        }
    }
    selected.ok_or("missing inherent method".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn translate(source: &str) -> Result<String, String> {
        let file = syn::parse_file(source).unwrap();
        let Item::Impl(block) = &file.items[1] else {
            panic!()
        };
        let ImplItem::Fn(method) = &block.items[0] else {
            panic!()
        };
        let (slice, _) = isolate(&file, block, method)?;
        rust2blood::translate_module(&slice, "demo")
    }
    #[test]
    fn record_method() {
        let out = translate(
            "struct Point { x:u32, y:u32 } impl Point {fn diagonal(&self)->bool {self.x==self.y}}",
        )
        .unwrap();
        assert!(out.contains("v_value.diagonal()"));
        assert!(
            translate("struct X { #[cfg(unix)] x:u8 } impl X {fn one(&self)->bool{true}}").is_err()
        );
    }
    #[test]
    fn borrows_receiver_and_owns_returned_fields() {
        for (ty, ret) in [("String", "&str"), ("Vec<String>", "&[String]")] {
            let out = translate(&format!(
                "struct Data {{ value:{ty} }} impl Data {{fn get(&self)->{ret} {{&self.value}}}}"
            ))
            .unwrap();
            assert!(out.contains("v_self.value.clone()"), "{out}");
        }
    }
    #[test]
    fn exhaustive_method() {
        let out=translate("enum State {A,B,C} impl State {fn active(&self)->bool {match self { Self::A|Self::B=>true, Self::C=>false }}}").unwrap();
        assert!(out.contains(".VB => true"));
        assert!(out.contains("v_value.active()"));
    }
    #[test]
    fn refuses_invalid_or_conditional_methods() {
        for source in [
            "enum S {A,B} impl S {fn a(self)->bool{match self{Self::A=>true}}}",
            "enum S {A,B} impl S {fn a(self)->bool{match self{Self::Z=>true,_=>false}}}",
            "enum S {A,B(i32)} impl S {fn a(self)->bool{true}}",
            "enum S {A,#[cfg(unix)] B} impl S {fn a(self)->bool{true}}",
            "enum S {A} #[cfg(unix)] impl S {fn a(self)->bool{true}}",
        ] {
            assert!(translate(source).is_err(), "{source}");
        }
    }
}
