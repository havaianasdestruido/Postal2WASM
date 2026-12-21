// Physical key codes preserve keyboard positions across layouts.
export class BrowserInput {
  constructor(canvas, { sensitivity = 1, invertY = false } = {}) {
    this.canvas = canvas;
    this.sensitivity = sensitivity;
    this.invertY = invertY;
    this.keys = new Set();
    this.dx = 0;
    this.dy = 0;
    this.listeners = [];
    const on = (target, name, fn) => {
      target.addEventListener(name, fn);
      this.listeners.push(() => target.removeEventListener(name, fn));
    };
    const clear = () => { this.keys.clear(); this.dx = this.dy = 0; };
    on(window, "keydown", e => {
      if (!this.locked) return;
      this.keys.add(e.code);
      if (["KeyW", "KeyA", "KeyS", "KeyD", "Space", "ShiftLeft", "ControlLeft", "KeyE"].includes(e.code)) e.preventDefault();
    });
    on(window, "keyup", e => this.keys.delete(e.code));
    on(window, "blur", clear);
    on(document, "visibilitychange", () => { if (document.hidden) clear(); });
    on(document, "pointerlockchange", () => { if (!this.locked) clear(); });
    on(document, "mousemove", e => {
      if (!this.locked) return;
      this.dx += (e.movementX || 0) * this.sensitivity;
      this.dy += (e.movementY || 0) * this.sensitivity * (this.invertY ? -1 : 1);
    });
  }
  get locked() { return document.pointerLockElement === this.canvas; }
  async lock() {
    try {
      await this.canvas.requestPointerLock({ unadjustedMovement: true });
    } catch (error) {
      if (error.name !== "NotSupportedError") throw error;
      await this.canvas.requestPointerLock();
    }
  }
  async lockKeyboard() {
    if (!document.fullscreenElement || !navigator.keyboard?.lock) return false;
    try { await navigator.keyboard.lock(); return true; } catch { return false; }
  }
  unlockKeyboard() { navigator.keyboard?.unlock?.(); }
  sample() {
    const result = { keys: new Set(this.keys), dx: this.dx, dy: this.dy };
    this.dx = this.dy = 0;
    return result;
  }
  dispose() {
    for (const remove of this.listeners) remove();
    this.listeners = [];
    this.keys.clear();
    this.dx = this.dy = 0;
    this.unlockKeyboard();
    if (this.locked) document.exitPointerLock();
  }
}
