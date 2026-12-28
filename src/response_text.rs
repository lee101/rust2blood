//! Generate the label dispatcher and decoding tables at translation time.
use encoding_rs::Encoding;
use std::collections::BTreeMap;
use std::fmt::Write;

// Labels from encoding_rs 0.8.35 src/test_labels_names.rs (CC0).
const LABELS: &str = include_str!("response_labels.txt");

#[path = "response_multibyte.rs"]
mod multibyte;

pub(super) fn emit(package: &str) -> Result<String, String> {
    let mut aliases = BTreeMap::new();
    let mut tables = BTreeMap::new();
    for label in LABELS.split_ascii_whitespace() {
        let enc = Encoding::for_label(label.as_bytes()).ok_or("unknown charset label")?;
        let name = enc.name();
        // The decoder checks the common UTF-8 spelling before alias lookup.
        if label != "utf-8" {
            aliases.entry(name).or_insert_with(Vec::new).push(label);
        }
        if enc.is_single_byte() && !tables.contains_key(name) {
            let mut table = String::with_capacity(512);
            for byte in 128..=255 {
                let bytes = [byte];
                let (decoded, _) = enc.decode_without_bom_handling(&bytes);
                let units = decoded.encode_utf16().collect::<Vec<_>>();
                let [unit] = units.as_slice() else {
                    return Err(format!("unsupported single-byte mapping for {name}"));
                };
                write!(table, "{unit:04x}").unwrap();
            }
            tables.insert(name, table);
        }
    }
    let mut labels = String::new();
    for (name, group) in aliases {
        let cond = group
            .iter()
            .map(|s| format!("key == {s:?}"))
            .collect::<Vec<_>>()
            .join(" || ");
        writeln!(labels, "    if {cond} {{ return {name:?} }}").unwrap();
    }
    let mut lookup = String::new();
    for (name, bytes) in tables {
        writeln!(lookup, "    if name == {name:?} {{ return {bytes:?} }}").unwrap();
    }
    Ok(include_str!("response_text.blood")
        .replace("@LABELS@", &labels)
        .replace("@TABLES@", &lookup)
        .replace("@HTTP@", package)
        .replace("@MULTIBYTE@", &multibyte::emit()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_inventory_is_complete_and_unique() {
        let labels = LABELS
            .split_ascii_whitespace()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(labels.len(), 228);
        let code = emit("client").unwrap();
        assert_eq!(code.matches("key == ").count(), labels.len());
        assert!(!code.contains("@TABLES@"));
    }

    #[test]
    fn compare_blood_text_to_locked_decoder() {
        if std::env::var_os("R2B_BLOOD_TEST").is_none() {
            return;
        }
        use std::{fs, process::Command};
        let dir = std::env::temp_dir().join(format!("r2b-charset-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("package.blood"),
            r#"Package { name: "fixture", version: "0.1.0", entry: "fixture.main" }"#,
        )
        .unwrap();
        let code = emit("fixture").unwrap();
        let (decoder, _) = code.split_once("pub fn ByteStream.text").unwrap();
        let mut fixture =
            format!("namespace fixture\npriv enum ReadError {{ UnsupportedCharset }}\n{decoder}");
        fixture.push_str(
            r#"
priv fn decoded(label: str, hex: str) -> str fails { std.Malformed, ReadError } {
    let data = std.bytes.Bytes.new()
    let _ = data.push_hex_decoded(hex)?
    let value = decode_text(move data,.Some("text/plain; charset=$label"))?
    std.enc.hex_str(std.bytes.of_str(value))
}
pub fn main() -> u8 needs { std.sys.Stdio, std.sys.Env } fails { std.sys.IoError } {
    let args = std.os.args()
    let data = std.sys.Stdio.read_all_bytes(1048576)?
    let text = decode_text(move data,.Some("text/plain; charset=${args[0]}")) catch { _ => { return 1 } }
    std.sys.Stdio.write_out(text)?
    0
}
test "charset labels and decoded bytes" {
"#,
        );
        let mut seen = std::collections::BTreeSet::new();
        let bytes = (0..=255u8).collect::<Vec<_>>();
        let hex = |data: &[u8]| data.iter().map(|b| format!("{b:02x}")).collect::<String>();
        for label in LABELS.split_ascii_whitespace() {
            let enc = Encoding::for_label(label.as_bytes()).unwrap();
            let name = enc.name();
            writeln!(fixture, "    assert encoding({label:?}) == {name:?}").unwrap();
            if seen.insert(name) {
                let (expected, _, _) = enc.decode(&bytes);
                writeln!(
                    fixture,
                    "    assert decoded({label:?},\"{}\")? == \"{}\"",
                    hex(&bytes),
                    hex(expected.as_bytes())
                )
                .unwrap();
            }
        }
        fixture.push_str("}\n");
        fs::write(dir.join("main.blood"), fixture).unwrap();
        let result = Command::new("blood")
            .arg("test")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        multibyte::compare(&dir);
        fs::remove_dir_all(dir).unwrap();
    }
}
