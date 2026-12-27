//! Carry the provider requirement through local methods and free functions without hoisting
//! initialization past branches or changing the order of observable operations.
use super::*;
use syn::visit::Visit;

pub const PROVIDER_NS: &str = "codex_packages.p_codex_utils_rustls_provider";

#[derive(Default)]
struct Calls(BTreeSet<String>);
pub(super) fn call_id(call: &syn::ExprCall) -> Option<String> {
    let Expr::Path(p) = &*call.func else {
        return None;
    };
    Some(
        p.path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>()
            .join("::"),
    )
}
impl<'a> Visit<'a> for Calls {
    fn visit_expr_call(&mut self, call: &'a syn::ExprCall) {
        if let Some(name) = call_id(call) {
            self.0.insert(
                name.strip_prefix("Self::")
                    .map(|n| format!(".{n}"))
                    .unwrap_or(name),
            );
        }
        syn::visit::visit_expr_call(self, call);
    }
    fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
        self.0.insert(format!(".{}", call.method));
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn requirements(file: &syn::File, mut required: BTreeSet<String>) -> Result<BTreeSet<String>> {
    let mut reverse = BTreeMap::<String, Vec<String>>::new();
    let mut seen = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    let mut add = |name: String, body: &Block| {
        if !seen.insert(name.clone()) {
            ambiguous.insert(name.clone());
        }
        let mut calls = Calls::default();
        calls.visit_block(body);
        for callee in calls.0 {
            reverse.entry(callee).or_default().push(name.clone());
        }
    };
    for item in &file.items {
        match item {
            Item::Fn(f) => {
                let name = f.sig.ident.to_string();
                if required.contains(&name) || name == "rust_provider_entry" {
                    return Err("ambiguous provider binding".into());
                }
                add(name, &f.block);
            }
            Item::Impl(block) => {
                for member in &block.items {
                    if let syn::ImplItem::Fn(f) = member {
                        add(format!(".{}", f.sig.ident), &f.block)
                    }
                }
            }
            _ => {}
        }
    }
    let mut queue = required.iter().cloned().collect::<Vec<_>>();
    while let Some(callee) = queue.pop() {
        if let Some(callers) = reverse.remove(&callee) {
            for caller in callers {
                if required.insert(caller.clone()) {
                    queue.push(caller)
                }
            }
        }
    }
    if !ambiguous.is_disjoint(&required) {
        return Err("ambiguous provider method".into());
    }
    Ok(required)
}

pub fn translate_provider_calls(
    file: &syn::File,
    ns: &str,
    imports: &BTreeMap<String, (String, usize)>,
    program: bool,
    symbols: &mut BTreeSet<String>,
) -> Result<String> {
    let imported = imports
        .iter()
        .filter(|(_, (symbol, _))| symbols.contains(symbol))
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    if imported.is_empty() {
        return if program {
            translate_program(file, ns, imports)
        } else {
            translate_linked(file, ns, None, imports)
        };
    }
    let required = requirements(file, imported)?;
    let code = module::translate_unit(file, ns, None, imports, program, &required)?;
    for item in &file.items {
        if let Item::Fn(f) = item
            && matches!(f.vis, syn::Visibility::Public(_))
            && required.contains(&f.sig.ident.to_string())
        {
            symbols.insert(format!("{ns}.{}", f.sig.ident));
        }
    }
    Ok(code)
}

pub(super) fn entry(body: &str) -> String {
    let ns = PROVIDER_NS;
    format!(
        r#"priv fn rust_provider_entry() -> u8 needs {{ std.sys.Stdio, {ns}.Rustls }} fails {{ std.sys.IoError, {ns}.ProviderError }} {body}

pub fn main() -> u8 needs {{ std.sys.Stdio }} fails {{ std.sys.IoError }} {{
    provide {{ {ns}.Rustls }} {{
        rust_provider_entry() catch {{
            {ns}.ProviderError.Missing => {{ return 2 }},
            {ns}.ProviderError.UnsupportedScheme => {{ return 3 }},
            err => {{ fail err }},
        }}
    }}
}}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follows_cycles_and_only_required_callers() {
        let file = syn::parse_quote! {
            fn a(){ b(); }
            fn b(){ a(); c(); }
            fn c(){ if condition() { tls::init(); } }
            fn unrelated(){condition();}
        };
        let required = requirements(&file, BTreeSet::from(["tls::init".into()])).unwrap();
        assert_eq!(
            required,
            BTreeSet::from(["tls::init", "a", "b", "c"].map(str::to_owned))
        );
    }
    #[test]
    fn ambiguous_methods_cannot_acquire_an_unrelated_requirement() {
        let file = syn::parse_quote! {
            impl A {fn start(&self){ install(); }}
            impl B {fn start(&self){}}
            fn begin(b:&B){ b.start(); }
        };
        assert!(requirements(&file, BTreeSet::from(["install".into()])).is_err());
    }

    #[test]
    fn linked_method_and_private_helper_propagate_errors() {
        let file = syn::parse_quote! {
            struct Client{enabled:bool}
            impl Client {fn setup(&self)->bool{ if self.enabled { init(); } self.enabled }}
            fn load(client:&Client)->bool {client.setup()}
            pub fn ready(enabled:bool)->bool{let client=Client{enabled};load(&client)}
        };
        let mut symbols = BTreeSet::from(["tls.init".into()]);
        let imports = BTreeMap::from([("init".into(), ("tls.init".into(), 0))]);
        let code = translate_provider_calls(&file, "http", &imports, false, &mut symbols).unwrap();
        assert!(code.contains("v_client.setup()?"));
        assert_eq!(code.matches("provider.Rustls } fails").count(), 3);
        assert!(symbols.contains("http.ready"));
        assert!(!symbols.contains("http.load"));
    }
    #[test]
    fn transitive_effect_survives_alias_and_stays_inside_branch() {
        let mut symbols = BTreeSet::from(["tls.init".into()]);
        let file = syn::parse_quote! {
            pub fn load(enabled:bool)->bool{if enabled { init(); } enabled}
            pub fn unrelated()->bool{true}
        };
        let imports = BTreeMap::from([("init".into(), ("tls.init".into(), 0))]);
        let code = translate_provider_calls(&file, "http", &imports, false, &mut symbols).unwrap();
        assert!(code.contains("if v_enabled {\n        tls.init()?"));
        assert!(symbols.contains("http.load"));
        assert!(!symbols.contains("http.unrelated"));
        let caller = syn::parse_quote! {fn main(){println!("before");let done=ready(true);println!("{done}");}};
        let imports = BTreeMap::from([("ready".into(), ("http.load".into(), 1))]);
        let code =
            translate_provider_calls(&caller, "program", &imports, true, &mut symbols).unwrap();
        assert!(code.find("before").unwrap() < code.find("http.load(true)?").unwrap());
        assert!(code.contains("ProviderError.Missing => { return 2 }"));
    }
}
