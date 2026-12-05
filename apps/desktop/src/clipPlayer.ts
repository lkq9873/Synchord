import type { CompanionClip } from "./companionClips";

const VERTEX = "attribute vec2 p; varying vec2 uv; void main() { uv = vec2((p.x + 1.0) / 2.0, (1.0 - p.y) / 2.0); gl_Position = vec4(p, 0.0, 1.0); }";

/**
 * The two halves put back together. The alpha's darkest and brightest few
 * percent are VP9's noise around nothing and solid, so they become exactly
 * that; the colour, premultiplied by the alpha the clip was encoded with, is
 * premultiplied again by the one shown and never exceeds it.
 */
const FRAGMENT = "precision mediump float; uniform sampler2D t; varying vec2 uv; void main() { vec3 c = texture2D(t, vec2(uv.x * 0.5, uv.y)).rgb; float raw = texture2D(t, vec2(0.5 + uv.x * 0.5, uv.y)).r; float a = clamp((raw - 0.04) / 0.92, 0.0, 1.0); vec3 k = raw > 0.004 ? c * (a / raw) : vec3(0.0); gl_FragColor = vec4(min(k, vec3(a)), a); }";

export interface ClipPlayback {
  /** The most solid alpha, 0 to 1, of the last frame drawn within `radius` CSS pixels of (`x`, `y`), measured from the canvas's top left. */
  alphaAround(x: number, y: number, radius: number): number;
  stop(): void;
}

/**
 * Plays a stacked clip, round and round or once (`play`), into `canvas` at the canvas's own size in
 * device pixels. With WebGL 2 the frame is mipmapped, so a clip shown at a
 * third of its height is averaged rather than sampled sparsely and does not
 * shimmer at its edges. `onFrame` follows the first frame drawn; `onDrawn`,
 * every frame drawn, with its time in the clip (a walk's steps are counted
 * from it); `onFailure`, a clip or a context that cannot play, after which
 * nothing more is drawn.
 *
 * Undefined where there is no WebGL (jsdom among them): the caller keeps its
 * still. The video stays in the document, hidden: that is how its frames were
 * measured to arrive at the clip's own rate (23.7 of 24 a second), and a
 * video outside the document is not promised them.
 */
export function playStackedClip(canvas: HTMLCanvasElement, clip: CompanionClip, onFrame: () => void, onFailure: () => void, play: { loop: boolean; onEnded?: () => void; onDrawn?: (mediaTime: number) => void } = { loop: true }): ClipPlayback | undefined {
  if (typeof WebGLRenderingContext === "undefined") return undefined;
  // The drawing is kept after it is shown, so where the pointer is can be
  // read from it between frames (`alphaAround`).
  const options: WebGLContextAttributes = { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false, preserveDrawingBuffer: true };
  const gl = (canvas.getContext("webgl2", options) ?? canvas.getContext("webgl", options)) as WebGLRenderingContext | null;
  if (!gl) return undefined;
  const mipmapped = typeof WebGL2RenderingContext !== "undefined" && gl instanceof WebGL2RenderingContext;
  const program = gl.createProgram();
  const shaders = [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]].map(([type, source]) => {
    const shader = gl.createShader(type as number)!;
    gl.shaderSource(shader, source as string);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
    return shader;
  });
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    for (const shader of shaders) gl.deleteShader(shader);
    gl.deleteProgram(program);
    return undefined;
  }
  gl.useProgram(program);
  const corners = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, corners);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const position = gl.getAttribLocation(program, "p");
  gl.enableVertexAttribArray(position);
  gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mipmapped ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

  const video = document.createElement("video");
  video.muted = true;
  video.loop = play.loop;
  video.playsInline = true;
  video.preload = "auto";
  video.hidden = true;
  let stopped = false;
  let drawn = false;
  let waiting: number | undefined;
  const draw = (mediaTime: number) => {
    const ratio = window.devicePixelRatio || 1;
    const width = Math.max(1, Math.round(canvas.clientWidth * ratio));
    const height = Math.max(1, Math.round(canvas.clientHeight * ratio));
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    gl.viewport(0, 0, width, height);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, video);
    if (mipmapped) gl.generateMipmap(gl.TEXTURE_2D);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    if (!drawn) {
      drawn = true;
      onFrame();
    }
    play.onDrawn?.(mediaTime);
  };
  const next = () => {
    if (stopped) return;
    waiting = video.requestVideoFrameCallback((_now, metadata) => {
      draw(metadata.mediaTime);
      next();
    });
  };
  const fail = () => {
    if (stopped) return;
    playback.stop();
    onFailure();
  };
  const playback: ClipPlayback = {
    alphaAround(x, y, radius) {
      if (stopped || !drawn) return 0;
      const ratio = canvas.width / Math.max(1, canvas.clientWidth);
      const reach = Math.max(0, Math.round(radius * ratio));
      const column = Math.round(x * ratio);
      const row = canvas.height - 1 - Math.round(y * ratio);
      const left = Math.max(0, column - reach);
      const bottom = Math.max(0, row - reach);
      const width = Math.min(canvas.width, column + reach + 1) - left;
      const height = Math.min(canvas.height, row + reach + 1) - bottom;
      if (width <= 0 || height <= 0) return 0;
      const pixels = new Uint8Array(width * height * 4);
      gl.readPixels(left, bottom, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      let most = 0;
      for (let index = 3; index < pixels.length; index += 4) most = Math.max(most, pixels[index]);
      return most / 255;
    },
    stop() {
      if (stopped) return;
      stopped = true;
      if (waiting !== undefined) video.cancelVideoFrameCallback(waiting);
      video.pause();
      video.removeAttribute("src");
      video.load();
      video.remove();
      canvas.removeEventListener("webglcontextlost", fail);
      // The context itself is left to the canvas: React mounts an effect
      // twice in development, and a canvas whose context was lost on purpose
      // hands the second mount that same lost context.
      gl.deleteTexture(texture);
      gl.deleteBuffer(corners);
      for (const shader of shaders) gl.deleteShader(shader);
      gl.deleteProgram(program);
    },
  };
  canvas.addEventListener("webglcontextlost", fail);
  video.addEventListener("error", fail);
  // A clip that plays once says so at its end; its last frame stays drawn
  // until the next clip's first replaces it (the drawing buffer is kept).
  if (!play.loop) video.addEventListener("ended", () => { if (!stopped) play.onEnded?.(); }, { once: true });
  video.addEventListener("loadeddata", () => {
    if (stopped) return;
    draw(video.currentTime);
    next();
    // A part of a frame or so can reach its end before play() settles:
    // Chromium then rejects play() ("interrupted by end of playback") and
    // says `ended` all the same. Gemini's way into her Agent loop is one
    // frame, and taken for a failure it left her standing still. A pause
    // rejects alike, but only `stop` pauses. Anything else is a failure.
    void video.play().catch((error: unknown) => {
      if (error instanceof DOMException && error.name === "AbortError") return;
      fail();
    });
  }, { once: true });
  video.src = clip.src;
  document.body.append(video);
  return playback;
}
