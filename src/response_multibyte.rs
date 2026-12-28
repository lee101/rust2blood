use encoding_rs::{BIG5, EUC_JP, EUC_KR, Encoding, GB18030, SHIFT_JIS};
use std::fmt::Write;

// Three printable six-bit digits give constant-time lookup, including Big5
// supplementary characters. Zero denotes a hole; 1..4 are Big5 expansions.
fn pack(out: &mut String, n: u32) -> Result<(), String> {
    if n >= 1 << 18 {
        return Err("response character exceeds 18-bit table".into());
    }
    for shift in [12, 6, 0] {
        out.push(char::from(48 + ((n >> shift) & 63) as u8));
    }
    Ok(())
}

fn mapping(enc: &'static Encoding, input: &[u8]) -> Result<u32, String> {
    let Some(text) = enc.decode_without_bom_handling_and_without_replacement(input) else {
        return Ok(0);
    };
    match text.as_ref() {
        "Ê\u{304}" => Ok(1),
        "Ê\u{30c}" => Ok(2),
        "ê\u{304}" => Ok(3),
        "ê\u{30c}" => Ok(4),
        _ => {
            let mut chars = text.chars();
            let Some(c) = chars.next() else {
                return Err("empty character mapping".into());
            };
            if chars.next().is_some() || (c as u32) < 5 {
                return Err(format!("unexpected {} mapping: {input:?}", enc.name()));
            }
            Ok(c as u32)
        }
    }
}

fn gb_ranges() -> Result<String, String> {
    let mut ranges = String::new();
    let mut previous = 0;
    for p in 0..=39419u32 {
        let bytes = [
            129 + (p / 12600) as u8,
            48 + (p / 1260 % 10) as u8,
            129 + (p / 10 % 126) as u8,
            48 + (p % 10) as u8,
        ];
        let scalar = mapping(GB18030, &bytes)?;
        if p == 0 || scalar != previous + 1 {
            pack(&mut ranges, p)?;
            pack(&mut ranges, scalar)?;
        }
        previous = scalar;
    }
    Ok(ranges)
}

pub(super) fn emit() -> Result<String, String> {
    let mut rows = String::new();
    for enc in [BIG5, EUC_KR, GB18030, SHIFT_JIS, EUC_JP] {
        let mut table = String::new();
        if enc == EUC_JP {
            for plane in [false, true] {
                for a in 161..=254 {
                    for b in 161..=254 {
                        let scalar = if plane {
                            mapping(enc, &[143, a, b])?
                        } else {
                            mapping(enc, &[a, b])?
                        };
                        pack(&mut table, scalar)?;
                    }
                }
            }
        } else {
            for a in 129..=254 {
                if enc == SHIFT_JIS && ((160..224).contains(&a) || a > 252) {
                    continue;
                }
                for b in 64..=254 {
                    pack(&mut table, mapping(enc, &[a, b])?)?;
                }
            }
        }
        writeln!(
            rows,
            "    if name == {:?} {{ return r#\"{table}\"# }}",
            enc.name()
        )
        .unwrap();
    }
    Ok(include_str!("response_multibyte.blood")
        .replace("@GB_RANGES@", &gb_ranges()?)
        .replace("@ROWS@", &rows))
}

#[cfg(test)]
pub(super) fn compare(dir: &std::path::Path) {
    use encoding_rs::{GBK, ISO_2022_JP};
    use std::{fs, process::Command};
    let exe = dir.join("compare");
    assert!(
        Command::new("blood")
            .current_dir(dir)
            .args(["build", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let input = dir.join("input");
    for enc in [BIG5, EUC_KR, GBK, GB18030, SHIFT_JIS, EUC_JP, ISO_2022_JP] {
        let mut corpus = Vec::new();
        // Exercise resynchronization without the NUL separators in the pair sweep.
        let mut seed = 42u32;
        for _ in 0..65536 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            corpus.push((seed >> 24) as u8);
        }
        if enc == ISO_2022_JP {
            corpus.extend(b"\x1b(J\\~\x1b(I!_\x1b(B\x1b(B\x1b$B\x21\x1b(B");
        }
        for a in 0..=255 {
            for b in 0..=255 {
                corpus.extend([a, b, 0]);
                if enc == EUC_JP {
                    corpus.extend([143, a, b, 0]);
                } else if enc == ISO_2022_JP {
                    corpus.extend([27, 36, 66, a, b, 27, 40, 66, 0]);
                }
            }
        }
        if enc == GBK || enc == GB18030 {
            for p in (0..=39420).chain([188999, 189000, 1237575, 1237576]) {
                corpus.extend([
                    129 + (p / 12600) as u8,
                    48 + (p / 1260 % 10) as u8,
                    129 + (p / 10 % 126) as u8,
                    48 + (p % 10) as u8,
                ]);
            }
            corpus.extend([129, 48, 32, 129, 48, 129, 33, 129, 48, 129]);
        }
        fs::write(&input, &corpus).unwrap();
        let result = Command::new(&exe)
            .arg(enc.name())
            .stdin(fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}: {}",
            enc.name(),
            String::from_utf8_lossy(&result.stderr)
        );
        let (expected, _, _) = enc.decode(&corpus);
        let actual = std::str::from_utf8(&result.stdout).unwrap();
        if actual != expected {
            let i = actual
                .chars()
                .zip(expected.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let sample = |s: &str| {
                s.chars()
                    .skip(i.saturating_sub(8))
                    .take(20)
                    .collect::<String>()
            };
            panic!(
                "{} at {i}: {:?} != {:?}",
                enc.name(),
                sample(actual),
                sample(&expected)
            );
        }
    }
}
