# nsh-vecanim Examples

Standalone [Native Shell (NSH)](https://nsh.dev) (`0.11.1`) TSX application demonstrating interactive vector animation playback with `<VecAnim />` and `VecAnimCompiler.inspect`.

| Example | APIs Demonstrated | Capabilities |
| --- | --- | --- |
| [`vecanim-showcase`](./vecanim-showcase) | `<VecAnim />`, inline `vaBytes` (`VA01`), `VecAnimCompiler.inspect`, `playing`, `loop`, `speed`, `fit`, `onReady`, `onFrame`, `onError` | `windows` |

## Integrating `nsh-vecanim` into Your NSH App

Add `nsh-vecanim` to your app's `nsh.json` via the NSH CLI:

```sh
nsh add --path /path/to/nsh-vecanim
```

Inline `vaBytes`, `lottieJson`, `svg`, and `asset:/` sources require no extra filesystem capability grants. Declare `capabilities.fs.read` only when loading local files from disk via `src`:

```json
{
  "capabilities": {
    "windows": true
  },
  "dependencies": {
    "nsh-vecanim": {
      "path": "../.."
    }
  }
}
```

> **Note (`rquickjs-sys` vs `quickjs-jit-sys`):** `vecanim-compiler 0.2.1` links `rquickjs-sys 0.15.0` while `nsh-js 0.11.1` links `quickjs-jit-sys 0.15.3`, and both export identical unprefixed QuickJS C symbols (`JS_*`). Native NSH JS/TSX hosts should link `nsh-vecanim` with `default-features = false, features = ["nsh"]` and play precompiled `VA01` assets (compiled ahead of time via `vecanimc` / `vecanim-compiler`).

## Running the Example

Launch the interactive showcase with the NSH CLI:

```sh
devenv shell -- nsh run examples/vecanim-showcase
```

## Automated Headless Verification

The example application (`App.tsx` and `App.test.tsx`) is verified end-to-end by the `nsh-vecanim-examples-e2e` workspace harness (`crates/examples-e2e`), which links `nsh-vecanim` with `default-features = false, features = ["nsh"]` alongside `nsh-testing` (`bundle` feature):

```sh
devenv shell -- cargo test --locked -p nsh-vecanim-examples-e2e --test examples_e2e
```
