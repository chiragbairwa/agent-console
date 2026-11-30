/** Path rules of the file viewer. No Node imports: the web page uses this file too. */

export const DOC_EXT = /\.(md|markdown|html?)$/i;
export const isMarkdown = (p: string) => /\.(md|markdown)$/i.test(p);

/** A relative path that is safe to serve below a root. Null for an empty path, a ".." part,
 *  a hidden part (".env", ".git", ".ssh") or a control character. Backslashes count as separators. */
export function safeRel(rel: string): string | null {
  if (/[\0-\x1f\x7f]/.test(rel)) return null;
  const parts = rel.replace(/\\/g, '/').split('/').filter(p => p && p !== '.');
  if (!parts.length || parts.some(p => p.startsWith('.') || /^[a-zA-Z]:$/.test(p))) return null;
  return parts.join('/');
}

/** The relative path of `p` below `root`, for a path that a terminal shows. Null when `p` is outside root. */
export function relInside(root: string, p: string): string | null {
  const r = root.replace(/\/+$/, '');
  if (p.startsWith('/')) return p.startsWith(r + '/') ? safeRel(p.slice(r.length + 1)) : null;
  if (p.startsWith('~')) return null;
  return safeRel(p);
}

/** The URL of one file below a /view/ base. Each part is encoded.
 *  `theme` is the theme toggle of the console, for a rendered Markdown page. */
export function docUrl(view: string, rel: string, source = false, theme?: string): string {
  const q = new URLSearchParams();
  if (source) q.set('source', '1');
  if (theme === 'light' || theme === 'dark') q.set('theme', theme);
  const qs = q.toString();
  return view + rel.split('/').map(encodeURIComponent).join('/') + (qs ? `?${qs}` : '');
}

/** Markdown and HTML paths in one terminal line. `start` is the 0-based column of the first character. */
export function docLinks(line: string): { start: number; path: string }[] {
  const out: { start: number; path: string }[] = [];
  const re = /(^|[\s'"`(\[<=])([~.\w/][^\s'"`()\[\]<>:]*\.(?:md|markdown|html?))(?=$|[\s'"`)\]>:,;.!?])/gi;
  for (let m; (m = re.exec(line));) {
    const path = m[2]!;
    if (path.startsWith('//')) continue; // the end of a URL such as https://example.com/a.html
    out.push({ start: m.index + m[1]!.length, path });
  }
  return out;
}
