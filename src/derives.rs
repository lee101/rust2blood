//! Production derive macros whose entire expansion is an empty token stream.
//! Recognize the source without loading a proc-macro library or running code.
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Ident, Item, Token, parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

struct Header {
    ident: Ident,
    helpers: BTreeSet<String>,
}
impl Parse for Header {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let ident = input.parse()?;
        let mut helpers = BTreeSet::new();
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
            let attr = input.parse::<Ident>()?;
            if attr != "attributes" {
                return Err(input.error("expected attributes"));
            }
            let args;
            parenthesized!(args in input);
            for helper in Punctuated::<Ident, Token![,]>::parse_terminated(&args)? {
                if !helpers.insert(helper.to_string()) {
                    return Err(args.error("duplicate helper"));
                }
            }
        }
        Ok(Self { ident, helpers })
    }
}
pub struct Derives {
    names: BTreeMap<String, (String, BTreeSet<String>)>,
    ns: String,
}
impl Derives {
    pub fn parse(file: &syn::File, ns: &str) -> Result<Self, String> {
        if !ns.split('.').all(crate::ident) || file.attrs.iter().any(|a| !a.path().is_ident("doc"))
        {
            return Err("invalid derive module".into());
        }
        let mut names = BTreeMap::new();
        let mut functions = BTreeSet::new();
        let mut imported = false;
        for item in &file.items {
            if !imported
                && item.to_token_stream().to_string()
                    == quote!(
                        use proc_macro::TokenStream;
                    )
                    .to_string()
            {
                imported = true;
                continue;
            }
            let Item::Fn(f) = item else {
                return Err("unsupported proc macro item".into());
            };
            let mut attrs = f.attrs.iter().filter(|a| !a.path().is_ident("doc"));
            let attr = attrs.next().ok_or("missing derive declaration")?;
            if attrs.next().is_some() || !attr.path().is_ident("proc_macro_derive") {
                return Err("expected derive".into());
            }
            let h = attr.parse_args::<Header>().map_err(|e| e.to_string())?;
            let name = h.ident.to_string();
            let fun = &f.sig.ident;
            let Some(syn::FnArg::Typed(arg)) = f.sig.inputs.first() else {
                return Err("missing token stream".into());
            };
            let syn::Pat::Ident(p) = &*arg.pat else {
                return Err("expected token identifier".into());
            };
            let input = &p.ident;
            if !matches!(f.vis, syn::Visibility::Public(_))
                || !crate::ident(&name)
                || !crate::ident(&fun.to_string())
                || !functions.insert(fun.to_string())
                || f.sig.to_token_stream().to_string()
                    != quote!(fn #fun(#input:TokenStream)->TokenStream).to_string()
                || f.block.to_token_stream().to_string()
                    != quote!({ TokenStream::new() }).to_string()
                || names.insert(name, (fun.to_string(), h.helpers)).is_some()
            {
                return Err("expected an empty derive expansion".into());
            }
        }
        if !imported || names.is_empty() {
            return Err("missing TokenStream import or derives".into());
        }
        Ok(Self {
            ns: ns.into(),
            names,
        })
    }
    pub fn emit(&self) -> String {
        let mut out = format!("namespace {}\n", self.ns);
        for (name, (fun, _)) in &self.names {
            out += &format!(
                "\npub fn {fun}(schema: std.meta.Schema) -> std.meta.DerivePlan {{\n    .Emit {{ types: [], pats: [], exprs: [], fns: [] }}\n}}\n\n@deriver({fun})\npub trait {name} {{}}\n"
            );
        }
        out
    }
    pub fn annotations(&self, item: &Item) -> Result<String, String> {
        let (attrs, fields) = match item {
            Item::Struct(s) => (
                &s.attrs,
                s.fields.iter().map(|f| &f.attrs).collect::<Vec<_>>(),
            ),
            Item::Enum(e) => (&e.attrs, e.variants.iter().map(|v| &v.attrs).collect()),
            _ => return Err("expected derive target".into()),
        };
        let mut enabled = BTreeSet::new();
        let mut out = String::new();
        for a in attrs.iter().filter(|a| a.path().is_ident("derive")) {
            for path in a
                .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                .map_err(|e| e.to_string())?
            {
                if let Some(n) = path.get_ident()
                    && let Some((_, helpers)) = self.names.get(&n.to_string())
                {
                    out += &format!("{}.{n}, ", self.ns);
                    enabled.extend(helpers.iter().cloned());
                }
            }
        }
        for a in attrs.iter().chain(fields.into_iter().flatten()) {
            if let Some(id) = a.path().get_ident()
                && self
                    .names
                    .values()
                    .any(|(_, h)| h.contains(&id.to_string()))
                && !enabled.contains(&id.to_string())
            {
                return Err("helper without active derive".into());
            }
        }
        Ok(out)
    }
}
#[test]
fn rejects_nonempty_expansion() {
    let file = |body: &str| {
        syn::parse_file(&format!("use proc_macro::TokenStream; #[proc_macro_derive(TS,attributes(ts))] pub fn derive_ts(x:TokenStream)->TokenStream{{{body}}}")).unwrap()
    };
    let d = Derives::parse(&file("TokenStream::new()"), "demo").unwrap();
    assert!(
        d.annotations(&syn::parse_quote!(
            #[derive(TS)]
            struct T {
                #[ts(skip)]
                x: String,
            }
        ))
        .unwrap()
        .contains("demo.TS")
    );
    assert!(
        d.annotations(&syn::parse_quote!(
            struct T {
                #[ts(skip)]
                x: String,
            }
        ))
        .is_err()
    );
    for bad in ["x", "side_effect(); TokenStream::new()", "todo!()"] {
        assert!(Derives::parse(&file(bad), "demo").is_err())
    }
}
