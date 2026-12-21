# Browser input

The runtime uses physical keyboard codes for movement. Mouse sensitivity can
be adjusted with `?sensitivity=2` (a multiplier from 0.1 to 10). Add
`&invertY=1` to invert vertical camera movement.

Pointer Lock requires a user gesture and may be denied by the browser.
Keyboard Lock is optional. Add `&keyboardLock=1` to request it for movement
keys while the canvas is fullscreen. Support and permission vary by browser.
The lock is released when fullscreen ends, the window loses focus or the
document becomes hidden. Escape remains available to exit fullscreen.

Browsers and operating systems retain control of reserved shortcuts. Tab,
F5, Ctrl+W and other shortcuts may remain unavailable to the page even with
Keyboard Lock. The runtime only prevents default behavior for mapped movement
keys while Pointer Lock is active.
