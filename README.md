# nsh-vecanim

Native Shell (`nsh` `0.11.1`) vector animation module and `VecAnim` component powered by [`vecanim`](https://crates.io/crates/vecanim), [`vecanim-ir`](https://crates.io/crates/vecanim-ir), [`vecanim-rig`](https://crates.io/crates/vecanim-rig), [`vecanim-mesh`](https://crates.io/crates/vecanim-mesh), and [`vecanim-compiler`](https://crates.io/crates/vecanim-compiler), serving as a high-speed drop-in replacement for `nsh-lottie`.

## Features

- **Unified `VA01` Playback**: Supports Lottie JSON (precomps, track mattes, trim paths, gradients, and optional After Effects `"x"` expression evaluation), animated SVG/SMIL/CSS, precompiled `.va` (`VA01`) binaries, and rigged 2D vector/Inochi2D puppets (`IrPayload::Vector`, `IrPayload::Rigged`, and `IrPayload::BakedFrames`).
- **`nsh-lottie` API Parity**: `loop`, `autoplay`, `playing`, `speed`, `direction`, `progress`, `fit`, `play()`, `pause()`, `stop()`, `seek()`, `seek_ms()`, `go_to_and_play()`, `go_to_and_stop()`, and `set_rig_param()`.
- **Feature Flags (Zero-C Default, Pluggable Expression Engines)**:
  - `default = ["nsh", "compiler"]`: Zero C dependencies and zero QuickJS symbol conflicts with `nsh-js`. Compiles and plays Lottie JSON, animated SVG/SMIL/CSS, `.va` (`VA01`), and rigged 2D puppets directly in Rust and TSX after a plain `nsh add nsh-vecanim`. Lottie `"x"` JS expressions fall back to authored static/keyframed values unless an expression backend is enabled or injected via `compile_lottie_asset_with_expr_engine`.
  - `compiler`: Enables Lottie JSON and SVG/SMIL compilation via `vecanim-compiler` (`default-features = false`). Disabling `compiler` (`--no-default-features --features nsh`) produces a `.va`-playback-only build.
  - `expr-quickjs-jit`: `quickjs-jit` backend sharing `nsh-js`'s QuickJS runtime for Lottie `"x"` expressions without duplicate `JS_*` symbols.
  - `expr-rquickjs`: Official `rquickjs` backend for standalone non-`nsh-js` Rust hosts (mutually exclusive with `expr-quickjs-jit`).
  - Custom evaluators (such as `boa_engine` or a host JS runtime) can be plugged in via `JsExprEngine` / `JsExprEngineFactory` and `compile_lottie_asset_with_expr_engine` without pulling extra dependency trees into `Cargo.lock`.
- **Straight RGBA8 Output**: Vector and rigged frames render directly into `ImageSrc::rgba` via `Pixmap::into_straight_rgba()`, and `BakedFrames` emit canonical SVG markup via `vecanim::emit_svg`.

## Required NSH Capabilities

When loading local animation files via `VecAnim`'s `src` prop, declare `capabilities.fs.read` in `nsh.json`. Inline `lottieJson`, `svg`, `vaBytes`, and `asset:/` URIs require no extra filesystem grant.

On `nsh 0.11.1`, `<VecAnim src="..." />` automatically resolves `${dataDir}`, `${cacheDir}`, and `${homeDir}`. Because `nsh-engine 0.11.1` only injects `AppDirs` (not `Bundle::system_paths`) into component `EngineContext`, hosts that want `<VecAnim src="${pluginDir}/..." />` (or relative capability roots) must inject `TrustedPaths` via `EngineConfig::context.with(paths)`. In TSX/JS bundles, `VecAnimCompiler.loadFile(src, loops?)` receives the VM's full `System` (including `Bundle::with_system_paths()`) directly from `nsh-engine`.

## Upstream `nsh 0.11.1` Limitations

The following behaviors are bounded by the locked `nsh-core 0.11.1`, `nsh-engine 0.11.1`, and `nsh-testing 0.11.1` APIs:

- **Component `asset:/` symlink containment**: `<VecAnim src="asset:/..." />` loads bundled assets through `nsh_core::element::fetch()`, which delegates to the host's `Assets::read` implementation after `nsh-engine`'s lexical URI check. Enforcing directory-root symlink containment on `asset:/` fetches is the responsibility of the host `Assets::read` implementation.
- **Handle-confined synchronous file opening**: `nsh_core::element::System::readable_file()` returns a `PathBuf` rather than a capability-confined file handle. For directory-backed `asset:/` loads, `nsh-vecanim` verifies canonical containment, opens non-blockingly, and re-verifies post-open identity (`dev`/`ino` on Unix), but kernel-enforced directory-handle confinement requires an upstream handle-returning API in `nsh-core`.
- **Unsearchable subdirectories inside granted roots**: `nsh-core 0.11.1`'s `System::readable_file()` discards `canonicalize()` errors (such as `EACCES` on a subdirectory lacking search permission) and reports `ENOENT` when no other granted root matches. `nsh-vecanim` preserves `EACCES` directly whenever `readable_file()` or `open()` surfaces it.
- **`VecAnimCompiler.loadFile("asset:/...")` under `nsh test`**: `nsh-testing 0.11.1`'s `DirectoryAssets` implements `Assets::read` without overriding `Assets::base()` (which returns `None`), so `System.asset_base` is `None` in `nsh test` VM sessions even though `fetch("asset:/...")` succeeds. Use `fetch` / `<VecAnim src="asset:/..." />` or configure `System::with_asset_base(...)` when testing synchronous `loadFile("asset:/...")`.

## Usage

```tsx
import { VecAnim } from "nsh-vecanim";

export function Loader() {
  return (
    <VecAnim
      lottieJson={myLottieJson}
      autoplay
      loop
      speed={1.0}
      onReady={(e) => console.log(e.info.durationMs)}
    />
  );
}
```

## Examples

Complete, standalone Native Shell (`0.11.1`) TSX example application lives under [`examples/`](examples/README.md):

- [`examples/vecanim-showcase`](examples/vecanim-showcase): Interactive `<VecAnim />` showcase compiling and playing inline Lottie JSON, animated SVG/SMIL, and `VA01` binary animations directly from TSX with `VecAnimCompiler.compileLottie` / `inspect`, Play/Pause, Loop, Speed (0.5x / 1x / 2x), and Fit (Contain / Cover) controls plus live `onReady` metadata and frame telemetry.

## Development

This repository uses [devenv](https://devenv.sh/) (native 2.x workflow) with:

- Pinned Rust toolchain in `rust-toolchain.toml` (`1.99.1`, MSRV `1.97`) via `oxalica/rust-overlay`
- Nightly `rustfmt` (`RUSTFMT`) and `taplo` for Rust and TOML formatting
- Native Shell CLI (`nsh 0.11.1`) via [`honsunrise/nsh-nix`](https://github.com/honsunrise/nsh-nix)

Enter the shell or run project commands directly (works identically in CI without direnv):

```sh
# Enter interactive development shell
devenv shell

# Verify tools provided by the environment
devenv shell -- nsh --version

# Format TOML and Rust sources
devenv shell -- taplo format
devenv shell -- cargo fmt --all

# Run the full check suite (taplo, rustfmt, clippy, and tests)
devenv shell rust-check
```

## Verification

```bash
nix-shell -p gcc --run "cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings && cargo test --all-targets"
```
