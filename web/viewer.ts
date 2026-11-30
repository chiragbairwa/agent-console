import { docUrl, isMarkdown } from '../src/docpath';

/** The file viewer panel in focus mode: the Markdown and HTML files of one worker.
 *  The file shows in an iframe from /view/. That route sends a CSP sandbox, so the page
 *  in the iframe has an opaque origin and cannot use the console API. */

interface DocFile { path: string; mtime?: number }
interface DocList { root: string; files: DocFile[]; view: string; truncated?: boolean; error?: string }
/** The theme toggle of the console: 'light', 'dark', or undefined for Auto. */
const theme = () => document.documentElement.dataset.theme;

export interface ViewerWorker { id: string; name: string; cwd: string }

/** The files whose path has every word of the query, in any order. Case does not matter. */
export function filterDocs<T extends { path: string }>(files: T[], q: string): T[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  return words.length ? files.filter(f => { const p = f.path.toLowerCase(); return words.every(w => p.includes(w)); }) : files;
}

/** "5 min", "3 h", "2 d" since a time. */
export function age(t: number | undefined, now = Date.now()): string {
  if (!t) return '';
  const m = Math.max(0, Math.round((now - t) / 60000));
  return m < 60 ? `${m} min` : m < 60 * 48 ? `${Math.round(m / 60)} h` : `${Math.round(m / 1440)} d`;
}

export class DocViewer {
  readonly el: HTMLElement;
  private list: DocList | null = null;
  private worker: ViewerWorker | null = null;
  private current: string | null = null;
  private source = false;
  private q = '';
  private onClose: () => void;

  constructor(parent: HTMLElement, private esc: (s: unknown) => string, opts: { onClose?: () => void } = {}) {
    this.onClose = opts.onClose ?? (() => {});
    const el = document.createElement('div');
    el.id = 'viewer'; el.hidden = true;
    el.innerHTML = `<div class="vside">
        <div class="vhd"><b>Files</b><span class="grow"></span><button class="ib" data-act="reload" title="Read the file list again">⟳</button></div>
        <input class="vq" type="search" placeholder="Filter .md and .html files" autocomplete="off">
        <div class="vlist"></div>
      </div>
      <div class="vmain">
        <div class="vbar">
          <code class="vpath"></code><span class="grow"></span>
          <span class="seg vmode"><button data-act="rendered" class="on">Rendered</button><button data-act="source">Source</button></span>
          <button class="tb" data-act="tab" title="Open the file in a new browser tab">Open in New Tab</button>
          <button class="tb" data-act="close" title="Close the viewer (Esc)">Close <kbd>Esc</kbd></button>
        </div>
        <iframe class="vframe" title="File viewer" referrerpolicy="no-referrer"
          sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads"></iframe>
        <div class="vempty empty">Choose a file on the left.</div>
      </div>`;
    parent.appendChild(el);
    this.el = el;
    el.addEventListener('click', e => {
      const b = (e.target as HTMLElement).closest('button') as HTMLElement | null;
      if (!b) return;
      if (b.dataset.doc !== undefined) this.show(b.dataset.doc);
      else if (b.dataset.act === 'reload') void this.load();
      else if (b.dataset.act === 'rendered') { this.source = false; this.show(this.current); }
      else if (b.dataset.act === 'source') { this.source = true; this.show(this.current); }
      else if (b.dataset.act === 'tab' && this.current && this.list) window.open(docUrl(this.list.view, this.current, this.source, theme()), '_blank', 'noopener');
      else if (b.dataset.act === 'close') this.close();
    });
    const qi = el.querySelector('.vq') as HTMLInputElement;
    qi.addEventListener('input', () => { this.q = qi.value; this.renderList(); });
    el.addEventListener('keydown', e => { if (e.key === 'Escape' && !e.shiftKey) { e.preventDefault(); e.stopPropagation(); this.close(); } });
  }

  get isOpen() { return !this.el.hidden; }
  get workerId() { return this.worker?.id ?? null; }

  /** Show the files of a worker. With `rel`, open that file too. */
  async open(w: ViewerWorker, rel?: string) {
    const same = this.worker?.id === w.id && this.list;
    this.worker = w;
    this.el.hidden = false;
    if (!same) { this.current = null; this.source = false; this.list = null; this.renderList(); this.show(null); }
    if (rel) this.show(rel);
    await this.load();
    if (!rel && !this.current) (this.el.querySelector('.vq') as HTMLInputElement).focus();
  }

  close() {
    if (this.el.hidden) return;
    this.el.hidden = true;
    (this.el.querySelector('.vframe') as HTMLIFrameElement).src = 'about:blank';
    this.current = null;
    this.onClose();
  }

  /** Read the file list again. */
  async load() {
    const w = this.worker;
    if (!w) return;
    const box = this.el.querySelector('.vlist')!;
    box.innerHTML = '<div class="empty">Reading the folder…</div>';
    const r = await fetch(`/api/workers/${encodeURIComponent(w.id)}/docs`).catch(() => null);
    if (this.worker !== w) return;
    if (!r?.ok) {
      const e = await r?.json().catch(() => ({})) as { error?: string } | undefined;
      box.innerHTML = `<div class="empty">Cannot read the files (${this.esc(e?.error ?? r?.status ?? 'offline')}).</div>`;
      return;
    }
    this.list = await r.json() as DocList;
    this.renderList();
    if (this.current) this.show(this.current);
  }

  private renderList() {
    const box = this.el.querySelector('.vlist')!;
    const l = this.list;
    if (!l) return;
    if (l.error) { box.innerHTML = `<div class="empty">Cannot read the folder (${this.esc(l.error)}).</div>`; return; }
    const shown = filterDocs(l.files, this.q);
    box.innerHTML = !l.files.length ? '<div class="empty">No Markdown or HTML files in this folder.</div>'
      : !shown.length ? '<div class="empty">No file matches the filter.</div>'
      : shown.map(f => {
        const i = f.path.lastIndexOf('/');
        const dir = i < 0 ? '' : f.path.slice(0, i + 1), name = f.path.slice(i + 1);
        return `<button class="vrow${f.path === this.current ? ' on' : ''}" data-doc="${this.esc(f.path)}" title="${this.esc(f.path)}">`
          + `<span class="vic">${isMarkdown(f.path) ? 'MD' : 'HTML'}</span><span class="vname">${this.esc(name)}<small>${this.esc(dir)}</small></span>`
          + `<span class="vage">${age(f.mtime)}</span></button>`;
      }).join('') + (l.truncated ? '<div class="empty">The list shows the first 1000 files. Use the filter.</div>' : '');
  }

  private show(rel: string | null) {
    const frame = this.el.querySelector('.vframe') as HTMLIFrameElement;
    const empty = this.el.querySelector('.vempty') as HTMLElement;
    this.current = rel;
    (this.el.querySelector('.vpath') as HTMLElement).textContent = rel ?? (this.worker ? `${this.worker.name} · ${this.worker.cwd}` : '');
    for (const b of this.el.querySelectorAll<HTMLElement>('.vmode button')) b.classList.toggle('on', (b.dataset.act === 'source') === this.source);
    for (const b of this.el.querySelectorAll<HTMLElement>('.vrow')) b.classList.toggle('on', b.dataset.doc === rel);
    (this.el.querySelector('[data-act="tab"]') as HTMLButtonElement).disabled = !rel;
    frame.hidden = !rel; empty.hidden = !!rel;
    if (!rel) { frame.src = 'about:blank'; return; }
    // The list holds the /view/ base. Before the first list arrives, load() calls show() again.
    if (this.list) frame.src = docUrl(this.list.view, rel, this.source, theme());
  }
}
