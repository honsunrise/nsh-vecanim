import { expect, open, test } from "nsh/test";

test("renders VecAnim metadata and updates playback controls", async () => {
  const app = await open("./App.tsx");

  await app.waitFor("text:Ready: 120x120 · 1000ms · 60fps · vector");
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

  await app.press("Play / Pause");
  await app.waitFor("text:Playback: playing | loop=off | speed=2x | fit=cover");
});
