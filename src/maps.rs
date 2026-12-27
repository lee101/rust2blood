//! Monomorphize paired string iterators to an ordered sequence of owned pairs.
//! BTreeMap lookups use Map. Key iteration must sort a snapshot explicitly.
use super::*;
use quote::{ToTokens, quote};

pub fn specialize(sig: &syn::Signature) -> Option<syn::Signature> {
    let params = sig.generics.type_params().collect::<Vec<_>>();
    let [iter, key, value] = params.as_slice() else {
        return None;
    };
    if sig.generics.params.len() != 3
        || params
            .iter()
            .any(|t| !t.attrs.is_empty() || !t.bounds.is_empty() || t.default.is_some())
    {
        return None;
    }
    let (i, k, v) = (&iter.ident, &key.ident, &value.ident);
    let clause = sig.generics.where_clause.as_ref()?;
    let bounds = clause
        .predicates
        .iter()
        .map(|p| p.to_token_stream().to_string())
        .collect::<BTreeSet<_>>();
    if clause.predicates.len() != 3
        || bounds
            != BTreeSet::from([
                quote!(#i: IntoIterator<Item=(#k,#v)>).to_string(),
                quote!(#k:AsRef<str>).to_string(),
                quote!(#v:AsRef<str>).to_string(),
            ])
    {
        return None;
    }
    let mut result = sig.clone();
    let mut converted = false;
    for arg in &mut result.inputs {
        if let FnArg::Typed(a) = arg
            && matches!(&*a.ty,Type::Path(p) if p.path.is_ident(i))
        {
            *a.ty = syn::parse_quote!(Vec<(String, String)>);
            converted = true;
        }
    }
    result.generics = syn::Generics::default();
    converted.then_some(result)
}

impl Scope {
    pub(super) fn pair_loop(&self, f: &syn::ExprForLoop) -> Result<String> {
        let Pat::Tuple(pair) = &*f.pat else {
            return Err("expected a pair".into());
        };
        if pair.elems.len() != 2
            || f.label.is_some()
            || self.infer(&f.expr) != Some("Vec<(str, str)>")
        {
            return Err("expected string pairs".into());
        }
        let mut child = self.clone();
        let mut setup = String::new();
        for (i, pat) in pair.elems.iter().enumerate() {
            let k = name(pat)?;
            let local = child.bind(pat)?;
            child.local_types.insert(k, "str".into());
            setup += &format!(
                "\n    let {local} = rust_pair_{0}.{i}.clone()",
                self.locals.len()
            );
        }
        let mut body = child.statements(&f.body)?;
        body.insert_str(1, &setup);
        Ok(format!(
            "for rust_pair_{} in {} {body}",
            self.locals.len(),
            self.arg(&f.expr)?
        ))
    }
    pub(super) fn replace_test(&self, m: &syn::ExprMethodCall) -> Result<String> {
        let Expr::MethodCall(call) = &*m.receiver else {
            return Err("expected map insertion".into());
        };
        if call.method != "insert"
            || call.turbofish.is_some()
            || call.args.len() != 2
            || self.infer(&call.receiver) != Some("Map<str, str>")
        {
            return Err("expected string map insertion".into());
        }
        Ok(format!(
            "rust_map_replace(mut {}, {}, {})",
            self.arg(&call.receiver)?,
            self.arg(&call.args[0])?,
            self.arg(&call.args[1])?
        ))
    }
}

#[test]
fn preserve_duplicate_detection() {
    let input="fn build<I,K,V>(vars:I)->Result<BTreeMap<String,String>,String> where I:IntoIterator<Item=(K,V)>,K:AsRef<str>,V:AsRef<str>{
        let mut m=BTreeMap::new();
        for (key,value) in vars{
            let key=key.as_ref().to_string();
            if m.insert(key.clone(),value.as_ref().to_string()).is_some(){return Err(key);}
        }
        Ok(m)
    }";
    let run = |s: &str| translate_module(&syn::parse_file(s).unwrap(), "demo");
    let code = run(input).unwrap();
    assert!(code.contains("rust_map_replace(mut v_m"));
    assert!(code.contains("Vec<(str, str)>"));
    assert!(run(&input.replace("V:AsRef<str>", "V:AsRef<[u8]>")).is_err());
}
