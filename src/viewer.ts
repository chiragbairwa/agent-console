import { readdirSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { join, sep } from 'node:path';
import type { HostLink } from './ssh';
import { DOC_EXT, isMarkdown, safeRel } from './docpath';

export { DOC_EXT, isMarkdown, safeRel } from './docpath';

/** The file viewer: Markdown and HTML files in the folder of a worker.
 *  The console never shows these files in its own page. The /view/ route serves them
 *  with a CSP sandbox, so a script in a file cannot reach the console API or its cookie. */

export interface DocFile { path: string; mtime?: number }
export interface DocList { root: string; files: DocFile[]; truncated?: boolean; error?: string }

const MAX_FILES = 1000;
/** The largest file that the viewer serves. */
export const MAX_BYTES = 20 * 1024 * 1024;
const SKIP_DIRS = new Set(['node_modules', 'dist', 'build', 'out', 'target', 'vendor', 'coverage']);
const GIT_ARGS = ['ls-files', '-co', '--exclude-standard', '-z', '--', '*.md', '*.markdown', '*.html', '*.htm', '*.MD'];

function sortFiles(files: DocFile[]): DocFile[] {
  // The newest file first: the file that an agent just wrote is the one to read.
  return files.sort((a, b) => (b.mtime ?? 0) - (a.mtime ?? 0) || a.path.localeCompare(b.path));
}

function clean(paths: string[]): { files: DocFile[]; truncated: boolean } {
  const seen = new Set<string>();
  for (const p of paths) { const s = safeRel(p); if (s && DOC_EXT.test(s) && !s.split('/').some(d => d === 'node_modules')) seen.add(s); }
  const all = [...seen];
  return { files: all.slice(0, MAX_FILES).map(path => ({ path })), truncated: all.length > MAX_FILES };
}

/** Walk a folder that is not a Git repository. Hidden folders and build output are left out. */
function walk(root: string, rel = '', depth = 0, out: string[] = []): string[] {
  if (depth > 6 || out.length > MAX_FILES) return out;
  let ents;
  try { ents = readdirSync(join(root, rel), { withFileTypes: true }); } catch { return out; }
  for (const e of ents) {
    if (e.name.startsWith('.')) continue;
    const r = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) { if (!SKIP_DIRS.has(e.name)) walk(root, r, depth + 1, out); }
    else if (e.isFile() && DOC_EXT.test(e.name)) out.push(r);
  }
  return out;
}

/** The Markdown and HTML files below a local folder. Git rules (.gitignore) apply in a repository. */
export function listLocalDocs(root: string): DocList {
  try { if (!statSync(root).isDirectory()) return { root, files: [], error: 'not a folder' }; }
  catch { return { root, files: [], error: 'no such folder' }; }
  const git = Bun.spawnSync(['git', '-C', root, ...GIT_ARGS], { stdout: 'pipe', stderr: 'ignore' });
  const paths = git.exitCode === 0 ? git.stdout.toString().split('\0').filter(Boolean) : walk(root);
  const { files, truncated } = clean(paths);
  for (const f of files) { try { f.mtime = statSync(join(root, f.path)).mtimeMs; } catch { /* deleted, but still in the index */ } }
  return { root, files: sortFiles(files.filter(f => f.mtime !== undefined)), ...(truncated ? { truncated } : {}) };
}

/** The Markdown and HTML files below a folder on a host. */
export async function listRemoteDocs(link: HostLink, root: string): Promise<DocList> {
  const git = await link.exec(['git', '-C', root, ...GIT_ARGS]);
  let paths: string[];
  if (git.code === 0) paths = git.out.split('\0').filter(Boolean);
  else {
    const f = await link.exec(['sh', '-c', 'cd -- "$1" && find . -maxdepth 7 \\( -name ".*" ! -name . -o -name node_modules -o -name dist \\) -prune -o -type f \\( -iname "*.md" -o -iname "*.markdown" -o -iname "*.html" -o -iname "*.htm" \\) -print | head -n 2000', '_', root]);
    if (f.code !== 0) return { root, files: [], error: f.err.trim() || 'cannot read this folder' };
    paths = f.out.split('\n').map(s => s.replace(/^\.\//, '')).filter(Boolean);
  }
  const { files, truncated } = clean(paths);
  return { root, files: sortFiles(files), ...(truncated ? { truncated } : {}) };
}

/** Read a local file below root. Null when it is missing, too big, or a symbolic link points out of root. */
export function readLocalDoc(root: string, rel: string): Uint8Array<ArrayBuffer> | null {
  const s = safeRel(rel);
  if (!s) return null;
  try {
    const base = realpathSync(root);
    const real = realpathSync(join(base, s));
    if (!real.startsWith(base + sep)) return null;
    const st = statSync(real);
    if (!st.isFile() || st.size > MAX_BYTES) return null;
    return new Uint8Array(readFileSync(real));
  } catch { return null; }
}

/** Read a file below root on a host. The same checks as readLocalDoc run on the host. */
export async function readRemoteDoc(link: HostLink, root: string, rel: string): Promise<Uint8Array<ArrayBuffer> | null> {
  const s = safeRel(rel);
  if (!s) return null;
  const script = 'b=$(cd -- "$1" && pwd -P) || exit 3; f=$(realpath -- "$1/$2" 2>/dev/null) || exit 3; '
    + 'case "$f" in "$b"/*) ;; *) exit 3;; esac; [ -f "$f" ] || exit 3; '
    + '[ "$(wc -c < "$f")" -le "$3" ] || exit 4; base64 < "$f"';
  const r = await link.exec(['sh', '-c', script, '_', root, s, String(MAX_BYTES)], undefined, { timeoutMs: 30000 });
  if (r.code !== 0) return null;
  return new Uint8Array(Buffer.from(r.out.replace(/\s+/g, ''), 'base64'));
}

const MD_OPTS = { tables: true, strikethrough: true, tasklists: true, autolinks: true, headings: { ids: true } } as const;

const MD_CSS = `
:root{color-scheme:light;--bg:#fff;--ink:#1d2330;--muted:#6b7385;--line:#d8dde6;--code:#f3f5f8;--accent:#3b6ef5}
@media (prefers-color-scheme:dark){:root:not([data-theme="light"]){color-scheme:dark;--bg:#0d1117;--ink:#e6edf3;--muted:#8b949e;--line:#30363d;--code:#161b22;--accent:#6e9bff}}
:root[data-theme="dark"]{color-scheme:dark;--bg:#0d1117;--ink:#e6edf3;--muted:#8b949e;--line:#30363d;--code:#161b22;--accent:#6e9bff}
*{box-sizing:border-box}
html{background:var(--bg)}
body{margin:0 auto;max-width:900px;padding:24px 28px 64px;color:var(--ink);background:var(--bg);
  font:15px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif;word-wrap:break-word}
h1,h2,h3,h4{line-height:1.25;margin:1.6em 0 .6em}h1{font-size:1.9em}h2{font-size:1.45em}h3{font-size:1.2em}
h1,h2{padding-bottom:.3em;border-bottom:1px solid var(--line)}
body>:first-child{margin-top:0}
a{color:var(--accent)}
code{font:.88em ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--code);padding:.15em .35em;border-radius:5px}
pre{background:var(--code);border:1px solid var(--line);border-radius:8px;padding:12px 14px;overflow:auto;line-height:1.45}
pre code{background:none;padding:0;font-size:.85em}
blockquote{margin:0 0 1em;padding:0 1em;color:var(--muted);border-left:4px solid var(--line)}
table{border-collapse:collapse;margin:0 0 1em;display:block;overflow:auto;max-width:100%}
th,td{border:1px solid var(--line);padding:6px 12px;text-align:left}
th{background:var(--code)}
img{max-width:100%}
hr{border:0;border-top:1px solid var(--line);margin:2em 0}
li.task-list-item{list-style:none}li.task-list-item input{margin:0 .5em 0 -1.4em}
`;

const escHtml = (s: string) => s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]!));

/** A full HTML page for a Markdown file. A ```mermaid block loads Mermaid (it needs the network). */
export function markdownPage(md: string, title: string, theme?: string): string {
  const th = theme === 'light' || theme === 'dark' ? ` data-theme="${theme}"` : '';
  const body = Bun.markdown.html(md, MD_OPTS);
  const mermaid = body.includes('class="language-mermaid"')
    ? `<script type="module">import m from 'https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.esm.min.mjs';
for (const c of document.querySelectorAll('pre>code.language-mermaid')) { const d = document.createElement('div'); d.className = 'mermaid'; d.textContent = c.textContent; c.parentElement.replaceWith(d); }
m.initialize({ startOnLoad: false, theme: getComputedStyle(document.documentElement).colorScheme === 'dark' ? 'dark' : 'default' }); m.run();</script>`
    : '';
  return `<!doctype html><html${th}><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${escHtml(title)}</title><style>${MD_CSS}</style></head><body>
${body}
${mermaid}</body></html>`;
}

/** The headers of every /view/ response. The sandbox gives the page an opaque origin:
 *  it cannot read the console cookie or call the console API. */
export const VIEW_HEADERS = {
  'content-security-policy': 'sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads',
  'x-content-type-options': 'nosniff',
  'cache-control': 'no-store',
  'referrer-policy': 'no-referrer',
  // A module script or a fetch() of the page comes from the opaque origin "null".
  // Only a holder of the view token gets here, so the file may go to that origin.
  'access-control-allow-origin': 'null',
};

/** The response for one file. A Markdown file is rendered unless `source` is set. */
export function docResponse(rel: string, data: Uint8Array<ArrayBuffer>, source: boolean, theme?: string): Response {
  const name = rel.split('/').pop() ?? rel;
  if (isMarkdown(rel) && !source)
    return new Response(markdownPage(new TextDecoder().decode(data), name, theme), { headers: { ...VIEW_HEADERS, 'content-type': 'text/html; charset=utf-8' } });
  const type = source ? 'text/plain; charset=utf-8' : Bun.file(name).type || 'application/octet-stream';
  return new Response(data, { headers: { ...VIEW_HEADERS, 'content-type': type.startsWith('text/') && !type.includes('charset') ? `${type}; charset=utf-8` : type } });
}
