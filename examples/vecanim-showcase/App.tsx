import { mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { VecAnim, VecAnimCompiler, type VecAnimFit } from "nsh-vecanim";

// Precompiled VA01 binary IR (120x120, 1000 ms, 60 fps, looping 2-layer animated vector badge)
// compiled from Lottie JSON via vecanim-compiler so playback runs in zero-C VA01 mode without
// requiring the optional `compiler` feature.
const SHOWCASE_VA01_BYTES = new Uint8Array([
  86, 65, 48, 49, 5, 0, 48, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 240, 66, 0, 0, 240, 66, 1, 0, 0, 240,
  66, 1, 0, 0, 240, 66, 1, 60, 3, 0, 0, 122, 68, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 193, 2, 6, 34, 0,
  0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 0, 0, 112, 66, 0, 0, 112, 66, 0, 0, 128,
  63, 1, 0, 0, 2, 3, 34, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0,
  0, 0, 0, 0, 128, 63, 1, 0, 0, 4, 5, 34, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63,
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 1, 0, 0, 3, 4, 89, 1, 1, 0, 0, 64, 194, 0, 0, 192, 193, 0,
  0, 192, 66, 0, 0, 64, 66, 0, 0, 64, 65, 0, 0, 64, 65, 1, 1, 255, 245, 232, 224, 0, 0, 128, 63, 0,
  0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 128, 64, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0,
  0, 0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 1, 0, 0, 34, 0, 0, 0, 128, 63,
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 1, 0, 0, 5, 6, 89,
  1, 1, 0, 0, 128, 193, 0, 0, 128, 193, 0, 0, 0, 66, 0, 0, 0, 66, 0, 0, 0, 65, 0, 0, 0, 65, 1, 1,
  255, 245, 133, 38, 0, 0, 128, 63, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 128, 64, 0, 0, 0,
  0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128,
  63, 1, 0, 0, 1, 0, 0, 2, 1, 0, 1, 0, 56, 1, 1, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 8, 0,
  232, 7, 3, 0, 0, 1, 0, 0, 240, 65, 0, 0, 112, 66, 244, 3, 0, 1, 0, 0, 180, 66, 0, 0, 112, 66,
  244, 3, 0, 1, 0, 0, 240, 65, 0, 0, 112, 66,
]);

function ActionButton(props: { label: string; active?: boolean; onPress: () => void }) {
  const baseClass = props.active
    ? "rounded-md bg-primary px-3 py-2 active:bg-primary/90"
    : "rounded-md border border-border bg-secondary px-3 py-2";
  const textClass = props.active ? "text-primary-foreground" : "text-secondary-foreground";
  return (
    <View role="button" onPress={props.onPress} class={baseClass}>
      <Text class={textClass}>{props.label}</Text>
    </View>
  );
}

function App() {
  const headerInfo = VecAnimCompiler.inspect(SHOWCASE_VA01_BYTES);
  const playing = signal(true);
  const looping = signal(true);
  const speed = signal(1);
  const fit = signal<VecAnimFit>("contain");
  const readySummary = signal("Loading vector animation...");
  const frameSummary = signal("Frame: 0ms (0%)");
  const errorSummary = signal("");

  return (
    <Scroll class="flex-1 bg-background">
      <View class="p-6 gap-4">
        <Text class="text-2xl font-semibold text-foreground">Vector Animation Showcase</Text>
        <Text class="text-sm text-muted-foreground">
          {`Self-contained VA01 binary (${SHOWCASE_VA01_BYTES.length} bytes, ${headerInfo.nodeCount} nodes, ${headerInfo.trackCount} track) rendered live with VecAnim.`}
        </Text>

        <View class="items-center justify-center rounded-md border border-border bg-card p-4">
          <View class="h-40 w-64 items-center justify-center">
            <VecAnim
              vaBytes={SHOWCASE_VA01_BYTES}
              playing={playing()}
              autoplay
              loop={looping()}
              speed={speed()}
              fit={fit()}
              renderWidth={160}
              renderHeight={160}
              class="h-40 w-64"
              onReady={(ev) => {
                const fpsText = ev.info.fps !== undefined && ev.info.fps !== null
                  ? `${Math.round(ev.info.fps)}fps`
                  : "static";
                readySummary.set(
                  `Ready: ${Math.round(ev.info.width)}x${Math.round(ev.info.height)} · ${ev.info.durationMs}ms · ${fpsText} · ${ev.info.payloadKind}`,
                );
              }}
              onFrame={(ev) => {
                frameSummary.set(`Frame: ${ev.timeMs}ms (${Math.round(ev.progress * 100)}%)`);
              }}
              onError={(ev) => {
                errorSummary.set(`Error: ${ev.message}`);
              }}
            />
          </View>
        </View>

        <View class="flex-row gap-3">
          <ActionButton
            label="Play / Pause"
            active={playing()}
            onPress={() => playing.set(!playing())}
          />
          <ActionButton
            label="Toggle Loop"
            active={looping()}
            onPress={() => looping.set(!looping())}
          />
        </View>

        <View class="flex-row gap-3">
          <ActionButton
            label="Speed 0.5x"
            active={speed() === 0.5}
            onPress={() => speed.set(0.5)}
          />
          <ActionButton
            label="Speed 1x"
            active={speed() === 1}
            onPress={() => speed.set(1)}
          />
          <ActionButton
            label="Speed 2x"
            active={speed() === 2}
            onPress={() => speed.set(2)}
          />
        </View>

        <View class="flex-row gap-3">
          <ActionButton
            label="Fit Contain"
            active={fit() === "contain"}
            onPress={() => fit.set("contain")}
          />
          <ActionButton
            label="Fit Cover"
            active={fit() === "cover"}
            onPress={() => fit.set("cover")}
          />
        </View>

        <View class="gap-1 rounded-md border border-border bg-card p-4">
          <Text class="text-sm font-medium text-foreground">{readySummary()}</Text>
          <Text class="text-sm text-foreground">
            {`Playback: ${playing() ? "playing" : "paused"} | loop=${looping() ? "on" : "off"} | speed=${speed()}x | fit=${fit()}`}
          </Text>
          <Text class="text-xs text-muted-foreground">{frameSummary()}</Text>
          {errorSummary() ? <Text class="text-xs text-destructive">{errorSummary()}</Text> : null}
        </View>
      </View>
    </Scroll>
  );
}

mount(() => (
  <Window id="main" title="nsh-vecanim Showcase" width={680} height={580}>
    {App}
  </Window>
));
