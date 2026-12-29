# nsh-vecanim

Native Shell (`nsh` `0.11.1`) vector animation module and `VecAnim` component powered by [`vecanim`](https://crates.io/crates/vecanim), [`vecanim-ir`](https://crates.io/crates/vecanim-ir), [`vecanim-rig`](https://crates.io/crates/vecanim-rig), [`vecanim-mesh`](https://crates.io/crates/vecanim-mesh), and [`vecanim-compiler`](https://crates.io/crates/vecanim-compiler), serving as a high-speed drop-in replacement for `nsh-lottie`.

## Features

- **Unified `VA01` Playback**: Supports Lottie JSON (with expression evaluation, precomps, track mattes, trim paths, and gradients), animated SVG/SMIL/CSS, precompiled `.va` (`VA01`) binaries, and rigged 2D vector/Inochi2D puppets (`IrPayload::Vector`, `IrPayload::Rigged`, and `IrPayload::BakedFrames`).
- **`nsh-lottie` API Parity**: `loop`, `autoplay`, `playing`, `speed`, `direction`, `progress`, `fit`, `play()`, `pause()`, `stop()`, `seek()`, `seek_ms()`, `go_to_and_play()`, `go_to_and_stop()`, and `set_rig_param()`.
- **Feature Flags**:
  - `default = ["nsh", "compiler"]`
  - `compiler`: Enables ahead-of-time Lottie JSON and SVG/SMIL compilation via `vecanim-compiler`. Disabling `compiler` (`--no-default-features --features nsh`) produces a zero-C `.va`-playback-only build.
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
- **`compiler` feature alongside `nsh-js 0.11.1`**: `vecanim-compiler 0.2.1` links `rquickjs-sys 0.15.0` while `nsh-js 0.11.1` links `quickjs-jit-sys 0.15.3`, both exporting unprefixed QuickJS C symbols (`JS_*`). JS/TSX hosts linking `nsh-js` should build `nsh-vecanim` with `--no-default-features --features nsh` and play precompiled `VA01` assets.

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

- [`examples/vecanim-showcase`](examples/vecanim-showcase): Interactive `<VecAnim />` showcase playing an inline precompiled `VA01` animation with `VecAnimCompiler.inspect`, Play/Pause, Loop, Speed (0.5x / 1x / 2x), and Fit (Contain / Cover) controls plus live `onReady` metadata and frame telemetry.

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
