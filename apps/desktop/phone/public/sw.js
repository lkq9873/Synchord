/*
 * Synchord's phone service worker.
 *
 * It keeps the page's shell and its built assets so the app opens quickly;
 * it never caches the API -- tokens, transcripts, answers, RPC results -- and
 * never queues or replays anything offline. It shows each push as a visible
 * notification, as iOS requires, and opens the conversation it names.
 */
const SHELL = "synchord-phone-shell-v1";
const SCOPE = new URL(self.registration.scope).pathname;
const API = SCOPE + "api/";
/** Assets kept at most; older builds' fall out first. */
const KEPT = 80;

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches.open(SHELL)
      .then((cache) => cache.addAll([SCOPE, SCOPE + "manifest.webmanifest", SCOPE + "icons/icon-192.png"]))
      .catch(() => undefined)
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys()
      .then((names) => Promise.all(names
        .filter((name) => name.startsWith("synchord-phone-") && name !== SHELL)
        .map((name) => caches.delete(name))))
      .then(() => self.clients.claim()),
  );
});

async function remember(request, response) {
  if (!response.ok || response.type !== "basic") return;
  const cache = await caches.open(SHELL);
  await cache.put(request, response);
  const keys = await cache.keys();
  for (const key of keys.slice(0, Math.max(0, keys.length - KEPT))) await cache.delete(key);
}

self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET") return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin || !url.pathname.startsWith(SCOPE) || url.pathname.startsWith(API)) return;
  // The shell has no query; one that does (the page or manifest carrying a
  // pairing code for the Home Screen app) goes to the computer and is never
  // kept. A Home Screen app may start from such an address every time: when
  // the computer cannot be reached, it gets the kept shell like any other.
  if (url.search) {
    if (request.mode === "navigate") event.respondWith(fetch(request).catch(() => caches.match(SCOPE).then((hit) => hit || Response.error())));
    return;
  }
  const immutable = url.pathname.startsWith(SCOPE + "assets/") || url.pathname.startsWith(SCOPE + "icons/");
  if (immutable) {
    // Built assets are named by their content: once fetched, they stay right.
    event.respondWith(caches.match(request).then((hit) => hit || fetch(request).then((response) => {
      const copy = response.clone();
      event.waitUntil(remember(request, copy));
      return response;
    })));
    return;
  }
  // The page and its manifest: the network first, so a new Synchord's page
  // arrives at once; the kept copy when the PC cannot be reached.
  event.respondWith(fetch(request).then((response) => {
    const copy = response.clone();
    event.waitUntil(remember(url.pathname === SCOPE || request.mode === "navigate" ? new Request(SCOPE) : request, copy));
    return response;
  }).catch(() => caches.match(request.mode === "navigate" ? SCOPE : request)
    .then((hit) => hit || caches.match(SCOPE))
    .then((hit) => hit || Response.error())));
});

/*
 * What a notification says, in the language chosen on the phone's settings
 * sheet, else the phone's own. The computer sends the same few words in
 * English for each kind and never a prompt, a command or a conversation's
 * name; a kind this page does not know keeps the computer's.
 */
const WORDS = {
  zh: { approval: "有对话在等你批准。", input: "有对话在等你回答。", turn_completed: "有一轮对话结束了。" },
  ja: { approval: "承認を待っている会話があります。", input: "回答を待っている会話があります。", turn_completed: "会話のターンが終わりました。" },
};
/**
 * The page keeps the choice beside its pairing, in its own IndexedDB; none is
 * the phone's language. A push must be shown, so storage never holds it up.
 */
function chosenLanguage() {
  return new Promise((resolve) => {
    setTimeout(() => resolve(undefined), 1000);
    try {
      const opening = self.indexedDB.open("synchord-phone", 1);
      opening.onupgradeneeded = () => opening.result.createObjectStore("device");
      opening.onerror = () => resolve(undefined);
      opening.onsuccess = () => {
        const database = opening.result;
        try {
          const reading = database.transaction("device", "readonly").objectStore("device").get("language");
          reading.onsuccess = () => { database.close(); resolve(reading.result); };
          reading.onerror = () => { database.close(); resolve(undefined); };
        } catch { database.close(); resolve(undefined); }
      };
    } catch { resolve(undefined); }
  });
}
function words(kind, chosen) {
  const language = chosen === "zh-Hans" || chosen === "ja" || chosen === "en" ? chosen.toLowerCase()
    : String((self.navigator && self.navigator.language) || "").toLowerCase();
  const table = language.startsWith("zh") ? WORDS.zh : language.startsWith("ja") ? WORDS.ja : undefined;
  return table && typeof kind === "string" && Object.prototype.hasOwnProperty.call(table, kind) ? table[kind] : undefined;
}

self.addEventListener("push", (event) => {
  let payload = null;
  try { payload = event.data ? event.data.json() : null; } catch { payload = null; }
  const ok = payload && payload.version === 1 && typeof payload.title === "string";
  const url = ok && typeof payload.url === "string" && payload.url.startsWith(SCOPE) ? payload.url : SCOPE;
  // Every push is shown, as iOS requires. A retried one carries the same
  // tag: it replaces its notification rather than alerting again.
  event.waitUntil(chosenLanguage().then((chosen) => self.registration.showNotification(ok ? payload.title : "Synchord", {
    body: ok ? words(payload.kind, chosen) || (typeof payload.body === "string" ? payload.body : "") : "",
    tag: ok && typeof payload.tag === "string" ? payload.tag : "synchord",
    icon: SCOPE + "icons/icon-192.png",
    data: { url, eventId: ok ? payload.eventId : undefined },
  })));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const asked = event.notification.data && event.notification.data.url;
  const target = new URL(typeof asked === "string" && asked.startsWith(SCOPE) ? asked : SCOPE, self.location.origin);
  event.waitUntil(self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((windows) => {
    for (const client of windows) {
      if (new URL(client.url).pathname.startsWith(SCOPE) && "focus" in client) {
        client.postMessage({ type: "open", url: target.href });
        return client.focus();
      }
    }
    return self.clients.openWindow(target.href);
  }));
});

// The page says which requests are no longer waiting; their notifications go.
self.addEventListener("message", (event) => {
  const data = event.data;
  if (!data || data.type !== "dismiss" || !Array.isArray(data.tags)) return;
  event.waitUntil(self.registration.getNotifications().then((shown) => {
    for (const notification of shown) if (data.tags.includes(notification.tag)) notification.close();
  }));
});
