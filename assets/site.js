(() => {
"use strict";
// Which of Synchord-chan's clips plays, and when the next one starts.
//
// This is the app's own director (apps/desktop/src/clipDirector.ts) in plain
// JavaScript, with the app's clip table for her (companionClips.ts) cut to the
// clips this page carries: her four loops, the reactions to a turn's end and
// to a touch, her doze, and her focused form for a long task with the change
// into it and back. Every clip is played forwards, as it is, and each begins
// where the one before it ended: nothing is reversed, and nothing is faded.
//
// One thing is the page's own. Her thinking does not come back to where it
// began, and the app plays that round there and back; here she leaves the
// pose and takes it up again instead, so that no clip of hers runs backwards.

const CLIP = (name) => ({ name, width: 374, height: 640 });
const HELD = (scene, parts, more = {}) => ({ ...Object.fromEntries(parts.map((part) => [part, CLIP(`${scene}-${part}`)])), ...more });

const SYNCHORD = {
  idle: HELD("idle", ["enter", "hold", "exit"]),
  loops: {
    thinking: HELD("thinking", ["enter", "hold", "exit"], { oneWay: true }),
    working: HELD("working", ["enter", "hold", "exit"]),
    approval: HELD("approval", ["enter", "hold", "exit"]),
  },
  once: { wave: CLIP("wave"), completed: CLIP("completed"), error: CLIP("error"), poke: CLIP("poke") },
  held: {
    doze: HELD("doze", ["enter", "hold", "exit"]),
    // Her focused form: changed into before it is entered, and back after it is left.
    agent: HELD("agent", ["enter", "hold", "exit"], { before: CLIP("transform"), after: CLIP("revert") }),
  },
};

/** A reaction older than this when its turn would come is no longer about anything. */
const REACTION_FRESH_MS = 6000;
/** A reaction asked as she changes back (a task done) waits for the change, which takes some seconds. */
const AFTER_CHANGE_FRESH_MS = 15_000;
const LOOPS = ["idle", "thinking", "working", "approval"];
const isLoop = (scene) => LOOPS.includes(scene);

function heldOf(companion, scene) {
  if (isLoop(scene)) return scene === "idle" ? companion.idle : companion.loops?.[scene];
  return companion.held?.[scene];
}

function baseOf(companion, wanted) {
  return wanted.base !== "idle" && companion.loops?.[wanted.base] ? wanted.base : "idle";
}

function partOf(scene, part, held) {
  return { scene, part, clip: held[part], held };
}

function waiting(companion, wanted, played, now) {
  const reaction = wanted.reaction;
  return reaction && reaction.id !== played && companion.once?.[reaction.scene] && now - reaction.at <= REACTION_FRESH_MS ? reaction : undefined;
}

/**
 * What plays next. `ended` says the clip playing has just come to its end;
 * `played` is the last reaction already shown. The answer is the clip to
 * play, the same object when nothing changes.
 */
function direct(companion, playing, wanted, ended, played, now) {
  const keep = { playing, played };
  const base = baseOf(companion, wanted);
  // At first, her loop's hold: what her still shows.
  if (!playing) return { playing: partOf(base, "hold", heldOf(companion, base)), played };
  const reaction = waiting(companion, wanted, played, now);
  if (!ended) return keep;
  if (playing.part === "once" || playing.part === "after") return next(companion, wanted, played, now, base, playing.part === "after" ? AFTER_CHANGE_FRESH_MS : REACTION_FRESH_MS);
  const scene = playing.scene;
  const held = playing.held ?? heldOf(companion, scene);
  if (playing.part === "exit") return held.after ? { playing: partOf(scene, "after", held), played } : next(companion, wanted, played, now, base);
  // Changed into it, she enters it.
  if (playing.part === "before") return { playing: partOf(scene, "enter", held), played };
  const stays = isLoop(scene) ? scene === base && !wanted.held && !reaction : wanted.held === scene;
  if (stays || (playing.part === "enter" && isLoop(scene))) {
    // A round that does not come back to itself is not played twice running: she leaves it, and enters it again.
    if (playing.part === "hold" && held.oneWay) return { playing: partOf(scene, "exit", held), played };
    return { playing: partOf(scene, "hold", held), played };
  }
  return { playing: partOf(scene, "exit", held), played };
}

/** After a reaction or a way out: a moment wanted, else a reaction waiting, else her loop from its entry. */
function next(companion, wanted, played, now, base, fresh = REACTION_FRESH_MS) {
  const held = wanted.held && companion.held?.[wanted.held];
  if (held) return { playing: partOf(wanted.held, held.before ? "before" : "enter", held), played };
  const reaction = wanted.reaction;
  if (reaction && reaction.id !== played) {
    const clip = companion.once?.[reaction.scene];
    if (clip && now - reaction.at <= fresh) return { playing: { scene: reaction.scene, part: "once", clip }, played: reaction.id };
    played = reaction.id;
  }
  return { playing: partOf(base, "enter", heldOf(companion, base)), played };
}

/** The clips that may follow the one playing, to have them at hand before they are asked for. */
function likelyNext(companion, playing, wanted) {
  const names = new Set();
  const add = (clip) => clip && names.add(clip.name);
  const held = playing.held;
  if (held) {
    add(held.enter);
    add(held.hold);
    add(held.exit);
    add(held.after);
  }
  const base = baseOf(companion, wanted);
  const loop = heldOf(companion, base);
  add(loop.enter);
  add(loop.hold);
  const moment = wanted.held && companion.held?.[wanted.held];
  if (moment) add(moment.before ?? moment.enter);
  if (wanted.reaction) add(companion.once?.[wanted.reaction.scene]);
  names.delete(playing.clip.name);
  return [...names];
}

// Draws Synchord-chan's clips. A clip is stacked, as in the app: one video
// twice as wide as the picture, the colour on the left half (premultiplied
// over black) and its alpha as grey on the right. The two halves are put back
// together here, frame by frame.
//
// The first way is the app's (apps/desktop/src/clipPlayer.ts): WebGL, with the
// app's own shader. A page opened from a file:// address may neither hand a
// video to WebGL nor read its pixels back, so there is a second way that reads
// nothing: each half is drawn on a canvas of its own and the browser blends
// them over what is behind her (see blendPainter). Where neither can draw,
// nothing is drawn and her still stays, as it does in the app.

const VERTEX = "attribute vec2 p; varying vec2 uv; void main() { uv = vec2((p.x + 1.0) / 2.0, (1.0 - p.y) / 2.0); gl_Position = vec4(p, 0.0, 1.0); }";
// The alpha's darkest and brightest few percent are VP9's noise around nothing
// and solid, so they become exactly that; the colour, premultiplied by the
// alpha the clip was encoded with, is premultiplied again by the one shown.
const FRAGMENT = "precision mediump float; uniform sampler2D t; varying vec2 uv; void main() { vec3 c = texture2D(t, vec2(uv.x * 0.5, uv.y)).rgb; float raw = texture2D(t, vec2(0.5 + uv.x * 0.5, uv.y)).r; float a = clamp((raw - 0.04) / 0.92, 0.0, 1.0); vec3 k = raw > 0.004 ? c * (a / raw) : vec3(0.0); gl_FragColor = vec4(min(k, vec3(a)), a); }";

function webglPainter(canvas) {
  const options = { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false, preserveDrawingBuffer: true };
  const gl = canvas.getContext("webgl2", options) ?? canvas.getContext("webgl", options);
  if (!gl) return undefined;
  const mipmapped = typeof WebGL2RenderingContext !== "undefined" && gl instanceof WebGL2RenderingContext;
  const program = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return undefined;
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const position = gl.getAttribLocation(program, "p");
  gl.enableVertexAttribArray(position);
  gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mipmapped ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  let lost = false;
  canvas.addEventListener("webglcontextlost", () => { lost = true; });
  return {
    kind: "webgl",
    /** False when this painter cannot draw the frame: the caller falls back. */
    paint(video) {
      if (lost) return false;
      const ratio = Math.min(window.devicePixelRatio || 1, 2);
      const width = Math.max(1, Math.round(canvas.clientWidth * ratio));
      const height = Math.max(1, Math.round(canvas.clientHeight * ratio));
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
      }
      try {
        gl.viewport(0, 0, width, height);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, video);
      } catch {
        return false;
      }
      if (mipmapped) gl.generateMipmap(gl.TEXTURE_2D);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      return true;
    },
  };
}

/**
 * The two halves without reading a pixel. Over a backdrop B the picture wanted
 * is B x (1 - alpha) + colour, the colour being premultiplied already. So the
 * alpha half is drawn inverted on one canvas, which the page multiplies into
 * what is behind her, and the colour half on a second, which the page adds on
 * top (mix-blend-mode: multiply, then plus-lighter; companion.css). It holds
 * wherever what is behind her is opaque and in her own stacking context, which
 * the stage she stands on sees to.
 */
function blendPainter(canvas) {
  if (!window.CSS?.supports?.("mix-blend-mode", "plus-lighter")) return undefined;
  const matte = canvas.cloneNode(false);
  const colour = canvas.cloneNode(false);
  matte.classList.add("chan-matte");
  colour.classList.add("chan-colour");
  const shade = matte.getContext("2d");
  const paint = colour.getContext("2d");
  if (!shade || !paint) return undefined;
  canvas.replaceWith(matte, colour);
  return {
    kind: "blend",
    paint(video) {
      const half = video.videoWidth >> 1;
      const tall = video.videoHeight;
      if (!half || !tall) return true;
      const ratio = Math.min(window.devicePixelRatio || 1, 2);
      const width = Math.min(half, Math.max(1, Math.round(colour.clientWidth * ratio)));
      const height = Math.min(tall, Math.max(1, Math.round(colour.clientHeight * ratio)));
      for (const surface of [matte, colour]) {
        if (surface.width !== width || surface.height !== height) {
          surface.width = width;
          surface.height = height;
        }
      }
      try {
        shade.globalCompositeOperation = "copy";
        shade.drawImage(video, half, 0, half, tall, 0, 0, width, height);
        // White less the alpha: what of the backdrop shows through her.
        shade.globalCompositeOperation = "difference";
        shade.fillStyle = "#fff";
        shade.fillRect(0, 0, width, height);
        paint.globalCompositeOperation = "copy";
        paint.drawImage(video, 0, 0, half, tall, 0, 0, width, height);
      } catch {
        return false;
      }
      return true;
    },
  };
}

/** Where the videos wait: in the document, laid out and unseen, so their frames keep arriving at the clip's own rate. */
function reel() {
  let box = document.querySelector(".chan-reel");
  if (box) return box;
  box = document.createElement("div");
  box.className = "chan-reel";
  box.setAttribute("aria-hidden", "true");
  document.body.append(box);
  return box;
}

/**
 * Plays clips one after another into a canvas, each from its first frame; the
 * last frame of one stays drawn until the first of the next replaces it.
 * `onEnded` hears each clip come to its end; `onLive`, the first frame drawn
 * and the way it was drawn ("webgl" or "blend": her still can go); `onStill`,
 * that nothing can be drawn (her still stays).
 */
function clipStage(canvas, base, { onEnded, onLive, onStill }) {
  const pool = new Map();
  let painter;
  let current;
  let pending;
  let running = false;
  let broken = false;
  let live = false;

  const fail = () => {
    if (broken) return;
    broken = true;
    stop();
    onStill();
  };
  const paint = (video) => {
    painter ??= webglPainter(canvas) ?? blendPainter(canvas);
    if (!painter) return fail();
    if (!painter.paint(video)) {
      if (painter.kind === "blend") return fail();
      // WebGL would not take the video (a file:// page): the blended way from here on.
      painter = blendPainter(canvas);
      if (!painter || !painter.paint(video)) return fail();
    }
    if (!live) {
      live = true;
      onLive(painter.kind);
    }
    return undefined;
  };
  const cancel = () => {
    if (!pending) return;
    if (pending.video) pending.video.cancelVideoFrameCallback(pending.id);
    else cancelAnimationFrame(pending.id);
    pending = undefined;
  };
  const follow = (video) => {
    if (!running || broken || current !== video) return;
    const drawn = () => { paint(video); follow(video); };
    pending = "requestVideoFrameCallback" in video ? { video, id: video.requestVideoFrameCallback(drawn) } : { id: requestAnimationFrame(drawn) };
  };
  const videoFor = (name) => {
    let video = pool.get(name);
    if (video) return video;
    video = document.createElement("video");
    video.muted = true;
    video.playsInline = true;
    video.preload = "auto";
    video.src = `${base}${name}.webm`;
    video.addEventListener("ended", () => { if (current === video && running) onEnded(); });
    video.addEventListener("error", () => { if (current === video) fail(); });
    reel().append(video);
    pool.set(name, video);
    return video;
  };
  const begin = (video) => {
    if (current !== video || !running || broken) return;
    paint(video);
    if (broken) return;
    cancel();
    follow(video);
    // A clip of a frame or so can reach its end before play() settles; that
    // rejection is not a failure, and `ended` is said all the same.
    video.play().catch((error) => {
      if (error instanceof DOMException && error.name === "AbortError") return;
      if (current === video) fail();
    });
  };
  function play(name) {
    if (broken) return;
    cancel();
    if (current) current.pause();
    const video = videoFor(name);
    current = video;
    running = true;
    const start = () => {
      if (current !== video) return;
      if (video.currentTime > 0) {
        video.addEventListener("seeked", () => begin(video), { once: true });
        video.currentTime = 0;
      } else begin(video);
    };
    if (video.readyState >= 2) start();
    else video.addEventListener("loadeddata", start, { once: true });
  }
  function prepare(names) {
    if (broken) return;
    for (const name of names) videoFor(name);
  }
  function pause() {
    running = false;
    cancel();
    if (current) current.pause();
  }
  function resume() {
    if (broken || running || !current) return;
    running = true;
    if (current.ended) onEnded();
    else if (current.readyState >= 2) begin(current);
    else current.addEventListener("loadeddata", () => begin(current), { once: true });
  }
  function stop() {
    running = false;
    cancel();
    for (const video of pool.values()) {
      video.pause();
      video.removeAttribute("src");
      video.load();
      video.remove();
    }
    pool.clear();
    current = undefined;
  }
  return { play, prepare, pause, resume, stop, get broken() { return broken; }, get started() { return current !== undefined; } };
}

// The companion as the page shows her: Synchord-chan's clips, the word over
// her head and what she says, after the app's companion window
// (apps/desktop/src/CompanionApp.tsx). She shows what the Agents are doing;
// here the page tells her what that is.

/** The app's own marks for each state (CompanionApp.tsx, STATE_GLYPH). */
const STATE_GLYPH = { idle: "○", thinking: "…", tool: "⚙", approval: "!", completed: "✓", error: "×" };
/** A wave for the pointer at most this often (companionReactions.ts, WAVE_EVERY_MS). */
const WAVE_EVERY_MS = 30_000;
/** How long a line about something finished stays over her head. */
const LINE_MS = 6000;

// What the page can ask of her: her loop, a moment held, a reaction played
// once, the word in her status pill, and a line said over her head. The names
// are the app's own for what she does (companionMoves.ts), and a few more for
// the walk-through.
const MOMENTS = {
  idle: { base: "idle", status: "idle" },
  thinking: { base: "thinking", status: "thinking" },
  // Running commands, editing files.
  working: { base: "working", status: "tool" },
  // Three Agents at work at once, each with its dot.
  competing: { base: "working", status: "tool", dots: ["codex", "claude", "grok"] },
  approval: { base: "approval", status: "approval", says: "approval" },
  completed: { base: "idle", status: "completed", says: "completed", react: "completed" },
  "completed-run": { base: "idle", status: "completed", react: "completed" },
  rest: { base: "idle", status: "completed" },
  error: { base: "idle", status: "error", says: "error", react: "error" },
  // A task that has run for about two minutes: she is in her focused form until it is done.
  agent: { base: "working", held: "agent", status: "tool" },
  // Nobody at the computer for a while: she dozes.
  doze: { base: "idle", held: "doze", status: "idle", dozing: true },
};
const SAYS = { approval: "saysApproval", completed: "saysCompleted", error: "saysError" };

function companion(root, data) {
  const says = root.querySelector(".chan-says");
  const glyph = root.querySelector(".chan-glyph");
  const word = root.querySelector(".chan-word");
  const dots = root.querySelector(".chan-dots");
  const body = root.querySelector(".chan-body");
  const zzz = root.querySelector(".chan-zzz");
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  let wanted = { base: "idle" };
  let playing;
  let played = 0;
  let reactions = 0;
  let stage;
  let visible = false;
  let moment = "idle";
  let lastWave = 0;
  let lineTimer;
  let greeting = false;

  // The clip now playing is also written on her, for whoever looks (tools/watch.mjs).
  const begin = () => {
    root.dataset.scene = playing.scene;
    root.dataset.clip = playing.clip.name;
    stage.play(playing.clip.name);
  };
  const decide = (ended) => {
    if (!stage || stage.broken) return;
    const next = direct(SYNCHORD, playing, wanted, ended, played, Date.now());
    played = next.played;
    if (next.playing === playing) return;
    playing = next.playing;
    begin();
    stage.prepare(likelyNext(SYNCHORD, playing, wanted));
  };
  const react = (scene) => {
    reactions += 1;
    wanted = { ...wanted, reaction: { scene, id: reactions, at: Date.now() } };
    if (stage && playing) stage.prepare(likelyNext(SYNCHORD, playing, wanted));
  };
  const run = () => {
    if (!visible || reduced.matches || document.hidden) return;
    if (!stage) {
      stage = clipStage(root.querySelector(".chan-canvas"), data.clips, {
        onEnded: () => decide(true),
        onLive: (way) => { root.dataset.way = way; root.classList.add("is-live"); },
        onStill: () => root.classList.remove("is-live"),
      });
      if (greeting) {
        // Her wave begins just past her still, so it can be the first thing she does.
        greeting = false;
        lastWave = Date.now();
        playing = { scene: "wave", part: "once", clip: SYNCHORD.once.wave };
        begin();
        stage.prepare(likelyNext(SYNCHORD, playing, wanted));
      } else decide(false);
    } else stage.resume();
  };
  const rest = () => stage?.pause();

  function line(kind) {
    window.clearTimeout(lineTimer);
    if (!kind) { says.hidden = true; return; }
    says.dataset.kind = kind;
    says.querySelector("strong").textContent = data.ui[SAYS[kind]];
    says.querySelector("small").textContent = data.ui.session;
    // Shown again, it pops again.
    says.hidden = true;
    void says.offsetWidth;
    says.hidden = false;
    // What waits for the person stays; what happened is said and goes.
    if (kind !== "approval") lineTimer = window.setTimeout(() => { says.hidden = true; }, LINE_MS);
  }

  /** Tells her what the Agents are doing now. */
  function show(name) {
    const next = MOMENTS[name] ?? MOMENTS.idle;
    const before = MOMENTS[moment];
    moment = name;
    root.dataset.state = next.status;
    glyph.textContent = STATE_GLYPH[next.status];
    word.textContent = data.ui[next.status];
    dots.replaceChildren(...(next.dots ?? []).map((agent) => Object.assign(document.createElement("i"), { className: `chan-dot is-${agent}` })));
    wanted = { base: next.base, ...(next.held ? { held: next.held } : {}), ...(wanted.reaction ? { reaction: wanted.reaction } : {}) };
    zzz.hidden = !next.dozing;
    // What waits is said once; what happened is said each time it happens.
    if (next.says !== before.says || next.react) line(next.says);
    if (next.react) react(next.react);
    if (stage && playing) stage.prepare(likelyNext(SYNCHORD, playing, wanted));
  }

  // She waves at the pointer when she has nothing else to do, and a double click pokes her, as on a desktop.
  body.addEventListener("pointerenter", () => {
    if (MOMENTS[moment].base !== "idle" || MOMENTS[moment].held || Date.now() - lastWave < WAVE_EVERY_MS) return;
    lastWave = Date.now();
    react("wave");
  });
  body.addEventListener("dblclick", (event) => {
    event.preventDefault();
    react("poke");
  });

  new IntersectionObserver((entries) => {
    visible = entries.some((entry) => entry.isIntersecting);
    if (visible) run();
    else rest();
  }, { threshold: 0.2 }).observe(body);
  document.addEventListener("visibilitychange", () => (document.hidden ? rest() : run()));
  reduced.addEventListener("change", () => {
    if (reduced.matches) { stage?.stop(); stage = undefined; playing = undefined; root.classList.remove("is-live"); } else run();
  });

  return {
    show,
    /** A greeting: she waves when she first comes into view. */
    greet() { greeting = true; },
  };
}

// The page itself: the walk-through's camera, the scores, the phone's part,
// the small switches.
// Without this script everything is still there to read; it only moves.

const data = JSON.parse(document.getElementById("page-data").textContent);
const still = window.matchMedia("(prefers-reduced-motion: reduce)");

const companions = {};
for (const root of document.querySelectorAll(".chan")) companions[root.dataset.chan] = companion(root, data);
companions.hero?.greet();

// ---- The walk-through: the step in the middle of the window decides what the stage shows.
{
  const steps = [...document.querySelectorAll(".tour-step")];
  const stage = document.querySelector(".tour-stage");
  const cam = stage?.querySelector(".cam");
  const layers = stage ? [...stage.querySelectorAll("[data-layer]")] : [];
  const dots = stage ? [...stage.querySelectorAll("[data-dot]")] : [];
  let current = -1;
  let fading;
  const go = (index) => {
    if (index === current || !cam) return;
    const before = layers[current];
    current = index;
    steps.forEach((step, at) => step.classList.toggle("is-on", at === index));
    dots.forEach((dot, at) => dot.classList.toggle("is-on", at === index));
    // The new picture comes in over the old one, which leaves once it is covered.
    window.clearTimeout(fading);
    for (const layer of layers) layer.classList.remove("was-on");
    before?.classList.add("was-on");
    layers.forEach((layer, at) => layer.classList.toggle("is-on", at === index));
    fading = window.setTimeout(() => before?.classList.remove("was-on"), 700);
    const [x, y, width] = layers[index].dataset.view.split(",");
    cam.style.setProperty("--cx", x);
    cam.style.setProperty("--cy", y);
    cam.style.setProperty("--cw", width);
    companions.tour?.show(steps[index].dataset.chan);
  };
  if (steps.length) {
    const watcher = new IntersectionObserver((entries) => {
      for (const entry of entries) if (entry.isIntersecting) go(Number(entry.target.dataset.step));
    }, { rootMargin: "-46% 0px -46% 0px" });
    for (const step of steps) watcher.observe(step);
    go(0);
  }
}

// ---- The scores play when they come into view, and again when pressed.
{
  const play = (score) => {
    score.classList.remove("is-playing");
    void score.getBoundingClientRect();
    score.classList.add("is-playing");
  };
  const watcher = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      play(entry.target);
      watcher.unobserve(entry.target);
    }
  }, { threshold: 0.6 });
  for (const score of document.querySelectorAll(".score")) {
    watcher.observe(score);
    score.addEventListener("click", () => play(score));
  }
}

// ---- The phone's part: four beats, played one after another while it is in
// view. A beat can be asked for by its line, which also stops the playing; with
// less motion nothing plays, and a line only changes the picture.
for (const figure of document.querySelectorAll("[data-relay]")) {
  const items = [...figure.querySelectorAll("[data-relay-step]")];
  const cam = figure.querySelector(".relay-desk .cam");
  const toggle = figure.querySelector(".relay-toggle");
  const views = figure.querySelector(".relay-steps").dataset.views.split(";").map((view) => view.split(","));
  /** How long each beat lasts: what moves in it, and a moment to read it. */
  const LASTS = [4600, 4600, 5000, 5200];
  let step = Number(figure.dataset.step);
  let playing = !still.matches;
  let seen = false;
  let begun = false;
  let timer;
  const show = (index, moving) => {
    step = index;
    // The playing is taken off and put back, so a beat asked for twice plays
    // twice; and it is back on before the beat is named, so that what the beat
    // changes can wait its moment (the phone's screen, until the message arrives).
    figure.classList.remove("is-playing");
    if (moving) {
      void figure.offsetWidth;
      figure.classList.add("is-playing");
    }
    figure.dataset.step = String(index);
    const [x, y, width] = views[index];
    cam.style.setProperty("--cx", x);
    cam.style.setProperty("--cy", y);
    cam.style.setProperty("--cw", width);
    items.forEach((item, at) => item.setAttribute("aria-pressed", String(at === index)));
  };
  const stop = () => {
    window.clearTimeout(timer);
    timer = undefined;
  };
  const go = () => {
    stop();
    if (!playing || !seen || still.matches || document.hidden) return;
    timer = window.setTimeout(() => {
      show((step + 1) % items.length, true);
      go();
    }, LASTS[step]);
  };
  const label = () => { toggle.textContent = playing ? toggle.dataset.pause : toggle.dataset.play; };
  const ask = (index) => {
    playing = false;
    label();
    stop();
    show(index, !still.matches);
  };
  for (const item of items) {
    item.setAttribute("role", "button");
    item.tabIndex = 0;
    item.addEventListener("click", () => ask(Number(item.dataset.relayStep)));
    item.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      ask(Number(item.dataset.relayStep));
    });
  }
  toggle.hidden = still.matches;
  figure.classList.toggle("is-live", !still.matches);
  toggle.addEventListener("click", () => {
    playing = !playing;
    label();
    if (playing) { show(step, true); go(); } else stop();
  });
  show(step, false);
  new IntersectionObserver((entries) => {
    seen = entries.some((entry) => entry.isIntersecting);
    if (!seen) { stop(); return; }
    if (!playing || still.matches || timer) return;
    // The first time it is seen it begins at the beginning; after that, where it was.
    show(begun ? step : 0, true);
    begun = true;
    go();
  }, { threshold: 0.3 }).observe(figure.querySelector(".relay-stage"));
  document.addEventListener("visibilitychange", () => (document.hidden ? stop() : go()));
}

// ---- Telling the companion what is going on: a row of the app's table.
{
  const buttons = [...document.querySelectorAll("[data-try]")];
  for (const button of buttons) {
    button.addEventListener("click", () => {
      for (const other of buttons) other.setAttribute("aria-pressed", String(other === button));
      companions.play?.show(button.dataset.try);
    });
  }
}

// ---- The characters: the one whose avatar is pressed is shown in both her looks.
for (const cast of document.querySelectorAll("[data-cast]")) {
  const thumbs = [...cast.querySelectorAll(".cast-thumb")];
  const panels = [...cast.querySelectorAll(".who")];
  for (const thumb of thumbs) {
    const panel = panels.find((candidate) => candidate.id === thumb.getAttribute("aria-controls"));
    // Her pictures are fetched when she is about to be asked for, not with the page.
    const fetchArt = () => { for (const picture of panel.querySelectorAll("img")) new Image().src = picture.src; };
    thumb.addEventListener("pointerenter", fetchArt, { once: true });
    thumb.addEventListener("focus", fetchArt, { once: true });
    thumb.addEventListener("click", () => {
      for (const other of thumbs) other.setAttribute("aria-pressed", String(other === thumb));
      for (const other of panels) other.classList.toggle("is-on", other === panel);
    });
  }
}

// ---- A whole screenshot opens in the colour scheme the page is shown in.
{
  const dark = window.matchMedia("(prefers-color-scheme: dark)");
  for (const link of document.querySelectorAll("a[data-dark]")) {
    const light = link.getAttribute("href");
    const choose = () => { link.href = dark.matches ? link.dataset.dark : light; };
    choose();
    dark.addEventListener("change", choose);
  }
}

// ---- The header: a rule once the page has moved, the section one is in, and
// the other languages opened at that same section.
{
  const top = document.querySelector(".top");
  const links = new Map([...document.querySelectorAll(".top-nav a")].map((link) => [link.getAttribute("href").slice(1), link]));
  let here = "";
  const onScroll = () => top.classList.toggle("is-moved", window.scrollY > 8);
  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();
  const watcher = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      here = entry.target.id;
      for (const [id, link] of links) {
        if (id === here) link.setAttribute("aria-current", "true");
        else link.removeAttribute("aria-current");
      }
    }
  }, { rootMargin: "-40% 0px -55% 0px" });
  for (const section of document.querySelectorAll("main > section[id]")) watcher.observe(section);
  for (const link of document.querySelectorAll(".langs a")) {
    const page = link.getAttribute("href");
    link.addEventListener("click", () => {
      link.href = here ? `${page}#${here}` : page;
    });
  }
}

// A reader who asked for less motion gets the page at rest.
if (still.matches) document.documentElement.classList.add("is-still");

})();
