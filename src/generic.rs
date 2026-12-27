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
pub(super) fn resolve(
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
                    || (a.args.len() == 2 && key == "Result")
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
                if key == "Vec" && inner == ["u8"] {
                    return Ok("std.bytes.Bytes".into());
                }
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
    let (params, mut bounds) = record_parameters(&block.generics)?;
    // Blood's mem.take requires storable payloads, including nested record parameters.
    let mut storage = crate::options::StorageRequirements::default();
    syn::visit::Visit::visit_item_impl(&mut storage, block);
    require_storage(&storage, scope, full, &params, &mut bounds);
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
                if let Some(Stmt::Expr(Expr::Path(p), None)) = method.block.stmts.last()
                    && let Some(id) = p.path.get_ident()
                    && let Some(ty) = output.strip_prefix(" -> ")
                {
                    local.returned_local = Some((id.to_string(), ty.to_owned()));
                }
                let code = local.statements(&method.block)?.replace("\n", "\n    ");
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
    translate_with_defaults(file, ns, &BTreeSet::new())
}

/// Translate selected types with explicit, same-namespace Blood providers.
/// Each provider must expose a zero-argument default constructor.
pub fn translate_with_defaults(
    file: &syn::File,
    ns: &str,
    native: &BTreeSet<String>,
) -> Result<String> {
    translate_with_methods(file, ns, native, &BTreeSet::new())
}

pub fn translate_with_methods(
    file: &syn::File,
    ns: &str,
    native: &BTreeSet<String>,
    methods: &BTreeSet<(String, String)>,
) -> Result<String> {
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
    let strings = module::string_constants(file, &mut sc)?;
    let traits = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Trait(t) => Some(t.ident.to_string()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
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
    for name in native {
        if records.insert(name.clone(), 0).is_some() {
            return Err(format!("native type conflicts with declaration {name}"));
        }
    }
    for item in &file.items {
        match item {
            Item::Enum(e) => {
                let (params, _) = record_parameters(&e.generics)?;
                let types = params.iter().cloned().collect();
                if params.is_empty()
                    && e.variants
                        .iter()
                        .any(|v| matches!(v.fields, syn::Fields::Named(_)))
                {
                    sc.register_payloads(e)?;
                }
                sc.enum_params.insert(e.ident.to_string(), params.clone());
                for v in &e.variants {
                    if let syn::Fields::Unnamed(fields) = &v.fields {
                        let values = fields
                            .unnamed
                            .iter()
                            .enumerate()
                            .map(|(i, f)| {
                                Ok((i.to_string(), resolve(&f.ty, &types, &params, &records)?))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        sc.payloads
                            .insert((e.ident.to_string(), v.ident.to_string()), values);
                    }
                }
                sc.variants.insert(
                    e.ident.to_string(),
                    e.variants.iter().map(|v| v.ident.to_string()).collect(),
                );
            }
            Item::Impl(b)
                if b.trait_.is_some()
                    && let Type::Path(p) = &*b.self_ty
                    && p.path.segments.len() == 1 =>
            {
                for member in &b.items {
                    if let syn::ImplItem::Fn(f) = member
                        && f.sig.receiver().is_some()
                    {
                        sc.trait_methods.insert((
                            p.path.segments[0].ident.to_string(),
                            f.sig.ident.to_string(),
                        ));
                    }
                }
            }
            Item::Impl(b)
                if b.trait_.is_none()
                    && let Type::Path(p) = &*b.self_ty
                    && p.path.segments.len() == 1 =>
            {
                for member in &b.items {
                    if let syn::ImplItem::Fn(f) = member
                        && f.sig.receiver().is_none()
                    {
                        let key = (
                            p.path.segments[0].ident.to_string(),
                            f.sig.ident.to_string(),
                        );
                        let mut owned_vectors = BTreeSet::new();
                        let mut mutable = BTreeSet::new();
                        for (index, arg) in f.sig.inputs.iter().enumerate() {
                            if let FnArg::Typed(a) = arg
                                && matches!(&*a.ty, Type::Reference(r) if r.mutability.is_some())
                            {
                                mutable.insert(index);
                            }
                            if let FnArg::Typed(a) = arg
                                && let Type::Path(t) = &*a.ty
                                && t.qself.is_none()
                                && t.path.segments.len() == 1
                                && t.path.segments[0].ident == "Vec"
                            {
                                owned_vectors.insert(index);
                            }
                        }
                        let returns_self = matches!(&f.sig.output, ReturnType::Type(_, ty)
                            if matches!(&**ty, Type::Path(t) if t.path.is_ident("Self")));
                        let signature = AssociatedFunction {
                            arity: f.sig.inputs.len(),
                            returns_self,
                            owned_vectors,
                            mutable,
                        };
                        if sc.associated.insert(key, signature).is_some() {
                            return Err("duplicate associated function".into());
                        }
                    }
                }
            }
            Item::Fn(f) => {
                sc.functions.insert(f.sig.ident.to_string());
            }
            _ => {}
        }
    }
    for (owner, method) in methods {
        let duplicate = file.items.iter().any(|item| {
            let Item::Impl(block) = item else {
                return false;
            };
            let Type::Path(p) = &*block.self_ty else {
                return false;
            };
            p.path.segments.last().is_some_and(|s| s.ident == owner)
                && block
                    .items
                    .iter()
                    .any(|item| matches!(item,syn::ImplItem::Fn(f) if f.sig.ident==method))
        });
        if !records.contains_key(owner) || duplicate {
            return Err(format!(
                "unknown owner or duplicate method {owner}::{method}"
            ));
        }
    }
    sc.native_methods = methods.clone();
    sc.native_receivers = native.clone();
    sc.defaults = native.clone();
    sc.generic_records = records.clone();
    sc.types.extend(records.keys().cloned());
    // Collect defaults before emitting any fields. A nested record may be
    // declared after its parent and may have a custom Default implementation.
    for item in &file.items {
        match item {
            Item::Struct(s) if s.generics.params.is_empty() && checked(&s.attrs, true)?.1 => {
                sc.defaults.insert(s.ident.to_string());
            }
            Item::Impl(b) if b.unsafety.is_none() => {
                if let Some((None, path, _)) = &b.trait_
                    && path.is_ident("Default")
                    && let Type::Path(t) = &*b.self_ty
                    && t.path.segments.len() == 1
                    && matches!(&b.items[..],[syn::ImplItem::Fn(f)] if f.sig.ident=="default" && f.sig.inputs.is_empty())
                {
                    sc.defaults.insert(t.path.segments[0].ident.to_string());
                }
                if b.trait_.is_none() {
                    for item in &b.items {
                        if let syn::ImplItem::Fn(f) = item {
                            sc.methods.insert(f.sig.ident.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for item in &file.items {
        if let Item::Struct(s) = item {
            let (params, _) = record_parameters(&s.generics)?;
            let types = params.iter().cloned().collect();
            for f in &s.fields {
                if let Some(field) = &f.ident {
                    let ty = resolve(&f.ty, &types, &params, &records)?;
                    sc.field_types
                        .insert((s.ident.to_string(), field.to_string()), ty);
                }
            }
        }
    }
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
                    fields.push(format!("pub {name}: {ty}"));
                    if default {
                        if sc.defaults.contains(&ty) && !params.contains(&ty) {
                            initializers.push(format!("{name}: {ty}.default()"));
                            continue;
                        }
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
                if e.generics.params.is_empty()
                    && e.variants
                        .iter()
                        .any(|v| matches!(v.fields, syn::Fields::Named(_)))
                {
                    for v in &e.variants {
                        checked(&v.attrs, false)?;
                        if v.discriminant.is_some() {
                            return Err("unsupported discriminant".into());
                        }
                        for f in &v.fields {
                            checked(&f.attrs, false)?;
                        }
                    }
                    defs.push(sc.register_payloads(e)?);
                    continue;
                }
                let copy=e.variants.iter().all(|v| matches!(v.fields,syn::Fields::Unit)) &&
                    e.attrs.iter().filter(|attr|attr.path().is_ident("derive")).any(|attr|{
                        let derives=attr.parse_args_with(syn::punctuated::Punctuated::<syn::Ident,syn::Token![,]>::parse_terminated);
                        derives.is_ok_and(|ds|ds.iter().any(|d|d=="Copy"))
                    });
                let derive = match (eq, copy) {
                    (true, true) => "@derive(Copy, std.Eq)\n",
                    (true, false) => "@derive(std.Eq)\n",
                    (false, true) => "@derive(Copy)\n",
                    _ => "",
                };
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
                let projection = trait_projection(file, block)?;
                let (params, bounds) = if let Some((param, _, _)) = &projection {
                    (vec![param.clone()], vec![param.clone()])
                } else {
                    record_parameters(&block.generics)?
                };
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
                    let mut bounds = bounds.clone();
                    let mut storage = crate::options::StorageRequirements::default();
                    syn::visit::Visit::visit_block(&mut storage, &f.block);
                    require_storage(&storage, &sc, &full, &params, &mut bounds);
                    let mut sig = f.sig.clone();
                    if let Some((param, contract, output)) = &projection {
                        use syn::fold::Fold;
                        let mut rewrite = Project {
                            param,
                            output,
                            used: false,
                        };
                        sig = rewrite.fold_signature(sig);
                        local.types.insert(output.clone());
                        local.associated_output = Some(output.clone());
                        for member in &contract.items {
                            if let TraitItem::Fn(m) = member {
                                local
                                    .trait_methods
                                    .insert((param.clone(), m.sig.ident.to_string()));
                            }
                        }
                        if rewrite.used {
                            bounds = vec![
                                format!("{output}: std.Storable"),
                                format!("{param}: {}<{output}>", contract.ident),
                            ];
                        }
                    }
                    let code = local.definition(&sig, &f.block, Some(&full))?;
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
            Item::Use(u)
                if matches!(u.vis, syn::Visibility::Inherited)
                    && u.leading_colon.is_none()
                    && let syn::UseTree::Path(path) = &u.tree
                    && path.ident == "crate"
                    && let syn::UseTree::Name(name) = &*path.tree
                    && (records.contains_key(&name.ident.to_string())
                        || traits.contains(&name.ident.to_string())) =>
            {
                checked(&u.attrs, false)?;
            }
            Item::Const(c) if let Some(value) = strings.get(&c.ident.to_string()) => {
                defs.push(format!(
                    "pub fn rust_const_{}() -> str {{ {value} }}",
                    c.ident
                ));
            }
            Item::Fn(f) => {
                checked(&f.attrs, false)?;
                if f.sig.generics.params.is_empty() {
                    defs.push(sc.clone().definition(&f.sig, &f.block, None)?);
                } else {
                    let (params, bounds) = record_parameters(&f.sig.generics)?;
                    let mut local = sc.clone();
                    local.types.extend(params);
                    let mut sig = f.sig.clone();
                    sig.generics = syn::Generics::default();
                    let name = sig.ident.to_string();
                    let code = local.definition(&sig, &f.block, None)?;
                    defs.push(code.replacen(
                        &format!("pub fn {name}("),
                        &format!("pub fn {}(", apply(&name, &bounds)),
                        1,
                    ));
                }
            }
            Item::Const(c) => {
                return Err(format!("unsupported generic module constant {}", c.ident));
            }
            Item::Use(_) => return Err("unsupported generic module import".into()),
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

#[test]
fn nested_defaults_and_struct_update() {
    let source = r#"
        #[derive(Default)] struct Outer { count:usize, child:Child, flags:Flags }
        impl Outer {
            fn new(count:usize)->Self { Self { count, ..Self::default() } }
        }
        #[derive(Default)] struct Flags { enabled:bool }
        struct Child { value: usize }
        impl Default for Child { fn default()->Self { Self { value:17 } } }
    "#;
    let compile = |s: &str| translate(&syn::parse_file(s).unwrap(), "demo");
    let code = compile(source).unwrap();
    assert!(code.contains("pub child: Child, pub flags: Flags"));
    assert!(code.contains("child: Child.default(), flags: Flags.default()"));
    assert!(code.contains("Child { value: 17 }"));
    assert!(code.contains("rust_base.count = move update_count"));
    assert!(code.find("let update_count").unwrap() < code.find("let rust_base").unwrap());
    for bad in [
        source.replace("..Self::default()", "..Flags::default()"),
        source.replace("..Self::default()", "..other()"),
        source.replace("count, ..", "missing:count, .."),
        source.replace("count, ..", "count,count, .."),
        source.replace("impl Default for Child", "impl Child"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn explicit_native_default_preserves_method_name() {
    let source = r#"
        #[derive(Default)] struct Reader { sink:Sink }
        impl Reader { fn put(&mut self, s:&str) { self.sink.push_str(s); } }
    "#;
    let file = syn::parse_file(source).unwrap();
    assert!(translate(&file, "demo").is_err());
    let bindings = BTreeSet::from(["Sink".to_string()]);
    let code = translate_with_defaults(&file, "demo", &bindings).unwrap();
    assert!(code.contains("pub sink: Sink"));
    assert!(code.contains("sink: Sink.default()"));
    assert!(code.contains("v_self.sink.push_str(v_s)"));
    let duplicate = syn::parse_file(&format!("{source} struct Sink{{x:bool}}")).unwrap();
    assert!(translate_with_defaults(&duplicate, "demo", &bindings).is_err());
}

#[test]
fn checked_generic_constructor_owns_record_vectors() {
    let source = r#"
        struct Entry<T> { key:T, label:String }
        struct Registry<T> { entries: Vec<Entry<T>> }
        impl<T> Registry<T> {
            fn new(entries:Vec<Entry<T>>)->Self {
                assert!(!entries.is_empty(),"entries required");
                for entry in &entries { assert!(!entry.label.is_empty()); }
                Self { entries }
            }
        }
        enum Key { First }
        struct List { registry: Registry<Key> }
        impl List {
            fn make()->Self {
                Self { registry:Registry::new(vec![Entry {key:Key::First, label:"one".to_string()}]) }
            }
        }
    "#;
    let run = |src: &str| translate(&syn::parse_file(src).unwrap(), "demo");
    let code = run(source).unwrap();
    assert!(code.contains("Registry.new<T>(move v_entries: Vec<Entry<T>>)"));
    assert!(code.contains("entries: move v_entries"));
    assert!(!code.contains("v_entries.clone()"));
    assert!(code.contains("assert !v_entry.label.is_empty()"));
    assert!(code.contains("Registry.new([Entry { key: Key.VFirst"));
    for bad in [
        source.replace("entries required", "bad {entries}"),
        source.replace("Registry::new(vec!", "Registry::new(true, vec!"),
        source.replace("Key::First", "Key::Other"),
        source.replace("Registry::new", "Unknown::new"),
    ] {
        assert!(run(&bad).is_err(), "{bad}");
    }
}

#[test]
fn unsigned_reverse_range_advances_before_continue() {
    let run = |src: &str| translate(&syn::parse_file(src).unwrap(), "demo");
    let source =
        "fn last(n:usize)->usize{ for k in (0..=n).rev(){if k==2 {continue;} return k;} 0 }";
    let code = run(source).unwrap();
    assert!(code.contains("reverse_at >= reverse_low"));
    assert!(code.contains("if reverse_more { reverse_at -= 1 }"));
    assert!(code.find("reverse_at -= 1").unwrap() < code.find("continue").unwrap());
    assert!(run(&source.replace("n:usize", "n:i64")).is_err());
}

#[test]
fn consume_generic_enum_with_singleton_payloads() {
    let src = r#"
        #[derive(Clone, Copy, Eq, PartialEq)] enum Label { Flag }
        enum Signal<T> { Begin(T), Part(T,String) }
        enum Output { Open, Text(String) }
        struct Batch<T>{items:Vec<T>}
        impl<T> Default for Batch<T>{fn default()->Self{Self{items:Vec::new()}}}
        fn convert(input:Vec<Signal<Label>>)->Batch<Output>{
            let mut out=Batch::default();
            for item in input {
                let mapped=match item {
                    Signal::Begin(Label::Flag)=>Output::Open,
                    Signal::Part(Label::Flag,data)=>Output::Text(data),
                };
                out.items.push(mapped);
            }
            out
        }"#;
    let compile = |s: &str| translate(&syn::parse_file(s).unwrap(), "demo");
    let out = compile(src).unwrap();
    for expected in [
        "@derive(Copy, std.Eq)",
        "Batch.default<Output>()",
        "for v_item in move v_input",
        "match move v_item",
        ".VPart(_, v_data)",
        "Output.VText(move v_data)",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
    for invalid in [
        src.replace("Label { Flag }", "Label { Flag, Other }"),
        src.replace("Signal<Label>", "Signal<usize>"),
        src.replace("Label::Flag", "Label::Missing"),
    ] {
        assert!(compile(&invalid).is_err());
    }
}

fn require_storage(
    storage: &crate::options::StorageRequirements,
    scope: &Scope,
    full: &str,
    params: &[String],
    bounds: &mut [String],
) {
    for (param, bound) in params.iter().zip(bounds) {
        if storage.fields.iter().any(|field| {
            scope
                .field_types
                .get(&(full.split('<').next().unwrap().into(), field.clone()))
                .is_some_and(|ty| {
                    ty.starts_with("Option<")
                        && ty.split(['<', '>', ',', ' ']).any(|name| name == param)
                })
        }) {
            bound.push_str(if bound == param {
                ": std.Storable"
            } else {
                " + std.Storable"
            });
        }
    }
}

struct Project<'a> {
    param: &'a str,
    output: &'a str,
    used: bool,
}
impl syn::fold::Fold for Project<'_> {
    fn fold_type(&mut self, t: Type) -> Type {
        if let Type::Path(p) = &t
            && p.qself.is_none()
            && p.path.segments.len() == 2
            && p.path.segments[0].ident == self.param
            && p.path.segments[1].ident == self.output
            && p.path.segments.iter().all(|s| s.arguments.is_none())
        {
            self.used = true;
            let id = &p.path.segments[1].ident;
            return syn::parse_quote!(#id);
        }
        syn::fold::fold_type(self, t)
    }
}
fn trait_projection<'a>(
    file: &'a syn::File,
    b: &syn::ItemImpl,
) -> Result<Option<(String, &'a syn::ItemTrait, String)>> {
    let Some(clause) = &b.generics.where_clause else {
        return Ok(None);
    };
    if b.trait_.is_some() || b.generics.params.len() != 1 || clause.predicates.len() != 1 {
        return Ok(None);
    }
    let Some(GenericParam::Type(p)) = b.generics.params.first() else {
        return Ok(None);
    };
    let Some(syn::WherePredicate::Type(t)) = clause.predicates.first() else {
        return Ok(None);
    };
    if !p.bounds.is_empty()
        || p.default.is_some()
        || !p.attrs.is_empty()
        || t.lifetimes.is_some()
        || t.bounds.len() != 1
        || !matches!(&t.bounded_ty,Type::Path(path) if path.path.is_ident(&p.ident))
    {
        return Ok(None);
    }
    let Some(syn::TypeParamBound::Trait(bound)) = t.bounds.first() else {
        return Ok(None);
    };
    if bound.lifetimes.is_some() || !matches!(bound.modifier, syn::TraitBoundModifier::None) {
        return Ok(None);
    }
    let Some(contract) = file.items.iter().find_map(|i| match i {
        Item::Trait(tr) if bound.path.is_ident(&tr.ident) => Some(tr),
        _ => None,
    }) else {
        return Ok(None);
    };
    let mut outputs = contract.items.iter().filter_map(|i| match i {
        TraitItem::Type(t) => Some(t.ident.to_string()),
        _ => None,
    });
    let output = outputs.next().ok_or("expected associated output")?;
    if outputs.next().is_some() {
        return Err("multiple associated outputs".into());
    }
    Ok(Some((p.ident.to_string(), contract, output)))
}
