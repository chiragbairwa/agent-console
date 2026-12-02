/** DOM writes that skip a value that did not change. A write with the same value still makes the
 *  browser do layout and paint again; in the desktop app each paint costs CPU in four processes. */

/** The text, HTML and class that each element got from setHTML: the browser can give back
 *  other text than we wrote (normalised HTML), so compare with what we wrote. */
const written = new WeakMap<object, { src: string; got: string }>();

export function setText(el: { textContent: string | null }, v: string) {
  if (el.textContent !== v) el.textContent = v;
}

export function setClass(el: { className: string }, v: string) {
  if (el.className !== v) el.className = v;
}

/** Use it for an element that only setHTML writes; a write from elsewhere is seen and repaired. */
export function setHTML(el: { innerHTML: string }, v: string) {
  const w = written.get(el);
  if (w && w.src === v && w.got === el.innerHTML) return;
  el.innerHTML = v;
  written.set(el, { src: v, got: el.innerHTML });
}

/** Blink the cursor only while the terminal input has the keyboard focus. A blinking cursor
 *  repaints the terminal twice a second, also when nobody looks at it. */
export function blinkWhileFocused(input: EventTarget | undefined, set: (on: boolean) => void) {
  input?.addEventListener('focus', () => set(true));
  input?.addEventListener('blur', () => set(false));
}
