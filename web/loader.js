(() => {
  "use strict";

  const debugMode = new URLSearchParams(window.location.search).has("debug");

  async function registerServiceWorker() {
    if (!("serviceWorker" in navigator)) return null;
    try {
      const reg = await navigator.serviceWorker.register("./sw.js", { scope: "./" });
      reg.addEventListener("updatefound", () => {
        const next = reg.installing;
        if (!next) return;
        next.addEventListener("statechange", () => {
          if (next.state === "installed" && navigator.serviceWorker.controller) {
            console.info("[Postal2WASM] Nova versao pronta em cache; sera usada na proxima recarga.");
          }
        });
      });
      return reg;
    } catch (err) {
      if (debugMode) {
        console.debug("[Postal2WASM] Service Worker indisponivel:", err);
      }
      return null;
    }
  }

  async function loadBuildInfo() {
    try {
      const res = await fetch("./build-info.json", { cache: "no-cache" });
      if (!res.ok) return null;
      const info = await res.json();
      globalThis.__POSTAL2_BUILD_INFO__ = info;
      console.info("[Postal2WASM] build-info:", {
        forkSha: info.forkSha,
        wasmSha: info.wasmSha,
        builtAt: info.builtAt,
      });
      if (debugMode) {
        console.debug("[Postal2WASM] build-info completo:", info);
      }
      return info;
    } catch (err) {
      if (debugMode) {
        console.debug("[Postal2WASM] build-info.json indisponivel:", err);
      }
      return null;
    }
  }

  async function loadRuntimeWasm(buildInfo) {
    const metaWasm = document.querySelector('meta[name="p2-wasm"]')?.getAttribute("content");
    const wasmPath = buildInfo?.assets?.wasm ? `./${buildInfo.assets.wasm}` : metaWasm;
    if (!wasmPath) return null;

    try {
      let result;
      if (typeof WebAssembly.instantiateStreaming === "function") {
        try {
          result = await WebAssembly.instantiateStreaming(fetch(wasmPath));
        } catch {
          const resp = await fetch(wasmPath);
          const bytes = await resp.arrayBuffer();
          result = await WebAssembly.instantiate(bytes);
        }
      } else {
        const resp = await fetch(wasmPath);
        const bytes = await resp.arrayBuffer();
        result = await WebAssembly.instantiate(bytes);
      }

      globalThis.__POSTAL2_WASM__ = result.instance;
      const abiVersion = result.instance.exports.postal2_runtime_version?.();
      if (debugMode) {
        console.debug("[Postal2WASM] runtime WASM carregado:", { wasmPath, abiVersion });
      }
      return result.instance;
    } catch (err) {
      if (debugMode) {
        console.debug("[Postal2WASM] Falha ao carregar runtime WASM:", err);
      }
      return null;
    }
  }

  async function boot() {
    await registerServiceWorker();
    const buildInfo = await loadBuildInfo();
    await loadRuntimeWasm(buildInfo);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot, { once: true });
  } else {
    boot();
  }
})();
