(() => {
  "use strict";

  const debugMode = new URLSearchParams(window.location.search).has("debug");

  // Mensagem de falha DENTRO do canvas (sem pagina extra). Só funciona
  // enquanto o canvas ainda nao foi tomado por getContext("webgpu").
  function drawFatalError(lines) {
    const canvas = document.getElementById("canvas");
    if (!canvas) return;
    let ctx = null;
    try {
      ctx = canvas.getContext("2d");
    } catch {
      ctx = null;
    }
    if (!ctx) {
      console.error("[Postal2WASM]", ...lines);
      return;
    }
    const dpr = window.devicePixelRatio || 1;
    const cssW = canvas.clientWidth || window.innerWidth || 1;
    const cssH = canvas.clientHeight || window.innerHeight || 1;
    canvas.width = Math.max(1, Math.round(cssW * dpr));
    canvas.height = Math.max(1, Math.round(cssH * dpr));
    const w = canvas.width;
    const h = canvas.height;
    ctx.fillStyle = "#101014";
    ctx.fillRect(0, 0, w, h);
    ctx.fillStyle = "#ffdddd";
    const size = Math.max(14, Math.min(40, Math.round(h * 0.045)));
    ctx.font = `bold ${size}px monospace`;
    let y = Math.round(h * 0.38);
    for (const line of lines) {
      ctx.fillText(line, Math.round(w * 0.08), y);
      y += Math.round(size * 1.6);
    }
  }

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

  // Caminho novo (Fase 03): importa o glue wasm-bindgen (ESM, hash no nome),
  // chama init com o caminho do .wasm (tambem com hash) e inicia o runtime
  // com `postal2_start(debug)`. Sem glue (dev/local) cai no caminho legado
  // de instancia crua, que apenas carrega o modulo.
  async function loadRuntimeWasm(buildInfo) {
    const metaWasm = document.querySelector('meta[name="p2-wasm"]')?.getAttribute("content");
    const metaGlue = document.querySelector('meta[name="p2-wasm-glue"]')?.getAttribute("content");
    const wasmPath = buildInfo?.assets?.wasm ? `./${buildInfo.assets.wasm}` : metaWasm;
    const gluePath = buildInfo?.assets?.wasmGlue ? `./${buildInfo.assets.wasmGlue}` : metaGlue;
    if (!wasmPath) return null;

    try {
      if (gluePath) {
        const glue = await import(gluePath);
        if (typeof glue.default !== "function") {
          throw new Error("glue wasm-bindgen sem export default init");
        }
        // Objeto { module_or_path } e a forma atual (0.2.1xx); aceita string
        // tambem, mas o objeto evita o aviso de deprecacao do proprio glue.
        await glue.default({ module_or_path: wasmPath });
        if (debugMode) {
          console.debug("[Postal2WASM] runtime carregado via wasm-bindgen:", { wasmPath, gluePath });
        }
        if (typeof glue.postal2_start !== "function") {
          throw new Error("export postal2_start ausente no glue");
        }
        glue.postal2_start(debugMode);
        globalThis.__POSTAL2_GLUE__ = glue;
        return glue;
      }

      // Legado (sem glue): instancia crua, apenas para leitura da ABI.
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
        console.debug("[Postal2WASM] runtime WASM legado (sem glue):", { wasmPath, abiVersion });
      }
      return result.instance;
    } catch (err) {
      console.error("[Postal2WASM] Falha ao carregar o runtime:", err);
      drawFatalError([
        "Falha ao carregar o runtime.",
        String(err && err.message ? err.message : err),
      ]);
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
