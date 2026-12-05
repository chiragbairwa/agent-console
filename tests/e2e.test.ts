import { afterAll, describe, expect, test } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Subprocess } from 'bun';

const override = process.env.AC_TEST_SERVER_BIN;
const bin = override ?? new URL('../dist/agent-console', import.meta.url).pathname;
const ready = !!override || (existsSync(bin) && !!Bun.which('tmux'));
const dir = mkdtempSync(join(tmpdir(), 'ac-e2e-'));
const socket = `ac-test-e2e-${process.pid}-${Math.random().toString(36).slice(2, 8)}`;
const port = 17000 + Math.floor(Math.random() * 1000);
const fakeBin = join(dir, 'bin');
const stubMarker = join(dir, 'stub-ran');
const env = {
  ...process.env,
  HOME: dir,
  SHELL: '/bin/sh',
  PATH: `${fakeBin}:${process.env.PATH ?? ''}`,
  AC_CONFIG_DIR: dir,
  AC_PORT: String(port),
  AC_TMUX_SOCKET: socket,
};
let proc: Subprocess | null = null;

const start = () => { proc = Bun.spawn([bin, 'serve', '--no-open'], { env, cwd: dir, stdout: 'ignore', stderr: 'inherit' }); };
const token = () => readFileSync(join(dir, 'token'), 'utf8').trim();
const request = (path: string, body?: unknown) => fetch(`http://127.0.0.1:${port}${path}`, {
  method: body === undefined ? 'GET' : 'POST',
  headers: { 'x-ac-token': token(), 'content-type': 'application/json' },
  body: body === undefined ? undefined : JSON.stringify(body),
});
const get = (path: string) => request(path);

async function until<T>(fn: () => Promise<T | undefined>, ms: number): Promise<T | undefined> {
  const end = Date.now() + ms;
  while (Date.now() < end) { try { const v = await fn(); if (v) return v; } catch { /* not up yet */ } await Bun.sleep(250); }
  return undefined;
}
const advisorListed = () => until(async () => {
  const s = await (await get('/api/state')).json() as { state: { workers: { id: string }[] } };
  return s.state.workers.some(w => w.id === 'advisor') || undefined;
}, 15_000);

afterAll(async () => {
  proc?.kill();
  await proc?.exited;
  if (Bun.which('tmux')) {
    await Bun.spawn(['tmux', '-L', socket, 'kill-server'], { stderr: 'ignore' }).exited;
  }
  rmSync(dir, { recursive: true, force: true });
});

describe.skipIf(!ready)('binary end to end', () => {
  test('starts, lists the advisor, gates a guarded hook, and survives a restart', async () => {
    mkdirSync(fakeBin);
    writeFileSync(join(fakeBin, 'claude'), '#!/bin/sh\ntouch "$AC_CONFIG_DIR/stub-ran"\nexec sleep 3600\n', { mode: 0o755 });
    writeFileSync(join(dir, 'config.json'), JSON.stringify({ roots: [dir], advisorCwd: dir, advisorDigestMin: 0 }));
    start();
    expect(await advisorListed()).toBe(true);
    expect(await until(async () => existsSync(stubMarker) || undefined, 5_000)).toBe(true);

    // These are compatibility strings that the UI displays verbatim.
    const errors = [
      ['/api/branches', undefined, 404, 'no such folder'],
      ['/api/hosts/missing/check', undefined, 404, 'unknown host'],
      ['/api/workers', {}, 400, 'name and an existing repo path are needed'],
      ['/api/workers/missing/move', {}, 404, 'unknown worker'],
      ['/api/workers/advisor/resize', { w: '120', h: 80 }, 400, 'w and h must be numbers'],
      ['/api/workers/advisor/send', {}, 400, 'to must be a host id'],
      ['/api/workers/advisor/send', { to: 'missing' }, 404, 'unknown host'],
    ] as const;
    for (const [path, body, status, error] of errors) {
      const response = await request(path, body);
      expect(response.status).toBe(status);
      expect(await response.json()).toEqual({ error });
    }

    const hook = fetch(`http://127.0.0.1:${port}/api/hook`, {
      method: 'POST', headers: { 'x-ac-token': token() },
      body: JSON.stringify({ event: 'PreToolUse', id: 'advisor', payload: { tool_name: 'Bash', tool_input: { command: 'git push origin main' } } }),
    });
    const need = await until(async () => {
      const s = await (await get('/api/state')).json() as { needs: { nid: string; kind: string }[] };
      return s.needs.find(n => n.kind === 'guard');
    }, 5_000);
    expect(need).toBeDefined();
    await fetch(`http://127.0.0.1:${port}/api/needs/${need!.nid}`, { method: 'POST', headers: { 'x-ac-token': token() }, body: '{"decision":"deny"}' });
    const out = await (await hook).json() as { output: { hookSpecificOutput: { permissionDecision: string } } };
    expect(out.output.hookSpecificOutput.permissionDecision).toBe('deny');

    const before = token();
    proc!.kill(); await proc!.exited;
    start();
    expect(await advisorListed()).toBe(true);
    expect(token()).toBe(before);
    const sessions = await new Response(Bun.spawn(['tmux', '-L', socket, 'ls', '-F', '#{session_name}'], { stdout: 'pipe' }).stdout).text();
    expect(sessions.split('\n').filter(s => s === 'ac-advisor').length).toBe(1);
  }, 60_000);
});
