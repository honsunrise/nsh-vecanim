import { expect, open, test } from "nsh/test";

test("plays inline Lottie JSON, animated SVG, and VA01 directly from TSX", async () => {
  const app = await open("./App.tsx");

  await app.waitFor("text:Ready [lottie]: 120x120 · 1000ms · 60fps · vector");
  expect(
    app.texts().some((line) => line === "Playback: playing | loop=on | speed=1x | fit=contain"),
  ).toBe(true);

  await app.press("Play / Pause");
  await app.waitFor("text:Playback: paused | loop=on | speed=1x | fit=contain");

  await app.press("Toggle Loop");
  await app.waitFor("text:Playback: paused | loop=off | speed=1x | fit=contain");

  await app.press("Speed 2x");
  await app.waitFor("text:Playback: paused | loop=off | speed=2x | fit=contain");

  await app.press("Fit Cover");
  await app.waitFor("text:Playback: paused | loop=off | speed=2x | fit=cover");

  await app.press("Animated SVG");
  await app.waitFor("text:Ready [svg]: 120x120 · 1200ms · 30fps · vector");

  await app.press("VA01 Binary");
  await app.waitFor("text:Ready [va01]: 120x120 · 1000ms · 60fps · vector");

  await app.press("Play / Pause");
  await app.waitFor("text:Playback: playing | loop=off | speed=2x | fit=cover");
  expect(app.texts().some((line) => line.startsWith("Error:"))).toBe(false);
});
