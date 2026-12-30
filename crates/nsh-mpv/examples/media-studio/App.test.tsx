import { expect, open, test } from "nsh/test";

test("inspects real MP3 metadata/cover art, converts subtitles, shifts timeline, and inspects MPV deck", async () => {
  const app = await open("./App.tsx", { platform: "linux", width: 1040, height: 740 });

  await app.waitFor("text:MPV Media Studio");

  // 1. Metadata & Cover Art tab: verify live lofty inspection + embedded PNG cover art
  await app.waitUntil(
    () => app.texts().some((line) => line.includes("Aurora Over Tokyo") && line.includes("LibMpv Studio")),
    { timeout: 5000 },
  );
  expect(app.texts().some((line) => line.includes("Cover Art: image/png · 69 bytes"))).toBe(true);
  expect(app.texts().some((line) => line.includes("44100 Hz"))).toBe(true);

  // 2. Subtitle Converter & Sync tab: convert ASS -> WebVTT, shift +500ms, apply FPS stretch
  await app.press("Subtitle Converter");
  await app.waitFor("text:Subtitle Converter & Framerate Sync");

  await app.press("Format: VTT");
  await app.waitUntil(() => app.texts().some((line) => line.startsWith("WEBVTT")), { timeout: 5000 });
  expect(app.texts().some((line) => line.includes("<v Alice>"))).toBe(true);

  await app.press("Shift +500ms");
  await app.waitUntil(() => app.texts().some((line) => line.includes("Offset: 500ms")), {
    timeout: 5000,
  });
  expect(app.texts().some((line) => line.includes("00:00:01.500 --> 00:00:04.500"))).toBe(true);

  await app.press("Apply 23.976->25fps");
  await app.waitUntil(() => app.texts().some((line) => line.includes("PAL")), {
    timeout: 5000,
  });
  await app.press("Reset FPS Scale");
  await app.press("Reset Offset");

  // 3. Timeline & Cue Search tab: active cue banner, scrubber jump, and live full-text search
  await app.press("Timeline & Search");
  await app.waitFor("text:Interactive Playback Scrubber");
  expect(
    app.texts().some((line) => line.includes("[Alice] Welcome to Media Studio / Pure-Rust Subtitle Engine")),
  ).toBe(true);

  await app.press("Jump Timeline");
  await app.waitUntil(
    () => app.texts().some((line) => line.includes("[Bob] Frame-accurate 23.976fps to 25fps sync")),
    { timeout: 5000 },
  );

  await app.type("id:sub-search-input", "lofty");
  await app.waitUntil(() => app.texts().some((line) => line.includes("Matches: 1")), {
    timeout: 5000,
  });

  // 4. MPV Control Deck tab: libmpv dynamic library probe & transport overview
  await app.press("MPV Control Deck");
  await app.waitFor("text:libmpv Dynamic Runtime Probe");
  expect(app.texts().some((line) => line.includes("Playback & Transport Capabilities"))).toBe(true);
});
