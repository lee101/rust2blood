//! Cargo discovers the actual package roots. Only wholly supported production
//! packages can emit code. Never emit a successful subset of a selected package.
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path, process::Command};

fn string<'a>(v: &'a Value, field: &str) -> Result<&'a str, String> {
    v[field]
        .as_str()
        .ok_or_else(|| format!("missing metadata field {field}"))
}
fn array<'a>(v: &'a Value, field: &str) -> Result<&'a [Value], String> {
    v[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("missing array {field}"))
}
fn inside(root: &Path, src: &str) -> Result<std::path::PathBuf, String> {
    let path = Path::new(src).canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("target outside package".into());
    }
    Ok(path)
}
fn translate(
    root: &Path,
    pkg: &Value,
    namespace: &str,
    target: &crate::target::Target,
    binding: Option<&crate::chartable::Binding>,
) -> Result<String, String> {
    let manifest = inside(root, string(pkg, "manifest_path")?)?;
    let dir = manifest.parent().ok_or("missing package directory")?;
    let targets = array(pkg, "targets")?;
    let mut libs = vec![];
    for target in targets {
        for kind in array(target, "kind")? {
            match kind.as_str().ok_or("target kind")? {
                "test" | "example" | "bench" => {}
                "lib" => libs.push(target),
                other => return Err(format!("unsupported target {other}")),
            }
        }
    }
    let [lib] = libs.as_slice() else {
        return Err("expected one library target".into());
    };
    let deps = array(pkg, "dependencies")?
        .iter()
        .filter(|dep| dep["kind"] != "dev")
        .map(|dep| string(dep, "name"))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let schema_wrappers = deps.len() == 2 && deps.contains("schemars") && deps.contains("serde");
    let json_toml = deps.len() == 2 && deps.contains("serde_json") && deps.contains("toml");
    let serde_only = deps.len() == 1 && deps.contains("serde");
    if let Some(map) = binding
        && (deps.len() != 1 || !deps.contains(map.dependency))
    {
        return Err("character dependency mismatch".into());
    }
    if !deps.is_empty() && !serde_only && !schema_wrappers && !json_toml && binding.is_none() {
        return Err(format!(
            "unresolved dependencies: {}",
            deps.into_iter().collect::<Vec<_>>().join(",")
        ));
    }
    let source = inside(dir, string(lib, "src_path")?)?;
    let mut file = syn::parse_file(&fs::read_to_string(&source).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if file
        .items
        .iter()
        .all(|item| matches!(item, syn::Item::Const(_)))
    {
        return crate::resources::translate(dir, &source, namespace);
    }
    target.resolve(&mut file)?;
    if file.items.iter().any(|i| matches!(i, syn::Item::Mod(_))) {
        file = crate::modules::join(file, &source, dir, target)?;
    }
    if file.items.iter().any(
        |item| matches!(item,syn::Item::Const(c) if !matches!(c.vis,syn::Visibility::Inherited)),
    ) {
        return Err("exported constant needs binding".into());
    }
    if let Some(map) = binding {
        let mut code =
            rust2blood::translate_with_char_binding(&file, namespace, Some(map.function))?;
        code.push_str(&crate::chartable::emit(map.function, map.table)?);
        return Ok(code);
    }
    if json_toml {
        return crate::values::translate(&file, namespace);
    }
    if schema_wrappers {
        return crate::transparent::translate(&file, namespace);
    }
    if serde_only {
        return crate::newtype::translate(&file, namespace);
    }
    if file
        .items
        .iter()
        .any(|i| matches!(i,syn::Item::Struct(s) if s.generics.const_params().next().is_some()))
    {
        return crate::bytebuf::translate(&file, namespace);
    }
    if file.items.iter().any(|i|matches!(i,syn::Item::Use(u) if quote::ToTokens::to_token_stream(u).to_string().replace(' ',"")=="usestd::collections::BTreeSet;")) {
        return crate::ordered::translate(&file,namespace);
    }
    let code = rust2blood::translate_module(&file, namespace)?;
    if !code.contains("pub fn ") {
        return Err("no library functions".into());
    }
    Ok(code)
}
pub fn run(
    root: &Path,
    selected: Option<(&str, &str)>,
    binding: Option<crate::chartable::Binding>,
) -> Result<String, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let config = Command::new("rustc")
        .args(["--print", "cfg", "-C", "opt-level=3"])
        .output()
        .map_err(|e| e.to_string())?;
    if !config.status.success() {
        return Err(String::from_utf8_lossy(&config.stderr).into_owned());
    }
    let target = crate::target::Target::parse(
        std::str::from_utf8(&config.stdout).map_err(|e| e.to_string())?,
    )?;
    let metadata = Command::new("cargo")
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"))
        .output()
        .map_err(|e| e.to_string())?;
    if !metadata.status.success() {
        return Err(String::from_utf8_lossy(&metadata.stderr).into_owned());
    }
    let value: Value = serde_json::from_slice(&metadata.stdout).map_err(|e| e.to_string())?;
    if Path::new(string(&value, "workspace_root")?)
        .canonicalize()
        .map_err(|e| e.to_string())?
        != root
    {
        return Err("expected workspace root".into());
    }
    let members = array(&value, "workspace_members")?;
    let mut packages = array(&value, "packages")?
        .iter()
        .filter(|p| members.contains(&p["id"]))
        .collect::<Vec<_>>();
    if packages.is_empty() || packages.len() != members.len() {
        return Err("incomplete workspace metadata".into());
    }
    if let Some(map) = &binding
        && !packages.iter().any(|p| p["name"] == map.package)
    {
        return Err("unknown character binding package".into());
    }
    packages.sort_by_key(|p| p["name"].as_str());
    let mut output = String::new();
    let mut namespaces = BTreeSet::new();
    for pkg in packages {
        let name = string(pkg, "name")?;
        let active = binding.as_ref().filter(|b| b.package == name);
        if let Some((selector, ns)) = selected {
            if name == selector {
                return translate(&root, pkg, ns, &target, active);
            }
            continue;
        }
        let ns = format!("codex_packages.p_{}", name.replace('-', "_"));
        if !ns.split('.').all(super::ident) || !namespaces.insert(ns.clone()) {
            return Err(format!("invalid or duplicate namespace {ns}"));
        }
        match translate(&root, pkg, &ns, &target, active) {
            Ok(code) => {
                eprintln!("candidate\t{name}\t{ns}");
                output.push_str(&code);
                output.push('\n');
            }
            Err(e) => eprintln!(
                "unsupported\t{name}\t{}",
                e.replace(['\r', '\n', '\t'], " ")
            ),
        }
    }
    if selected.is_some() {
        return Err("unknown package".into());
    }
    Ok(output)
}
