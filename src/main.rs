mod ansi;
mod async_utils;
mod attachments;
mod build;
mod bytebuf;
mod cache;
mod cached_str;
mod cargo;
mod chartable;
mod commands;
mod constants;
mod cookies;
mod critical_path;
mod custom_ca;
mod derives;
mod diagnostics;
mod dispatch;
mod display;
mod endpoints;
mod extensions;
mod futures;
mod headers;
mod home;
mod http_errors;
mod http_library;
mod inventory;
mod json_equality;
mod keyed_max;
mod methods;
mod model_id;
mod model_instructions;
mod modules;
mod native_roots;
mod network_policy;
mod newtype;
mod openapi;
mod openssl;
mod ordered;
mod patch_parser;
mod path_links;
mod path_utils;
mod paths;
mod pattern;
mod plugin_common;
mod probes;
mod projection;
mod provider;
mod proxy;
mod proxy_windows;
mod redirect;
mod request_body;
mod request_draft;
mod request_ids;
mod resources;
mod response_limit;
mod retry_after;
mod reuse;
mod route_pool;
mod schema_records;
mod shapes;
mod slice;
mod target;
mod terminal;
mod text_utils;
mod tls_fallback;
mod tool_timing;
mod transparent;
mod values;
mod wire;
use std::{collections::BTreeMap, env, fs, path::Path, process::ExitCode};
const HELP: &str = "rust2blood 0.1.0
  rust2blood workspace ROOT                   Audit complete production packages
  rust2blood build ROOT NAME OUTPUT [--release] [--bin TARGET] [--modules DEPENDENCY MODULE,...] [--char-map PACKAGE DEPENDENCY FUNCTION TABLE] [--rustls-library ARCHIVE | --openssl PREFIX | --no-tls]  Build a translated executable with Blood
  rust2blood openssl-runtime NEW_DIRECTORY NAME [PREFIX]  Stage native TLS for a standalone Blood package
  rust2blood libraries ROOT NAME...          Emit a JSON graph of separate Blood libraries
  rust2blood package ROOT NAME NS             Translate one complete Cargo package
  rust2blood package ROOT NAME NS --char-map DEP FN TABLE
  rust2blood workspace ROOT [--char-map NAME DEP FN TABLE] [--rustls-abi | --openssl-abi]
  rust2blood package ROOT codex-utils-rustls-provider NS (--rustls-abi | --openssl-abi)
  rust2blood target-module FILE NS CFG        Resolve production cfg before translation
  rust2blood functions|methods|probes|method-probes ROOT --cfg CFG
  rust2blood target-modules ROOT CFG          Scan for one target
  rust2blood module FILE.rs NAMESPACE         Translate a self-contained module
  rust2blood module FILE.rs NAMESPACE --unicode-17  Pin alphabetic lowercase collection to Rust 1.99
  rust2blood module FILE.rs NAMESPACE --char-binding NAME  Bind one external character mapping
  rust2blood async FILE NS [--types FILE] NAMES...  Lower resumable Boolean decisions
  rust2blood display FILE NS ROOTS...           Include enum Display match arms
  rust2blood types NS [--native-default NAME] [--native-method TYPE::METHOD] [--module FILE] [FILE TYPE]...  Join types and methods
  rust2blood slice FILE NS FUNCTIONS...      Include referenced same-file helpers
  rust2blood emit FILE.rs [FUNCTION ...]     Lower functions into a Blood fragment
  rust2blood audit DIRECTORY                 Report top-level function coverage as TSV
  rust2blood provider FILE NS                 Bind a rustls provider initializer
  rust2blood model-instructions ROOT NS  Translate catalog instruction selection and personality removal
  rust2blood http-library ROOT NS    Emit supported HTTP modules as a JSON map
  rust2blood network-policy ROOT NS  Translate HTTP permits and server restrictions
  rust2blood redirect FILE NS      Translate route-aware HTTP redirect policy
  rust2blood response-limit FILE NS [RESPONSE POLICY_NS [--transport NS [--budget NS]]]  Translate bounded HTTP readers
  rust2blood http-errors HTTP_SRC NS  Translate HTTP failure classes, URL removal and retry advice access
  rust2blood retry-after FILE NS  Translate monotonic HTTP retry advice
  rust2blood custom-ca FILE NS     Translate environment bundle selection and PEM extraction
  rust2blood path-links PATH_URI_SRC NS ID_NS  Translate lexical file and environment links
  rust2blood endpoints HTTP_SRC NS   Translate destination policy, host rules and URL validators
  rust2blood patch-parser APPLY_PATCH_SRC NS   Compile the streaming patch grammar
  rust2blood cookies HTTP_SRC NS   Translate scoped HTTP cookie stores and routing pins
  rust2blood outbound-proxy HTTP_SRC NS  Compile environment fallback and system decision cache
  rust2blood tls-fallback HTTP_SRC NS   Translate route-scoped TLS retry policy and client cache
  rust2blood request-draft HTTP_SRC NS  Translate buffered HTTP request construction with sibling redirect and provider_headers modules
  rust2blood request-body REQUEST_FILE CLIENT_FILE NS  Translate wire body preparation and compression policy
  rust2blood request-ids FILE NS  Translate HTTP header maps, request ID lookups and diagnostic summaries
  rust2blood headers FILE CONSTANTS NS OWNER CONSTRUCTOR  Translate HTTP header selection
  rust2blood projection FILE NS STRUCT FIELDS...  Emit a scalar JSON decoder
  rust2blood resources ROOT FILE NS          Translate include_str! constants
  rust2blood commands FILE NS ENUM           Extract clap subcommand identities
  rust2blood dispatch FILE NS MACRO          Extract a request method table
  rust2blood wire-read FILE NS TYPE [--derives SOURCE NS]  Generate an inbound schema
  rust2blood wire FILE NS TYPE [--import PATH SOURCE]  Generate a Serde codec
  rust2blood wire-probe FILE NS TYPE [--import PATH SOURCE]  Emit a codec reference
  rust2blood wire-probes ROOT                Emit a Rust Serde reference program
  rust2blood wire-types ROOT                 Scan supported Serde records
  rust2blood wire-catalog ROOT               Emit one JSON line per supported Serde declaration
  rust2blood method FILE NS TYPE NAME            Translate a receiver query
  rust2blood methods ROOT                       Translate isolated receiver queries
  rust2blood method-probes ROOT                 Emit Rust reference queries
  rust2blood probes ROOT                     Emit a Rust reference harness for trusted sources
  rust2blood functions ROOT                  Translate independent free functions
  rust2blood modules ROOT                    Emit whole module candidates with per-file diagnostics
  rust2blood shapes ROOT                     Emit supported owned data layouts
  rust2blood inventory ROOT                  Count tracked declarations and feature usage
  rust2blood port ROOT MANIFEST.tsv NAMESPACE Emit a reviewed Blood module tree";
fn scan(p: &Path) -> Result<(), String> {
    if p.is_symlink() {
        return Ok(());
    }
    if p.is_dir() {
        let mut paths = fs::read_dir(p)
            .map_err(|e| e.to_string())?
            .map(|e| e.map(|d| d.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        paths.sort();
        for f in paths {
            if !matches!(
                f.file_name().and_then(|x| x.to_str()),
                Some("target" | "vendor" | ".git" | "node_modules")
            ) {
                scan(&f)?
            }
        }
    } else if p.extension().is_some_and(|x| x == "rs") {
        let src = fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
        match syn::parse_file(&src) {
            Ok(file) => {
                for (n, result) in rust2blood::audit(&file) {
                    println!("{}\t{n}\t{result}", p.display())
                }
            }
            Err(_) => println!("{}\t-\tparse error", p.display()),
        }
    }
    Ok(())
}
fn emit(path: &Path, names: &[String]) -> Result<String, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file = syn::parse_file(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    rust2blood::translate(&file, names).map_err(|e| format!("{}: {e}", path.display()))
}
fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
fn port(root: &Path, manifest: &str, namespace: &str) -> Result<String, String> {
    if !ident(namespace) {
        return Err("invalid namespace".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut files = BTreeMap::<String, (&str, Vec<String>)>::new();
    for line in manifest.lines() {
        let (file, name) = line
            .split_once('\t')
            .ok_or("expected relative path, tab, function name")?;
        let module = file
            .strip_suffix(".rs")
            .ok_or("expected .rs file")?
            .replace(['/', '-'], "_");
        if !ident(&module) || !ident(name) {
            return Err(format!("invalid manifest entry {line}"));
        }
        let (origin, names) = files.entry(module).or_insert((file, vec![]));
        if *origin != file || names.iter().any(|n| n == name) {
            return Err(format!("duplicate or conflicting entry {line}"));
        }
        names.push(name.into());
    }
    if files.is_empty() {
        return Err("empty manifest".into());
    }
    let mut chunks =
        vec!["// Generated by rust2blood. See NOTICE for upstream attribution.".into()];
    for (module, (file, names)) in files {
        let path = root
            .join(file)
            .canonicalize()
            .map_err(|e| format!("{file}: {e}"))?;
        if !path.starts_with(&root) {
            return Err("file outside source root".into());
        }
        chunks.push(format!(
            "// {file}\nnamespace {namespace}.{module}\n\n{}",
            emit(&path, &names)?
        ));
    }
    Ok(chunks.join("\n\n"))
}
fn run() -> Result<(), String> {
    let a = env::args().skip(1).collect::<Vec<_>>();
    match a.as_slice() {
        [cmd, destination, name, rest @ ..] if cmd == "openssl-runtime" && ident(name) => {
            let prefix = match rest {
                [] => openssl::discover().map_err(|e| e.to_string())?,
                [prefix] => std::path::PathBuf::from(prefix),
                _ => return Err("expected at most one OpenSSL prefix".into()),
            };
            openssl::package(Path::new(destination), name, &prefix).map_err(|e| e.to_string())?;
        }
        [cmd, root, name, output, rest @ ..] if cmd == "build" => {
            let (release, rest) = match rest {
                [flag, tail @ ..] if flag == "--release" => (true, tail),
                _ => (false, rest),
            };
            let (binary, rest) = match rest {
                [flag, name, tail @ ..] if flag == "--bin" => (Some(name.as_str()), tail),
                _ => (None, rest),
            };
            let (modules, rest) = match rest {
                [flag, dep, names, tail @ ..] if flag == "--modules" => {
                    (Some((dep.as_str(), names.as_str())), tail)
                }
                _ => (None, rest),
            };
            let table_source;
            let (binding, rest) = match rest {
                [flag, package, dependency, function, table, tail @ ..] if flag == "--char-map" => {
                    table_source = fs::read_to_string(table).map_err(|e| e.to_string())?;
                    (
                        Some(chartable::Binding {
                            package,
                            dependency,
                            function,
                            table: &table_source,
                        }),
                        tail,
                    )
                }
                _ => (None, rest),
            };
            let tls = match rest {
                [] => build::Tls::Auto,
                [flag] if flag == "--no-tls" => build::Tls::None,
                [flag, prefix] if flag == "--openssl" => build::Tls::OpenSsl(Path::new(prefix)),
                [flag, archive] if flag == "--rustls-library" => {
                    build::Tls::Rustls(Path::new(archive))
                }
                _ => return Err("unexpected build option".into()),
            };
            build::run(
                Path::new(root),
                name,
                Path::new(output),
                build::Target { binary, modules },
                tls,
                binding,
                release,
            )?
        }
        [cmd, path, ns] if cmd == "model-instructions" && ns.split('.').all(ident) => {
            print!("{}", model_instructions::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "http-library" && ident(ns) => {
            let units = http_library::translate(Path::new(path), ns)?;
            println!(
                "{}",
                serde_json::to_string(&units).map_err(|e| e.to_string())?
            );
        }
        [cmd, path, ns] if cmd == "network-policy" && ns.split('.').all(ident) => {
            print!("{}", network_policy::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "redirect" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            print!("{}", redirect::translate(&src, ns)?);
        }
        [cmd, path, ns, response, policy, rest @ ..]
            if cmd == "response-limit"
                && ns.split('.').all(ident)
                && policy.split('.').all(ident) =>
        {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let guard = fs::read_to_string(response).map_err(|e| e.to_string())?;
            let code = match rest {
                [] => response_limit::guarded(&src, ns, &guard, policy)?,
                [flag, transport] if flag == "--transport" && transport.split('.').all(ident) => {
                    response_limit::with_transport(&src, ns, &guard, policy, transport, None)?
                }
                [flag, transport, option, budget]
                    if flag == "--transport"
                        && option == "--budget"
                        && transport.split('.').all(ident)
                        && budget.split('.').all(ident) =>
                {
                    response_limit::with_transport(
                        &src,
                        ns,
                        &guard,
                        policy,
                        transport,
                        Some(budget),
                    )?
                }
                _ => return Err("invalid response transport".into()),
            };
            print!("{code}");
        }
        [cmd, path, ns] if cmd == "response-limit" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            print!("{}", response_limit::translate(&src, ns)?);
        }
        [cmd, path, ns] if cmd == "http-errors" && ns.split('.').all(ident) => {
            print!("{}", http_errors::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "retry-after" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            print!("{}", retry_after::translate(&src, ns)?);
        }
        [cmd, path, ns] if cmd == "custom-ca" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            print!("{}", custom_ca::translate(&src, ns)?);
        }
        [cmd, path, ns, ids]
            if cmd == "path-links" && ns.split('.').all(ident) && ids.split('.').all(ident) =>
        {
            print!("{}", path_links::translate(Path::new(path), ns, ids)?);
        }
        [cmd, path, ns] if cmd == "endpoints" && ns.split('.').all(ident) => {
            print!("{}", endpoints::from_dir(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "patch-parser" && ns.split('.').all(ident) => {
            print!("{}", patch_parser::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "cookies" && ns.split('.').all(ident) => {
            print!("{}", cookies::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "outbound-proxy" && ns.split('.').all(ident) => {
            print!("{}", proxy::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "tls-fallback" && ns.split('.').all(ident) => {
            print!("{}", tls_fallback::translate(Path::new(path), ns)?);
        }
        [cmd, path, ns] if cmd == "request-draft" && ns.split('.').all(ident) => {
            print!("{}", request_draft::translate(Path::new(path), ns)?);
        }
        [cmd, path, client, ns] if cmd == "request-body" && ns.split('.').all(ident) => {
            let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let policy = fs::read_to_string(client).map_err(|e| e.to_string())?;
            print!("{}", request_body::translate(&source, &policy, ns)?);
        }
        [cmd, path, ns] if cmd == "request-ids" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            print!("{}", request_ids::translate(&file, ns)?);
        }
        [cmd, path, constants, ns, owner, constructor]
            if cmd == "headers"
                && ns.split('.').all(ident)
                && ident(owner)
                && ident(constructor) =>
        {
            let parse = |p: &str| {
                syn::parse_file(&fs::read_to_string(p).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())
            };
            print!(
                "{}",
                headers::translate(&parse(path)?, &parse(constants)?, ns, owner, constructor)?
            );
        }
        [cmd, path, ns] if cmd == "provider" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            print!("{}", provider::translate(&file, ns)?);
        }
        [cmd] if cmd == "--help" || cmd == "-h" => println!("{HELP}"),
        [cmd, path, ns, names @ ..] if cmd == "async" && ns.split('.').all(ident) => {
            let file = syn::parse_file(&fs::read_to_string(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let mut file = file;
            let names = if let [flag, types, rest @ ..] = names
                && flag == "--types"
            {
                let schema =
                    syn::parse_file(&fs::read_to_string(types).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                if schema.attrs.iter().any(|a| !a.path().is_ident("doc")) {
                    return Err("expected unconditional schema".into());
                }
                file.items.extend(
                    schema
                        .items
                        .into_iter()
                        .filter(|i| matches!(i, syn::Item::Struct(_) | syn::Item::Enum(_))),
                );
                rest
            } else {
                names
            };
            print!("{}", futures::generate(&file, ns, names)?);
        }
        [cmd, root, names @ ..] if cmd == "libraries" && !names.is_empty() => {
            println!("{}", cargo::libraries(Path::new(root), names)?);
        }
        [cmd, root, name, ns, rest @ ..] if cmd == "package" && ns.split('.').all(ident) => {
            let source;
            let (binding, provider) = match rest {
                [] => (None, None),
                [flag] if flag == "--rustls-abi" && name == provider::PACKAGE => {
                    (None, Some(provider::Backend::Rustls))
                }
                [flag] if flag == "--openssl-abi" && name == provider::PACKAGE => {
                    (None, Some(provider::Backend::OpenSsl))
                }
                [flag, dependency, function, table] if flag == "--char-map" => {
                    source = fs::read_to_string(table).map_err(|e| e.to_string())?;
                    (
                        Some(chartable::Binding {
                            package: name,
                            dependency,
                            function,
                            table: &source,
                        }),
                        None,
                    )
                }
                _ => return Err("unexpected package binding".into()),
            };
            print!(
                "{}",
                cargo::run(Path::new(root), Some((name, ns)), binding, provider)?
            )
        }
        [cmd, root, rest @ ..] if cmd == "workspace" => {
            let source;
            let (binding, rest) = match rest {
                [flag, name, dependency, function, table, tail @ ..] if flag == "--char-map" => {
                    source = fs::read_to_string(table).map_err(|e| e.to_string())?;
                    (
                        Some(chartable::Binding {
                            package: name,
                            dependency,
                            function,
                            table: &source,
                        }),
                        tail,
                    )
                }
                _ => (None, rest),
            };
            let provider = match rest {
                [] => None,
                [flag] if flag == "--rustls-abi" => Some(provider::Backend::Rustls),
                [flag] if flag == "--openssl-abi" => Some(provider::Backend::OpenSsl),
                _ => return Err("unexpected workspace binding".into()),
            };
            print!("{}", cargo::run(Path::new(root), None, binding, provider)?)
        }
        [cmd] if cmd == "--version" => println!("rust2blood {}", env!("CARGO_PKG_VERSION")),
        [cmd, path, flag, cfg]
            if flag == "--cfg"
                && matches!(
                    cmd.as_str(),
                    "functions" | "methods" | "probes" | "method-probes"
                ) =>
        {
            let target =
                target::Target::parse(&fs::read_to_string(cfg).map_err(|e| e.to_string())?)?;
            return inventory::inventory(Path::new(path), cmd, Some(&target));
        }
        [cmd, path, cfg] if cmd == "target-modules" => {
            let target =
                target::Target::parse(&fs::read_to_string(cfg).map_err(|e| e.to_string())?)?;
            return inventory::inventory(Path::new(path), "modules", Some(&target));
        }
        [cmd, path, ns, cfg] if cmd == "target-module" && ns.split('.').all(ident) => {
            let target =
                target::Target::parse(&fs::read_to_string(cfg).map_err(|e| e.to_string())?)?;
            let mut file = syn::parse_file(&fs::read_to_string(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            target.resolve(&mut file)?;
            println!("{}", rust2blood::translate_module(&file, ns)?);
        }
        [cmd, path]
            if matches!(
                cmd.as_str(),
                "inventory"
                    | "modules"
                    | "shapes"
                    | "methods"
                    | "method-probes"
                    | "functions"
                    | "probes"
                    | "wire-types"
                    | "wire-catalog"
                    | "wire-probes"
            ) =>
        {
            return inventory::inventory(Path::new(path), cmd, None);
        }
        [cmd, path, ns, name, fields @ ..]
            if cmd == "projection"
                && ns.split('.').all(ident)
                && name.split("::").all(ident)
                && fields.iter().all(|n| ident(n)) =>
        {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            println!("{}", projection::generate(&file, ns, name, fields)?);
        }
        [cmd, root, file, ns] if cmd == "resources" && ns.split('.').all(ident) => {
            print!(
                "{}",
                resources::translate(Path::new(root), Path::new(file), ns)?
            );
        }
        [cmd, ns, pairs @ ..] if cmd == "types" && ns.split('.').all(ident) => {
            if pairs.is_empty() || pairs.len() % 2 != 0 {
                return Err("expected FILE TYPE pairs".into());
            }
            let mut selected = syn::File {
                attrs: vec![],
                shebang: None,
                items: vec![],
            };
            let mut seen = std::collections::BTreeSet::new();
            let mut native = std::collections::BTreeSet::new();
            let mut native_methods = std::collections::BTreeSet::new();
            let mut origins = std::collections::BTreeSet::new();
            for pair in pairs.as_chunks::<2>().0 {
                if pair[0] == "--native-method" {
                    let (owner, method) =
                        pair[1].split_once("::").ok_or("expected TYPE::METHOD")?;
                    if !ident(owner)
                        || !ident(method)
                        || !native_methods.insert((owner.to_owned(), method.to_owned()))
                    {
                        return Err("invalid native method".into());
                    }
                    continue;
                }
                if pair[0] == "--native-default" {
                    if !ident(&pair[1]) || !native.insert(pair[1].clone()) {
                        return Err("invalid native default".into());
                    }
                    continue;
                }
                if pair[0] == "--module" {
                    let text = fs::read_to_string(&pair[1]).map_err(|e| e.to_string())?;
                    let module = syn::parse_file(&text).map_err(|e| e.to_string())?;
                    selected.attrs.extend(module.attrs);
                    if let Some(stem) = Path::new(&pair[1]).file_stem().and_then(|s| s.to_str()) {
                        for item in &module.items {
                            let name = match item {
                                syn::Item::Struct(s) => &s.ident,
                                syn::Item::Enum(e) => &e.ident,
                                _ => continue,
                            };
                            origins.insert((stem.to_owned(), name.to_string()));
                        }
                    }
                    // Only test-only modules are outside the production join.
                    // Leave all other attributes for the strict type pass.
                    selected.items.extend(module.items.into_iter().filter(|item| {
                        !matches!(item,syn::Item::Mod(m) if m.attrs.iter().any(|a|
                            a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|id|id=="test")))
                    }));
                    continue;
                }
                if !seen.insert(&pair[1]) {
                    return Err(format!("duplicate selection {}", pair[1]));
                }
                let text = fs::read_to_string(&pair[0]).map_err(|e| e.to_string())?;
                let file = syn::parse_file(&text).map_err(|e| e.to_string())?;
                let member = slice::type_member(&file, &pair[1])?;
                if matches!(member, syn::Item::Enum(_) | syn::Item::Struct(_))
                    && let Some(stem) = Path::new(&pair[0]).file_stem().and_then(|s| s.to_str())
                {
                    origins.insert((stem.to_owned(), pair[1].clone()));
                }
                selected.items.push(member);
            }
            // Flatten imports only when the named type came from that module.
            for item in &mut selected.items {
                if let syn::Item::Use(u) = item
                    && let syn::UseTree::Path(root) = &mut u.tree
                    && root.ident == "crate"
                    && let syn::UseTree::Path(module) = &*root.tree
                    && let syn::UseTree::Name(name) = &*module.tree
                    && origins.contains(&(module.ident.to_string(), name.ident.to_string()))
                {
                    root.tree = module.tree.clone();
                }
            }
            display::normalize(&mut selected)?;
            if selected.items.is_empty() {
                return Err("expected at least one selected declaration".into());
            }
            println!(
                "{}",
                rust2blood::translate_with_methods(&selected, ns, &native, &native_methods)?
            );
        }
        [cmd, path, ns, roots @ ..]
            if (cmd == "slice" || cmd == "display") && ns.split('.').all(ident) =>
        {
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&text).map_err(|e| e.to_string())?;
            let mut selected = slice::Index::new(&file).select(roots)?;
            if cmd == "display" {
                display::attach(&file, &mut selected)?;
            }
            println!("{}", rust2blood::translate_module(&selected, ns)?);
        }
        [cmd, path, ns, owner, name]
            if cmd == "method" && ns.split('.').all(ident) && ident(owner) && ident(name) =>
        {
            let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&source).map_err(|e| e.to_string())?;
            println!("{}", methods::select(&file, ns, owner, name)?);
        }
        [cmd, path, ns, name] if cmd == "commands" && ns.split('.').all(ident) && ident(name) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            println!("{}", commands::generate(&file, ns, name)?);
        }
        [cmd, path, ns, name, options @ ..]
            if cmd == "dispatch" && ns.split('.').all(ident) && ident(name) =>
        {
            let macros = match options {
                [] => None,
                [flag, m] if flag == "--experimental" && m.split('.').all(ident) => {
                    Some(m.as_str())
                }
                _ => return Err("expected --experimental MACRO_NAMESPACE".into()),
            };
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            println!("{}", dispatch::generate(&file, ns, name, macros)?);
        }
        [cmd, ns, macros, paths @ ..]
            if cmd == "experimental-inventory"
                && !paths.is_empty()
                && ns.split('.').all(ident)
                && macros.split('.').all(ident) =>
        {
            print!("{}", cargo::experimental::inventory(ns, macros, paths)?);
        }
        [cmd, path, ns, name, flag, source, macros]
            if cmd == "wire-read"
                && flag == "--derives"
                && ns.split('.').all(ident)
                && ident(name) =>
        {
            let parse = |path: &str| {
                syn::parse_file(&fs::read_to_string(path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())
            };
            let derives = derives::Derives::parse(&parse(source)?, macros)?;
            print!(
                "namespace {ns}\n\n{}",
                wire::inbound(&parse(path)?, name, Some(&derives))?
            );
        }
        [cmd, path, ns, name] if cmd == "wire-read" && ns.split('.').all(ident) && ident(name) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            print!("namespace {ns}\n\n{}", wire::decoder(&file, name)?);
        }
        [cmd, path, ns, name, imports @ ..]
            if (cmd == "wire" || cmd == "wire-probe")
                && ns.split('.').all(ident)
                && ident(name) =>
        {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let mut file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            for spec in imports.chunks(3) {
                let [flag, ty, source] = spec else {
                    return Err("expected --import PATH SOURCE".into());
                };
                if flag != "--import" {
                    return Err("unknown wire flag".into());
                }
                let text = fs::read_to_string(source).map_err(|e| e.to_string())?;
                wire::import(
                    &mut file,
                    ty,
                    &syn::parse_file(&text).map_err(|e| e.to_string())?,
                )?;
            }
            wire::qualify_json_values(&mut file);
            let mut defs = file
                .items
                .iter()
                .filter_map(|item| wire::schema(&file, item))
                .filter(|s| &s.name == name);
            let Some(schema) = defs.next() else {
                if cmd == "wire" && imports.is_empty() {
                    print!(
                        "{}",
                        keyed_max::wire(&file, ns, name)
                            .map_err(|_| "unsupported or unknown Serde type")?
                            .code
                    );
                    return Ok(());
                }
                return Err("unsupported or unknown Serde type".into());
            };
            if defs.next().is_some() {
                return Err("duplicate declaration".into());
            }
            if cmd == "wire-probe" {
                print!("{}", schema.probe_all(&file, ns)?);
            } else {
                print!("namespace {ns}\n\n{}", schema.code);
            }
        }
        [cmd, path] if cmd == "audit" => return scan(Path::new(path)),
        [cmd, path, ns, flag]
            if cmd == "module" && ns.split('.').all(ident) && flag == "--unicode-17" =>
        {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let file = syn::parse_file(&src).map_err(|e| e.to_string())?;
            println!("{}", rust2blood::translate_unicode17(&file, ns)?);
        }
        [cmd, path, ns, flag, binding]
            if cmd == "module"
                && ns.split('.').all(ident)
                && flag == "--char-binding"
                && ident(binding) =>
        {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let f = syn::parse_file(&src).map_err(|e| e.to_string())?;
            println!(
                "{}",
                rust2blood::translate_with_char_binding(&f, ns, Some(binding))?
            );
        }
        [cmd, path, ns] if cmd == "module" && ns.split('.').all(ident) => {
            let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let f = syn::parse_file(&src).map_err(|e| e.to_string())?;
            println!("{}", rust2blood::translate_module(&f, ns)?);
        }
        [cmd, path, names @ ..] if cmd == "emit" => println!("{}", emit(Path::new(path), names)?),
        [cmd, root, manifest, namespace] if cmd == "port" => println!(
            "{}",
            port(
                Path::new(root),
                &fs::read_to_string(manifest).map_err(|e| e.to_string())?,
                namespace
            )?
        ),
        _ => return Err(HELP.into()),
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rust2blood: {e}");
            ExitCode::FAILURE
        }
    }
}
