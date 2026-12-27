//! Transparent string wrappers with independently defined Debug and Serialize.
//! Never infer serialization from Debug, or fall back to a derived serializer.
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, File, ImplItem, Item, Lit, Stmt, Type};
type R<T> = Result<T, String>;
fn compact(t: impl ToTokens) -> String {
    t.to_token_stream().to_string().replace(' ', "")
}
fn literal(e: &Expr) -> R<String> {
    if let Expr::Lit(x) = e
        && x.attrs.is_empty()
        && let Lit::Str(s) = &x.lit
    {
        return Ok(format!("{:?}", s.value().replace('$', "$$")));
    }
    Err("expected constant string".into())
}
#[derive(Default)]
struct Record {
    inner: String,
    derives: BTreeSet<String>,
    constants: BTreeMap<String, String>,
    debug: Option<String>,
    serialize: Option<String>,
    methods: BTreeSet<String>,
}
fn records(file: &File) -> R<BTreeMap<String, Record>> {
    let mut table = BTreeMap::new();
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("conditional module".into());
    }
    for item in &file.items {
        match item {
            Item::Struct(s) => {
                let syn::Fields::Unnamed(fields) = &s.fields else {
                    return Err("expected newtype".into());
                };
                let Some(field) = fields.unnamed.first() else {
                    return Err("missing field".into());
                };
                let Type::Path(ty) = &field.ty else {
                    return Err("expected string or local wrapper".into());
                };
                let inner = ty
                    .path
                    .get_ident()
                    .ok_or("unknown newtype base")?
                    .to_string();
                if !super::ident(&s.ident.to_string())
                    || fields.unnamed.len() != 1
                    || !field.attrs.is_empty()
                    || !matches!(field.vis, syn::Visibility::Inherited)
                    || !s.generics.params.is_empty()
                    || s.generics.where_clause.is_some()
                    || ty.qself.is_some()
                {
                    return Err("unsupported newtype layout".into());
                }
                let mut r = Record {
                    inner,
                    ..Default::default()
                };
                let mut transparent = false;
                for a in &s.attrs {
                    if a.path().is_ident("doc") {
                        continue;
                    }
                    if compact(a) == "#[serde(transparent)]" && !transparent {
                        transparent = true;
                        continue;
                    }
                    if !a.path().is_ident("derive") {
                        return Err("unexpected newtype attribute".into());
                    }
                    let ds=a.parse_args_with(syn::punctuated::Punctuated::<syn::Ident,syn::Token![,]>::parse_terminated).map_err(|e|e.to_string())?;
                    for d in ds {
                        let key = d.to_string();
                        if !matches!(
                            key.as_str(),
                            "Default"
                                | "Debug"
                                | "Eq"
                                | "PartialEq"
                                | "Clone"
                                | "Serialize"
                                | "Deserialize"
                                | "JsonSchema"
                        ) || !r.derives.insert(key)
                        {
                            return Err("unsupported wrapper derive".into());
                        }
                    }
                }
                if !transparent
                    || !r.derives.contains("Deserialize")
                    || table.insert(s.ident.to_string(), r).is_some()
                {
                    return Err("expected unique transparent deserializer".into());
                }
            }
            Item::Use(u)
                if matches!(
                    compact(u).as_str(),
                    "useschemars::JsonSchema;"
                        | "useserde::Deserialize;"
                        | "useserde::Serialize;"
                        | "useserde::Serializer;"
                        | "usestd::fmt;"
                        | "usestd::ops::Deref;"
                        | "usestd::ops::DerefMut;"
                ) => {}
            Item::Impl(_) => {}
            _ => return Err("unsupported wrapper module".into()),
        }
    }
    if table.is_empty() {
        return Err("missing wrapper".into());
    }
    Ok(table)
}

pub fn translate(file: &File, ns: &str) -> R<String> {
    let mut table = records(file)?;
    for item in &file.items {
        let Item::Impl(i) = item else { continue };
        let name = compact(&i.self_ty);
        let owner = &i.self_ty;
        let r = table.get_mut(&name).ok_or("unknown wrapper")?;
        if !i.attrs.is_empty()
            || i.unsafety.is_some()
            || i.defaultness.is_some()
            || !i.generics.params.is_empty()
            || i.generics.where_clause.is_some()
        {
            return Err("conditional wrapper impl".into());
        }
        let path = match &i.trait_ {
            Some((None, p, _)) => compact(p),
            None => String::new(),
            _ => return Err("negative wrapper impl".into()),
        };
        if path == "Deref"
            && compact(i)
                == compact(
                    quote!(impl Deref for #owner {type Target=String;fn deref(&self)->&Self::Target{&self.0}}),
                )
            && r.inner == "String"
        {
            r.methods.insert("deref".into());
            continue;
        }
        for member in &i.items {
            if let ImplItem::Const(c) = member
                && path.is_empty()
                && compact(&c.ty) == "&'staticstr"
                && c.attrs.is_empty()
                && super::ident(&c.ident.to_string())
            {
                let value = literal(&c.expr)?;
                if r.constants.insert(c.ident.to_string(), value).is_some() {
                    return Err("duplicate constant".into());
                }
                continue;
            }
            let ImplItem::Fn(f) = member else {
                return Err("unsupported wrapper member".into());
            };
            let [Stmt::Expr(expr, None)] = f.block.stmts.as_slice() else {
                return Err("expected single expression".into());
            };
            let code = compact(f);
            let method = match path.as_str() {
                "" if code == "pubfninto_inner(self)->String{self.0}" && r.inner == "String" => {
                    "into_inner"
                }
                "DerefMut"
                    if code == "fnderef_mut(&mutself)->&mutSelf::Target{&mutself.0}"
                        && r.inner == "String" =>
                {
                    "deref_mut"
                }
                "From<String>"
                    if code == "fnfrom(value:String)->Self{Self(value)}" && r.inner == "String" =>
                {
                    "from_string"
                }
                "From<&str>"
                    if code == "fnfrom(value:&str)->Self{Self(value.to_owned())}"
                        && r.inner == "String" =>
                {
                    "from_str"
                }
                _ if path == format!("From<{}>", r.inner)
                    && r.inner != "String"
                    && code == format!("fnfrom(value:{})->Self{{Self(value)}}", r.inner) =>
                {
                    "wrap"
                }
                "fmt::Debug"
                    if f.attrs.is_empty()
                        && compact(&f.sig)
                            == compact(
                                quote!(fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result),
                            ) =>
                {
                    let Expr::MethodCall(call) = expr else {
                        return Err("expected constant Debug".into());
                    };
                    let Some(arg) = call.args.first() else {
                        return Err("missing debug text".into());
                    };
                    if compact(expr) != compact(quote!(f.write_str(#arg)))
                        || r.derives.contains("Debug")
                    {
                        return Err("nonconstant debug".into());
                    }
                    r.debug = Some(literal(arg)?);
                    "debug"
                }
                "Serialize"
                    if f.attrs.is_empty()
                        && compact(&f.sig)
                            == compact(
                                quote!(fn serialize<S:Serializer>(&self,serializer:S)->Result<S::Ok,S::Error>),
                            ) =>
                {
                    let Expr::MethodCall(call) = expr else {
                        return Err("expected serializer method".into());
                    };
                    let Some(Expr::Path(p)) = call.args.first() else {
                        return Err("expected serialization constant".into());
                    };
                    let constant = &p.path.segments.last().ok_or("missing constant")?.ident;
                    if compact(expr) != compact(quote!(serializer.serialize_str(Self::#constant)))
                        || r.derives.contains("Serialize")
                    {
                        return Err("nonconstant serializer".into());
                    }
                    r.serialize = Some(constant.to_string());
                    "serialize"
                }
                _ => return Err(format!("unsupported wrapper method {name}.{}", f.sig.ident)),
            };
            if !r.methods.insert(method.into()) {
                return Err("duplicate wrapper method".into());
            }
        }
    }
    let mut out = format!("namespace {ns}\n");
    for (name, r) in &table {
        let base = r.inner == "String";
        let inner = if base { "str" } else { &r.inner };
        if !base
            && !table
                .get(inner)
                .is_some_and(|parent| parent.inner == "String")
        {
            return Err("unsupported wrapper chain".into());
        }
        let mut derives = vec![];
        if r.derives.contains("Eq") {
            derives.push("std.Eq")
        }
        let transparent = r.derives.contains("Serialize");
        if transparent {
            derives.push("std.Json")
        }
        if !derives.is_empty() {
            out += &format!("\n@derive({})\n", derives.join(", "))
        }
        if transparent {
            out += "@std.Json(transparent)\n"
        }
        out += &format!("pub struct {name} {{ priv value: {inner} }}\n");
        if r.derives.contains("Default") && base {
            out += &format!("pub fn {name}.default() -> {name} {{ {name} {{ value: \"\" }} }}\n")
        }
        if r.derives.contains("JsonSchema") {
            if !base {
                return Err("unsupported nested schema".into());
            }
            let schema = serde_json::json!({"$schema":"http://json-schema.org/draft-07/schema#","title":"String","type":"string"});
            out += &format!("pub fn {name}.json_schema() -> str {{ r#\"{schema}\"# }}\n");
        }
        if let Some(debug) = &r.debug {
            out += &format!(
                "impl std.Show for {name} {{ fn show(x: Self, mut s: str) {{ s.push({debug}) }} }}\n"
            )
        } else if r.derives.contains("Debug") && !base {
            out += &format!(
                "impl std.Show for {name} {{ fn show(x: Self, mut s: str) {{ s.push(\"{name}(\"); x.value.show(mut s); s.push(\")\") }} }}\n"
            )
        } else {
            return Err("missing safe Debug mapping".into());
        }
        for (k, v) in &r.constants {
            out += &format!(
                "pub fn {name}.{}() -> str {{ {v} }}\n",
                k.to_ascii_lowercase()
            )
        }
        if let Some(k) = &r.serialize {
            if base || !r.constants.contains_key(k) {
                return Err("missing serialization constant".into());
            }
            let method = k.to_ascii_lowercase();
            out += &format!(
                r#"impl std.Json for {name} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{ {name}.{method}().to_json(mut out, mut at) }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {name} {{ value: {inner}.from_json(bytes, mut at)? }}
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
        {name} {{ value: {inner}.from_json_at(bytes, mut at, depth)? }}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{ {name} {{ value: {inner}.absent()? }} }}
}}
"#
            )
        } else if !transparent {
            return Err("missing serialization behavior".into());
        }
        for method in &r.methods {
            out += &match method.as_str() {
                "deref" => format!("pub fn {name}.deref(x: {name}) -> str {{ x.value.clone() }}\n"),
                "deref_mut" => format!(
                    "pub fn {name}.replace(mut x: {name}, move value: str) {{ x.value = move value }}\n"
                ),
                "from_string" | "wrap" => format!(
                    "pub fn {name}.{method}(move value: {inner}) -> {name} {{ {name} {{ value: move value }} }}\n"
                ),
                "from_str" => format!(
                    "pub fn {name}.from_str(value: str) -> {name} {{ {name} {{ value: value.clone() }} }}\n"
                ),
                "into_inner" => {
                    format!("pub fn {name}.into_inner(move x: {name}) -> str {{ move x.value }}\n")
                }
                _ => String::new(),
            };
        }
    }
    Ok(out)
}

#[test]
fn no_fallback_for_unknown_redaction() {
    let src = r#"
        #[derive(Deserialize,Serialize,JsonSchema)]
        #[serde(transparent)]
        pub struct Secret(String);
        impl fmt::Debug for Secret{
            fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("hidden value")}
        }
        #[derive(Deserialize,Debug)]
        #[serde(transparent)]
        pub struct Output(Secret);
        impl Output{pub const STUB:&'static str="not shown";}
        impl Serialize for Output{
            fn serialize<S:Serializer>(&self,serializer:S)->Result<S::Ok,S::Error>{serializer.serialize_str(Self::STUB)}
        }
    "#;
    let run = |s: &str| translate(&syn::parse_file(s).unwrap(), "demo");
    let out = run(src).unwrap();
    assert!(out.contains("s.push(\"hidden value\")"));
    assert!(out.contains("Output.stub().to_json"));
    assert!(out.contains("\"not shown\""));
    for (a, b) in [
        ("Self::STUB", "&self.0.0"),
        ("Self::STUB", "Self::OTHER"),
        ("f.write_str(\"hidden value\")", "f.write_str(&self.0)"),
        ("impl Serialize", "#[cfg(test)] impl Serialize"),
        ("serde(transparent)", "serde(default)"),
    ] {
        assert!(run(&src.replace(a, b)).is_err(), "{b}")
    }
}
