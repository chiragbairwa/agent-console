import { expect, test } from 'bun:test';
import { TERM_LOOK } from '../web/termopts';

// Claude Code draws some text (for example the question of a choice dialog) in a faint, dark
// colour. On the dark terminal background it was almost unreadable (seen 2026-12-02).
test('terminals lift dark text to a readable contrast', () => {
  expect(TERM_LOOK.minimumContrastRatio).toBeGreaterThanOrEqual(4.5);
});

test('terminals keep the dark theme', () => {
  expect(TERM_LOOK.theme.background).toBe('#0d1117');
  expect(TERM_LOOK.theme.foreground).toBe('#c9d1d9');
});
