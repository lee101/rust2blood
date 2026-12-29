# Blood bootstrap compiler

This independent, dependency-free Blood package implements a subset of
`rust2blood emit` and `rust2blood port`. It reads Rust source as text,
not through syn, rustc, Cargo, the Rust translator or a subprocess.

From this directory with Blood 0.0.24:

```sh
blood check
blood test
blood build -o /tmp/r2b
/tmp/r2b emit ../../codex-infinity/codex-rs/core/src/tools/handlers/list_dir.rs default_limit
/tmp/r2b port ROOT SELECTION.tsv my_namespace
```

Supply explicit function names. A selection is one relative .rs path,
a tab and one function name per line. Module order is sorted; function
order within a file follows the selection. Output goes to stdout only
after all entries succeed. Symlinks inside the input tree are rejected.

Use trusted, already validated 64-bit Rust sources. This is not a Rust
syntax checker or a general frontend. It selects top-level, single-expression
functions with ASCII names, bool, usize, u64 and borrowed string types.
It lowers integer constants, multiplication, selected comparisons,
boolean OR, if/else, string lengths, saturating operations and div_ceil.
It does not evaluate cfg attributes, resolve imports, expand macros or
support Cargo builds. Check the output with Blood and compare against
the reference compiler before adopting new input shapes.

The initial corpus is the 30 functions in Codex Infinity Blood's
generated.blood. Its four truncate.rs helpers are generated separately
by the string library pipeline, not by this compiler.
