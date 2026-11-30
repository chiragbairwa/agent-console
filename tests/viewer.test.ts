import { describe, expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, symlinkSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { docLinks, docUrl, relInside, safeRel } from '../src/docpath';
import { docResponse, listLocalDocs, markdownPage, readLocalDoc, VIEW_HEADERS } from '../src/viewer';
import { age, filterDocs } from '../web/viewer';

describe('safeRel', () => {
  test('a normal path stays, "." parts and doubled slashes go', () => {
    expect(safeRel('docs/plan.md')).toBe('docs/plan.md');
    expect(safeRel('./docs//a.html')).toBe('docs/a.html');
    expect(safeRel('docs\\win.md')).toBe('docs/win.md');
  });
  test('"..", hidden parts, control characters, drive letters and an empty path are refused', () => {
    for (const p of ['../x.md', 'a/../../x.md', '.env', 'a/.git/config', '.claude/plans/p.md', 'a\0b.md', 'a\nb.md', 'C:/x.md', '', '/', '.'])
      expect(safeRel(p)).toBeNull();
  });
});

describe('relInside', () => {
  test('an absolute path below the root gives its relative path', () => {
    expect(relInside('/r/app', '/r/app/docs/a.md')).toBe('docs/a.md');
    expect(relInside('/r/app/', '/r/app/a.md')).toBe('a.md');
  });
  test('a path outside the root, a sibling with the same prefix, or a "~" path is refused', () => {
    expect(relInside('/r/app', '/r/other/a.md')).toBeNull();
    expect(relInside('/r/app', '/r/app2/a.md')).toBeNull();
    expect(relInside('/r/app', '~/a.md')).toBeNull();
  });
  test('a relative path counts from the root', () => {
    expect(relInside('/r/app', 'docs/a.md')).toBe('docs/a.md');
    expect(relInside('/r/app', '../a.md')).toBeNull();
  });
});

describe('docUrl', () => {
  test('each part is encoded; source and theme go in the query', () => {
    expect(docUrl('/view/t/w/', 'my docs/a#1.md')).toBe('/view/t/w/my%20docs/a%231.md');
    expect(docUrl('/view/t/w/', 'a.md', true, 'dark')).toBe('/view/t/w/a.md?source=1&theme=dark');
    expect(docUrl('/view/t/w/', 'a.md', false, 'evil')).toBe('/view/t/w/a.md');
  });
});

describe('docLinks', () => {
  test('finds Markdown and HTML paths with their columns', () => {
    const line = '  Wrote docs/plans/plan-1.md and /tmp/x/report.html.';
    expect(docLinks(line)).toEqual([{ start: 8, path: 'docs/plans/plan-1.md' }, { start: 33, path: '/tmp/x/report.html' }]);
  });
  test('a path in quotes, in brackets, or with a line number', () => {
    expect(docLinks('see "README.md" (docs/a.htm) x.md:12').map(l => l.path)).toEqual(['README.md', 'docs/a.htm', 'x.md']);
  });
  test('the end of a URL and other extensions are not links', () => {
    expect(docLinks('https://example.com/a.html and notes.txt and a.mdx')).toEqual([]);
  });
});

describe('filterDocs and age', () => {
  const files = [{ path: 'docs/plans/plan-a.md' }, { path: 'README.md' }, { path: 'site/index.html' }];
  test('every word must match, in any order, case-insensitive', () => {
    expect(filterDocs(files, 'PLAN docs').map(f => f.path)).toEqual(['docs/plans/plan-a.md']);
    expect(filterDocs(files, '  ')).toHaveLength(3);
    expect(filterDocs(files, 'nothing')).toEqual([]);
  });
  test('age', () => {
    const now = 1_000_000_000;
    expect(age(undefined, now)).toBe('');
    expect(age(now - 5 * 60000, now)).toBe('5 min');
    expect(age(now - 3 * 3600000, now)).toBe('3 h');
    expect(age(now - 5 * 86400000, now)).toBe('5 d');
  });
});

function folder() {
  const root = mkdtempSync(join(tmpdir(), 'ac-view-'));
  mkdirSync(join(root, 'docs'));
  mkdirSync(join(root, 'node_modules', 'x'), { recursive: true });
  mkdirSync(join(root, '.hidden'));
  writeFileSync(join(root, 'README.md'), '# Hi');
  writeFileSync(join(root, 'docs', 'page.html'), '<p>x</p>');
  writeFileSync(join(root, 'docs', 'notes.txt'), 'no');
  writeFileSync(join(root, 'node_modules', 'x', 'skip.md'), 'no');
  writeFileSync(join(root, '.hidden', 'skip.md'), 'no');
  writeFileSync(join(root, '.env'), 'SECRET=1');
  utimesSync(join(root, 'README.md'), new Date(1000), new Date(1000));
  return root;
}

describe('listLocalDocs', () => {
  test('a plain folder: hidden folders and node_modules are left out; the newest file comes first', () => {
    const root = folder();
    const l = listLocalDocs(root);
    expect(l.files.map(f => f.path)).toEqual(['docs/page.html', 'README.md']);
    expect(l.files[0]!.mtime).toBeGreaterThan(1000);
  });
  test('a Git repository: .gitignore applies, and untracked files count', () => {
    const root = folder();
    Bun.spawnSync(['git', 'init', '-q', root]);
    writeFileSync(join(root, '.gitignore'), 'docs/\n');
    expect(listLocalDocs(root).files.map(f => f.path)).toEqual(['README.md']);
  });
  test('a missing folder gives an error', () => {
    expect(listLocalDocs('/no/such/folder/x').error).toBe('no such folder');
  });
});

describe('readLocalDoc', () => {
  test('reads a file below the root', () => {
    const root = folder();
    expect(new TextDecoder().decode(readLocalDoc(root, 'README.md')!)).toBe('# Hi');
  });
  test('refuses "..", a hidden file, a folder and a symbolic link out of the root', () => {
    const root = folder();
    const out = mkdtempSync(join(tmpdir(), 'ac-out-'));
    writeFileSync(join(out, 'secret.md'), 'x');
    symlinkSync(join(out, 'secret.md'), join(root, 'link.md'));
    expect(readLocalDoc(root, '../x.md')).toBeNull();
    expect(readLocalDoc(root, '.env')).toBeNull();
    expect(readLocalDoc(root, 'docs')).toBeNull();
    expect(readLocalDoc(root, 'link.md')).toBeNull();
    expect(readLocalDoc(root, 'missing.md')).toBeNull();
  });
});

describe('markdownPage and docResponse', () => {
  test('renders GitHub-style Markdown with the theme', () => {
    const html = markdownPage('# Title\n\n| a |\n|---|\n| 1 |\n\n- [x] done', 'a.md', 'dark');
    expect(html).toContain('<html data-theme="dark">');
    expect(html).toContain('<table>');
    expect(html).toContain('checked');
    expect(html).toContain('<title>a.md</title>');
    expect(html).not.toContain('mermaid');
  });
  test('a mermaid block loads Mermaid; a bad theme is ignored', () => {
    const html = markdownPage('```mermaid\ngraph TD; A-->B\n```', '<x>.md', 'evil');
    expect(html).toContain('mermaid@11.4.1');
    expect(html).toContain('<html><head>');
    expect(html).toContain('<title>&lt;x&gt;.md</title>');
  });
  test('every response has the sandbox headers', async () => {
    const md = docResponse('d/a.md', new TextEncoder().encode('# A'), false);
    expect(md.headers.get('content-type')).toBe('text/html; charset=utf-8');
    expect(md.headers.get('content-security-policy')).toBe(VIEW_HEADERS['content-security-policy']);
    expect(await md.text()).toContain('<h1 id="a">A</h1>');
    const src = docResponse('d/a.md', new TextEncoder().encode('# A'), true);
    expect(src.headers.get('content-type')).toBe('text/plain; charset=utf-8');
    expect(await src.text()).toBe('# A');
    const html = docResponse('p.html', new TextEncoder().encode('<b>x</b>'), false);
    expect(html.headers.get('content-type')).toMatch(/^text\/html; ?charset=utf-8$/);
    expect(html.headers.get('content-security-policy')).toContain('sandbox');
    expect(docResponse('i.png', new Uint8Array([1]), false).headers.get('content-type')).toBe('image/png');
  });
});
