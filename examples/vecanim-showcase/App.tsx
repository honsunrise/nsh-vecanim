import { mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { VecAnim, VecAnimCompiler, type VecAnimFit } from "nsh-vecanim";

// Real inline Lottie (Bodymovin) JSON (120x120, 60 fps, 1000 ms) compiled directly at runtime
// by nsh-vecanim's default zero-C `compiler` feature after a plain `nsh add nsh-vecanim`.
const SHOWCASE_LOTTIE_JSON = JSON.stringify({
  v: "5.7.4",
  fr: 60,
  ip: 0,
  op: 60,
  w: 120,
  h: 120,
  nm: "pulse-badge",
  ddd: 0,
  assets: [],
  layers: [
    {
      ddd: 0,
      ind: 1,
      ty: 4,
      nm: "badge",
      sr: 1,
      ks: {
        o: { a: 0, k: 100 },
        r: { a: 0, k: 0 },
        p: {
          a: 1,
          k: [
            { t: 0, s: [30, 60, 0], e: [90, 60, 0], i: { x: [0.5], y: [0.5] }, o: { x: [0.5], y: [0.5] } },
            { t: 30, s: [90, 60, 0], e: [30, 60, 0], i: { x: [0.5], y: [0.5] }, o: { x: [0.5], y: [0.5] } },
            { t: 60, s: [30, 60, 0] },
          ],
        },
        a: { a: 0, k: [0, 0, 0] },
        s: { a: 0, k: [100, 100, 100] },
      },
      shapes: [
        {
          ty: "rc",
          p: { a: 0, k: [0, 0] },
          s: { a: 0, k: [64, 64] },
          r: { a: 0, k: 14 },
        },
        {
          ty: "fl",
          c: { a: 0, k: [0.15, 0.52, 0.96, 1] },
          o: { a: 0, k: 100 },
        },
      ],
      ip: 0,
      op: 60,
      st: 0,
    },
  ],
});

// Animated SVG/SMIL document compiled at runtime into VA01.
const SHOWCASE_ANIMATED_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 120" width="120" height="120">
  <rect x="20" y="20" width="80" height="80" rx="16" fill="#10b981">
    <animate attributeName="opacity" values="0.35;1;0.35" dur="1.2s" repeatCount="indefinite" />
  </rect>
</svg>`;

type SourceMode = "lottie" | "svg" | "va01";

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
  const compiledVaBytes = VecAnimCompiler.compileLottie(SHOWCASE_LOTTIE_JSON, true);
  const headerInfo = VecAnimCompiler.inspect(compiledVaBytes);
  const sourceMode = signal<SourceMode>("lottie");
  const playing = signal(true);
  const looping = signal(true);
  const speed = signal(1);
  const fit = signal<VecAnimFit>("contain");
  const readySummary = signal("Loading vector animation...");
  const frameSummary = signal("Frame: 0ms (0%)");
  const errorSummary = signal("");

  const handleReady = (ev: {
    info: { width: number; height: number; durationMs: number; fps?: number | null; payloadKind: string };
  }) => {
    const fpsText = ev.info.fps !== undefined && ev.info.fps !== null
      ? `${Math.round(ev.info.fps)}fps`
      : "static";
    readySummary.set(
      `Ready [${sourceMode()}]: ${Math.round(ev.info.width)}x${Math.round(ev.info.height)} · ${ev.info.durationMs}ms · ${fpsText} · ${ev.info.payloadKind}`,
    );
  };

  return (
    <Scroll class="flex-1 bg-background">
      <View class="p-6 gap-4">
        <Text class="text-2xl font-semibold text-foreground">Vector Animation Showcase</Text>
        <Text class="text-sm text-muted-foreground">
          {`Live Lottie JSON, animated SVG, and VA01 playback (${compiledVaBytes.length}B compiled VA01, ${headerInfo.nodeCount} nodes, ${headerInfo.trackCount} track).`}
        </Text>

        <View class="flex-row gap-3">
          <ActionButton
            label="Lottie JSON"
            active={sourceMode() === "lottie"}
            onPress={() => {
              errorSummary.set("");
              sourceMode.set("lottie");
            }}
          />
          <ActionButton
            label="Animated SVG"
            active={sourceMode() === "svg"}
            onPress={() => {
              errorSummary.set("");
              sourceMode.set("svg");
            }}
          />
          <ActionButton
            label="VA01 Binary"
            active={sourceMode() === "va01"}
            onPress={() => {
              errorSummary.set("");
              sourceMode.set("va01");
            }}
          />
        </View>

        <View class="items-center justify-center rounded-md border border-border bg-card p-4">
          <View class="h-40 w-64 items-center justify-center">
            <VecAnim
              lottieJson={sourceMode() === "lottie" ? SHOWCASE_LOTTIE_JSON : undefined}
              svg={sourceMode() === "svg" ? SHOWCASE_ANIMATED_SVG : undefined}
              vaBytes={sourceMode() === "va01" ? compiledVaBytes : undefined}
              playing={playing()}
              autoplay
              loop={looping()}
              speed={speed()}
              fit={fit()}
              renderWidth={160}
              renderHeight={160}
              class="h-40 w-64"
              onReady={handleReady}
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
  <Window id="main" title="nsh-vecanim Showcase" width={680} height={620}>
    {App}
  </Window>
));
