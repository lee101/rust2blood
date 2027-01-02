//! A package-specific native lowering can depend on data files as well as
//! Rust syntax. Pin the entire source tree in that case, including manifests,
//! nested modules, tests alongside them and embedded prompts. Never follow
//! links out of a package or run a program from its build environment.
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

fn manifest(data: &str) -> Result<BTreeMap<&str, &str>, String> {
    let mut map = BTreeMap::new();
    for line in data.lines() {
        let (digest, name) = line.split_once("  ").ok_or("malformed source pin")?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || !(name == "Cargo.toml" || name.starts_with("src/"))
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
            || map.insert(name, digest).is_some()
        {
            return Err(format!("invalid source pin for {name}"));
        }
    }
    if !map.contains_key("Cargo.toml")
        || (!map.contains_key("src/lib.rs") && !map.contains_key("src/main.rs"))
    {
        return Err("incomplete library source pin".into());
    }
    Ok(map)
}

pub(super) fn check(root: &Path, data: &str) -> Result<(), String> {
    let mut expected = manifest(data)?;
    let mut pending = vec![root.join("Cargo.toml"), root.join("src")];
    while let Some(path) = pending.pop() {
        let name = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or("invalid source path")?;
        let metadata = fs::symlink_metadata(&path).map_err(|e| format!("{name}: {e}"))?;
        if metadata.is_dir() && name != "Cargo.toml" {
            for item in fs::read_dir(&path).map_err(|e| format!("{name}: {e}"))? {
                pending.push(item.map_err(|e| format!("{name}: {e}"))?.path());
            }
            continue;
        }
        if !metadata.is_file() {
            return Err(format!("{name}: expected regular source file"));
        }
        let digest = expected
            .remove(name)
            .ok_or_else(|| format!("unexpected source: {name}"))?;
        let mut file = fs::File::open(&path).map_err(|e| format!("{name}: {e}"))?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).map_err(|e| format!("{name}: {e}"))?;
        if format!("{:x}", hash.finalize()) != digest {
            return Err(format!("source contract changed: {name}"));
        }
    }
    if let Some((name, _)) = expected.first_key_value() {
        return Err(format!("missing source: {name}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_include_nested_assets_and_forbid_drift() {
        let root = std::env::temp_dir().join(format!("r2b-source-pin-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("src/text")).unwrap();
        let files = ["Cargo.toml", "src/lib.rs", "src/text/prompt.md"];
        let mut data = String::new();
        for name in files {
            fs::write(root.join(name), name).unwrap();
            data.push_str(&format!("{:x}  {name}\n", Sha256::digest(name)));
        }
        check(&root, &data).unwrap();
        assert!(check(&root, &data.repeat(2)).is_err());
        assert!(check(&root, &data.replace("src/lib.rs", "src/../lib.rs")).is_err());
        let extra = root.join("src/text/extra");
        fs::write(&extra, "new").unwrap();
        assert!(check(&root, &data).unwrap_err().contains("unexpected"));
        fs::remove_file(extra).unwrap();
        let nested = root.join(files[2]);
        fs::write(&nested, "changed").unwrap();
        assert!(check(&root, &data).unwrap_err().contains("changed"));
        fs::remove_file(&nested).unwrap();
        assert!(check(&root, &data).unwrap_err().contains("missing"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(files[0]), &nested).unwrap();
            assert!(check(&root, &data).unwrap_err().contains("regular"));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
