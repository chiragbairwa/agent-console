import { expect, test } from 'bun:test';
import { blinkWhileFocused, setClass, setHTML, setText } from '../web/dom';

/** A stand-in element that counts each write, as the browser counts each DOM change. */
function fake(init = '', norm = (h: string) => h) {
  const el = { writes: 0, _t: init, _h: init, _c: init,
    get textContent() { return this._t; }, set textContent(v: string) { this._t = v; this.writes++; },
    get innerHTML() { return this._h; }, set innerHTML(v: string) { this._h = norm(v); this.writes++; },
    get className() { return this._c; }, set className(v: string) { this._c = v; this.writes++; },
  };
  return el;
}

test('setText writes only when the text changes', () => {
  const el = fake('a');
  setText(el, 'a'); expect(el.writes).toBe(0);
  setText(el, 'b'); expect(el.writes).toBe(1); expect(el.textContent).toBe('b');
  setText(el, 'b'); expect(el.writes).toBe(1);
});

test('setClass writes only when the class changes', () => {
  const el = fake('dot s-idle');
  setClass(el, 'dot s-idle'); expect(el.writes).toBe(0);
  setClass(el, 'dot s-running'); expect(el.writes).toBe(1);
});

test('setHTML writes only when the source HTML changes, also when the browser normalises it', () => {
  const el = fake('', h => h.replace('<br/>', '<br>')); // the browser gives back other text than we wrote
  setHTML(el, '<b>x</b><br/>'); expect(el.writes).toBe(1); expect(el.innerHTML).toBe('<b>x</b><br>');
  setHTML(el, '<b>x</b><br/>'); expect(el.writes).toBe(1);
  setHTML(el, '<b>y</b>'); expect(el.writes).toBe(2); expect(el.innerHTML).toBe('<b>y</b>');
});

test('setHTML writes again after somebody else changed the element', () => {
  const el = fake();
  setHTML(el, '<i>1</i>');
  el.innerHTML = ''; // another writer
  setHTML(el, '<i>1</i>'); expect(el.innerHTML).toBe('<i>1</i>');
});

test('blinkWhileFocused turns blink on with focus and off with blur', () => {
  const input = new EventTarget(), seen: boolean[] = [];
  blinkWhileFocused(input, on => seen.push(on));
  input.dispatchEvent(new Event('focus'));
  input.dispatchEvent(new Event('blur'));
  expect(seen).toEqual([true, false]);
});

test('blinkWhileFocused does nothing without an input', () => {
  expect(() => blinkWhileFocused(undefined, () => {})).not.toThrow();
});
