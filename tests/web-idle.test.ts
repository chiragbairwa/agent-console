import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

// An animation that never ends makes WebKit paint a frame on each display refresh. In the
// desktop app each frame then goes through the web process, the UI process, Xwayland and the
// compositor: about 1.2 CPU cores while nobody uses the app (measured 2026-12-02).
const css = readFileSync(join(import.meta.dir, '..', 'web', 'styles.css'), 'utf8');

test('styles.css has no animation that runs for ever', () => {
  expect(css).not.toMatch(/\binfinite\b/);
  expect(css).not.toMatch(/animation-iteration-count\s*:\s*infinite/);
});

test('the running dot is still different from the idle dot', () => {
  const rule = /\.s-running\{([^}]*)\}/.exec(css)?.[1] ?? '';
  expect(rule).toContain('var(--run)');
  expect(rule).not.toContain('animation');
});
