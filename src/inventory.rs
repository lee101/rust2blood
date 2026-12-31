//! Inventory the checked-out, Git-tracked source, independent of local build output.
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use syn::visit::{self, Visit};
#[derive(Default)]
struct Counts(BTreeMap<&'static str, usize>);
impl Counts {
    fn add(&mut self, key: &'static str, n: usize) {
        *self.0.entry(key).or_default() += n;
    }
    fn signature(&mut self, s: &syn::Signature) {
        if s.asyncness.is_some() {
            self.add("async_signatures", 1)
        }
        if s.unsafety.is_some() {
            self.add("unsafe_signatures", 1)
        }
        if !s.generics.params.is_empty() {
            self.add("generic_signatures", 1)
        }
    }
}
impl<'ast> Visit<'ast> for Counts {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.add("free_functions", 1);
        self.signature(&f.sig);
        visit::visit_item_fn(self, f)
    }
    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.add("impl_methods", 1);
        self.signature(&f.sig);
        visit::visit_impl_item_fn(self, f)
    }
    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        self.add("trait_methods", 1);
        self.signature(&f.sig);
        visit::visit_trait_item_fn(self, f)
    }
    fn visit_item(&mut self, item: &'ast syn::Item) {
        use syn::Item::*;
        match item {
            Struct(_) => self.add("structs", 1),
            Enum(_) => self.add("enums", 1),
            Trait(_) => self.add("traits", 1),
            Impl(_) => self.add("impls", 1),
            Mod(_) => self.add("modules", 1),
            Union(_) => self.add("unions", 1),
            ForeignMod(_) => self.add("foreign_modules", 1),
            _ => {}
        }
        visit::visit_item(self, item)
    }
    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.add("macros", 1);
        visit::visit_macro(self, m)
    }
}
pub fn inventory(
    path: &Path,
    mode: &str,
    target: Option<&crate::target::Target>,
) -> Result<(), String> {
    let listing = Command::new("git")
        .current_dir(path)
        .args(["ls-files", "-z", "--", "*.rs"])
        .output()
        .map_err(|e| e.to_string())?;
    if !listing.status.success() {
        return Err(String::from_utf8_lossy(&listing.stderr).into_owned());
    }
    let mut generated = String::new();
    let mut calls = String::new();
    let mut id = 0;
    if matches!(mode, "method-probes" | "probes") {
        generated.push_str(crate::probes::PRELUDE);
    }
    let mut skipped = vec![];
    let mut workspace = crate::shapes::Workspace::default();
    let mut namespaces = std::collections::BTreeSet::new();
    let mut stats = Counts::default();
    let root = path.canonicalize().map_err(|e| e.to_string())?;
    for file in std::str::from_utf8(&listing.stdout)
        .map_err(|e| e.to_string())?
        .split_terminator('\0')
    {
        let p = root.join(file);
        if !p
            .canonicalize()
            .map_err(|e| format!("{file}: {e}"))?
            .starts_with(&root)
        {
            return Err(format!("{file}: outside workspace"));
        }
        let src = fs::read_to_string(p).map_err(|e| format!("{file}: {e}"))?;
        stats.add("files", 1);
        stats.add("lines", src.lines().count());
        let mut parsed = match syn::parse_file(&src) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("{file}: {e}");
                stats.add("parse_errors", 1);
                continue;
            }
        };
        if let Some(target) = target
            && let Err(e) = target.resolve(&mut parsed)
        {
            eprintln!("unsupported\t{file}\t{e}");
            continue;
        }
        let module = file
            .trim_end_matches(".rs")
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    char::from(b).to_string()
                } else {
                    format!("_{b:02x}")
                }
            })
            .collect::<String>();
        let ns = format!("codex_types.r_{module}");
        if !namespaces.insert(ns.clone()) {
            return Err(format!("namespace collision: {file}"));
        }
        if matches!(mode, "wire-types" | "wire-catalog" | "wire-probes") {
            crate::wire::qualify_json_values(&mut parsed);
        }
        if mode == "wire-probes" {
            for (i, item) in parsed.items.iter().enumerate() {
                if let Some(schema) = crate::wire::schema(&parsed, item) {
                    generated.push_str(&schema.probe(&format!("{ns}.wire_{i}"), id));
                    calls.push_str(&format!("r{id}::probe();\n"));
                    id += 1;
                }
            }
            continue;
        }
        if mode == "wire-catalog" {
            for (i, item) in parsed.items.iter().enumerate() {
                if let Some(schema) = crate::wire::schema(&parsed, item) {
                    let row = serde_json::json!({
                        "file": file,
                        "name": schema.name,
                        "reference": format!("{ns}.wire_{i}"),
                        "source": schema.root_code(),
                    });
                    generated.push_str(&row.to_string());
                    generated.push('\n');
                }
            }
            continue;
        }
        if mode == "wire-types" {
            for (i, item) in parsed.items.iter().enumerate() {
                if let Some(schema) = crate::wire::schema(&parsed, item) {
                    let (id, code) = (schema.name, schema.code);
                    generated.push_str(&format!("namespace {ns}.wire_{i}\n\n{code}\n"));
                    eprintln!("candidate\t{file}\t{id}");
                }
            }
            continue;
        }
        if matches!(mode, "methods" | "method-probes") {
            for (i, item) in parsed.items.iter().enumerate() {
                let syn::Item::Impl(block) = item else {
                    continue;
                };
                for (j, member) in block.items.iter().enumerate() {
                    let syn::ImplItem::Fn(method) = member else {
                        continue;
                    };
                    let name = &method.sig.ident;
                    let namespace = format!("{ns}.impl_{i}_{j}");
                    let result = crate::methods::isolate(&parsed, block, method).and_then(
                        |(unit, adapter)| {
                            let code = rust2blood::translate_module(&unit, &namespace)?;
                            Ok((code, unit, adapter))
                        },
                    );
                    match result {
                        Ok((_, unit, adapter)) if mode == "method-probes" => {
                            crate::probes::add(
                                &mut generated,
                                &mut calls,
                                &adapter,
                                &unit.items,
                                &namespace,
                                id,
                            )?;
                            id += 1;
                        }
                        Ok((code, _, _)) => {
                            generated.push_str(&code);
                            generated.push('\n');
                            eprintln!("candidate\t{file}\t{name}\t{namespace}");
                        }
                        Err(e) => eprintln!("unsupported\t{file}\t{name}\t{e}"),
                    }
                }
            }
            continue;
        }
        if matches!(mode, "functions" | "probes") {
            let index = crate::slice::Index::new(&parsed);
            let mut unit = syn::File {
                shebang: None,
                attrs: parsed.attrs.clone(),
                items: Vec::new(),
            };
            for (i, item) in parsed.items.iter().enumerate() {
                let syn::Item::Fn(f) = item else { continue };
                let name = f.sig.ident.to_string();
                if f.sig.asyncness.is_some()
                    || f.sig.unsafety.is_some()
                    || !f.sig.generics.params.is_empty()
                {
                    eprintln!("unsupported\t{file}\t{name}\tsignature");
                    continue;
                }
                unit.items.push(syn::Item::Fn(f.clone()));
                let namespace = format!("{ns}.item_{i}");
                let mut result = rust2blood::translate_module(&unit, &namespace);
                if result.as_ref().is_err_and(|e| {
                    e.contains("unresolved call")
                        || e.contains("unresolved identifier")
                        || e.contains("unsupported named type")
                        || e.contains("unresolved variant")
                }) && let Ok(selected) = index.select(std::slice::from_ref(&name))
                    && selected.items.len() > 1
                    && !selected.items.iter().any(|it|matches!(it,syn::Item::Enum(e) if e.variants.iter().any(|v|!matches!(v.fields,syn::Fields::Unit))))
                {
                    unit = selected;
                    result = rust2blood::translate_module(&unit, &namespace);
                }
                match result {
                    Ok(_) if mode == "probes" => {
                        crate::probes::add(
                            &mut generated,
                            &mut calls,
                            f,
                            &unit.items,
                            &format!("{ns}.item_{i}"),
                            id,
                        )
                        .map_err(|e| format!("{file} {name}: {e}"))?;
                        id += 1;
                    }
                    Ok(code) => {
                        // Isolated comparison fixtures need structural equality even when
                        // the original Rust record has no PartialEq implementation.
                        for line in code.lines() {
                            if let Some(rest) = line.strip_prefix("@derive(Copy) pub struct ") {
                                generated.push_str(&format!(
                                    "@derive(Copy, std.Eq) pub struct {rest}\n"
                                ));
                                continue;
                            }
                            if line.starts_with("pub struct ") {
                                generated.push_str("@derive(std.Eq)\n")
                            }
                            generated.push_str(line);
                            generated.push('\n');
                        }
                        generated.push('\n');
                        eprintln!("candidate\t{file}\t{name}\t{ns}.item_{i}");
                    }
                    Err(e) => eprintln!("unsupported\t{file}\t{name}\t{e}"),
                }
                unit.items.clear();
            }
            continue;
        }
        if mode == "modules" {
            match rust2blood::translate_module(&parsed, &ns) {
                Ok(code) if code.contains("pub fn ") => {
                    eprintln!("candidate\t{file}");
                    generated.push_str(&code);
                    generated.push('\n');
                }
                Ok(_) => eprintln!("no_functions\t{file}"),
                Err(e) => eprintln!("unsupported\t{file}\t{e}"),
            }
            continue;
        }
        workspace.add(file, &ns, &parsed.items);
        if mode == "shapes" {
            continue;
        }
        stats.visit_file(&parsed);
        for (_, reason) in rust2blood::audit(&parsed) {
            stats.add("top_level_functions", 1);
            if reason == "candidate" {
                stats.add("function_candidates", 1)
            }
        }
    }
    if stats.0.is_empty() {
        return Err("no tracked Rust files".into());
    }
    if mode == "inventory" || mode == "shapes" {
        stats.add(
            "data_declarations_emitted",
            workspace.emit(&mut generated, &mut skipped),
        );
    }
    if mode != "inventory" {
        if stats.0.contains_key("parse_errors") {
            return Err("incomplete parse".into());
        }
        for name in skipped {
            eprintln!("unsupported\t{name}")
        }
        if mode == "wire-probes" {
            generated.insert_str(0, crate::wire::PRELUDE);
        }
        if matches!(mode, "probes" | "wire-probes" | "method-probes") {
            generated.push_str(&format!("fn main(){{{calls}}}"));
        }
        print!("{generated}");
        return Ok(());
    }
    for (k, v) in &stats.0 {
        println!("{k}\t{v}")
    }
    if stats.0.contains_key("parse_errors") {
        return Err("incomplete inventory".into());
    }
    Ok(())
}
