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
            } else if t.path.is_ident("Copy") {
                "std.Copy"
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
fn checked(attrs: &[syn::Attribute], record: bool) -> Result<(bool, bool)> {
    let mut eq = false;
    let mut default = false;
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
                    "Default" if !default => default = true,
                    _ => return Err("unsupported generic derive".into()),
                }
            }
        } else {
            return Err("unsupported generic attribute".into());
        }
    }
    Ok((eq, default))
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
            if matches!(seg.arguments, PathArguments::None) && records.get(&key) == Some(&0) {
                return Ok(key);
            }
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
    let types = args.iter().chain(records.keys()).cloned().collect();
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
/// Bind associated outputs in trait declaration order and reuse the expression
/// lowerer for method bodies. Require a locally declared, complete contract.
fn implementation(
    file: &syn::File,
    block: &syn::ItemImpl,
    scope: &Scope,
    records: &BTreeMap<String, usize>,
    full: &str,
) -> Result<String> {
    use syn::fold::Fold;
    let Some((None, path, _)) = &block.trait_ else {
        return Err("expected positive implementation".into());
    };
    let name = path.get_ident().ok_or("expected local trait")?;
    let mut declarations = file.items.iter().filter_map(|i| match i {
        Item::Trait(t) if t.ident == *name => Some(t),
        _ => None,
    });
    let decl = declarations.next().ok_or("unknown local trait")?;
    if declarations.next().is_some() || block.defaultness.is_some() {
        return Err("ambiguous trait".into());
    }
    let (params, bounds) = record_parameters(&block.generics)?;
    let mut types = scope.types.clone();
    types.extend(params);
    let mut methods = BTreeMap::new();
    struct Bind(BTreeMap<String, Type>);
    impl Fold for Bind {
        fn fold_type(&mut self, t: Type) -> Type {
            if let Type::Path(p) = &t
                && p.qself.is_none()
                && p.path.segments.len() == 2
                && p.path.segments[0].ident == "Self"
                && p.path.segments.iter().all(|s| s.arguments.is_none())
                && let Some(bound) = self.0.get(&p.path.segments[1].ident.to_string())
            {
                return bound.clone();
            }
            syn::fold::fold_type(self, t)
        }
    }
    let mut bind = Bind(BTreeMap::new());
    for part in &block.items {
        match part {
            syn::ImplItem::Type(t)
                if t.defaultness.is_none() && parameters(&t.generics)?.is_empty() =>
            {
                checked(&t.attrs, false)?;
                if bind.0.insert(t.ident.to_string(), t.ty.clone()).is_some() {
                    return Err("duplicate associated type".into());
                }
            }
            syn::ImplItem::Fn(f) if f.defaultness.is_none() => {
                checked(&f.attrs, false)?;
                if methods.insert(f.sig.ident.to_string(), f).is_some() {
                    return Err("duplicate method".into());
                }
            }
            _ => return Err("unsupported trait implementation item".into()),
        }
    }
    let mut args = vec![];
    let mut body = String::new();
    for member in &decl.items {
        match member {
            TraitItem::Type(t) => {
                let ty = bind
                    .0
                    .get(&t.ident.to_string())
                    .ok_or("missing associated type")?;
                args.push(resolve(ty, &types, &[], records)?)
            }
            TraitItem::Fn(f) => {
                let method = methods
                    .remove(&f.sig.ident.to_string())
                    .ok_or("missing trait method")?;
                let sig = bind.fold_signature(method.sig.clone());
                let expected = bind.fold_signature(f.sig.clone());
                if sig.asyncness.is_some()
                    || sig.abi.is_some()
                    || sig.unsafety.is_some()
                    || sig.variadic.is_some()
                    || sig.constness.is_some()
                    || !parameters(&sig.generics)?.is_empty()
                    || sig.inputs.len() != expected.inputs.len()
                {
                    return Err("invalid method signature".into());
                }
                let mut local = scope.clone();
                local.types.clone_from(&types);
                local.owner = Some(full.into());
                let mut inputs = vec![];
                for (arg, want) in sig.inputs.iter().zip(&expected.inputs) {
                    match (arg, want) {
                        (FnArg::Receiver(r), FnArg::Receiver(e))
                            if r.reference.is_some()
                                && r.colon_token.is_none()
                                && r.mutability.is_some() == e.mutability.is_some() =>
                        {
                            local.locals.insert("self".into());
                            inputs.push(if r.mutability.is_some() {
                                "mut v_self: Self".into()
                            } else {
                                "v_self: Self".into()
                            })
                        }
                        (FnArg::Typed(a), FnArg::Typed(e)) => {
                            let key = super::name(&a.pat)?;
                            let ty = resolve(&a.ty, &types, &[], records)?;
                            if ty != resolve(&e.ty, &types, &[], records)? {
                                return Err("trait argument mismatch".into());
                            }
                            if ty == "str" {
                                local.borrowed_strings.insert(key.clone());
                            }
                            local.locals.insert(key.clone());
                            local.local_types.insert(key.clone(), ty.clone());
                            inputs.push(format!("v_{key}: {ty}"))
                        }
                        _ => return Err("trait receiver mismatch".into()),
                    }
                }
                let ret = |r: &ReturnType| -> Result<String> {
                    match r {
                        ReturnType::Default => Ok(String::new()),
                        ReturnType::Type(_, t) => {
                            Ok(format!(" -> {}", resolve(t, &types, &[], records)?))
                        }
                    }
                };
                let output = ret(&sig.output)?;
                if output != ret(&expected.output)? {
                    return Err("trait return mismatch".into());
                }
                local.result_return = output.starts_with(" -> Result<");
                let code = local.statements(&method.block)?;
                body += &format!(
                    "    fn {}({}){output} {code}\n",
                    sig.ident,
                    inputs.join(", ")
                );
            }
            _ => return Err("unsupported trait item".into()),
        }
    }
    if !methods.is_empty() || args.len() != bind.0.len() {
        return Err("extra trait implementation item".into());
    }
    Ok(format!(
        "{} {} for {full} {{\n{body}}}",
        apply("impl", &bounds),
        apply(&name.to_string(), &args)
    ))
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
        let (name, generics) = match item {
            Item::Struct(s) => (&s.ident, &s.generics),
            Item::Enum(e) => (&e.ident, &e.generics),
            _ => continue,
        };
        let (params, _) = record_parameters(generics)?;
        if records.insert(name.to_string(), params.len()).is_some() {
            return Err("duplicate generic type".into());
        }
    }
    sc.types.extend(records.keys().cloned());
    for item in &file.items {
        match item {
            Item::Struct(s) if matches!(s.fields, syn::Fields::Named(_)) => {
                let (eq, default) = checked(&s.attrs, true)?;
                let derive = if eq { "@derive(std.Eq)\n" } else { "" };
                let (params, declarations) = record_parameters(&s.generics)?;
                let types = params.iter().cloned().collect();
                let mut fields = Vec::new();
                let mut initializers = Vec::new();
                for f in &s.fields {
                    checked(&f.attrs, false)?;
                    let name = f.ident.as_ref().unwrap();
                    let ty = resolve(&f.ty, &types, &params, &records)?;
                    if default {
                        let value = match ty.as_str() {
                            "bool" => "false",
                            "str" => r#""""#,
                            "u8" | "u16" | "u32" | "u64" | "i32" | "i64" => "0",
                            _ if ty.starts_with("Option<") => ".None",
                            _ if ty.starts_with("Vec<") => "[]",
                            _ => return Err(format!("unknown field default for {ty}")),
                        };
                        initializers.push(format!("{name}: {value}"));
                    }
                    fields.push(format!("pub {name}: {ty}"));
                }
                defs.push(format!(
                    "{derive}pub struct {} {{ {} }}",
                    apply(&s.ident.to_string(), &declarations),
                    fields.join(", ")
                ));
                if default {
                    let name = s.ident.to_string();
                    defs.push(format!(
                        "pub fn {name}.{}() -> {} {{\n    {name} {{ {} }}\n}}",
                        apply("default", &declarations),
                        apply(&name, &params),
                        initializers.join(", ")
                    ));
                }
            }
            Item::Enum(e) => {
                let (eq, default) = checked(&e.attrs, true)?;
                if default {
                    return Err("generic enum default".into());
                }
                let derive = if eq { "@derive(std.Eq)\n" } else { "" };
                let (params, declarations) = record_parameters(&e.generics)?;
                let types = params.iter().cloned().collect();
                let mut variants = vec![];
                for variant in &e.variants {
                    checked(&variant.attrs, false)?;
                    if variant.discriminant.is_some() {
                        return Err("generic enum discriminant".into());
                    }
                    let mut name = format!("V{}", variant.ident);
                    match &variant.fields {
                        syn::Fields::Unit => {}
                        syn::Fields::Unnamed(fields) if !fields.unnamed.is_empty() => {
                            let mut values = vec![];
                            for f in fields.unnamed.iter() {
                                checked(&f.attrs, false)?;
                                values.push(resolve(&f.ty, &types, &params, &records)?);
                            }
                            name.push_str(&format!("({})", values.join(", ")));
                        }
                        _ => return Err("unsupported generic variant fields".into()),
                    }
                    variants.push(name);
                }
                if variants.is_empty() {
                    return Err("empty generic enum".into());
                }
                defs.push(format!(
                    "{derive}pub enum {} {{ {}, }}",
                    apply(&e.ident.to_string(), &declarations),
                    variants.join(", ")
                ));
            }
            Item::Trait(t) => defs.push(contract(t, &records)?),
            Item::Impl(block) if block.unsafety.is_none() => {
                checked(&block.attrs, false)?;
                let (params, bounds) = record_parameters(&block.generics)?;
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
                    &params
                        .iter()
                        .cloned()
                        .chain(records.keys().cloned())
                        .collect(),
                    &params,
                    &records,
                )?;
                if full != apply(&owner, &params) {
                    return Err("specialized impl".into());
                }
                let default = match &block.trait_ {
                    None => false,
                    Some((None, path, _)) if path.is_ident("Default") => true,
                    _ => {
                        defs.push(implementation(file, block, &sc, &records, &full)?);
                        continue;
                    }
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
                    let code = local.definition(&f.sig, &f.block, Some(&full))?;
                    defs.push(if params == bounds {
                        code
                    } else {
                        code.replacen(
                            &apply(&f.sig.ident.to_string(), &params),
                            &apply(&f.sig.ident.to_string(), &bounds),
                            1,
                        )
                    });
                }
            }
            _ => return Err("unsupported generic module item".into()),
        }
    }
    Ok(module::assemble(ns, &defs))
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

#[test]
fn local_trait_bindings_and_rejections() {
    let source="pub trait Counter {type Item; fn current(&self)->Self::Item;fn bump(&mut self, delta:Self::Item);}
pub struct Tally {pub value:usize}
impl Counter for Tally {
    type Item=usize;
    fn current(&self)->Self::Item{self.value}
    fn bump(&mut self, delta:Self::Item){self.value=self.value.saturating_add(delta);}
}";
    let run = |src: &str| crate::translate_module(&syn::parse_file(src).unwrap(), "trial");
    let code = run(source).unwrap();
    assert!(code.contains("impl Counter<u64> for Tally"));
    assert!(code.contains("fn bump(mut v_self: Self, v_delta: u64)"));
    for (from, to) in [
        ("type Item=usize;", ""),
        ("type Item=usize;", "type Item=usize;type Extra=bool;"),
        ("fn current(&self)->Self::Item{", "fn current(&self)->bool{"),
        ("fn current(&self)->Self::Item{self.value}", ""),
        ("delta:Self::Item){", "delta:bool){"),
        (
            "fn bump(&mut self, delta:Self::Item){",
            "fn bump(&self, delta:Self::Item){",
        ),
        ("impl Counter", "impl Missing"),
    ] {
        assert!(run(&source.replace(from, to)).is_err(), "{to}")
    }
}

#[test]
fn generic_segments() {
    let run = |source: &str| crate::translate_module(&syn::parse_file(source).unwrap(), "test");
    let code=run("#[derive(PartialEq, Eq)] enum Segment<T:Copy + Eq>{Empty,Text(String),Delta(T,String),List(Vec<T>)}").unwrap();
    assert!(code.contains("@derive(std.Eq)"));
    assert!(code.contains(
        "Segment<T: std.Copy + std.Eq> { VEmpty, VText(str), VDelta(T, str), VList(Vec<T>)"
    ));
    for bad in [
        "enum S<T>{A(T)=1}",
        "enum S<T>{A{field:T}}",
        "enum S<T>{A(Missing<T>)}",
        "enum S<T>{#[cfg(unix)] A(T)}",
    ] {
        assert!(run(bad).is_err(), "{bad}");
    }
}

#[test]
fn derived_generic_defaults_are_concrete() {
    let run = |source: &str| crate::translate_module(&syn::parse_file(source).unwrap(), "fixture");
    let code=run("#[derive(Default)] struct State<T:Copy+Eq>{enabled:bool, text:String, ids:Vec<T>, current:Option<T>}").unwrap();
    assert!(code.contains("State.default<T: std.Copy + std.Eq>() -> State<T>"));
    assert!(code.contains(r#"enabled: false, text: "", ids: [], current: .None"#));
    assert!(run("#[derive(Default)] struct Bad<T>{ item:T }").is_err());
    assert!(run("#[derive(Default)] enum Bad<T>{Item(T)}").is_err());
}
