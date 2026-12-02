/** The look of every terminal. Kept apart from term.ts so tests can import it without xterm. */
export const TERM_LOOK = {
  theme: { background: '#0d1117', foreground: '#c9d1d9', cursor: '#c9d1d9', selectionBackground: '#264f78' },
  // Some programs draw faint or dark text (Claude Code dialogs do). xterm lifts each cell to at least
  // this contrast against the background, so that text stays readable on the dark theme (WCAG AA).
  minimumContrastRatio: 4.5,
};
