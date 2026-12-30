# nsh-vecanim Examples

Standalone [Native Shell (NSH)](https://nsh.dev) (`0.12.0`) TSX application demonstrating interactive Lottie JSON, animated SVG, and `VA01` vector animation playback with `<VecAnim />` and `VecAnimCompiler`.

| Example | APIs Demonstrated | Capabilities |
| --- | --- | --- |
| [`vecanim-showcase`](./vecanim-showcase) | `<VecAnim />`, inline `lottieJson`, `svg`, and `vaBytes` (`VA01`), `VecAnimCompiler.compileLottie`, `VecAnimCompiler.inspect`, `playing`, `loop`, `speed`, `fit`, `onReady`, `onFrame`, `onError` | `windows` |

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

> **Expression backends:** Default features (`nsh` + `compiler`) compile Lottie JSON and animated SVG with zero C dependencies and zero QuickJS symbol conflicts alongside `nsh-js`. If your Lottie JSON files use After Effects `"x"` JavaScript expressions, opt into `expr-quickjs-jit` (shares `nsh-js`'s QuickJS symbols) or plug in any JS engine (e.g. `boa_engine`) via `JsExprEngine` / `compile_lottie_asset_with_expr_engine`.

## Running the Example

Launch the interactive showcase with the NSH CLI:

```sh
devenv shell -- nsh run examples/vecanim-showcase
```

## Automated Headless Verification

The example application (`App.tsx` and `App.test.tsx`) is verified end-to-end by the `nsh-vecanim-examples-e2e` workspace harness (`crates/examples-e2e`), which links `nsh-vecanim` with its default features (`nsh` + `compiler`) directly alongside `nsh-testing` (`bundle` feature):

```sh
devenv shell -- cargo test --locked -p nsh-vecanim-examples-e2e --test examples_e2e
```
