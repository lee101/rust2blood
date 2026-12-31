//! Shared GNU/Linux host HTTP contracts for the local model providers.
use super::{array, context_ids, inside, provider_services::check, string};
use crate::target::Target;
use serde_json::{Value, json};
use std::{fs, path::Path};

const HTTP: &str = "codex-http-client";
const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
pub type Dependency = (&'static str, &'static str, bool, &'static [&'static str]);
const HTTP_EXPORTS: &str = "
    mod outbound_proxy;
    mod route_aware_client_pool;
    pub use crate::outbound_proxy::ClientRouteClass;
    pub use crate::outbound_proxy::HttpClientFactory;
    pub use crate::route_aware_client_pool::RouteAwareClientPool;
";
const POOL: &str = "
impl RouteAwareClientPool {
    pub fn with_connect_timeout(
        http_client_factory: HttpClientFactory,
        route_class: ClientRouteClass,
        connect_timeout: Duration,
    ) -> Self {
        Self::with_builder(
            http_client_factory,
            route_class,
            HttpClientBuilder::new().connect_timeout(connect_timeout),
        )
    }
    pub fn get<U>(&self, url: U) -> RequestBuilder where U: IntoUrl, {
        self.request(Method::GET, url)
    }
    pub fn post<U>(&self, url: U) -> RequestBuilder where U: IntoUrl, {
        self.request(Method::POST, url)
    }
}";

fn check_pool(source: &str) -> Result<(), String> {
    let mut pool = context_ids::parse(source)?;
    for item in &mut pool.items {
        if let syn::Item::Impl(block) = item {
            block.items.retain(|method| {
                matches!(method, syn::ImplItem::Fn(f) if matches!(
                    f.sig.ident.to_string().as_str(), "with_connect_timeout" | "get" | "post"
                ))
            });
        }
    }
    context_ids::require(&pool, POOL)
        .map_err(|_| "unsupported local model provider route pool request or timeout".into())
}

fn plain(d: &Value) -> bool {
    d["kind"].is_null() && d["rename"].is_null() && d["target"].is_null() && d["optional"] == false
}

pub fn bound(pkg: &Value, d: &Value) -> bool {
    matches!(
        pkg["name"].as_str(),
        Some(super::lmstudio::PACKAGE | super::ollama::PACKAGE)
    ) && d["name"] == HTTP
        && plain(d)
        && d["uses_default_features"] == true
        && d["features"] == json!([])
        && d["req"] == "*"
        && d["source"].is_null()
        && d["path"].is_string()
}

fn dependencies<'a>(pkg: &'a Value, external: &[Dependency]) -> Result<&'a Path, String> {
    let entries = array(pkg, "dependencies")?;
    if entries.len() != external.len() + 1 {
        return Err("unexpected local model provider dependencies".into());
    }
    for &(name, req, defaults, features) in external {
        if !entries.iter().any(|d| {
            d["name"] == name
                && plain(d)
                && d["source"] == REGISTRY
                && d["path"].is_null()
                && d["req"] == req
                && d["uses_default_features"] == defaults
                && d["features"] == json!(features)
        }) {
            return Err(format!(
                "unsupported local model provider dependency {name}"
            ));
        }
    }
    let dep = entries
        .iter()
        .find(|d| bound(pkg, d))
        .ok_or("expected local model provider HTTP factory")?;
    Ok(Path::new(string(dep, "path")?))
}

fn library<'a>(root: &Path, pkg: &'a Value) -> Result<&'a Path, String> {
    let dir = Path::new(string(pkg, "manifest_path")?)
        .parent()
        .ok_or("missing package directory")?;
    let targets = array(pkg, "targets")?;
    let mut libs = targets.iter().filter(|t| t["kind"] == json!(["lib"]));
    let Some(lib) = libs.next() else {
        return Err("expected a single library for local model provider and HTTP".into());
    };
    if libs.next().is_some()
        || (pkg["name"] != HTTP && targets.len() != 1)
        || lib["name"] != string(pkg, "name")?.replace('-', "_")
        || inside(root, string(lib, "src_path")?)? != dir.join("src/lib.rs")
        || inside(root, string(pkg, "manifest_path")?)? != dir.join("Cargo.toml")
    {
        return Err("unexpected local model provider or HTTP library target".into());
    }
    Ok(dir)
}

fn linux(target: &Target) -> Result<(), String> {
    if !target.dependency(
        r#"cfg(all(unix,not(windows),target_os="linux",target_env="gnu"))"#,
        "",
    )? {
        return Err("local model provider requires GNU/Linux".into());
    }
    Ok(())
}

pub fn verify(
    root: &Path,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
    external: &[Dependency],
    sources: &[(&str, &str)],
) -> Result<(), String> {
    linux(target)?;
    let dir = library(root, pkg)?;
    let http = members
        .iter()
        .find(|p| p["name"] == HTTP)
        .ok_or("missing HTTP workspace library")?;
    let http_dir = library(root, http)?;
    if dependencies(pkg, external)? != http_dir {
        return Err("wrong local model provider HTTP dependency path".into());
    }
    let read = |dir: &Path, name: &str| -> Result<String, String> {
        let path = dir.join("src").join(name);
        if inside(
            dir,
            path.to_str()
                .ok_or("non-UTF8 local model provider source")?,
        )? != path
        {
            return Err("unexpected local model provider source path".into());
        }
        fs::read_to_string(path).map_err(|e| e.to_string())
    };
    for &(name, expected) in sources {
        check(target, &read(dir, name)?, expected)
            .map_err(|e| format!("{} {name}: {e}", pkg["name"]))?;
    }
    let http = context_ids::parse(&read(http_dir, "lib.rs")?)?;
    context_ids::require(&http, HTTP_EXPORTS)
        .map_err(|_| "unsupported local provider HTTP interface")?;
    let pool = read(http_dir, "route_aware_client_pool.rs")?;
    check_pool(&pool)?;
    if pkg["name"] == super::ollama::PACKAGE {
        super::ollama::check_route(&http, &pool)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{lmstudio, ollama};
    use super::*;

    #[test]
    fn checks_platform_and_http_pool() {
        let cfg = "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"gnu\"";
        let target = Target::parse(cfg).unwrap();
        linux(&target).unwrap();
        for other in [cfg.replace("gnu", "musl"), cfg.replace("linux", "macos")] {
            assert!(linux(&Target::parse(&other).unwrap()).is_err());
        }
        let exports =
            context_ids::parse(&HTTP_EXPORTS.replace("HttpClientFactory", "Other")).unwrap();
        assert!(context_ids::require(&exports, HTTP_EXPORTS).is_err());
        check_pool(POOL).unwrap();
        assert!(check_pool(&POOL.replace(".connect_timeout(", ".timeout(")).is_err());
        assert!(check_pool(&POOL.replace("Method::POST", "Method::PUT")).is_err());
    }

    #[test]
    fn binds_only_the_expected_http_dependency_and_manifest() {
        check_manifest(lmstudio::PACKAGE, lmstudio::EXTERNAL);
        check_manifest(ollama::PACKAGE, ollama::EXTERNAL);
    }

    fn check_manifest(package: &str, external: &[Dependency]) {
        let mut deps = vec![
            json!({"name":HTTP,"req":"*","path":"/http","optional":false,"uses_default_features":true,"features":[]}),
        ];
        for &(name, req, defaults, features) in external {
            deps.push(json!({"name":name,"req":req,"source":REGISTRY,"optional":false,"uses_default_features":defaults,"features":features}));
        }
        let pkg = json!({"name":package,"dependencies":deps});
        assert_eq!(dependencies(&pkg, external).unwrap(), Path::new("/http"));
        assert!(!bound(&json!({"name":"other"}), &deps[0]));
        for (index, key, value) in [
            (0, "rename", json!("other")),
            (0, "optional", json!(true)),
            (0, "features", json!(["other"])),
            (1, "uses_default_features", json!(!external[0].2)),
            (2, "features", json!(["other"])),
            (3, "kind", json!("build")),
            (4, "req", json!("^1")),
            (5, "source", Value::Null),
        ] {
            let mut changed = pkg.clone();
            changed["dependencies"][index][key] = value;
            assert!(dependencies(&changed, external).is_err(), "{key}");
        }
    }
}
