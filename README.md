# rust2blood

A small Rust-to-[Blood](https://github.com/anomalyco/blood) source compiler for incremental ports. It parses files with `syn`, selects top-level functions, inlines supported constants, and emits Blood source. The Blood compiler checks ownership and types and produces the native binary.

## Codex protocol on Linux

```sh
rust2blood libraries "$CODEX_RS" codex-protocol >protocol.json
```

This emits the compiled graph's sources in dependency order, including
typed request, response and event codecs, configuration, model metadata,
usage, approvals, path and sandbox policies, and shell-output decoding.
The [native lowering](src/protocol/) links the actual workspace packages
for paths, headers, images, cached strings and other shared types. It does
not run Rust or a JSON conversion process at runtime. A `// blood unit:`
comment marks a file boundary for consumers that want to split a single
namespace back into its constituent Blood files.

The [source pin](src/protocol/sources.sha256) covers Cargo.toml and every
file under src, including the embedded base prompt. A changed, missing,
additional or symlinked source fails the package contract. Revalidate the
port against upstream before updating pins; Cargo feature and linked-path
checks still apply separately. See the [companion project](https://github.com/lee101/codex-infinity-blood)
for the Rust/Blood wire and behavior comparisons. These are tested
contracts, not a general translator for arbitrary serde or Tokio code.

## Feature flags on Linux

`rust2blood libraries "$CODEX_RS" codex-features` emits the [feature catalog,
typed settings and resolution logic](src/features/). It targets the Linux
default build without a bundled Statsig client key. Membership uses a
five-word bitset; independent tables preserve the Rust declaration and
catalog orders. Check the companion project's `make features-parity`
before changing the pin or its derived indices.

## Provider configuration on Linux

`rust2blood libraries "$CODEX_RS" codex-model-provider-info` links
[provider settings](src/model_provider_info/) to the native client, HTTP
headers, protocol and redacted strings. The source pin includes the
inherited Cargo package version used in request headers. The companion
project's `make provider-info-parity` checks both implementations under
isolated environments, without issuing network requests.

## Codex HTTP client on Linux

```sh
rust2blood libraries "$CODEX_RS" codex-http-client >libraries.json
rust2blood http-library "$CODEX_RS" codex_http_client >modules.json
rust2blood build "$CODEX_RS" codex-http-client ./ca-check --bin custom_ca_probe
./ca-check
```

`libraries` returns the root API and its component namespaces in dependency
graph format. `http-library` returns the separate units, including the probe.
The full workspace command also verifies the Cargo binary target. These
commands check the Linux library exports, dependency features, CA builders,
probe and transport contracts in addition to the per-module checks. Other
targets are not certified. This is a source-specific translation, not general
support for arbitrary reqwest clients.

Blood's `http.Client` and `tls` replace the process-global Rust runtime.
The probe build uses the Blood 0.0.24 lockfile and grants in
[`runtime/http`](runtime/http/). `transport.ReqwestTransport` is a Blood
type, not an FFI handle. Provide `transport.SingleHop` over an unwrapped
`http.Client` for direct requests or implement `transport.Driver` to bind
platform routing. The latter must issue exactly one hop, with no hidden
redirects or retries. Close streams even after an early return.

The probe supports direct HTTP, TLS 1.3 and HTTPS via an explicit HTTP
CONNECT proxy. Run `make http-probe-parity live_transport` in
codex-infinity-blood to exercise hermetic certificates, revocation and
loopback sockets. Blood's TLS implementation is pre-alpha and unaudited;
keep the existing production transport for real credentials.

## Provider, retry and server-sent events

`rust2blood libraries "$CODEX_RS" codex-client` checks all five active
Rust modules and emits `codex-http-client` before `codex-client`. HTTP
re-exports, including the `CodexHttpClient` and `CodexRequestBuilder`
aliases, point at the same library types. Use the HTTP namespaces directly
from Blood. No second HTTP stack or Rust async runtime is linked.

Use `execute_with_retry` to rebuild the request and record telemetry on each
attempt. Use `SseStream.open` for live HTTP streams; it joins split UTF-8,
enforces an idle timeout per **complete event**, and propagates revocation.
`SseStream.forward` respects sink backpressure and closes on cancellation.
`make client-parity client_consumer` in codex-infinity-blood compares Rust
decisions and exercises both transport callbacks and a real loopback server.

## WebSocket client on Linux

`rust2blood libraries "$CODEX_RS" codex-websocket-client` links the same
HTTP factory, policy leases and cookie store into a native Blood WebSocket
client. It checks the active Rust modules and Cargo features, not just the
public signatures. The generated library uses the locked Blood HTTP
framing engine, poller and TLS 1.3 sessions. It does not link Tungstenite
or Tokio. The TLS caveat above also applies to this client.

Use `WebSocketConnector.connect` with an explicit host lookup and proxy
resolver. `connect_loopback_direct` filters the DNS answers before dialing.
Each call to `send` or `next` is guarded by the acquired permit, including
while blocked. The caller owns one connection rather than a pair of Rust
split futures. Call `close` to send a normal close, or `abort` to release
the socket and permit without further writes.

Run `make websocket-parity` in codex-infinity-blood to exercise the Rust and
Blood clients against the same local frame, TLS, proxy and revocation peers.

## Linux processes, pipes and PTYs

`rust2blood libraries "$CODEX_RS" codex-utils-pty` checks the command,
child, reaper, descriptor, session, helper and process-group modules
against the active Rust target. The library uses a narrow set of glibc
symbols listed in `src/pty_symbols.json`; applications installing the
Linux service must explicitly grant FFI. It needs little-endian x86-64
or AArch64 GNU/Linux, glibc 2.36+ and Linux 5.11+ for CLOSE_RANGE_CLOEXEC.

The parent prepares byte strings, pointer arrays, file descriptors and
executable candidates before calling `_Fork`. The child branch has a zero
heap-allocation budget and reports setup errors on a close-on-exec pipe.
The optional early-dispatch helper requires registration at entry. Blood
uses linear child ownership, scoped channel workers and explicit cleanup
instead of Tokio's background task handles and drop hooks. Run
`make pty-parity` in codex-infinity-blood for Linux launch comparisons.

## WebRTC control

`rust2blood libraries "$CODEX_RS" codex-realtime-webrtc` checks the Linux
client, control messages, frame reader, exit phases, ALSA lookup, session
driver and cross-terminal call ownership. Blood uses a scoped worker,
linear ownership and explicit cancellation rather than Tokio. The port
requires the installed same-build voice helper for actual media; it
translates the controller, not the separate `codex-voice-host` package.
`make voice-parity` in codex-infinity-blood exercises the bindings against
the original Rust integration-test peer without opening audio devices.

## Plugin host

`rust2blood build "$CODEX_RS" codex-plugin-host ./plugin-helper --no-tls`
checks the Rust packet types, framing configuration, process manager and
test helper before linking the Linux Blood binary. The lib links the same
process and terminal packages as the rest of the workspace. Its linear
handle uses a caller-driven poll loop rather than Tokio streams. The host
does not implement V8 or confer isolation on a helper. The integration
suite in codex-infinity-blood runs the same host against the Rust and
Blood helper executables (`make plugin-host-parity`).

## Linux bubblewrap launcher

```sh
rust2blood build "$CODEX_RS" codex-bwrap ./bwrap --release --no-tls
./bwrap --version
```

This translates the Rust argument adapter, not the C isolation mechanism.
It accepts the pinned 64-bit Linux build and checks both Rust entry points
and every vendored C/header digest without executing Cargo's build script.
It rejects disabled and alternate-source builds. Blood's native linker
compiles the verified private copies with libcap. This requires
`/usr/bin/sha256sum` and libcap development headers. The upstream C source
retains its LGPL-2.0-or-later license (see the Codex vendor directory).
Use `make bwrap-parity` in codex-infinity-blood to exercise byte arguments,
the NULL sentinel, exit statuses and non-executing CLI probes.

## Fuzzy file search on Linux

```sh
rust2blood build "$CODEX_RS" codex-file-search ./search --release --no-tls
./search --json --compute-indices -C "$CODEX_RS" -l 8 'protocol'
```

The library and binary contracts check the walker, snapshot ranking,
CLI source and pinned Nucleo revision. The Blood implementation uses
its own rolling-row matcher, bounded top-K selection and a scoped search
worker. `search_chars.blood` is generated from public normalization
results by `tools/fuzzy` in codex-infinity-blood (see `make file-search-parity`
there). Parallel walks can disagree on equally ranked ties. The port
limits ignore files to regular UTF-8 files up to 8 MiB and brace expansion
to 1024 non-nested alternatives; it does not process Git config includes.

## Native filesystem libraries

`rust2blood libraries "$CODEX_RS" codex-file-watcher codex-windows-sandbox-test-support`
checks the notifier's Linux implementation and the sandbox helper's Windows
implementation. The latter is **not** accepted merely because Rust removes
its contents with `cfg(windows)` on Linux. Its Windows source and staging
module are also checked and the portable implementation runs on Linux.

The watcher uses Blood's Linux filesystem notification API. It drains
events while receiving or changing registrations instead of spawning a
Tokio background task. Close registrations, receivers and subscribers
explicitly. In codex-infinity-blood, run `make filesystem_consumer` to
check real notifications, a cross-process lock, and staged replacements.
This is not a test of Windows sandbox execution.

## Provider, connector and response libraries

`rust2blood libraries ../codex-infinity/codex-rs codex-utils-oss codex-connectors-extension`
emits two Blood packages as JSON. Their production Rust sources are checked
against token contracts, including the plugin config parser and provider
constants. Changes to those contracts require reviewing the lowering.

The caller supplies the resolved environment path and a `PluginFiles` layer
for plugin reads, or a `ProviderSetup` layer for provider I/O. The generated
packages handle parsing, ordering, model defaults and setup errors. They do
not implement the underlying HTTP, filesystem or model clients.

`rust2blood libraries ../codex-infinity/codex-rs codex-response-debug-context`
generates response diagnostics with the same typed header bindings as the
HTTP library. Error projections preserve the fields used by diagnostics,
not raw HTTP response bodies. The compiler checks the upstream API and
transport error variants before emitting the projection.

## Linux OTEL trace bridge

`rust2blood libraries ../codex-infinity/codex-rs codex-otel-trace-websocket`
checks the upstream module and its Cargo dependency declarations before
emitting a Blood HTTP/1 and WebSocket bridge. It uses Blood sockets and a
single nonblocking worker thread rather than linking Axum or Tokio. Both
listeners are restricted to IPv4 loopback, even though Rust accepts other
listen addresses. The binding does not translate arbitrary Axum routers.
Run `make trace-bridge-parity` in codex-infinity-blood for live comparisons.

## Message history on 64-bit macOS and GNU/Linux

`rust2blood libraries /path/to/codex-rs codex-message-history` checks the
two production modules and the config declarations for history persistence
and byte limits. The generated library uses Blood file descriptors, native
advisory locks and positioned reads. It projects only those config types,
not the rest of codex-config. Supply `std.os.Libc`, filesystem and clock
services and run the blocking calls on a worker when used from an async app.
The Rust metadata pair maps to `HistoryMetadata { log_id, count }`.

## GNU/Linux keyring store

`rust2blood libraries /path/to/codex-rs codex-keyring-store` checks the
active Rust modules and both keyring feature declarations. The Blood library
implements entry lifetime, missing-entry handling, headless Secret Service
lookup, error redaction and typed Linux cause classification. The application
must supply `KeyringApi` for OS operations; no storage fallback is installed.
Ambiguity carries a count, not native credential objects. The separate
account-keyed mock is for tests only. Run `cargo test keyring::` for the
contract guards and `make keyring-parity` in codex-infinity-blood for the
isolated Rust and Blood consumers.

## Linux plugin models

`rust2blood libraries /path/to/codex-rs codex-plugin` emits the plugin
library and six transitive or direct dependencies. The backend checks the
active Rust implementation, dependency identities and relevant hook declarations
before lowering load outcomes, manifest mapping, environment resource binding
and bundled hook predicates. It uses strings for connector IDs and event names,
JSON for opaque hook payloads and a projection of the MCP handler fields the
predicates read. This does not translate codex-config or codex-protocol, or
execute hooks. Run `cargo test plugin::` for the source and dependency guards.

## GNU/Linux Ollama

`rust2blood libraries ../codex-infinity/codex-rs codex-ollama` checks the
six production modules, dependencies and route-pool API, including legacy
custom CA fallback. The Blood client owns probing, version gates, model
selection, incremental NDJSON decoding and progress reporting. It shares the
SemVer parser with the plugin utilities and the compiler's HTTP contract
checks with LM Studio. Bind the application's Other-route pool through
`HttpTransport`; the host still owns routing, proxies, TLS and stream I/O.
This is not a translation of codex-http-client. See `make ollama-parity`
in codex-infinity-blood for a standalone loopback consumer.

## GNU/Linux LM Studio

`rust2blood libraries ../codex-infinity/codex-rs codex-lmstudio` checks both
production modules, the Cargo dependencies and the HTTP pool entry points.
The generated client owns the readiness sequence, model list parsing, JSON
load requests and `lms` child processes. Supply an `HttpTransport` layer
backed by the application's Other-route pool. Use the five-second timeout
only for connecting, not for the response. The layer must schedule submitted
requests in the background; it owns the HTTP policy, TLS and job lifetime.
See `make lmstudio-parity` in codex-infinity-blood for a loopback consumer.

## Linux user input

`rust2blood libraries ../codex-infinity/codex-rs codex-user-input` emits
the attachment and message library with its path URI and image dependencies.
The translator checks the selected Rust implementation, dependency metadata,
protocol declarations and filesystem interface before applying the binding.
It does not translate the whole protocol or filesystem crate. The caller
supplies an authorized stream through `EnvironmentAccess`; this is a pull
interface, not a Tokio runtime. Run `make user-input-parity` in
codex-infinity-blood to compare client snapshots and messages against Rust.

## Linux Git-root discovery

`rust2blood libraries ../codex-infinity/codex-rs codex-utils-git-discovery`
emits discovery and its absolute-path dependency. The compiler checks
the active discovery module, dependency metadata and the two functions
behind the `get_git_repo_root` re-export. This does not translate the
rest of `codex-git-utils`.

The Blood implementation shares up to eight live probes per instance.
It uses `std.sys.Process` and a fixed `/bin/sh` worker for filesystem tests,
with the path passed as a separate argument. No Git executable is needed.
Waiters use cancellable task sleeps instead of Tokio notifications. After
all waiters cancel, the next lookup reaps finished workers before reuse;
closing the final handle aborts outstanding children. Run
`make git-discovery-parity` in codex-infinity-blood for differential tests.

## Linux user verification

`rust2blood libraries ../codex-infinity/codex-rs codex-user-verification`
checks the six active modules and dependency metadata before emitting the
Linux provider. It checks shared cancellation before reporting that native
verification is unavailable. Other targets are rejected, not silently
mapped to this provider. The public-key constructor needs `std.sys.Process`
and `/usr/bin/openssl` (OpenSSL 3) for P-256 point validation and expansion.
It does not handle private keys or implement signing.

## Agent graph storage

`rust2blood libraries ../codex-infinity/codex-rs codex-agent-graph-store`
emits the four graph operations as an `AgentGraphStore` service and a
`SqliteGraph` layer. The compiler checks the production store sources,
the protocol thread ID, and the state runtime's edge schema, status and
queries. The remaining protocol and state packages are not translated by
this binding.

On Unix, pass the absolute path of an existing migrated state database to
`LocalAgentGraphStore.new`. The layer needs `std.sys.Process` and uses
`/usr/bin/sqlite3` with safe mode, no shell and a five-second busy timeout.
This is a blocking, per-statement driver rather than Rust's async SQLx
pool. Run `make agent-graph-parity` in codex-infinity-blood to compare
against the original graph store and state queries.

## Terminal Mermaid

`rust2blood libraries ../codex-infinity/codex-rs codex-mermaid` checks
all eight production modules against the reviewed Rust syntax and the
Cargo dependency declaration. It emits a standalone Blood library, not a
Rust renderer binding. At translation time the compiler derives scalar
width ranges and ligature flags from unicode-width 0.2.1, matching the
reference lockfile. Review the width tables and run `make mermaid-parity`
in codex-infinity-blood before changing that version.

## Prompt images

`rust2blood libraries ../codex-infinity/codex-rs codex-utils-image`
checks the Rust library, error and sanitizer source contracts, the codec
dependency declarations and the translated cache backend. The generated
package needs Blood's `image` package (tested at v0.0.24) and the emitted
`codex_utils_cache`. Pass a mutable `ImageCache` to cached loads and close
it when done; the port does not reproduce the process-global Rust cache.

Run `make image-parity` in codex-infinity-blood to compare with Rust.
Re-encoding, resampling and color management are codec-dependent. The
port handles RGB matrix profiles, not arbitrary ICC lookup tables.

## WebSocket upgrade policy

`rust2blood libraries ../codex-infinity/codex-rs codex-websocket-auth`
emits the Linux/macOS policy and its absolute-path dependency. The binding
checks Cargo dependency sources and features and compares the production
syntax tree with the reviewed contract. The default clock skew and minimum
secret length come from Rust integer literals. Other policy changes require
review; this is not a general translation of clap, serde or jsonwebtoken.

The caller supplies parsed arguments, the first Authorization header and
the socket's loopback classification. Blood provides filesystem, environment,
clock and cryptographic operations. The companion project's
`make websocket-auth-parity` compares decisions with the Rust crate on Linux.

## Try it

Use Rust 1.99 or newer on a 64-bit host. The companion CLI targets Blood 0.0.24.

```sh
cargo test --locked
cargo install --locked --path .
echo 'pub fn bytes(n: usize) -> usize { n.saturating_mul(4) }' > example.rs
rust2blood emit example.rs
```

```rust
pub fn bytes(v_n: u64) -> u64 {
    std.u64.saturating_mul(v_n, 4)
}
```

## Port a workspace incrementally

For bounded outcome keys, the module compiler lowers
`s.chars().filter(|c| c.is_alphabetic()).take(n).flat_map(char::to_lowercase).collect::<String>()`.
The limit counts accepted input scalars rather than output characters.
Use `rust2blood module FILE NS --unicode-17` with Blood 0.0.24 to match
Rust 1.99's Unicode 17 alphabetic set instead of the Blood Unicode 18
default for this chain. This option is not general Unicode version emulation.

```sh
rust2blood audit ../codex-infinity/codex-rs > audit.tsv
rust2blood emit ../codex-infinity/codex-rs/utils/string/src/truncate.rs approx_token_count
rust2blood port ../codex-infinity/codex-rs ../codex-infinity-blood/port.tsv codex_infinity_blood > /tmp/port.blood
```

The audit reports path, function name and outcome, separated by tabs. It walks regular Rust files, skips symlinks and common build/vendor directories, and counts file-level free functions only. A candidate still needs Blood checks and behavioral tests. The audit includes test sources and does not evaluate Cargo features or expand macros.

Each manifest row contains a relative Rust file path, a tab and one function name. The compiler maps path separators and hyphens to underscores in module names and rejects collisions. It checks the whole selection before printing. Without a selection, `emit` rejects unsupported top-level items. Use a temporary output file before replacing tracked sources.

## Scope and limitations

- Supported inputs include 64-bit `usize` and `u64`, booleans, borrowed strings, tuples, immutable bindings, simple constants, tail expressions, if/else, comparison and arithmetic, string length, saturating arithmetic and unsigned ceiling division.
- The translator assumes valid, trusted 64-bit Rust. It does not run rustc type or borrow checking. It treats casts between the two supported unsigned types as identity. Avoid casts from other types, unchecked overflow, division by zero, custom methods and conditional compilation. Blood arithmetic may trap where optimized Rust wraps.
- No general support for traits, async, generics, user-defined types, cross-module resolution, macros or FFI. Unknown syntax or a missing symbol can stop a port. Review generated output and compare to Rust before relying on it.
- Blood is pre-alpha. Pin its version and check each module with `blood check`, `blood test` and `blood build`.

The companion project **codex-infinity-blood** contains an example manifest, a native CLI and differential tests. Both projects use Apache-2.0. Output derived from other projects remains subject to their licenses.

## Whole modules and migration reports

Generated string trims scan only the requested edges, stopping at the
first non-whitespace scalar on each side. They use Unicode whitespace,
not Blood's ASCII-only default trim. For example, `s.trim().is_empty()`
on a known string borrows the resulting range without allocating a string.
An owned result still copies the retained bytes.

`rust2blood module FILE.rs NAMESPACE` translates a restricted synchronous Rust module, including named structs, inherent methods, selected string operations, ranges, Option patterns and formatting. The emitter rejects unsupported declarations and excludes conventional cfg(test) test modules. Validate each output with Blood and compare behavior against Rust. This is a syntax-based compiler without Rust type inference, macro expansion or Cargo feature resolution.

The following commands use tracked Rust files under ROOT.

- `inventory ROOT` counts syntax including methods, nested items and test code.
- `modules ROOT` writes whole-file function candidates to stdout and per-file diagnostics to stderr. Each unsupported file reports its first blocker.
- `shapes ROOT` writes standalone structural declarations to stdout and skipped names to stderr. These declarations do not provide ABI compatibility, derives, method bodies or serialization.

The companion project's `make coverage` checks modules and shapes in separate temporary Blood packages.

For a broader scan, `rust2blood functions ROOT` isolates each file-level free function, emits candidates in unique namespaces and writes a TSV report to stderr. On unresolved names it follows referenced functions and constants in the same file. Use `rust2blood slice FILE NS FUNCTION...` to select these dependencies explicitly. Types and external imports still require separate migration. The older `audit` command uses the narrower manifest translator.

`rust2blood probes ROOT` emits Rust source for the same function selections. Compiling and running this program on **trusted inputs only** produces Blood tests with Rust reference outputs. The companion `make differential` command verifies that the two namespace sets agree before running them. This samples a small set of arguments per signature. Results do not establish general equivalence, production reachability or coverage of a containing crate.

The module compiler accepts `String::from` for string literals and expressions
it recognizes as text, including borrowed `&str` parameters. It clones
borrowed text so later changes leave the source intact. It rejects unknown
conversions, including numeric inputs and byte literals.

### Codex patch grammar

```sh
rust2blood patch-parser ../codex-infinity/codex-rs/apply-patch/src codex_infinity_blood.patch_parser
```

This pass specializes the Codex parser and streaming state machine. It checks
the executable syntax of both Rust modules against the supported revision,
reads their marker strings and strictness setting, and emits a Blood parser
for complete patches and incremental UTF-8 deltas. The caller reads completed
lines through `Parser.hunks` after each push. Errors carry a line number.
Path resolution, writes and the Rust error message text are outside this pass.
Unrecognized grammar changes stop generation.

### JSON field projections

`rust2blood projection FILE NAMESPACE TYPE FIELD...` emits a Blood decoder for named scalar fields, including selected Option fields, Serde rename and scalar defaults. For a named enum payload, use `Enum::Variant` as TYPE. The caller must check the wire discriminator before decoding a variant. Only selected fields are decoded. This does not reproduce a complete Serde implementation.

### Character iterator bindings

`rust2blood module FILE NS --char-binding NAME` leaves the selected Rust character function external. Supply a Blood implementation with the same name taking a u32 scalar and returning Vec<u32> in that namespace. The companion fuzzy matcher uses this path with an exhaustive lookup table generated from Rust. Binding mode requires a separate comparison of the external function. A successful translation alone does not validate its behavior.

`rust2blood resources ROOT FILE NS` embeds UTF-8 string constants initialized with literal `include_str!` paths. Both the source and each canonical resource path must be regular files under ROOT. Only run it on trusted, stable source trees.

The shapes pass follows conventional library module paths and explicit imports and re-exports within a crate. It materializes immutable borrowed data as owned snapshots. It skips unresolved names and ambiguous modules. It does not preserve pointer identity, lifetimes, mutation through references or collection iteration order.

### Serde wire types

`rust2blood wire-catalog ROOT` emits JSON Lines for packaging. Each row
contains the Rust source path (`file`), type name (`name`), matching
`wire-probes` key (`reference`) and Blood declaration (`source`). Group
declarations from the same file in the same namespace: each local type
is emitted once rather than repeated for every record that uses it.
Use `wire-types` instead for independent, self-contained declarations.

Wire codecs support `serde_json::Value` and explicit file-level imports
such as `use serde_json::Value as JsonValue;`. Unresolved names are not
assumed to be JSON. The generated probes include nested data and nulls.
The catalog covers data representations only; it does not certify the
enclosing Cargo package's runtime behavior.

`rust2blood wire FILE NS TYPE` generates a Blood JSON codec for a selected standalone record, transparent scalar wrapper or unit-variant enum deriving both Serialize and Deserialize. It supports a subset of serde attributes including explicit names, case conversion, aliases, scalar defaults and rejection of unknown fields. Other data types, custom codecs and unmodeled attributes still need work.

`wire-types ROOT` emits supported file-level declarations in isolated namespaces. `wire-probes ROOT` emits reference Rust that retains the data declarations and serde attributes and samples nonempty and empty fields and every supported enum variant. Use the companion project's `make wire-parity` on trusted input.

`rust2blood dispatch FILE NS MACRO` reads a single Rust method table with
`Variant => "method" { ... }` entries. The generated Blood enum and lookup
preserve method identities. This pass treats payloads as opaque and leaves
implementation and capability checks to the server. Add
`--experimental MACRO_NAMESPACE` to emit a Blood ExperimentalApi derive
and preserve the explicit reason on each gated variant. Duplicate entries,
conditional compilation and malformed method annotations fail generation.

`rust2blood libraries ROOT codex-experimental-api-macros` checks the
Rust proc macro and dependencies, then emits a native Blood deriver.
Use `@derive(ExperimentalApi)` on the type and
`@ExperimentalApi(reason: "method.field")` on a variant or field.
`@ExperimentalApi(nested: true)` delegates to the field, including through
options, vectors and maps. In declaration order, the first active reason
wins. An option containing an empty collection is still present.
`Type.experimental_fields()` returns direct registrations; named fields
use ASCII camel casing and translated tuple slots use `field_name: "0"`,
`field_name: "1"`, etc.

`rust2blood experimental-inventory NS MACRO_NAMESPACE FILE...` emits
a deterministic aggregate of top-level derived struct fields from the
selected Rust declaration files. Supply active modules only: this pass
does not expand macros, walk inline modules or evaluate cfg attributes.
The CIB parity probe compares the aggregate with Rust's linker inventory.

`method FILE NS TYPE NAME` selects one inherent query taking only a
unit-enum or named-field record receiver. `methods ROOT` and `method-probes ROOT` emit isolated
queries and Rust comparisons that exercise each variant or six record samples.
Returned string and vector field borrows become owned Blood values. For
enums these probes preserve
built-in comparison derives, exclude serialization metadata and omit
unrelated impl members. The
compiler rejects conditional variants, discriminants and payloads here.

Generate a production target file with `rustc --print cfg -C opt-level=3`.
Use `target-module FILE NS CFG` for one input or `target-modules ROOT CFG`
to check all tracked files for that configuration. This resolves top-level
cfg predicates for a 64-bit target. Inside functions and methods it evaluates
known `cfg!()` expressions and selects single-expression `if cfg!() { … } else { … }`
branches using that target. Unknown Cargo and build-script flags
produce diagnostics. Nested conditions and cfg_attr remain unsupported.

Whole-module lowering also supports simple tuple and named enum payloads,
construction, and exhaustive field bindings. The automatic per-method
comparison pass excludes payload variants. Payload behavior needs
a matching reference fixture, such as CIB's plugin identity test.

Synchronous modules can use two-parameter Result types with Ok, Err
and early returns for compatible errors. The compiler also recognizes
short-circuit character predicates. Nontrivial error conversions and
external error types still need explicit lowering.

### Cargo workspace inputs

Use `rust2blood workspace ROOT` for translated sources on stdout and a TSV
report on stderr, or `rust2blood package ROOT NAME NS` for one package.
Cargo metadata is queried offline with the lockfile and without building
the project. Direct calls between translated libraries support ordinary
workspace path dependencies, Cargo renames and private function imports
with aliases. A selected package includes its dependency closure in
dependency order. The linker checks public function names and arity.
Blood checks the resulting types. Feature-dependent edges, imported types,
glob imports and cross-package reexports are unsupported. Set
`R2B_BLOOD_TEST=1` for the three-package execution test.
It uses host release cfg from rustc. The report
rejects unsupported targets, build scripts and dependencies as a unit.
Tests, examples, benches and dev dependencies are outside this pass.
Use trusted Cargo workspaces and run Blood checks and behavioral tests
on the output. The Unix Command constructor maps OS strings to raw bytes.

`display FILE NS ROOTS...` translates a selected dependency closure and
adds display_text methods from supported fmt::Display implementations.
This subset accepts a match on self with a single write to the formatter
in each branch. Escaped braces are preserved in the generated string.

The Serde-only package pass accepts direct string wrapper conversions.
It translates supported From, Borrow, Deref and Display implementations
to explicit methods. String accessors currently return owned strings.
The generated types do not implement general Rust trait dispatch.

### Explicit character tables

`package ROOT NAME NS --char-map DEP FN TABLE` supports one external
dependency implemented through a pure character transformation. The
workspace equivalent is `workspace ROOT --char-map NAME DEP FN TABLE`.
The caller supplies a trusted text table, ordered by input code point.
Each row contains the decimal input followed by one or two output scalars.
Omitted inputs map to themselves. The compiler checks the function
signature, dependency name, scalar ranges and ordering, and compresses
contiguous runs. Validate the table against the trusted original for
each source revision. The compiler cannot infer purity or verify that
the supplied table represents that revision.

Generic record modules can contain unbounded type parameters, simple
inherent methods, Default constructors and trait signatures with associated
output types. The compiler maps associated outputs to explicit Blood trait
parameters. Local implementations support mutable and shared receivers,
named associated types, and Clone and Eq bounds. Each implementation must
supply every required method with matching parameter and result types.
Async methods, default methods, external traits and blanket implementations
remain unsupported. Use type-checked Rust as input.

### Plugin identities and installed versions

`rust2blood libraries ../codex-infinity/codex-rs codex-core-plugin-common`
checks the module layout and both path dependencies. The compiler lowers
the identity enum and validators, generates the Serde metadata codec,
and evaluates the schema and size limits. The Blood runtime handles
plugin keys, semantic version precedence including build metadata, and
bounded reads from no-follow regular files. Directory discovery ignores
symlinks and gives the default local installation priority.

The comparison falls back to lexical order when either operand fails
semantic version parsing. Mixing these two orders can create cycles,
so for mixed sets without a consistent maximum the selected version can
depend on directory order and the sorting implementation. Blood reports
malformed JSON and file errors using its own diagnostics. Run the companion
CLI's `make plugin-parity` to compare results with the Rust library.

### Styled transcripts

`rust2blood libraries ../codex-infinity/codex-rs codex-ansi-escape`
checks the Rust adapter and its dependency features, extracts the tab
replacement width, and emits a native Blood ANSI parser. The output
retains spans, inherited colors, explicit resets, and Ratatui modifier
masks. The single-line adapter requires Stdio. It writes multiline counts
directly to stderr in place of routing them through a tracing subscriber.
The companion CLI's `make ansi-parity` compares both APIs against Rust.

### Terminal detection

`rust2blood libraries ../codex-infinity/codex-rs codex-terminal-detection`
checks the identity and color modules on 64-bit Unix. It extracts the Rust
program aliases and rejects duplicate aliases or changes to probe precedence,
header sanitization and color overrides. The runtime implements supports-color
3.0.2 and is_ci 1.2.0 for Unix. Linked callers inherit Blood Env and Stdio
requirements through helpers and imports. Only TLS calls require provider
error propagation.

Capture `terminal_info()` and `stdout_color_level()` once per session.
Blood reads the current environment on each call instead of using Rust's
process-global OnceLock. Non-UTF-8 values are absent in Blood's Env service.
This differs for non-UTF-8 SSH markers and omits Rust tracing warnings.
The companion CLI's `make terminal-parity` compares separate processes
with synthetic environments.

### Async utilities

```sh
rust2blood libraries ../codex-infinity/codex-rs codex-async-utils
```

The Cargo pass checks both Rust modules and the active rand and Tokio
dependencies. It evaluates the stack size and initial delay constants and
derives bounds for the retry exponent. Changes to the select arms, watch
predicate, jitter range or conversion rules stop generation.

Blood callers use `or_cancel<T>(token) { ... }` for a cooperative operation
on PoolTasks. A monitor checks cancellation at 1 ms intervals and signals
the enclosing operation scope. The caller joins the monitor before
returning. Cancellation cannot interrupt arbitrary blocking foreign code.
A token already cancelled takes precedence. Tokio may choose either
ready arm in a tie. For sender-drop completion, `pending_completion`
returns a separately owned receiver handle that the caller releases.
`backoff` returns milliseconds, requires `std.sys.Random` and propagates
entropy errors. Its random sequence can differ from Rust. The translation
is specialized to the checked async-utils grammar. Arbitrary Tokio futures
and downstream trait call sites still need lowering.

### Polling asynchronous decisions

`rust2blood async FILE NS NAME...` emits a Blood state machine for each
selected async Boolean function. Immutable Boolean locals are saved in the
task across suspension. A top-level guard can return a Boolean early. Arguments can be booleans or owned
`impl Future<Output=bool>` values. The caller drives `poll()` and provides
the child future implementations. Short-circuit branches skip unused children,
Pending preserves the current child, and polling after Ready returns Complete.
This pass has no executor, wake registration, or general I/O support.

Use `async FILE NS --types SCHEMA.rs NAMES...` to include declarations
for immutable record arguments. The generated task owns a snapshot.
This supports Boolean and string fields, optional strings and optional unit
enums, including `matches!` with alternative cases. A selected function can
await a second selected helper with pure arguments. The compiler inlines
that single level and rejects recursive calls, unsupported fields, and
conditional declarations. Input types and helpers must resolve unambiguously
by name. Use a type-checked Rust input.

The Cargo driver resolves inline and file modules, including nested
`mod.rs` trees, before lowering. It follows simple local imports and
re-export chains and applies the target configuration before loading
children. The generated namespace is flat, so colliding definitions,
ambiguous module files, path overrides, wildcard imports, and cycles
are rejected. Rust visibility boundaries are not reproduced in Blood.

`slice` can also select named record declarations and their local field
dependencies. For generic records, the compiler preserves Clone and Eq
constraints written inline or as simple where predicates. It rejects
unknown bounds. Selecting a record alone translates its data layout,
excluding impl blocks.

The display pass supports a single-payload match arm delegating to
`inner.fmt(f)` when the wrapped type has a selected Display implementation
and the formatter is the original argument.

### Const-generic byte buffers

The Cargo driver has a specialized lowering pass for stores with a
single const usize parameter, private byte vectors, byte deques and
usize counters. It handles the head-tail buffer's production methods.
It represents the budget as an immutable constructor argument and
checks matching budgets at merge time. A mismatch returns false before
changing the destination. A byte deque is a growable ring whose equality
compares live bytes in order. Private helpers that split an input slice
can return its cut position so the caller reborrows from the original
input after mutation.

This pass recognizes a limited set of AST patterns, including a checked
split with a whole-input fallback, prefix drains and two-slice iteration.
It does not implement general const evaluation, arbitrary VecDeque
element types, Rust's Debug formatting, or Rust's static guarantee that
different capacities are distinct types.

A string-pair iterator bounded by IntoIterator and two AsRef<str>
arguments can be specialized to Vec<(str, str)>. The string map lowering
preserves duplicate detection when testing insert(...).is_some().

### Ordered collections and typed errors

The Cargo pass for ordered string collections lowers the Codex template
crate. String sets and maps use Blood maps with sorted key snapshots
for ordered iteration. The placeholders iterator returns an owned vector.
The compiler handles mutable vector parameters, a string append through
a matched final enum variant, tuple result propagation and direct
From conversions in a two-stage result chain. Error source delegation
is exposed as source_text returning an optional string. Rust trait
objects are not supported by this pass. Derives for Debug and Clone are
accepted as metadata. The compiler targets the production parsing and
rendering API, with Rust impl details expressed as Blood methods.

The schema and Serde wrapper pass supports the Codex redacted string
package. It distinguishes a constant Debug formatter from a custom
constant JSON serializer. A transparent wrapper still encodes the raw
string unless the Rust type implements the constant serializer.
DerefMut becomes a replacement method. The string schema is the
Schemars 0.8 draft-07 root schema used by this checkout.

The package translator recognizes recursive serde_json::Value to toml::Value
matches. It verifies all six arms, recursive call targets and numeric fallback
order. Callers must supply JSON values representable by serde_json. The emitted
enum covers the TOML variants reachable from JSON, excluding date/time.

`commands FILE NS ENUM` reads a Clap Subcommand derive and emits the
command identity, name lookup and visible name list. It supports kebab-case
names, literal overrides, aliases, hidden variants and selected platform guards.
Payload parsing and handlers remain separate.

The Serde pass follows acyclic same-file record and unit-enum references
through Option and Vec. A root emits its dependencies once. Supported
omission predicates include Option::is_none and defaulted empty strings
or vectors. The Rust probe keeps the matching declarations together.

Use `wire-read FILE NS TYPE` for inbound data only. It also accepts
serde_json::Value and imported std::collections::HashMap with String
keys for selected schemas. Output-only skip predicates have no effect on
decoding. Do not serialize these inbound types as protocol responses.

### Standalone executable builds

`rust2blood build ROOT NAME OUTPUT` selects the sole binary or Cargo default-run.
Add `--release` immediately after OUTPUT for Blood optimization level 3 and thin LTO.
Use `--bin TARGET` after that optional flag to choose a specific executable
by Cargo target name, overriding default-run. A missing target or unmet
required features fail before an executable is published.
On Apple Silicon this explicitly targets `aarch64-apple-darwin`. The compiler
still derives Rust configuration from the host, so this is a native build.
It links the package library using the declared library name. It supports
a synchronous unit-returning main, local bindings, print!, println! and
eprintln! using the supported formatting subset. It emits Blood into a
temporary sibling directory and calls blood build. The destination must be
new and its parent must support hard links. Failed builds leave an existing
output untouched. Run `R2B_BLOOD_TEST=1 cargo test --locked --test workspace`
to compare status and both streams with a three-crate Rust application.
The workspace scan still requires support for every production target.

For incremental ports, a caller can explicitly select self-contained modules
from a dependency that still contains unsupported code.

```sh
rust2blood build . caller ./caller-blood --modules codex-http-client chatgpt_hosts,openai_headers --no-tls
```

Use valid Cargo sources and compare the caller with Cargo. This option skips
unselected code and dependencies of the named library. It does not validate
the whole crate. Selected files must contain only supported functions and
constants. The caller can import public items explicitly re-exported by the
crate root, including aliases. Build scripts, redirected module paths and
missing exports fail the build. Ordinary supported flat libraries also
expose translated public constants, including string resources from
`include_str!`, without this flag.

The translator recognizes a single literal Cargo linker argument guarded by
a target OS check, such as the Codex CLI's macOS `-ObjC` directive. It can
omit this script on other systems. On macOS, `build` uses Blood's
`BLOOD_CC` hook to pass `-ObjC` only to the final Clang link. The hook
delegates to an existing BLOOD_CC or /usr/bin/clang and must confirm a
successful link before the executable can be published. Source-only
translation rejects that active directive because plain Blood source
cannot retain it. Other active directives and general build scripts remain
unsupported. No build script is executed by translation.
For Unicode mappings, pass `--char-map PACKAGE DEPENDENCY FUNCTION TABLE`
before any archive flag. The package must be in the selected graph.

Production proc-macro packages that consist entirely of empty derives
are translated to Blood marker traits with empty @deriver implementations.
The pass validates the function signature and empty TokenStream body.
It never executes the source macro. For matching inbound records use
`wire-read FILE NS TYPE --derives MACRO_FILE MACRO_NS`. The translator
consumes the registered helper attributes and emits the marker derives
alongside std.Json. This supports Codex's production no-op annotations.
It does not generate TypeScript or JSON Schema exports.

The wire pass also accepts named-field enum variants, internal Serde tags
and string enums with a final serde(other) fallback. Use
`wire FILE NS TYPE --import crate_name::module::Type SOURCE` to supply
a standalone public declaration for the matching explicit import. The
source mapping is supplied by the caller. Rust name resolution is not run.
`wire-probe` takes the same arguments and generates a Rust reference
program for the root and its transitive schema dependencies.

Cargo path linking applies Rust cfg expressions and literal target triples
before traversing dependencies, using the host reported by rustc. Inactive
target edges are excluded. An unknown predicate stops translation. This pass
does not infer Cargo feature activation or execute arbitrary build scripts.

### Standalone OpenSSL 3 backend

Standalone executable builds select OpenSSL 3 when the active dependency
graph includes the supported Codex TLS provider. Programs without that
dependency skip discovery and linking. The compiler needs OpenSSL 3 headers,
static libssl and libcrypto archives, a native C compiler, ar and Blood.

The default prefix is `/opt/homebrew/opt/openssl@3` on Apple Silicon,
`/usr/local/opt/openssl@3` on Intel Macs and `/usr` on Linux. Set
`R2B_OPENSSL_PREFIX` to an absolute trusted installation path to override
discovery. Explicit `--openssl PREFIX` and `--rustls-library ARCHIVE` take
precedence. Use `--no-tls` to reject a required provider. Source-only
package and workspace translations still require an explicit ABI choice.

```sh
rust2blood build ROOT NAME OUTPUT --release --openssl PREFIX
rust2blood package ROOT codex-utils-rustls-provider NS --openssl-abi
python3 runtime/openssl/check.py CODEX_RS target/release/rust2blood PREFIX
```

The first command builds an executable. The second prints the generated
Blood binding. The third checks the real Cargo package against a test
caller, builds and runs development and release binaries, checks linked
symbols, then tests the C backend with in-memory TLS 1.3 connections.
The test requires nm and cached Cargo metadata. On Apple Silicon with
Homebrew OpenSSL 3 compiled for macOS 27, use
`MACOSX_DEPLOYMENT_TARGET=27.0` and `PREFIX=/opt/homebrew/opt/openssl@3`.
Match the deployment target to the libraries on your host.

The generated initializer checks a process-wide OpenSSL client context
and its ECDSA P-521/SHA-512 capability. The client factory configures
peer verification, DNS name validation, SNI and a TLS 1.2 minimum.
It uses OpenSSL's default trust paths. Keep this backend separate from
embedded rustls consumers, which require the original process registry
and the adapter below. The OpenSSL backend links C code and does not
implement the rest of the Codex HTTP transport. An unrecognized Rust
initializer or missing archives fail the build.

For a translated workspace, `rust2blood openssl-runtime NEW_DIRECTORY NAME [PREFIX]`
stages the native libraries and a Blood manifest with entry point `NAME.main`.
Add the source emitted by `workspace ROOT --openssl-abi` and the corresponding
entry point before running `blood build` in that directory. Staging refuses
existing destinations. The native binary uses no rustls runtime archive.

### Optional rustls adapter

`rust2blood provider FILE NS` lowers the supported Once-based AWS-LC
provider initializer. The emitted Blood code checks whether a default is
present and whether it supports the required signature scheme. It raises
typed errors in place of Rust panics. The native adapter caches installation
ownership, leaving an existing host provider in place. Its query reads the
process default again on subsequent calls. The ABI must be shared with
any future HTTP consumer in the same final link.

Run `python3 runtime/rustls/check.py SOURCE target/release/rust2blood` with
the path to utils/rustls-provider/src/lib.rs. The probe links the pinned
external rustls library with an isolated Blood executable and checks
repeated initialization, provider preservation and rejected source changes.

Enable the adapter explicitly for Cargo translation with
`rust2blood package ROOT codex-utils-rustls-provider NS --rustls-abi`
or `rust2blood workspace ROOT --rustls-abi`. The workspace command
accepts the flag after the optional character map. Both inspect the
Cargo target, dependency features, and initializer before emitting
extern declarations. A successful translation still requires linking
and running against the actual archive.

After running the probe, use
`rust2blood build ROOT NAME OUTPUT --rustls-library runtime/rustls/target/release/libr2b_rustls.a`.
Use a trusted archive. The compiler follows calls across renamed Cargo
dependencies, private helpers and unambiguous local receiver methods.
The entry point provides the service. Calls retain their original position
and conditions. Provider failures propagate to exit status 2 for a missing
provider or 3 for an unsupported scheme. The executable contains Rust
library code. The probe checks both failure paths with test-only archives
and checks successful initialization against the real provider.

When following a path dependency, Cargo selects its library even if the
dependency also ships binaries. The library's declared target name is
used unless the dependency edge explicitly renames it. Direct `package`
and `workspace` translations include every production binary regardless of
default-run. For a library with binaries or a package with multiple binaries,
each entry lives under `NS.bin_TARGET.main`, replacing hyphens with
underscores. The library stays in NS. Colliding target names and unsupported
companions reject the whole package without exposing partial code or exports.

The `functions`, `methods`, `probes` and `method-probes` scans accept
`ROOT --cfg CFG` with the output of `rustc --print cfg -C opt-level=3`.
The two passes must use identical configuration. The scan reports files
with unknown conditions separately. It inspects each tracked file in
isolation and does not establish reachability from a Cargo entry point.

### UTF-8 prefixes

For `s.chars().take(n).collect()` the generated Blood helper borrows the
input, walks at most `n` scalar boundaries, and clones the resulting slice.
When a typed String binding is immediately followed by a check that this
prefix has fewer characters than its source, the compiler compares byte
lengths. Every additional UTF-8 scalar adds at least one byte. An intervening
statement or comparison against a different string retains the scalar counts.

### Selecting shared streaming types

`rust2blood types NS FILE TYPE [FILE TYPE ...]` joins explicitly selected
records, enums and inherent methods into one Blood namespace. Supply the
owner separately when selecting a method. For example, from Codex's
`utils/stream-parser/src` directory run

```sh
rust2blood types stream proposed_plan.rs ProposedPlanSegment \
  assistant_text.rs AssistantTextChunk assistant_text.rs AssistantTextChunk::is_empty
```

Each selection must be unique. The caller identifies the Rust declarations
that belong together. A private import such as `use crate::lines::Tag`
resolves if the caller selects `Tag` from `lines.rs`. General module
resolution and aliases remain unsupported. Method selection accepts
simple owners, including unspecialized generic impls. Generic enum
declarations support unit and tuple variants, including nested vectors and
options. The type pass translates Copy, Clone and Eq bounds. Derived record
defaults support empty strings, empty vectors, absent options, booleans
and selected integers. An unknown field default fails translation.

The type pass accepts `--module FILE` to include a production module in
the join. It excludes modules marked `#[cfg(test)]`. A simple private
`use crate::Type` must resolve to a joined type or trait. Unresolved
imports, aliases and conditional production items fail the join.

Derived defaults can call other selected records' default constructors.
For a handwritten Blood dependency, `--native-default NAME` declares a
type in the same namespace with a zero-argument `NAME.default()`. The
caller must supply this implementation and its methods. Blood checks the
combined signatures. A Rust struct update with a known default constructor
evaluates the explicit fields first, constructs the base once and replaces
those fields. This keeps custom initialization of the remaining fields.

Selected constructors accept vectors of named records, including records
with unit enum tags. An owned vector parameter moves into the constructed
record. Statement assertions with no message or a literal message become
Blood assertions. They reject invalid input, but do not reproduce the Rust
panic message or unwinding behavior. Formatted messages are unsupported.

The module pass also handles unsigned inclusive reverse loops, UTF-8
boundary checks, and direct field projections from consuming vector
iterators. The CIB release probe exercises these with real Codex citation
delimiters and checks the result after each input chunk.

### Borrowed vector reductions

The types pass can join free functions with generic record methods and
pass mutable records to associated helpers. A borrowed vector can map to
unsigned 64-bit values and take a maximum with zero as the empty fallback.
For indexed literal searches the compiler fuses enumeration, filtering
by a successful string search, tuple key construction, minimum selection
and tuple projection into one scan. Each comparison must pair the same
key from both candidates. Reversing the operands reverses that key's
order. Equal keys retain the first match. Custom comparison functions
and closures containing extra statements are rejected.

### Stateful stream parsers

The types pass uses the return type of a trait method to instantiate a
generic default constructor when the result variable is the method's
tail expression. It also supports unlabelled loops, option extraction
with `take`, single-field projections from borrowed options, a single
string append through `as_mut`, and dropping a consumed string prefix
with `drain(..end)`. The append restriction lets the compiler restore
the option before any early exit. Generic parameters in option payloads
taken from the receiver acquire a Blood `std.Storable` bound.

Borrowed vector predicates support `any`, `all` and projecting a named
field from the first matching element. A borrowed record indexed inside
a loop currently uses an owned lookup to keep views out of stored state.
This can copy more fields than Rust does. Release comparisons in
codex-infinity-blood cover the complete inline hidden tag module and
selected methods of the separate tagged line parser.


### Consuming enum transformations

A function that consumes a vector in a direct loop can move its elements
through an exhaustive tuple enum match. The compiler checks a nested unit
pattern against the payload type before replacing it with a wildcard.
Only a tag with exactly one unit variant can use this optimization.
A subsequent borrowed match can inspect the mapped payload. The compiler
also accepts a chain of two owned vector fields from method calls. It
evaluates both calls once, in order, before consuming the elements.

`types --native-method` is specified after the namespace, for example
`rust2blood types stream --native-method Lines::parse lines.rs Lines`.
It declares a method on a selected receiver. Blood checks the signature
against the implementation provided in the same namespace. A missing
owner or a duplicate implementation fails translation.

The Codex stream parser now translates as a complete package without
native method declarations. The compiler handles guarded appends to the
last enum element, moves from consuming receivers and wrapper methods
whose result depends on a parser trait's associated type. For checked
UTF-8 matches on borrowed byte buffers, the Blood runtime helper reports
the valid prefix and optional invalid sequence width. The generated
caller controls rollback, buffering and end-of-stream errors.

```sh
rust2blood package ../codex-infinity/codex-rs codex-utils-stream-parser codex_utils_stream_parser > stream.blood
```

### Network policy records

The package compiler can translate the Codex network policy types. The
ordered reduction uses a string-to-index map and an output vector. It
preserves first-seen order and compares unit variants by their declaration
order. The compiler checks the Rust reduction body and both custom Serde
implementations before emitting the map codec. JSON decoding sorts keys
and keeps the last duplicate. Encoding resolves conflicts before sorting.

The record compiler also supports the single flattened string map used for
socket permissions, false flags omitted on write but defaulted on read,
and the draft-07 schemas for defaulted credential configuration and its
authentication enum. It rejects unrecognized method bodies and field
layouts. The generated schemas are JSON objects whose key order may
differ from Schemars output.

```sh
rust2blood package ../codex-infinity/codex-rs codex-network-policy-types codex_network_policy_types > policy.blood
```

Use `method` to select just the ordered reduction, or `wire` to select
the reduction with both checked Serde implementations. The CIB repository
contains a release comparison against the original Cargo library under
`tools/domain_parity.py`.

### Provider request headers

```sh
root=../codex-infinity/codex-rs
rust2blood headers "$root/model-provider-info/src/lib.rs" \
  "$root/http-client/src/openai_headers.rs" demo.provider ModelProviderInfo create_openai_provider
```

This projection checks the provider's two map types, the body of
`build_header_map`, and the environment table in the selected constructor.
The compiler resolves header constants without reading the environment.
The generated resolver accepts static string values and environment
variable names in separate maps. It validates ASCII header names, folds
them to lowercase, rejects invalid value bytes and lets a valid nonblank
environment value override a static value. It preserves whitespace in
accepted values. Treat the returned map as sensitive.

The projection covers string input for ordinary-sized configurations.
It does not implement duplicate response headers, HTTP transport, the
rest of the provider constructor or a complete Cargo package. The CIB
repository's `make header-parity` compares 531 inputs with the original
method and the locked Rust HTTP crate.

### Response request IDs

`rust2blood request-ids "$root/http-client/src/header_map.rs" demo.ids`
translates the typed response header map, request ID macro accessors,
nonempty ASCII filter and `preferred_request_id` fallback chain.
`CodexHeaderMap.from_http` consumes a vector of already parsed HTTP fields.
It retains duplicate values, opaque bytes and sensitivity flags. Names are
compared case-insensitively. The first value controls lookup even when
empty or unreadable. `copy_request_id_headers` preserves all matching
values for forwarding. Diagnostic summaries omit sensitive IDs and
support display, debug and a field/value callback for recording on a span.
Blood snapshots the filtered entries and delegates tracing to that callback.
The original first-value map functions remain available for normalized data.
The compiler accepts only the five known correlation header names.
The generated accessors do not implement sensitive flags, tracing,
summary formatting or forwarding of duplicate headers.


### Bounded HTTP response bodies

`rust2blood response-limit "$root/http-client/src/transport.rs" demo.response_limit`
translates the Codex try_unfold stream and its byte collector together.
It checks both function bodies, including the remaining-byte subtraction,
error path and order of collection. The declared length and chunk guards
can independently use strict or inclusive comparisons.

Call `bounded_response_stream(length, maximum)` once per response, then
`accept_chunk(mut budget, size)` before consuming each chunk. Stop at the
first rejection. A missing declared length still enforces the observed limit.
The generated `bounded_response_bytes` reads from a Blood IoChild and returns
None on overflow. The caller aborts the child on rejection or I/O failure and
closes it on success. The adapter uses Blood's process errors. The rest
of reqwest and the route-aware pool are outside this translation.

To require revocable reads, append `"$root/http-client/src/response.rs" demo.network_policy`
to the command above. Generate the policy namespace with `network-policy`.
This variant checks both `HttpResponse::chunk` and `bytes_stream` against
the supported Rust forms. It emits a `PolicyBody` that owns the child and
shares the request permit. Call `attach` after upload and consume the body
with `PolicyBody.close` or `PolicyBody.abort`. Reads check permission both
before and after I/O. The enclosing task must cancel blocked I/O on revocation.
Closing polls for process exit so a child that closes stdout early is still
subject to revocation. This lowering targets a byte stream and does not
implement the generic Rust HTTP frame or trailer APIs.

Append `--transport demo.transport` to the guarded form for an in-process
driver. The generated reader owns a `demo.transport.Transfer` and requires
the `demo.transport.Driver` service. Its `read_stdout_some` operation
receives a borrowed permit for cancellation between polls. The outer reader
still checks before and after every read and clears data received after
revocation. Supply `wait_within`, `close` and `abort` on the transfer as in
the CIB libcurl adapter. This choice preserves the same generated byte
budget and does not require a particular HTTP library.

### HTTP error types and classification

`rust2blood http-errors "$root/http-client/src" demo.http_errors`
reads the error enums, HttpError alias, direct and routed classifiers,
URL removal, timeout and connection predicates, and retry accessor.
It checks their Rust syntax together and emits Blood variants using sibling
`network_policy`, `request_ids` and `retry_after` namespaces. The generated
accessor returns the stored deadline without resampling either clock.

The adapter supplies a request failure with separate URL, URL-free reason,
connection and timeout flags. Route-construction errors cross as strings.
The generated summary omits URLs, headers, body and free-form messages.
It accepts literal unit messages and the numeric response byte bound from
thiserror attributes. It does not implement arbitrary Display templates,
reqwest error sources or the rest of the HTTP library. The companion CLI
checks both libcurl and curl against an isolated server in `make header-parity`.

### HTTP retry deadlines

`rust2blood retry-after "$root/http-client/src/retry_after.rs" demo.retry_after`
translates the checked Codex retry-advice type. The compiler validates the
header lookup, clock order, decimal parser and deadline arithmetic before
emitting Blood. The runtime accepts nonnegative delay seconds and all
three HTTP date formats accepted by httpdate 1.0.3. It preserves the
1970–2069 window for two-digit years. Dates before receipt and explicit
zero yield an expired deadline. Invalid and overflowing inputs yield None.

Pass first values keyed by lowercase header name to `from_headers`.
`from_header` samples wall time before monotonic time. Call
`remaining_delay` on the returned value to avoid restarting a delay.
The generated `TimeParts` stores whole seconds and nanoseconds separately.
`from_header_at` and `remaining_at` take explicit clock samples for
deterministic testing. The checked-add limit uses signed 64-bit seconds,
as observed on the macOS host.

### Lossless JSON comparison

`rust2blood package ROOT codex-utils-json-equality codex_utils_json_equality`
lowers the indexed serde_json RawValue comparator to Blood. It recognizes
the source structure in `src/json_equality.rs.in`, binds the export name,
reads the recursion limit (0–128), and translates the supported match arms.
Changes to key matching or decimal arithmetic outside those patterns fail
translation. This is a specialized lowering, not general serde support.

The Blood function takes two strings, validates each JSON value and compares
decimal digits and checked exponents without converting to floating point.
The companion CIB repository runs the original Rust test inputs against both
implementations with `make json-equality-parity`.

### UTF-8 utilities and JSON sizing

`rust2blood package ROOT codex-utils-string codex_utils_string` checks the
three production modules together. The normal module translator compiles
truncation and the Cargo resolver publishes its re-exported functions to
dependent packages. For the root helpers and JSON writers, specialized
patterns check the Rust implementations. The compiler extracts the metric
tag bound and compiles hyphen-separated fixed-width hexadecimal regex runs
to a non-overlapping byte scanner. Other regex forms fail translation.

Generated JSON functions use Blood's `std.Json` contract. The sizing pass
counts UTF-8 bytes with a one-byte scratch slice. Bounded output checks
that size before allocating the final buffer, verifies the written length,
then transfers the buffer into a string. It returns None on overflow or
invalid output. The ASCII writer escapes supplementary characters as two
lowercase UTF-16 escapes. These helpers operate on Blood JSON types and
do not translate arbitrary custom Rust Serialize implementations.

### Absolute paths on POSIX

`rust2blood package ROOT codex-utils-absolute-path codex_utils_absolute_path`
validates the production library, lexical path walker and system alias
policy against their Rust patterns after target selection. This specialized
lowering reads the device path prefixes and schema description from Rust.
It refuses a Windows target. A separate helper can still strip Windows
device prefixes from strings on POSIX.

Paths use UTF-8 strings. Use `AbsolutePathBufGuard.new(base)` and
`guard.deserialize(raw)` for relative paths. Pass the guard returned by
`guard.with_home_directory(home)` into a nested scope to override the home
directory without ambient thread state. Plain JSON decoding requires an
absolute path. Default home expansion uses the POSIX HOME environment
variable. The Rust fallback to the system account database when HOME is
missing is not available in this adapter. Non-UTF-8 OS strings and implicit
thread-local guard propagation need further compiler support.

Canonicalization checks the target with `stat_follow_os` because Blood's
`Fs.resolve` permits missing leaves. System alias normalization inspects
only the first component. Neither lexical normalization nor preserving
logical symlinks establishes a sandbox boundary.

### Separate Blood libraries

`rust2blood libraries "$root" codex-home` checks the provider and the
extension API instruction declarations against the supported Rust source.
The Blood adapter uses synchronous filesystem reads. Its shared handles
retain the last good snapshot across read errors; one-shot callers can
use `read_user_instructions` to avoid allocating a cache or mutex.

```sh
rust2blood libraries "$root" codex-utils-home-dir codex-utils-string > graph.json
```

The JSON array contains one object per library in dependency order.
Each object has the original Cargo `package`, the Blood `namespace`, a
sorted list of direct local `dependencies` by namespace, and Blood
`source`. Write each source to its own package and declare a Blood dependency
for every name in that list. Cargo aliases are resolved during translation.
The command selects library targets only. It checks the active transitive
path dependencies, removes duplicate roots and shares one Cargo metadata
lookup across roots. An unsupported selected library, missing dependency
or duplicate namespace rejects the entire graph before output.

For the POSIX Codex home resolver, the compiler binds the two environment
variables, directory constants and list of credential filenames from the
source. It requires a translated absolute-path library. The first-use
function may create the new directory, copy the configuration and link
existing legacy credentials. `preview_codex_home` only resolves the path.
Explicit overrides must already name an existing directory. The same
UTF-8 and HOME limitations as the absolute-path adapter apply.

### POSIX installation context

`rust2blood libraries "$root" codex-install-context` emits the absolute path,
home and installation libraries in dependency order. This specialization
compares the target-resolved Rust syntax against the supported installation
policy, binds package components from string constants, and requires both
translated path backends. Changed lookup logic or unsafe names fail closed.
The compiler also resolves target-specific expressions in free and associated
constants.

The Blood representation uses a snapshot with optional release and resource
paths. Standalone implies Unix. Call `current()` once at startup and pass
the snapshot to consumers in place of a process-global Rust OnceLock.
`inspect(exe, home)` takes explicit paths and skips home migration. Executable
stamps use file size and signed Unix nanoseconds. Manifest versions are
validated SemVer 2 strings. This adapter does not provide general-purpose
semver crate operations, Windows installation support or non-UTF-8 paths.

### Build targets and runtime provenance

The Cargo frontend recognizes a build script that reads `TARGET`, forwards it
to an uppercase key with `cargo:rustc-env`, and declares
`cargo:rerun-if-changed=build.rs`. It replaces matching `env!` expressions
with the selected Rust host triple. It does not execute the script, read the
same key from the caller's environment, or apply it to other packages.
Extra statements or an unrecognized script are rejected.

`rust2blood libraries "$root" codex-build-info` translates the POSIX
installation chain and the supported Codex build metadata policy. It
requires the verified `CODEX_BUILD_TARGET` directive and the translated
installation backend. The Blood module uses the standard SHA-256 function
for Codex build IDs and preserves historical records without a target.
Pass one mutable `BuildState` through startup for first-initialization
semantics. The executable supplies its Git stamp, so library generation is
independent of that stamp. This is a source-specific adapter for the
validated policy. General Rust macros and arbitrary build scripts remain
unsupported. Regenerate for the intended host before compiling Blood.

### HTTP endpoint policy

`rust2blood endpoints "$root/http-client/src" app.hosts` translates the
OpenAI destination classifier, ChatGPT host predicate, and the general and
HTTPS-only endpoint validators. It extracts literal domains and API hosts
from the Rust syntax and rejects unexpected classifier or validator changes.
This is a module selection, so the command does not claim that unrelated
HTTP transport modules compile.

The Blood adapter uses `std.url` for canonicalization and also validates
ASCII Punycode labels. Blood's IDNA implementation does not implement all
bidirectional or contextual character checks. Keep credential destinations
limited to known ASCII API origins. The general validator permits loopback
HTTP. `trusted_api_url` combines HTTPS validation and the first-party
classifier before returning a canonical URL.

### Custom CA bundles

`rust2blood custom-ca "$root/http-client/src/custom_ca.rs" app.custom_ca`
extracts the production environment-selection and PEM parsing policy.
It binds the CA variable names from source constants. Changes to precedence,
section handling, or checked DER lengths require a matching adapter update.
`normalize` produces a certificate-only PEM stream, trimming the leading
DER item in OpenSSL trusted bundles and omitting CRLs and unrelated
sections. It borrows one line at a time and checks length bounds before
slicing. Inner X.509 and hostname verification belong to the TLS backend.
This module does not translate the Rust HTTP client or root-store builders.

### HTTP request preparation

`rust2blood request-body REQUEST_FILE CLIENT_FILE NS` checks the production
request definitions and methods against the adapted Codex source in
`src/request_body.rs.in`. It excludes tests, documentation and the unrelated
response struct. It emits a Blood implementation for this specific body API
and compiles the compression condition from the client's Rust expression.
Unknown conditions and changes to preparation or privacy policy fail generation.
The caller supplies the feature, authentication and provider observations.
This adapter handles owned buffers, private JSON, redaction and Zstandard
frames. It does not translate arbitrary HTTP clients. Blood's encoder can
produce different valid frames than Rust's level-3 encoder. Sign and retry
the prepared bytes from the same request. The generated HTTP library exposes
`transport.Request.into_prepared` and the nonmutating
`Request.prepare_body_for_send` preview. Private JSON rejects the preview.
The optional trace flag on consuming preparation retains the uncompressed
public JSON for that preparation only. The CIB repository's
`make request-body-parity` compares against the original Rust module offline.

### Critical path timing

`rust2blood package ROOT codex-utils-critical-path timing` joins production
modules, extracts the path depth bound, emits the work enum and lowers
the category-to-duration match. Shared observation, cancellation and path
traversal use a Blood implementation checked against the inlined Rust
production shape. Changes to those semantics require another review.

A caller owns one `Timeline` per observed turn. Pass handles only to their
originating timeline. A fork copies a path index, and joins select a single
prefix. All timestamps are monotonic nanoseconds relative to the turn.
A timeline retains its allocated nodes until the turn ends, including
discarded branches. Depth collapse bounds the traversal of a path.
For concurrent callbacks, guard the timeline with `std.sync.Mutex`.
Every linear attempt must be consumed by `finish` or `cancel`, including
on error. The companion CIB package tests concurrent observations and
compares duration fields against Rust with `make critical-path-parity`.

### Tool timing and imported types

`rust2blood libraries ROOT codex-direct-tool-timing` resolves the critical
path dependency first. The timing backends publish their public root types
to the Cargo linker alongside exported functions. The module resolver checks
nested imports against that table. Reexported review observers keep their
original Blood type. The direct-tool backend compiles blocking precedence
from `path_at` and validates the remaining production structure against
`src/tool_timing.rs.in` before emitting the recorder. Other backends still
need their own type lowering before they can consume these records.

Supply timestamps from one monotonic nanosecond clock to each recorder.
Use one recorder per turn and serialize mutations, including through a mutex
for concurrent callbacks. The invocation owner is linear. Pass its guard
to lookups and close the owner on every exit. Release an admission before
unlocking the tool gate, and end each blocking interval even on cancellation.
A stale guard cannot complete a later invocation with the same call ID.
See the companion CIB repository's `make tool-timing-parity` for scheduled
Rust and Blood executions using the same clock readings.

### POSIX path utilities

`rust2blood libraries ROOT codex-utils-path` links the absolute-path package
and checks the regular-file, environment, system-command and path operations
for macOS and Linux. The extractor turns Rust installation and search lists
into Blood constants. The active host must match the checked target policy.
The Blood implementation uses UTF-8 paths, validates the opened descriptor
before truncation, and follows final symlink chains with a visited set.
System helpers are resolved only under the source installation roots.

The write-only replacement mode needs `std.os.Libc` for nonblocking
`open` without truncation. The caller supplies the host filesystem service
and declares the `open` symbol when using that operation. Bounded reads and
atomic writes need only `std.sys.Fs`. The CIB repository exercises the library
against the source crate with `make path-utils-parity`. Windows-specific
private-file APIs and non-UTF-8 paths are outside this binding.

### Generated OpenAPI model libraries

The Cargo package translator recognizes the two-level Serde model layout
used by `codex-backend-openapi-models`. It reads module declarations,
reexports, record fields, unit enums and straight-line constructors from
the Rust source. Boxed records become values. By-value cycles are rejected.
A Serde double option becomes a Blood `FieldPatch` so absent, null and set
values survive a JSON round trip. Sorted string maps retain key order when
serialized. Unknown adapters and computed constructors stop translation.

Run `make openapi-parity` in codex-infinity-blood to check generated codecs,
defaults and constructors against the Rust crate. This backend targets
generated models and does not implement arbitrary Serde procedural macros.

### Route-aware HTTP redirects

`rust2blood redirect FILE NS` lowers the helpers in Codex
`http-client/src/route_aware_redirect.rs`. The compiler reads the hop limit,
status alternatives and header removal lists from the syntax tree. It refuses
changes outside the supported control flow, including changes to replay,
credential filtering or referrer policy. The caller supplies the first
Location header, a parsed HTTP(S) origin and whether a request may be replayed.
The generated request holds the original version, timeout and optional buffered
body. It does not itself make a network request, resolve proxies or authorize
the next destination. See `make redirect-parity` in codex-infinity-blood
for the comparison against the original reqwest helpers.

### Session identifiers

`rust2blood libraries ROOT codex-turn-milestones` recognizes the checked
registration, predicates and observer implementation. A shared host supplies
callbacks in Blood. One mutex protects registration transfer; once taken,
the two watches use independent relaxed atomic swaps. Close each handle to
release the host after the last user. Thread IDs use the checked protocol
UUID representation; cutoff and elapsed values use nanoseconds. Changes to
the Rust watch policy require a new lowering rather than silently reusing it.

`rust2blood libraries ROOT codex-utils-plugins` translates connector
normalization and emits the plugin inventory, marketplace priorities,
mention sigils, migrated skill roots and manifest discovery. The three
Rust modules share one package namespace. The emitter checks the executor
protocol's public re-export and ordered path constant, not the entire RPC
crate. It links the translated absolute-path package. Slice constants become
vector functions; use `PluginIndex.ordered_ids()` for BTreeMap key order.
Discovery uses Blood's filesystem capability on UTF-8 paths.

`rust2blood libraries ROOT codex-execpolicy-rules` translates the in-memory
Unix policy evaluator and links the generated absolute-path library. The
compiler checks all six Rust modules, lowers literal decision and protocol
matches, and generates Unicode tables from caseless 0.2.2 and
unicode-normalization 0.1.25. Blood applies NFD, full case folding and
NFD, with a separate ASCII fast path. The fuzzy-search fold is not used.

The Blood map holds the workspace's concrete `PrefixRule` values rather
than Rust `Arc<dyn Rule>` objects. External custom rule implementations
are not translated. Use `matches_for_command_with_options` for raw matches
or `check_with_options` to supply a fallback. Executable paths are UTF-8.
This package excludes Starlark loading (`codex-execpolicy`), Windows
executable suffix handling and live command execution.

`rust2blood libraries ROOT codex-http-headers-helper` checks the Rust
helper, its active dependencies and the Unix process-group operations
it calls. The generated library depends on the translated
`codex-utils-process` and binds group cleanup to Blood's owned child
process. This narrower binding is independent of the Linux PTY port. Blood
uses a single deadline for capture and exit, checks cancellation between
bounded waits, and rejects duplicate headers in wire order. Failures
are typed and omit child output. The driver targets macOS and Linux
with UTF-8 argv and environment entries. It does not implement Windows
job objects or macOS's per-member retry after a denied group signal.

`rust2blood libraries ROOT codex-utils-cargo-bin` validates the Unix
fixture helpers and runfiles dependency before emitting Cargo binary
discovery, Bazel manifest and directory lookups, repository mappings,
and executable writing and copying. Blood callers pass a `BuildContext`
instead of relying on Rust macro expansion for caller paths. The port
targets UTF-8 paths on macOS and Linux. It does not implement Windows
executable lookup or reproduce Rust error strings.

`rust2blood libraries ROOT codex-uds` checks the target-selected Unix
listener, stream and daemon-directory modules on Linux and macOS. The
generated Blood operations use UTF-8 filesystem paths, not Linux abstract
socket addresses. They require the caller to supply `std.os.Libc` and,
for canonicalization, `std.sys.Fs`. No Tokio runtime is linked. Accept,
read and write return `.None` when pending; register the borrowed descriptor
with the caller's poller and retry on readiness. A positive-size read
returning `.Some(0)` means EOF. Shutdown closes the write half only.
Explicitly close both listener and stream handles. Private directory mode
repair uses a no-follow directory descriptor and can fail if the directory
cannot be opened. The Windows socket and peer-validation code is not lowered.

`rust2blood libraries ROOT codex-context-fragments` emits the fragment
library and its string dependency. The binding reads the recap and side
conversation instructions, question quote prefix and UTF-8 byte limits
from the Rust sources. It checks the production modules, protocol message
shape and text truncation plan before specializing the head/tail edit for
segmented text. Only the cut parts need UTF-8 rounding. The Blood API
uses public fields for content access, generic fragment operations for
trait helpers, and an opaque JSON payload for non-message response items.
The generated `Message.id` is now `Option<str>`, not arbitrary JSON. Supply
the displayed ID, not its stored allocation. Generation checks the Rust
`OptionalWireItemId` adapter and the string projection it serializes.
This does not translate the rest of codex-protocol.

`rust2blood libraries ROOT codex-protocol-test-support` resolves the
checked `ContentItem` from the context-fragments binding instead of emitting
a second copy of the enum. Both crates must reference the same Cargo
protocol path. The compiler checks the Rust `into_text` match and the
assertion trait, including its caller attributes. Blood reports the
failing test and assertion label, not Rust's exact `#[track_caller]` span.

`rust2blood libraries ROOT codex-utils-output-truncation` links the
translated string library and emits the mixed text, image, encrypted
content and audio budget operations. The binding checks the production
module, protocol types, budget conversion, plain-text classifier and MCP
challenge removal. Typed resource links with string URIs share half the
MCP budget, counting one separator byte per link. Per-error and cumulative error byte limits come from
the Rust constants. The owned Blood API consumes vectors and MCP results
instead of returning a Rust Cow. For measured metadata, supply a count,
an indexed producer and a default-value callback; the producer is called
once per part in order. The generated code does not invoke a tokenizer.

`rust2blood libraries ROOT codex-utils-approval-presets` emits both preset
functions and the protocol types needed for built-in profiles. It lowers
display text from the Rust vector and checks the policy assignments, ID
lookup and protocol constructors against reviewed syntax. Workspace entries
remain symbolic, including the skip-if-missing read-only metadata rules.
This is a projection for the built-in presets, not a general protocol
translator, permission resolver or sandbox implementation.

`rust2blood libraries ROOT codex-thread-context-ids-test-support` emits
the thread allocator followed by the fixture package. The allocator's
protocol dependency is specialized to the checked UUID display, text
window constructor, response-item suffix and admitted input methods.
Display turns get UUIDv7 IDs. The admission UUID is reused for the
`msg_input_` response ID rather than allocating a second ID. This does not
translate the protocol crate or the other allocation variants.

The Blood API uses `std.Uuid` for the thread and returns the wire strings
constructed by this Rust allocator. `share` and `close` manage handles
to one monotonic UUIDv7 sequence per allocator, not a process-global
sequence. Prefix assignment is a no-op for this allocator. Prompt-only
IDs derive a UUIDv5 namespace once per request, then feed the namespace
and borrowed content separately to Blood's SHA-1 implementation.

`rust2blood libraries ROOT codex-environment-id` translates the model ID
library and its environment binding in dependency order. The backend reads
the record fields, sequence version, decimal pool size, round count and
environment prefix from Rust. It checks the remaining generator, key
serialization and restore logic against supported syntax before lowering.
The emitted code uses Blood's standard BLAKE3 implementation. No Rust
generator or precomputed ID table is required at runtime. The generated
`EnvironmentNames` selection keeps assigned names separate from registered
names, including empty selections. Reverse lookup matches the displayed
alias exactly; it does not grant access.

The Blood trait carries the namespace prefix. Each concrete binding
specializes the Rust associated key and alias types in its `from_parts`
method. The linker resolves both reexports back to the original package.
This specialization covers the environment binding, and general associated
type translation is still outstanding. The companion CLI's
`make model-id-parity` compares the two implementations offline.

### File and environment references

`rust2blood path-links PATH_URI_SRC NS ID_NS` emits Blood for the lexical URI
and file-link methods used by the native CLI. Pass the Rust path-uri source
directory, output namespace and namespace of the generated model ID library.
The compiler extracts the opaque URI prefix and Windows device, port and
share lists. It checks the selected Rust syntax before emitting the reader
guards, normalization, containment, owner classification and JSON codecs.
Unsupported changes to those methods stop generation.

For the package backend, run `rust2blood libraries CODEX_RS codex-utils-path-uri`.
It checks syntax across all nine Rust production modules, dependency versions
and features, and both local library bindings. It generates the model ID and
absolute path dependencies before the URI library. The package adds native
joins, descendant and parent-component guards, POSIX and Windows rendering,
home and glob resolution, and Unix host conversions. The companion CLI runs
`make path-links-parity` against the original Rust library.

This is a specialized lowering for these source shapes. Errors carry a reason
string instead of the individual Rust error variants. Unix host paths use the
UTF-8 AbsolutePathBuf adapter. For arbitrary POSIX filenames use byte joins
and the byte conversion API. Windows syntax can be processed on Unix without
opening a file or resolving a session alias.

### Extension turn items

`rust2blood libraries CODEX_RS codex-extension-items` emits the typed
extension envelopes and their path dependencies. The package backend reads
the Rust fields, variant order, serde names and defaults. It emits Blood
records, enum dispatch, positional decoders, and flattened JSON writers.
The untagged image reference tries a file identifier before inline data.
The path validator interprets the original machine's spelling without
opening the file. An unknown search action becomes Other, while an unknown
extension kind fails.

The backend checks the four production modules against the syntax in
`src/extensions/*.rs.in`, including the documentation used by the derives.
It embeds TypeScript and draft-07 schema output from those checked Rust
declarations in `contracts.json`. This limits support to the recognized
contracts. Compilation does not execute Rust macros from the input.
To verify the derive output and serialized values, run
`make extension-parity` in codex-infinity-blood. Its offline Rust oracle
prints the contracts as its first JSON line, followed by replay results.

### HTTP network policy

`rust2blood http-library CODEX_RS PACKAGE` emits a deterministic JSON map
from 22 module names to Blood source. Each module uses a subnamespace of
the supplied package identifier. The compiler checks all inputs before
writing the map, so a failed translation cannot publish a subset. This
includes the provider header and request body policies from related crates.
The `factory` binding checks synchronous and asynchronous route selection in
`outbound_proxy.rs`, the origin rules and `RouteAwareClientPool::with_builder`.
It emits the proxy policy variants and uses the existing proxy fallback,
network policy and cookie implementations. Blood accepts a parsed URL and
an injected system resolver. `resolve_proxy_route_async` uses a nonblocking
cache probe before dispatching platform misses through Blood scoped tasks.
The host provides a `Resolver` layer and shares a `proxy.Cache` across its
requests. The discovery permit stays with the worker until lookup finishes.
This is a structured join, not a detached Tokio task: cancellation can wait
for an outstanding native operation. The factory's `reuse_key(env)` takes a
snapshot of proxy variables from its caller. On macOS it checks the manual
proxy switches and reads three trust domains on a scoped worker using
`proxy.PlatformSettings`. Failed reads prevent sharing.

The `client_builder` projection checks the Rust default constructor, selected
methods and parts extraction, then emits consuming setters from assignments.
`into_parts` moves defaults and logging into a request client and returns
transport options separately. Durations are unsigned nanoseconds.
`Arc<AtomicBool>` redirect tracking lowers to a shared Blood atomic. The
manual route loop marks it after constructing a replayable redirect but
before checking the scheme, redirect count or destination. Automatic
transports must invoke `TransportOptions.observe_redirect()` at their
redirect policy hook. Both the builder policy and the manual store are
checked against the source. Close unused builders and consumed transport
options to release their observer and reuse-key handles. A builder retains
the key passed to `with_reuse_key`; `TransportOptions.proxy_routing` honors
a verified direct pin. The legacy CA fallback helper takes injected custom,
system and fresh transport constructors, marking the shared key on the
first failure. This projection does not instantiate reqwest or configure
platform TLS itself.

The `client_tls` projection checks `client_tls.rs`, the strict builder
branches and the route class formatter. It emits the route names and
labels from the Rust match arms. The Blood configuration parses explicit
anchors separately from environment roots. For a combined identity PEM
it preserves certificate order, parses the last supported private key,
checks that it matches the leaf and wipes it on final release. The parser
uses Blood TLS types and can reject inputs accepted by reqwest.

`build_with_tls` creates a strict, lazily populated route pool. A client
identity selects Rustls and requires HTTPS on each hop. The host transport
must apply the supplied configuration, including using only the explicit
anchors when present. This translation does not implement the Windows
proxy TLS connector or a native client-authentication handshake.

Consumers supply the Blood `http` and `tls` dependencies for cookie storage
and trust anchor import. The response reader accepts a process stream and
network permit. The separate `response` module accepts framed drivers.
`from_authorized` moves the route pool's final permit into the response.
`from_direct` wraps unmanaged replies only. The compiler checks the Rust
`From` implementations for both reqwest and http responses, including the
unmanaged policy acquisition. Use `buffered(headers, bytes)` to construct
a payload for either path without implementing a frame driver. It reports
the exact remaining size and transfers the buffer at most once.
`poll_frame` forwards data, trailers and request failures without flattening
them. `next_frame` runs a pending source's wait under the permit. Drivers
must use nonblocking polls and cancellation-aware waits that remember
notifications between poll and wait. Close the response on every path.
The compiler checks the permit guards on `chunk`, `bytes_stream`, `bytes`
and `json` in `response.rs`. The byte readers ignore trailers. Use
`HttpResponse.bounded_stream` for untrusted bodies: it checks exact size
hints before reading and charges each chunk against the same budget as
the process reader. `ByteStream.collect` and `ByteStream.json` consume and
close the stream; manual callers of `next` must close it themselves.
Typed decoding uses Blood's `std.Json`, not arbitrary serde deserializers.
`HttpResponse.text` and `ByteStream.text` detect UTF-8 and UTF-16 BOMs
before consulting the first Content-Type header. The compiler uses
encoding_rs 0.8.35 at translation time to generate 228 label aliases,
29 single-byte tables and packed multibyte mappings. GBK and GB18030
share a table, and ISO-2022-JP reuses the first EUC-JP plane. The resulting
Blood library has no Rust runtime dependency for text decoding. Unknown
labels default to UTF-8. With `R2B_BLOOD_TEST=1`, the decoder test compares
Blood against encoding_rs on streams containing every byte pair, mixed
input, escape sequences and GB18030 four-byte range boundaries.
The `transport.send` lowering consumes a request, prepares its wire body,
and dispatches through the generated client. The direct driver receives
a built request with defaults applied. The routed driver receives the
defaults separately for `Pool.send_authorized` or `Pool.send_with_fallback`.
Both drivers must enforce the request timeout, the absolute monotonic
opening deadline in nanoseconds through header receipt and the private
body replay veto. Drivers own wire I/O; the direct path is unmanaged.
The result retains the original URL, byte limit, deadline and final permit.
Consume it with `Received.execute`, `Received.stream` or `Received.close`.
Successful streams outlive the opening deadline. Call `StreamResponse.close`
even after EOF. The separate `finish_execute` and `finish_stream` adapters
remain available to drivers that already own a framed response.
Use `response-limit FILE NS RESPONSE POLICY_NS --transport DRIVER --budget PACKAGE.response_limit`
to share the same budget with a custom driver generated from the same
Rust inputs. Native drivers and the complete Cargo package remain outside
this command.

The `route_pool` lowering extracts `MAX_CACHED_ROUTES` and checks the
route selection, build and redirect policy methods in
`http-client/src/route_aware_client_pool.rs` against a supported Rust AST.
Blood uses a bounded FIFO instead of choosing an arbitrary HashMap entry
for eviction. The host supplies synchronous route, socket identity and
transport build callbacks. Async task lifetime and cancellation are not
translated.

The HTTP bundle also checks `send_authorized` in
`route_aware_client_pool/execution.rs` before emitting the request and
pool modules. The generated buffered exchange joins per-hop policy
acquisition, route selection, redirect rewriting and deadline checks.
It returns the last response with its network permit. The host supplies
elapsed nanoseconds from a single monotonic origin and an executor that
honors the per-hop timeout and private body replay flag. Use
`Pool.send_with_fallback` for TLS negotiation recovery. Logging and
Windows proxy authentication remain the caller's responsibility.

`rust2blood network-policy CODEX_RS NS` checks the HTTP policy module, the
TUI's destination projection and the two app-server protocol declarations.
It reads the secure scheme matcher and error strings from Rust. Changes to
account binding, endpoint intersection, revocation, or publication control
flow stop generation. The output is a specialized module of the HTTP client.

Blood uses shared mutex state for the controller, linear handles for permits
and cancellable wait flags for subscribers. Use `share()` for independent
lifetimes and `close(move handle)` on each handle. A shared permit unregisters
once, on the last close. A policy reload failure revokes current permits but
keeps the account generation. Invalidation advances it and rejects stale
publications. The change subscriber returns false on cancellation or closure
after the last pending update. `NetworkPermit.run` uses scoped tasks and
requires operations to cooperate with cancellation. An arbitrary blocking
foreign call cannot be interrupted by this adapter.

Run `make network-parity` in codex-infinity-blood to compare mixed sequences
of publications, endpoint decisions, stale loads and revocations against
the original Rust implementation without opening network sockets.

### Inline attachment store

`rust2blood package ../codex-infinity/codex-rs codex-attachment-store codex_attachment_store`
emits the attachment records, Serde representations, error types, store
trait and inline implementation. The compiler checks the production syntax
including the redaction paths, then maps borrowed inputs to Blood values,
emits tagged and flattened JSON fields, and moves the media buffer into
the result. The inline futures contain no suspension points, so their
Blood methods return completed results directly. The two default trait
methods are expanded on the inline implementation. Implementations of the
Blood trait supply all four methods.

This specialization does not provide a general Tokio executor, external
storage backend or tracing subscriber. Debug output uses sorted tag keys
and JSON string escaping. It redacts payloads and download URLs. Wire
serialization retains those fields. The companion CLI's
`make attachment-parity` runs the original store tests and compares
generated JSON, error acceptance and redacted diagnostics with Rust.

### Blocking LRU cache

`rust2blood package ../codex-infinity/codex-rs codex-utils-cache codex_utils_cache`
specializes the checked Tokio, lru and sha1 source pattern. It validates the
production methods, enabled features and runtime guard before emission.
The generated Blood uses a hash map and doubly linked dense slots. A
swap removal repairs both neighbour links and the moved key's map entry.

Callers supply `.Active` or `.Outside` at each operation to represent the
current Rust runtime context. Outside calls bypass persistent storage and
`with_mut` supplies a temporary unbounded cache. A scoped callback replaces
the borrowed mutex guard. Use `BlockingLruCache.close` on ordinary caches.
For the Rust `Arc<OnceLock<V>>` specialization, instantiate with
`OnceCell<V>`, use `get_or_init`, and finish with `close_once`. The cell
outlives eviction while another caller is using it. The factory runs under
the cell lock after releasing the cache lock. `get_cell` and `remove_cell`
return owned handles that need `OnceCell.close`. Borrowed lookups use the
Blood key type directly. The digest helper delegates to the standard
library and `DigestKey` adds hash-map support for the fixed 20-byte key.

The companion CLI runs the upstream tests and compares ordered cache
contents and return values with Rust using `make cache-parity`. This
specialization does not lower arbitrary Tokio futures or third-party
LRU implementations.

### Shared strings and model instructions

`rust2blood package ../codex-infinity/codex-rs codex-utils-cached-str codex_utils_cached_str`
translates the transparent atom wrapper, including string comparison, JSON,
debug formatting, schema and TypeScript metadata. Blood callers supply a
`StringPool` to constructors and decoders, share handles with `share()` and
release them with `close`. Each pool keeps one reference per live long
string. Values of seven UTF-8 bytes or fewer bypass the table. The compiler
derives Unicode debug escape boundaries from its Rust toolchain.
Primitive TypeScript declarations and flattening return typed errors where
the Rust library panics.

`rust2blood model-instructions ../codex-infinity/codex-rs codex_infinity_blood.model_instructions`
checks the selected Rust fields, legacy fallback and personality removal
functions before emitting a catalog projection that uses this package.
It ignores unrelated model fields. Changes to the checked algorithms
require a corresponding compiler update. Run `make cached-str-parity` in
Codex Infinity Blood to compare the generated code against the Rust sources.

### Buffered HTTP request drafts

`rust2blood request-draft "$root/http-client/src" app.request_draft`
emits a Blood adapter for the checked Codex request draft and request
builder methods. Generate sibling `app.redirect` and `app.provider_headers`
modules with the redirect and headers commands. Changes to the Rust
construction, default header, timeout or redirect policies stop generation.

The compiler extracts GET, HEAD, POST and DELETE mappings from the client.
`HttpClient.request` also accepts an explicit method. Configure the request
through `builder.draft` and consume the builder with `RequestBuilder.send`.
The direct callback gets a built request with defaults applied. The
routed callback gets the draft and default headers for deferred resolution.
Both callbacks receive the logging preference. Neither runs on a recorded
builder error. Bulk headers are checked when queued, not deferred until
the routed driver builds the request. Invalid client defaults also prevent
dispatch and release any pending upload without polling it.

Use a parsed HTTP URL and method with `Draft.new`, or move an existing
redirect request into `Draft.from_request`. Queue append and replacement
operations before calling `Draft.build`. URL authentication precedes these
updates. Mark a private body explicitly with `mark_private`. Query input is
a sequence of string pairs, and timeouts use nanoseconds. The builder
returns a typed error on invalid headers or unprotected same-origin mode.

`Built.apply_defaults` runs once before the first send. The caller acquires
a permit and resolves each route, then supplies total elapsed time and
route changes to `prepare_hop`. `Built.redirect` returns an optional next
request or a policy error.

For one-shot uploads, configure the builder first and call
`RequestBuilder.body_stream` with an owned `UploadSource`. This replaces
any buffered body. Consume the result with `StreamingRequest.cancel` or
`StreamingRequest.send`. Both send callbacks receive a built request and
a linear upload; the routed callback also receives unapplied defaults.
Poll only when the transport can accept a chunk. On Pending, wait for
readiness with cancellation and deadline handling in the driver. Close
the upload on every exit. EOF and source errors release the source once.
The generated TLS fallback rejects streaming requests before selecting a
retry client. Redirects may drop the body but never replay the stream.
Socket I/O and task scheduling remain driver responsibilities. See CIB's
`make request-draft-parity` for the offline Rust comparison.

### HTTP and WebSocket cookies

`rust2blood cookies "$root/http-client/src" app.cookies` checks both Rust
cookie modules, extracts the routing names and compiles the infrastructure
allowlist. It requires Blood's `http` package plus sibling `app.hosts` and
`app.redirect` modules. The caller owns a process-scoped infrastructure jar
and supplies configured cookies separately per factory. Pass Unix seconds
to each operation. Pins hold their own cookie jar and connection UUID.
The emitted API uses string headers and refuses unsafe URI forms. Cookie
storage limits and parsing follow Blood's CookieJar. Use the companion
CLI's `make cookie-parity` for the offline Rust comparison.

### Route-scoped TLS fallback

`rust2blood tls-fallback "$root/http-client/src" app.tls_fallback`
generates retry policy for buffered requests from the sibling
`app.request_draft` module. It checks the Codex fallback implementation,
proxy route type, backend enum and retry method. It translates the cache
bound and error markers. Removing a trust veto or broadening the permitted
negotiation failures stops generation.

Enable `Policy.fallback` to allow the pool to select a remembered client.
The `send_with_fallback` classifier must return None for non-request
errors. Its factory must honor `BuildMode.RustlsResolved` with a verified
rustls transport for the supplied route. The pool checks the permit and
remaining deadline before replay and excludes failed or late replies
from the cache. For standalone retries use `RustlsClientCache<V>`.
Use cloneable transport handles for V. Call `select` with the HTTPS URL
and resolved route, and `close` each shared cache handle when done. Cache
entries include host, effective port, proxy URL and exclusions. At capacity,
Blood evicts the oldest destination where Rust permits an arbitrary victim.

Supply the original connection and timeout flags plus the underlying error
sources in order. Exclude the top-level request description, which may
contain a URL. The retry callback receives a buffered replay with the
remaining timeout. It must execute under the original network permit
with normal certificate verification and redirect policy. The cache records
successful transports only, excluding destination-specific Windows proxy
pipes. Socket creation and transport execution belong to the caller.
Run `make tls-parity` in Codex Infinity Blood for a loopback exercise.

### Diagnostic gauges and process measurements

The Cargo translator checks the active `codex-diagnostics` syntax against
`src/diagnostics.rs.in`, including the target-specific process query and
the exact libc dependency contract. Changed guard and counter semantics
are rejected. The generated library uses one explicit Blood registry per
process. Allocate each static gauge once with `Gauge.new(registry, name)`
and use the handle only with its own registry. The mutex protects registration
and updates. Snapshot sorting runs after releasing the lock. A linear guard
requires `defer release(move guard, registry)` for Rust-style scope exit.

The application must provide a `ProcessProbe` service for `snapshot`.
The [Codex Blood host](https://github.com/lee101/codex-infinity-blood)
implements the service with a native OS query. This lowering does not yet
translate arbitrary downstream Rust static declarations or implicit drops.

### Outbound proxy selection

`rust2blood outbound-proxy HTTP_SRC NS` reads `outbound_proxy.rs` and
emits a Blood module next to the generated `tls_fallback` module. It
compiles ordered Rust `or_else` chains, both cache lifetimes and the entry
limit. The compiler checks the surrounding syntax, including the scheme
mapping, bypass handling, upper/lower case precedence and cache key prefix.
Unsupported calls and unrecognized environment variables fail translation.
The generated cache serializes discovery per cache, not reads. A miss
rechecks expiry after acquiring the discovery permit and starts its TTL
after the platform callback returns.

The compiler also reads `native_roots.rs` and the macOS proxy helpers.
It checks default pool eligibility, the manual proxy switches, the trust
read status mapping and the three-domain snapshot shape. It emits the
source domain IDs in user, admin and system order. Call `pool_route` with
the default policy flag, custom trust flag, platform flags and a lazy
manual-proxy lookup. A missing route prevents sharing. Use
`HttpClientReuseKey.matches` to compare the route, each domain's raw bytes
and fallback state, and close each shared key independently.
The `native_roots` module in `http-library` uses
`std.sync.SingleFlight` to share a platform read only while it is running.
Keep one `NativeRootsLoader<RootStore>` for the process and release each
shared result. File and directory overrides bypass sharing, even when the
variable is present but empty. The native adapter reads regular PEM files
up to 16 MiB each, deduplicates DER certificates, and returns import
diagnostics as a count. Blood TLS and rustls can differ in certificate
acceptance. The generated loader does not replace libcurl verification.

Supply a parsed URI scheme to `route`. The caller owns platform discovery
and passes a monotonic nanosecond clock and lookup callback to
`Cache.resolve`. Cache misses serialize under a mutex. The callback must
not reenter the cache. Keys include the full normalized request URL as a
SHA-256 digest. Proxy decisions can contain credentials and have no Show
implementation. The module also exposes a separate fingerprint of the
proxy environment for connection reuse.

The command also reads `outbound_proxy/macos.rs`, validates CFNetwork
candidate selection and compiles the PAC timeout. Generated `choose`
visits candidates in order and invokes a PAC callback only when needed.
It maps HTTPS tunnel proxies to HTTP, brackets bare IPv6 hosts and treats
an empty candidate list as direct. An unsupported list returns unavailable.
The Blood transport supplies native discovery and PAC execution. The
selection API merges unavailable reason codes into one fallback decision.
This remains a partial translation of the HTTP client.

For Windows, the command additionally reads `outbound_proxy/windows.rs`
and the shared parser in `outbound_proxy.rs`. The compiler extracts the
directive aliases from Rust match arms and checks that the two-word
classifier accepts the same set. It verifies the discovery order, automatic
logon flags and bypass rules. The generated module provides
`windows_list`, `windows_bypass` and `windows_route`. The host callback
supplies configured PAC, auto-detection and manual results on demand.
Only the last stage applies the static bypass list. Unsupported proxy
schemes and unavailable settings share the fallback decision. WinHTTP
handles and wide strings remain the host's responsibility.
