/* Service Worker do Postal2WASM — estrategia stale-while-revalidate. */
const BUILD_HASH = /* __BUILD_HASH__ */ "dev";
const CACHE_NAME = `postal2-wasm-${BUILD_HASH}`;
const PRECACHE_URLS = /* __PRECACHE_URLS__ */ ["./", "./index.html", "./loader.js", "./asset_worker.js", "./assets-manifest.json", "./build-info.json"];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(PRECACHE_URLS))
      .then(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((key) => key.startsWith("postal2-wasm-") && key !== CACHE_NAME)
            .map((key) => caches.delete(key))
        )
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;

  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.endsWith("/sw.js")) return;

  event.respondWith(
    caches.open(CACHE_NAME).then(async (cache) => {
      const matchOpts = request.mode === "navigate" ? { ignoreSearch: true } : undefined;
      const cached = await cache.match(request, matchOpts);

      const networkPromise = fetch(request, { cache: "no-cache" })
        .then((response) => {
          if (response && response.ok && response.type === "basic") {
            cache.put(request, response.clone());
          }
          return response;
        })
        .catch(() => undefined);

      if (cached) {
        event.waitUntil(networkPromise);
        return cached;
      }

      const networkResponse = await networkPromise;
      if (networkResponse) {
        return networkResponse;
      }

      return new Response("Offline", { status: 503, statusText: "Service Unavailable" });
    })
  );
});
