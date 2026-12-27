//! Fuse first-seen key order and a BTreeMap maximum into one offset map.
//! Method selection omits codecs. Wire translation also checks both Serde impls.
use quote::{ToTokens, quote};
use syn::{Expr, Fields, File, Ident, Item, Pat, Stmt, Type};

type R<T> = Result<T, String>;

fn record<'a>(file: &'a File, id: &Ident) -> R<&'a syn::ItemStruct> {
    let mut found = file.items.iter().filter_map(|i| match i {
        Item::Struct(s) if s.ident == *id => Some(s),
        _ => None,
    });
    let s = found.next().ok_or("missing reduction record")?;
    if found.next().is_some()
        || !matches!(s.fields, Fields::Named(_))
        || !s.generics.params.is_empty()
        || s.generics.where_clause.is_some()
    {
        return Err("expected a single concrete record".into());
    }
    Ok(s)
}

fn variable(p: &Pat) -> R<&Ident> {
    if let Pat::Ident(id) = p {
        Ok(&id.ident)
    } else {
        Err("expected reduction binding".into())
    }
}

pub fn translate(file: &File, ns: &str, block: &syn::ItemImpl, f: &syn::ImplItemFn) -> R<String> {
    Ok(emit(file, ns, block, f, false)?.code)
}

pub struct Reduction {
    pub code: String,
    pub row: String,
    pub rank: String,
}

pub fn wire(file: &File, ns: &str, name: &str) -> R<Reduction> {
    let mut matches = file
        .items
        .iter()
        .filter_map(|i| {
            let Item::Impl(block) = i else { return None };
            if block.trait_.is_some()
                || !matches!(&*block.self_ty, Type::Path(p) if p.path.is_ident(name))
            {
                return None;
            }
            Some(block)
        })
        .flat_map(|b| {
            b.items.iter().filter_map(move |i| match i {
                syn::ImplItem::Fn(f) => Some((b, f)),
                _ => None,
            })
        });
    let (b, f) = matches.next().ok_or("missing ordered map method")?;
    if matches.next().is_some() {
        return Err("ambiguous ordered map method".into());
    }
    emit(file, ns, b, f, true)
}

fn codec(file: &File, [owner, row, rank, entries, key, val, method]: [&Ident; 7]) -> R<String> {
    let serialize = quote! {
        impl Serialize for #owner {
            fn serialize<S>(&self, serializer:S)->std::result::Result<S::Ok,S::Error>
            where S: Serializer, {
                self.#method().into_iter().map(|entry|(entry.#key,entry.#val)).collect::<BTreeMap<_,_>>().serialize(serializer)
            }
        }
    };
    let deserialize = quote! {
        impl<'de> Deserialize<'de> for #owner {
            fn deserialize<D>(deserializer:D)->std::result::Result<Self,D::Error>
            where D: Deserializer<'de>, {
                let #entries=BTreeMap::<String,#rank>::deserialize(deserializer)?.into_iter().map(|(#key,#val)|#row{#key,#val,}).collect();
                Ok(Self{#entries})
            }
        }
    };
    for expected in [serialize, deserialize] {
        let expected = syn::parse2::<Item>(expected)
            .map_err(|e| e.to_string())?
            .to_token_stream();
        if file
            .items
            .iter()
            .filter(|i| {
                matches!(i, Item::Impl(_))
                    && i.to_token_stream().to_string() == expected.to_string()
            })
            .count()
            != 1
        {
            return Err("expected ordered map Serde implementation".into());
        }
    }
    Ok(format!(
        r#"
@derive(std.Json)
@std.Json(transparent)
priv struct Wire_{owner} {{ value: Map<str, {rank}> }}

impl std.Json for {owner} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{
        let values = Map.new<str, {rank}>()
        for entry in x.{method}() {{ values.insert(entry.{key}.clone(), entry.{val}) }}
        let keys = values.keys()
        keys.sort()
        let sorted = Map.new<str, {rank}>()
        for k in keys {{
            if values.lookup(k) is .Some(v) {{ sorted.insert(k.clone(), v) }}
        }}
        sorted.to_json(mut out, mut at)
    }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {owner}.from_json_at(bytes, mut at, 0)?
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
        let input = Wire_{owner}.from_json_at(bytes, mut at, depth)?
        let keys = input.value.keys()
        keys.sort()
        let rows = Vec.new<{row}>()
        for k in keys {{
            if input.value.lookup(k) is .Some(v) {{ rows.push({row} {{ {key}: k.clone(), {val}: v }}) }}
        }}
        {owner} {{ {entries}: move rows }}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{
        fail std.json.Bad {{ at: 0, expected: "object", found: .Missing }}
    }}
}}
"#
    ))
}

fn emit(
    file: &File,
    ns: &str,
    block: &syn::ItemImpl,
    f: &syn::ImplItemFn,
    with_wire: bool,
) -> R<Reduction> {
    let fail = "unsupported ordered reduction";
    let Type::Path(path) = &*block.self_ty else {
        return Err(fail.into());
    };
    let owner = path.path.get_ident().ok_or(fail)?;
    if !file
        .attrs
        .iter()
        .chain(&block.attrs)
        .chain(&f.attrs)
        .all(|a| a.path().is_ident("doc"))
        || !block.generics.to_token_stream().is_empty()
        || block.generics.where_clause.is_some()
        || block.unsafety.is_some()
        || !file.items.iter().any(|i| {
            i.to_token_stream().to_string()
                == quote!(
                    use std::collections::BTreeMap;
                )
                .to_string()
        })
    {
        return Err(fail.into());
    }
    let wrapper = record(file, owner)?;
    let mut fields = wrapper.fields.iter();
    let list = fields.next().ok_or(fail)?;
    let entries = list.ident.as_ref().ok_or(fail)?;
    let Type::Path(vec) = &list.ty else {
        return Err(fail.into());
    };
    let syn::PathArguments::AngleBracketed(args) = &vec.path.segments.last().ok_or(fail)?.arguments
    else {
        return Err(fail.into());
    };
    let Some(syn::GenericArgument::Type(Type::Path(elem))) = args.args.first() else {
        return Err(fail.into());
    };
    let row = elem.path.get_ident().ok_or(fail)?;
    let pair = record(file, row)?;
    if fields.next().is_some()
        || pair.fields.len() != 2
        || list.ty.to_token_stream().to_string() != quote!(Vec<#row>).to_string()
    {
        return Err(fail.into());
    }
    let key = pair
        .fields
        .iter()
        .find(|v| matches!(&v.ty,Type::Path(p) if p.path.is_ident("String")))
        .ok_or(fail)?
        .ident
        .as_ref()
        .ok_or(fail)?;
    let value = pair
        .fields
        .iter()
        .find(|v| v.ident.as_ref() != Some(key))
        .ok_or(fail)?;
    let val = value.ident.as_ref().ok_or(fail)?;
    let Type::Path(t) = &value.ty else {
        return Err(fail.into());
    };
    let rank = t.path.get_ident().ok_or(fail)?;
    let mut enums = file.items.iter().filter_map(|i| match i {
        Item::Enum(e) if e.ident == *rank => Some(e.clone()),
        _ => None,
    });
    let mut e = enums.next().ok_or(fail)?;
    if enums.next().is_some()
        || e.variants
            .iter()
            .any(|v| !matches!(v.fields, Fields::Unit) || v.discriminant.is_some())
    {
        return Err(fail.into());
    }
    let mut derives = std::collections::BTreeSet::new();
    for a in &e.attrs {
        if a.path().is_ident("doc") || a.path().is_ident("serde") {
            continue;
        }
        if !a.path().is_ident("derive") {
            return Err(fail.into());
        }
        for d in a
            .parse_args_with(syn::punctuated::Punctuated::<Ident, syn::Token![,]>::parse_terminated)
            .map_err(|_| fail)?
        {
            let d = d.to_string();
            if !matches!(
                d.as_str(),
                "Debug"
                    | "Copy"
                    | "Clone"
                    | "Eq"
                    | "PartialEq"
                    | "Ord"
                    | "PartialOrd"
                    | "Serialize"
                    | "Deserialize"
            ) || !derives.insert(d)
            {
                return Err(fail.into());
            }
        }
    }
    if !["Copy", "Clone", "Ord", "PartialOrd", "PartialEq", "Eq"]
        .iter()
        .all(|d| derives.contains(*d))
    {
        return Err(fail.into());
    }
    let [
        Stmt::Local(a),
        Stmt::Local(b),
        Stmt::Expr(Expr::ForLoop(l), _),
        _,
    ] = &f.block.stmts[..]
    else {
        return Err(fail.into());
    };
    let Some(Stmt::Local(c)) = l.body.stmts.get(1) else {
        return Err(fail.into());
    };
    let (order, map, item, current) = (
        variable(&a.pat)?,
        variable(&b.pat)?,
        variable(&l.pat)?,
        variable(&c.pat)?,
    );
    let method = &f.sig.ident;
    let expected = quote!({
        let mut #order=Vec::new();
        let mut #map=BTreeMap::new();
        for #item in &self.#entries {
            if !#map.contains_key(&#item.#key){#order.push(#item.#key.clone());}
            let #current=#map.entry(#item.#key.clone()).or_insert(#item.#val);
            if #item.#val > *#current {*#current=#item.#val;}
        }
        #order.into_iter().filter_map(|#key|{
            #map.remove(&#key).map(|#val|{#row{#key,#val,}})
        }).collect()
    });
    if f.sig.to_token_stream().to_string() != quote!(fn #method(&self)->Vec<#row>).to_string()
        || f.block.to_token_stream().to_string() != expected.to_string()
    {
        return Err(fail.into());
    }
    let arms = e
        .variants
        .iter()
        .enumerate()
        .map(|(i, v)| format!(".V{} => {i},", v.ident))
        .collect::<Vec<_>>()
        .join(" ");
    let (wire_enum, extra) = if with_wire {
        let (_, decl) =
            crate::wire::declaration(&Item::Enum(e.clone())).ok_or("unsupported serde enum")?;
        (
            Some(decl.replacen("@derive(std.Json)", "@derive(Copy, std.Eq, std.Json)", 1)),
            codec(file, [owner, row, rank, entries, key, val, method])?,
        )
    } else {
        (None, String::new())
    };
    e.attrs = vec![syn::parse_quote!(#[derive(Clone,Copy,PartialEq,Eq)])];
    let unit = syn::File {
        shebang: None,
        attrs: vec![],
        items: vec![
            Item::Enum(e),
            Item::Struct(pair.clone()),
            Item::Struct(wrapper.clone()),
        ],
    };
    let mut types = rust2blood::translate_types(&unit, ns)?;
    if let Some(decl) = wire_enum {
        let enum_unit = syn::File {
            items: vec![unit.items[0].clone()],
            attrs: vec![],
            shebang: None,
        };
        let prefix = rust2blood::translate_types(&enum_unit, ns)?;
        let records = types.strip_prefix(prefix.trim_end()).ok_or(fail)?;
        types = format!("namespace {ns}\n\n{}{records}", decl.trim_end());
    }
    let code = format!(
        r#"{types}

priv fn rust_rank_{rank}(value: {rank}) -> u64 {{
    match value {{ {arms} }}
}}

pub fn {owner}.{method}(source: {owner}) -> Vec<{row}> {{
    let offsets = Map.new<str, u64>()
    let result = Vec.new<{row}>()
    for entry in source.{entries} {{
        if offsets.lookup(entry.{key}) is .Some(index) {{
            if rust_rank_{rank}(entry.{val}) > rust_rank_{rank}(result[index].{val}) {{
                result[index].{val} = entry.{val}
            }}
        }} else {{
            offsets.insert(entry.{key}.clone(), result.len())
            result.push({row} {{ {key}: entry.{key}.clone(), {val}: entry.{val} }})
        }}
    }}
    move result
}}
{extra}"#
    );
    Ok(Reduction {
        code,
        row: row.to_string(),
        rank: rank.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = r#"
        use std::collections::BTreeMap;
        #[derive(PartialEq,Eq,Copy,Clone,Ord,PartialOrd)]
        enum Level { Low, Medium, High }
        struct Pair { key: String, level: Level }
        struct Collection { items: Vec<Pair> }
        impl Collection {
            fn merge(&self)->Vec<Pair>{
                let mut keys=Vec::new();
                let mut best=BTreeMap::new();
                for row in &self.items {
                    if !best.contains_key(&row.key){ keys.push(row.key.clone()); }
                    let old=best.entry(row.key.clone()).or_insert(row.level);
                    if row.level > *old { *old=row.level; }
                }
                keys.into_iter().filter_map(|key|{
                    best.remove(&key).map(|level|{ Pair { key,level, } })
                }).collect()
            }
        }
    "#;

    fn lower(src: &str) -> R<String> {
        crate::methods::select(
            &syn::parse_file(src).unwrap(),
            "demo",
            "Collection",
            "merge",
        )
    }

    #[test]
    fn order_comes_from_declaration() {
        let output = lower(SOURCE).unwrap();
        assert!(output.contains(".VLow => 0, .VMedium => 1, .VHigh => 2,"));
        assert!(output.contains("result[index].level = entry.level"));
        let reversed = lower(&SOURCE.replace("Low, Medium, High", "High, Medium, Low")).unwrap();
        assert!(reversed.contains(".VHigh => 0, .VMedium => 1, .VLow => 2,"));
    }

    #[test]
    fn reject_non_equivalent_aggregations() {
        for (from, to) in [
            ("row.level >", "row.level <"),
            ("Low, Medium", "Low=5, Medium"),
            ("Medium, High", "#[cfg(unix)] Medium, High"),
            ("PartialOrd", "Debug"),
            ("keys.into_iter()", "keys.into_iter().rev()"),
            ("impl Collection", "#[cfg(unix)] impl Collection"),
            ("BTreeMap::new()", "custom()"),
            ("*old=row.level;", "*old=row.level; report();"),
        ] {
            assert!(lower(&SOURCE.replace(from, to)).is_err(), "{to}");
        }
    }
}
