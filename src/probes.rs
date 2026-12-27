//! Emit a standalone reference program for trusted input only. No source is
//! executed by the compiler. Its stdout becomes a Blood differential suite.
use quote::ToTokens;
use syn::{FnArg, ItemFn, Type};
pub const PRELUDE: &str = r#"
#![allow(dead_code, unused_imports,unused_mut)]
use std::ops::Range;
impl Expected for Range<usize> {fn blood(&self)->String {format!("RustU64Range {{ start: {}, end: {} }}",self.start,self.end)}}
trait Expected { fn blood(&self)->String; }
macro_rules! primitives {
    ($($ty:ty),*)=>{$(impl Expected for $ty {fn blood(&self)->String {self.to_string()}})*}
}
primitives!(u8,u16,u32,u64,usize,i8,i16,i32,i64,isize,bool);
impl Expected for char {fn blood(&self)->String {(*self as u32).to_string()}}
impl Expected for std::time::Duration {
 fn blood(&self)->String {format!("std.time.nanos({})",u64::try_from(self.as_nanos()).expect("duration exceeds Blood range"))}
}
impl Expected for () {fn blood(&self)->String {"()".into()}}
impl<T:Expected,E:Expected> Expected for Result<T,E>{
 fn blood(&self)->String {match self{Ok(v)=>format!(".Ok({})",v.blood()),Err(e)=>format!(".Err({})",e.blood())}}
}
impl Expected for &str {fn blood(&self)->String { format!("{:?}",self.replace('$',"$$")) }}
impl Expected for String {fn blood(&self)->String {self.as_str().blood()}}
impl<T:Expected> Expected for &[T] {
    fn blood(&self)->String {format!("[{}]",self.iter().map(Expected::blood).collect::<Vec<_>>().join(", "))}
}
impl<T:Expected> Expected for Vec<T> {
    fn blood(&self)->String {format!("[{}]",self.iter().map(Expected::blood).collect::<Vec<_>>().join(", "))}
}
impl<T:Expected> Expected for Option<T> {
    fn blood(&self)->String {match self { Some(t)=>format!(".Some({})",t.blood()),None=>".None".into() }}
}
impl<A:Expected,B:Expected> Expected for (A,B) {
    fn blood(&self)->String {format!("({}, {})",self.0.blood(),self.1.blood())}
}
impl<A:Expected,B:Expected,C:Expected> Expected for (A,B,C) {
    fn blood(&self)->String {format!("({}, {}, {})",self.0.blood(),self.1.blood(),self.2.blood())}
}
"#;
pub(crate) fn sample(t: &Type, index: usize) -> Option<(String, String)> {
    let s = [
        "\"\"",
        "\"abc\"",
        "\" a-B.猫 \"",
        "\"dumb\"",
        "\"a/b/v1\"",
        "\"AbC\"",
    ][index];
    let pair = |v: &str| Some((v.to_string(), v.to_string()));
    match t.to_token_stream().to_string().replace(' ', "").as_str() {
        "&str" | "&'staticstr" | "implInto<String>" => pair(s),
        "Duration" => {
            let ms = [0, 999, 1125, 60000, 61000, 3600000][index];
            Some((
                format!("Duration::from_millis({ms})"),
                format!("std.time.millis({ms})"),
            ))
        }
        "char" => {
            let ch = ['a', 'π', '猫', '🦀', 'é', ' '][index];
            Some((format!("{ch:?}"), (ch as u32).to_string()))
        }
        "String" => Some((format!("{s}.to_owned()"), s.into())),
        "bool" => pair(if index.is_multiple_of(2) {
            "false"
        } else {
            "true"
        }),
        "u8" | "u16" | "u32" | "u64" | "usize" | "i64" | "i32" => {
            pair(["0", "1", "2", "60", "127", "4"][index])
        }
        "Option<String>" => {
            if index.is_multiple_of(3) {
                Some(("None".into(), ".None".into()))
            } else {
                Some((format!("Some({s}.to_owned())"), format!(".Some({s})")))
            }
        }
        "Option<&str>" => {
            if index == 0 {
                Some(("None".into(), ".None".into()))
            } else {
                Some((format!("Some({s})"), format!(".Some({s})")))
            }
        }
        "Vec<String>" => Some((format!("vec![{s}.into()]"), format!("[{s}]"))),
        "&[String]" => Some((format!("&[{s}.into()]"), format!("[{s}]"))),
        _ => None,
    }
}
pub fn add(
    output: &mut String,
    calls: &mut String,
    f: &ItemFn,
    items: &[syn::Item],
    ns: &str,
    id: usize,
) -> Result<(), String> {
    let name = &f.sig.ident;
    let source = items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            match &mut item {
                syn::Item::Fn(f) => f.vis = syn::Visibility::Inherited,
                syn::Item::Const(c) => c.vis = syn::Visibility::Inherited,
                _ => {}
            }
            item.to_token_stream().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut code = format!(
        "mod case_{id} {{ use super::Expected; use std::ops::Range; use std::time::Duration; {} ",
        source
    );
    let mut records = std::collections::BTreeMap::new();
    let mut sizes = std::collections::BTreeMap::new();
    for item in items {
        if let syn::Item::Struct(s) = item {
            let ty = &s.ident;
            records.insert(ty.to_string(), s);
            if !s.generics.params.is_empty() {
                return Err("generic record probe".into());
            }
            let fields = s
                .fields
                .iter()
                .map(|f| {
                    let name = f.ident.as_ref().ok_or("unnamed probe field")?;
                    Ok(format!(r#"format!("{name}: {{}}",self.{name}.blood())"#))
                })
                .collect::<Result<Vec<_>, String>>()?
                .join(",");
            code.push_str(&format!(r#"impl Expected for {ty} {{fn blood(&self)->String {{format!("{ty} {{{{ {{}} }}}}",[{fields}].join(", "))}}}}
"#));
        }
        if let syn::Item::Enum(e) = item {
            let ty = &e.ident;
            let labels = e
                .variants
                .iter()
                .map(|v| v.ident.to_string())
                .collect::<Vec<_>>();
            let arms = labels
                .iter()
                .map(|v| format!("{ty}::{v} => \"{ty}.V{v}\".to_string(),"))
                .collect::<String>();
            code.push_str(&format!(
                "impl Expected for {ty} {{fn blood(&self)->String {{match self {{{arms}}}}}}}\n"
            ));
            sizes.insert(ty.to_string(), labels);
        }
    }
    code.push_str("pub fn probe() {\n");
    let header = format!("namespace {ns}\n\ntest \"Rust comparison {name}\" {{");
    code.push_str(&format!("println!(\"{{}}\", {header:?});\n"));
    let samples = if f.sig.inputs.is_empty() {
        1
    } else {
        sizes.values().map(Vec::len).max().unwrap_or(0).max(6)
    };
    for k in 0..samples {
        let mut rust = vec![];
        let mut blood = vec![];
        for (i, arg) in f.sig.inputs.iter().enumerate() {
            let FnArg::Typed(arg) = arg else {
                return Err("receiver".into());
            };
            let name = arg.ty.to_token_stream().to_string();
            let (r, b) = sizes
                .get(&name)
                .map(|variants| {
                    let v = &variants[(k + i) % variants.len()];
                    (format!("{name}::{v}"), format!("{name}.V{v}"))
                })
                .or_else(|| {
                    let (prefix, name) = match &*arg.ty {
                        Type::Reference(r) if r.mutability.is_none() => {
                            ("&", r.elem.to_token_stream().to_string())
                        }
                        _ => ("", name.clone()),
                    };
                    let record = records.get(&name)?;
                    let mut r = vec![];
                    let mut b = vec![];
                    for (j, field) in record.fields.iter().enumerate() {
                        let label = field.ident.as_ref()?;
                        let (rv, bv) = sample(&field.ty, if k < 2 { k } else { (k + j + i) % 6 })?;
                        r.push(format!("{label}: {rv}"));
                        b.push(format!("{label}: {bv}"));
                    }
                    Some((
                        format!("{prefix}{name} {{ {} }}", r.join(", ")),
                        format!("{name} {{ {} }}", b.join(", ")),
                    ))
                })
                .or_else(|| sample(&arg.ty, (k + i) % 6))
                .ok_or_else(|| format!("unsupported probe type {}", arg.ty.to_token_stream()))?;
            rust.push(r);
            blood.push(b);
        }
        let lhs = format!("    assert {name}({}) == ", blood.join(", "));
        code.push_str(&format!(
            "println!(\"{{}}{{}}\",{lhs:?},{name}({}).blood());\n",
            rust.join(", ")
        ));
    }
    code.push_str("println!(\"}}\"); } }\n");
    output.push_str(&code);
    calls.push_str(&format!("case_{id}::probe();\n"));
    Ok(())
}
