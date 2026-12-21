// Keyboard Lock is optional and browser support varies. Never lock Escape.
const GAME_KEYS = ["KeyW", "KeyA", "KeyS", "KeyD", "Space", "ShiftLeft",
  "ShiftRight", "ControlLeft", "ControlRight", "KeyE", "KeyR"];

export function installKeyboardLock({ document: doc = document, window: win = window,
  navigator: nav = navigator, enabled = false } = {}) {
  const keyboard = nav.keyboard;
  let generation = 0;
  let active = false;
  let disposed = false;
  function release() {
    generation++;
    if (active) keyboard?.unlock?.();
    active = false;
  }
  async function update() {
    release();
    if (disposed || !enabled || !keyboard?.lock || doc.hidden ||
      doc.fullscreenElement?.id !== "canvas") return false;
    const current = generation;
    try {
      await keyboard.lock(GAME_KEYS);
      if (current !== generation || disposed) {
        // A pending request can resolve after fullscreen was exited.
        if (!active) keyboard.unlock?.();
        return false;
      }
      active = true;
      return true;
    } catch {
      return false;
    }
  }
  const listeners = [
    [doc, "fullscreenchange", update],
    [doc, "visibilitychange", update],
    [win, "blur", release],
    [win, "focus", update],
  ];
  for (const [target, name, fn] of listeners) target.addEventListener(name, fn);
  void update();
  return {
    dispose() {
      disposed = true;
      release();
      for (const [target, name, fn] of listeners) target.removeEventListener(name, fn);
    },
  };
}
