//! LM Studio owns request construction and readiness; the host supplies routed HTTP.
use super::{array, context_ids, inside, provider_services::check, string};
use crate::target::Target;
use serde_json::{Value, json};
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-lmstudio";
const HTTP: &str = "codex-http-client";
const LIB: &str = include_str!("lmstudio_lib.rs.in");
const CLIENT: &str = include_str!("lmstudio_client.rs.in");
const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const EXTERNAL: &[(&str, &str, bool, &[&str])] = &[
    (
        "rustls",
        "^0.23.46",
        false,
        &["aws_lc_rs", "std", "prefer-post-quantum"],
    ),
    ("serde_json", "^1.0.157", true, &["arbitrary_precision"]),
    ("tokio", "^1", true, &["rt"]),
    ("tracing", "^0.1.44", true, &["log"]),
    ("which", "^8.0", true, &[]),
];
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
        .map_err(|_| "unsupported LM Studio route pool request or timeout".into())
}

fn plain(d: &Value) -> bool {
    d["kind"].is_null() && d["rename"].is_null() && d["target"].is_null() && d["optional"] == false
}

pub fn bound(pkg: &Value, d: &Value) -> bool {
    pkg["name"] == PACKAGE
        && d["name"] == HTTP
        && plain(d)
        && d["uses_default_features"] == true
        && d["features"] == json!([])
        && d["req"] == "*"
        && d["source"].is_null()
        && d["path"].is_string()
}

fn dependencies(pkg: &Value) -> Result<&Path, String> {
    let entries = array(pkg, "dependencies")?;
    if entries.len() != EXTERNAL.len() + 1 {
        return Err("unexpected LM Studio dependencies".into());
    }
    for &(name, req, defaults, features) in EXTERNAL {
        if !entries.iter().any(|d| {
            d["name"] == name
                && plain(d)
                && d["source"] == REGISTRY
                && d["path"].is_null()
                && d["req"] == req
                && d["uses_default_features"] == defaults
                && d["features"] == json!(features)
        }) {
            return Err(format!("unsupported LM Studio dependency {name}"));
        }
    }
    let dep = entries
        .iter()
        .find(|d| bound(pkg, d))
        .ok_or("expected LM Studio HTTP factory")?;
    Ok(Path::new(string(dep, "path")?))
}

fn library<'a>(root: &Path, pkg: &'a Value) -> Result<&'a Path, String> {
    let dir = Path::new(string(pkg, "manifest_path")?)
        .parent()
        .ok_or("missing package directory")?;
    let targets = array(pkg, "targets")?;
    let mut libs = targets.iter().filter(|t| t["kind"] == json!(["lib"]));
    let Some(lib) = libs.next() else {
        return Err("expected a single library for LM Studio and HTTP".into());
    };
    if libs.next().is_some()
        || (pkg["name"] == PACKAGE && targets.len() != 1)
        || lib["name"] != string(pkg, "name")?.replace('-', "_")
        || inside(root, string(lib, "src_path")?)? != dir.join("src/lib.rs")
        || inside(root, string(pkg, "manifest_path")?)? != dir.join("Cargo.toml")
    {
        return Err("unexpected LM Studio or HTTP library target".into());
    }
    Ok(dir)
}

fn linux(target: &Target) -> Result<(), String> {
    if !target.dependency(
        r#"cfg(all(unix,not(windows),target_os="linux",target_env="gnu"))"#,
        "",
    )? {
        return Err("LM Studio requires GNU/Linux".into());
    }
    Ok(())
}

pub fn translate(
    root: &Path,
    ns: &str,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
) -> Result<String, String> {
    linux(target)?;
    let dir = library(root, pkg)?;
    let http = members
        .iter()
        .find(|p| p["name"] == HTTP)
        .ok_or("missing HTTP workspace library")?;
    let http_dir = library(root, http)?;
    if dependencies(pkg)? != http_dir {
        return Err("wrong LM Studio HTTP dependency path".into());
    }
    let read = |dir: &Path, name: &str| -> Result<String, String> {
        let path = dir.join("src").join(name);
        if inside(dir, path.to_str().ok_or("non-UTF8 LM Studio source")?)? != path {
            return Err("unexpected LM Studio source path".into());
        }
        fs::read_to_string(path).map_err(|e| e.to_string())
    };
    check(target, &read(dir, "lib.rs")?, LIB)?;
    check(target, &read(dir, "client.rs")?, CLIENT)?;
    let http = context_ids::parse(&read(http_dir, "lib.rs")?)?;
    context_ids::require(&http, HTTP_EXPORTS)
        .map_err(|_| "unsupported LM Studio HTTP interface")?;
    check_pool(&read(http_dir, "route_aware_client_pool.rs")?)?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("lmstudio.blood")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_linux_and_unchanged_provider_logic() {
        let cfg = "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"gnu\"";
        let target = Target::parse(cfg).unwrap();
        linux(&target).unwrap();
        for other in [cfg.replace("gnu", "musl"), cfg.replace("linux", "macos")] {
            assert!(linux(&Target::parse(&other).unwrap()).is_err());
        }
        for (src, token) in [
            (LIB, "tokio::spawn"),
            (LIB, "openai/gpt-oss-20b"),
            (CLIENT, "from_secs(5)"),
            (CLIENT, "/models"),
            (CLIENT, "max_output_tokens"),
            (CLIENT, "--yes"),
            (CLIENT, "which::which"),
        ] {
            check(&target, src, src).unwrap();
            assert!(
                check(&target, &src.replace(token, "changed"), src).is_err(),
                "{token}"
            );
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
        let mut deps = vec![
            json!({"name":HTTP,"req":"*","path":"/http","optional":false,"uses_default_features":true,"features":[]}),
        ];
        for &(name, req, defaults, features) in EXTERNAL {
            deps.push(json!({"name":name,"req":req,"source":REGISTRY,"optional":false,"uses_default_features":defaults,"features":features}));
        }
        let pkg = json!({"name":PACKAGE,"dependencies":deps});
        assert_eq!(dependencies(&pkg).unwrap(), Path::new("/http"));
        assert!(!bound(&json!({"name":"other"}), &deps[0]));
        for (index, key, value) in [
            (0, "rename", json!("other")),
            (0, "optional", json!(true)),
            (0, "features", json!(["other"])),
            (1, "uses_default_features", json!(true)),
            (2, "features", json!([])),
            (3, "kind", json!("build")),
            (4, "req", json!("^1")),
            (5, "source", Value::Null),
        ] {
            let mut changed = pkg.clone();
            changed["dependencies"][index][key] = value;
            assert!(dependencies(&changed).is_err(), "{key}");
        }
    }
}
