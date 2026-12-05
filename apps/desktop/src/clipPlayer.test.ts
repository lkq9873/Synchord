// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { playStackedClip } from "./clipPlayer";

// jsdom has neither WebGL nor video: the context is a stand-in that takes
// every call, and the test plays the video's part. What is measured is
// Chromium's own (headless Edge 157): a clip of one frame fires
// `loadeddata`, then `pause`, rejects play() with AbortError ("interrupted
// by end of playback") and fires `ended`; one of two frames plays first.
const gl = new Proxy({}, { get: (_target, key) => (key === "getProgramParameter" ? () => true : typeof key === "string" && /^[A-Z0-9_]+$/.test(key) ? 0 : () => ({})) });
let refusal: DOMException;

beforeEach(() => {
  vi.stubGlobal("WebGLRenderingContext", class {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(gl as never);
  vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(() => Promise.reject(refusal));
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  Object.assign(HTMLVideoElement.prototype, { requestVideoFrameCallback: () => 1, cancelVideoFrameCallback: () => undefined });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

function start() {
  const onFrame = vi.fn();
  const onFailure = vi.fn();
  const onEnded = vi.fn();
  const canvas = document.createElement("canvas");
  document.body.append(canvas);
  const playback = playStackedClip(canvas, { src: "gemini-agent-enter.webm", width: 592, height: 1000 }, onFrame, onFailure, { loop: false, onEnded });
  const video = document.querySelector("video")!;
  return { playback, video, onFrame, onFailure, onEnded };
}

it("goes on after a part that ends before it starts to play (Gemini's one-frame way into her Agent loop)", async () => {
  refusal = new DOMException("The play() request was interrupted by end of playback.", "AbortError");
  const { playback, video, onFrame, onFailure, onEnded } = start();
  expect(playback).toBeDefined();
  video.dispatchEvent(new Event("loadeddata"));
  await Promise.resolve();
  await Promise.resolve();
  video.dispatchEvent(new Event("ended"));
  expect(onFrame).toHaveBeenCalledTimes(1);
  expect(onFailure).not.toHaveBeenCalled();
  expect(onEnded).toHaveBeenCalledTimes(1);
});

it("still gives up on a clip the browser will not play", async () => {
  refusal = new DOMException("play() can only be initiated by a user gesture.", "NotAllowedError");
  const { video, onFailure, onEnded } = start();
  video.dispatchEvent(new Event("loadeddata"));
  await Promise.resolve();
  await Promise.resolve();
  video.dispatchEvent(new Event("ended"));
  expect(onFailure).toHaveBeenCalledTimes(1);
  expect(onEnded).not.toHaveBeenCalled();
});
