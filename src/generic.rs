//! Generic record modules and abstract associated outputs. Associated types
//! become explicit type arguments in Blood trait signatures.
use super::*;
use syn::{GenericArgument, GenericParam, Generics, PathArguments, TraitItem};
fn parameters(g: &Generics) -> Result<Vec<String>> {
    if g.where_clause.is_some() {
        return Err("generic bounds".into());
    }
    g.params
        .iter()
        .map(|p| match p {
            GenericParam::Type(t)
                if t.bounds.is_empty() && t.default.is_none() && t.attrs.is_empty() =>
            {
                Ok(t.ident.to_string())
            }
            _ => Err("expected unbounded type parameters".into()),
        })
        .collect()
}
// Keep declaration constraints distinct from use-site type arguments.
fn record_parameters(g: &Generics) -> Result<(Vec<String>, Vec<String>)> {
    let mut names = vec![];
    let mut limits = BTreeMap::<String, Vec<String>>::new();
    for p in &g.params {
        let GenericParam::Type(t) = p else {
            return Err("expected type parameter".into());
        };
        if t.default.is_some() || !t.attrs.is_empty() {
            return Err("generic default or attribute".into());
        }
        let name = t.ident.to_string();
        if limits.insert(name.clone(), vec![]).is_some() {
            return Err("duplicate parameter".into());
        }
        names.push(name);
    }
    let mut add = |name: String,
                   bounds: &syn::punctuated::Punctuated<syn::TypeParamBound, syn::Token![+]>|
     -> Result<()> {
        let list = limits.get_mut(&name).ok_or("unknown constrained type")?;
        for bound in bounds {
            let syn::TypeParamBound::Trait(t) = bound else {
                return Err("unsupported lifetime bound".into());
            };
            if t.lifetimes.is_some() || !matches!(t.modifier, syn::TraitBoundModifier::None) {
                return Err("conditional trait bound".into());
            }
            let b = if t.path.is_ident("Clone") {
                "std.Clone"
            } else if t.path.is_ident("Eq") {
                "std.Eq"
            } else {
                return Err("unsupported record bound".into());
            };
            if !list.iter().any(|s| s == b) {
                list.push(b.into())
            }
        }
        Ok(())
    };
    for p in g.type_params() {
        add(p.ident.to_string(), &p.bounds)?
    }
    if let Some(c) = &g.where_clause {
        for p in &c.predicates {
            let syn::WherePredicate::Type(t) = p else {
                return Err("expected bounded parameter".into());
            };
            let Type::Path(ty) = &t.bounded_ty else {
                return Err("expected type parameter".into());
            };
            if ty.qself.is_some() || t.lifetimes.is_some() {
                return Err("unsupported associated bound".into());
            }
            add(
                ty.path
                    .get_ident()
                    .ok_or("expected simple parameter")?
                    .to_string(),
                &t.bounds,
            )?;
        }
    }
    let declarations = names
        .iter()
        .map(|name| {
            let bounds = &limits[name];
            if bounds.is_empty() {
                name.clone()
            } else {
                format!("{name}: {}", bounds.join(" + "))
            }
        })
        .collect();
    Ok((names, declarations))
}
fn checked(attrs: &[syn::Attribute], record: bool) -> Result<bool> {
    let mut eq = false;
    for a in attrs {
        if a.path().is_ident("doc") {
            continue;
        }
        if record && a.path().is_ident("derive") {
            for d in a
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?
            {
                match d.to_string().as_str() {
                    "Debug" | "Clone" | "Copy" | "PartialEq" => {}
                    "Eq" => eq = true,
                    _ => return Err("unsupported generic derive".into()),
                }
            }
        } else {
            return Err("unsupported generic attribute".into());
        }
    }
    Ok(eq)
}
fn apply(name: &str, params: &[String]) -> String {
    if params.is_empty() {
        return name.into();
    }
    format!("{name}<{}>", params.join(", "))
}
fn resolve(
    t: &Type,
    types: &BTreeSet<String>,
    args: &[String],
    records: &BTreeMap<String, usize>,
) -> Result<String> {
    if let Type::Path(p) = t
        && p.qself.is_none()
    {
        if p.path.segments.len() == 2 && p.path.segments[0].ident == "Self" {
            let key = p.path.segments[1].ident.to_string();
            if args.contains(&key) {
                return Ok(key);
            }
        }
        if p.path.segments.len() == 1 {
            let seg = &p.path.segments[0];
            let key = seg.ident.to_string();
            if let PathArguments::AngleBracketed(a) = &seg.arguments
                && (records.get(&key) == Some(&a.args.len())
                    || (a.args.len() == 1 && matches!(key.as_str(), "Vec" | "Option")))
            {
                let inner = a
                    .args
                    .iter()
                    .map(|arg| match arg {
                        GenericArgument::Type(inner) => resolve(inner, types, args, records),
                        _ => Err("generic type argument".into()),
                    })
                    .collect::<Result<Vec<_>>>()?;
                return Ok(apply(&key, &inner));
            }
        }
    }
    module::module_type(t, types, None)
}

fn contract(item: &syn::ItemTrait, records: &BTreeMap<String, usize>) -> Result<String> {
    checked(&item.attrs, false)?;
    if item.unsafety.is_some()
        || item.auto_token.is_some()
        || !item.supertraits.is_empty()
        || !parameters(&item.generics)?.is_empty()
    {
        return Err("unsupported trait bounds".into());
    }
    let mut args = Vec::new();
    for part in &item.items {
        if let TraitItem::Type(t) = part {
            checked(&t.attrs, false)?;
            if !t.bounds.is_empty() || t.default.is_some() || !parameters(&t.generics)?.is_empty() {
                return Err("unsupported associated type".into());
            }
            args.push(t.ident.to_string());
        }
    }
    let types = args.iter().cloned().collect();
    let mut out = format!("pub trait {} {{\n", apply(&item.ident.to_string(), &args));
    for part in &item.items {
        if matches!(part, TraitItem::Type(_)) {
            continue;
        }
        let TraitItem::Fn(f) = part else {
            return Err("unsupported trait item".into());
        };
        checked(&f.attrs, false)?;
        let sig = &f.sig;
        if f.default.is_some()
            || sig.asyncness.is_some()
            || sig.unsafety.is_some()
            || sig.abi.is_some()
            || sig.variadic.is_some()
            || !parameters(&sig.generics)?.is_empty()
        {
            return Err("unsupported trait method".into());
        }
        let mut inputs = Vec::new();
        for input in &sig.inputs {
            match input {
                FnArg::Receiver(r)
                    if r.reference.is_some() && r.colon_token.is_none() && r.attrs.is_empty() =>
                {
                    let modifier = if r.mutability.is_some() { "mut " } else { "" };
                    inputs.push(format!("{modifier}v_self: Self"))
                }
                FnArg::Typed(a) if a.attrs.is_empty() => inputs.push(format!(
                    "v_{}: {}",
                    name(&a.pat)?,
                    resolve(&a.ty, &types, &args, records)?
                )),
                _ => return Err("unsupported trait argument".into()),
            }
        }
        if sig.receiver().is_none() {
            return Err("trait method needs receiver".into());
        }
        let ret = match &sig.output {
            ReturnType::Default => String::new(),
            ReturnType::Type(_, t) => format!(" -> {}", resolve(t, &types, &args, records)?),
        };
        out.push_str(&format!(
            "    fn {}({}){ret} from {{}}\n",
            sig.ident,
            inputs.join(", ")
        ));
    }
    Ok(format!("{out}}}"))
}
pub fn translate(file: &syn::File, ns: &str) -> Result<String> {
    struct Attributes(bool);
    impl<'ast> syn::visit::Visit<'ast> for Attributes {
        fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
            if !attr.path().is_ident("doc") && !attr.path().is_ident("derive") {
                self.0 = false;
            }
        }
    }
    let mut check = Attributes(true);
    syn::visit::Visit::visit_file(&mut check, file);
    if !check.0 {
        return Err("conditional or macro attribute in generic module".into());
    }
    checked(&file.attrs, false)?;
    let mut records = BTreeMap::new();
    let mut defs = vec![];
    let mut sc = scope(file);
    sc.full = true;
    for item in &file.items {
        if let Item::Struct(s) = item {
            let (params, _) = record_parameters(&s.generics)?;
            records.insert(s.ident.to_string(), params.len());
        }
    }
    for item in &file.items {
        match item {
            Item::Struct(s) if matches!(s.fields, syn::Fields::Named(_)) => {
                let derive = if checked(&s.attrs, true)? {
                    "@derive(std.Eq)\n"
                } else {
                    ""
                };
                let (params, declarations) = record_parameters(&s.generics)?;
                let types = params.iter().cloned().collect();
                let mut fields = Vec::new();
                for f in &s.fields {
                    checked(&f.attrs, false)?;
                    fields.push(format!(
                        "pub {}: {}",
                        f.ident.as_ref().unwrap(),
                        resolve(&f.ty, &types, &params, &records)?
                    ));
                }
                defs.push(format!(
                    "{derive}pub struct {} {{ {} }}",
                    apply(&s.ident.to_string(), &declarations),
                    fields.join(", ")
                ));
            }
            Item::Trait(t) => defs.push(contract(t, &records)?),
            Item::Impl(block) if block.unsafety.is_none() => {
                checked(&block.attrs, false)?;
                let params = parameters(&block.generics)?;
                let Type::Path(p) = &*block.self_ty else {
                    return Err("expected generic owner".into());
                };
                if p.path.segments.len() != 1 || p.qself.is_some() {
                    return Err("expected local generic owner".into());
                }
                let owner = p.path.segments[0].ident.to_string();
                if records.get(&owner) != Some(&params.len()) {
                    return Err("unknown generic owner".into());
                }
                let full = resolve(
                    &block.self_ty,
                    &params.iter().cloned().collect(),
                    &params,
                    &records,
                )?;
                if full != apply(&owner, &params) {
                    return Err("specialized impl".into());
                }
                let default = match &block.trait_ {
                    None => false,
                    Some((None, path, _)) if path.is_ident("Default") => true,
                    _ => return Err("unsupported generic trait impl".into()),
                };
                for member in &block.items {
                    let syn::ImplItem::Fn(f) = member else {
                        return Err("generic associated item".into());
                    };
                    checked(&f.attrs, false)?;
                    if default && f.sig.ident != "default" {
                        return Err("expected default".into());
                    }
                    let mut local = sc.clone();
                    local.types.extend(params.iter().cloned());
                    defs.push(local.definition(&f.sig, &f.block, Some(&full))?);
                }
            }
            _ => return Err("unsupported generic module item".into()),
        }
    }
    Ok(format!("namespace {ns}\n\n{}\n", defs.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_generic_receiver_and_associated_output() {
        let file = syn::parse_file(
            r#"
            struct Batch<T>{items:Vec<T>}
            impl<T> Default for Batch<T>{ fn default()->Self { Self{items:Vec::new()} } }
            impl<T> Batch<T>{ fn empty(&self)->bool {self.items.is_empty()} }
            trait Source {type Element; fn read(&mut self)->Batch<Self::Element>;}
        "#,
        )
        .unwrap();
        let code = translate(&file, "demo").unwrap();
        assert!(code.contains("Batch.default<T>() -> Batch<T>"));
        assert!(code.contains("Batch.empty<T>(v_self: Batch<T>)"));
        assert!(code.contains("pub trait Source<Element>"));
        assert!(code.contains("fn read(mut v_self: Self) -> Batch<Element> from {}"));
    }
    #[test]
    fn reject_bounds_or_unresolved_associated_outputs() {
        for source in [
            "struct S<T: Send>{p:T}",
            "struct S<T>{p:T} impl<T> S<T>{fn f(&self){#[cfg(unix)] return;}}",
            "struct S<T>{v:T} trait X{type T:Clone;}",
            "struct S<T>{v:T} trait X{fn read(&self)->Self::Other;}",
        ] {
            assert!(translate(&syn::parse_file(source).unwrap(), "demo").is_err());
        }
    }
}

#[test]
fn record_bound_preservation() {
    let file = syn::parse_file(
        "struct State<T> where T: Clone+Eq {value:T} struct Wrap<A:Clone+Eq>{inner:State<A>}",
    )
    .unwrap();
    let code = translate(&file, "demo").unwrap();
    assert!(code.contains("State<T: std.Clone + std.Eq>"));
    assert!(code.contains("Wrap<A: std.Clone + std.Eq>"));
    assert!(code.contains("inner: State<A>"));
}
