// Build the JSON fixtures for the Rust client tests from typed sample objects.
// The types come from src/types.ts, so `bun run typecheck` fails when the contract changes.
// Run: bun native/scripts/fixtures.ts
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Link, Need, State, StateEvent, Worker } from '../../src/types';
import type { StepTrack } from '../../src/steps';

const advisor: Worker = {
  id: 'advisor', name: 'Advisor', role: 'advisor', cwd: '/home/u/code', repo: '/home/u/code',
  status: 'running', task: 'Plan the work', x: 0, y: 0, agent: 'claude', sessionId: 's-1',
};
const worker: Worker = {
  id: 'w1', name: 'api-fix', role: 'worker', cwd: '/home/u/code/api', repo: '/home/u/code/api',
  branch: 'fix/x', worktree: '/home/u/code/api/.worktrees/x', status: 'needs-you', task: 'Fix the bug',
  x: 820, y: 0, w: 760, h: 560, lastUserInputAt: 1764480000000, host: 'mac-mini',
  options: { model: 'opus' }, lastSessions: { claude: 's-2' },
};
const shell: Worker = {
  id: 'sh-mac-mini', name: 'Shell', role: 'worker', cwd: '~', repo: '~', status: 'idle', task: '',
  x: 0, y: 700, kind: 'shell', host: 'mac-mini',
};
const linked: Worker = {
  id: 'ext-42', name: 'own-tab', role: 'worker', cwd: '/home/u', repo: '/home/u', status: 'waiting',
  task: '', x: 1640, y: 0, kind: 'linked', pid: 42,
};
const links: Link[] = [{ a: 'advisor', b: 'w1', by: 'advisor' }];
const needs: Need[] = [
  { nid: 'n1', id: 'w1', kind: 'guard', text: 'git push origin fix/x', createdAt: 1764480000000 },
  { nid: 'n2', id: 'advisor', kind: 'question', text: 'Which branch?', createdAt: 1764480001000 },
];
const track: StepTrack = {
  source: 'chat', loose: [],
  steps: [
    { key: 'c1', text: 'Read the code', status: 'completed', startedAt: 1, endedAt: 2, tools: [{ at: 1, tool: 'Read', detail: 'a.ts', end: 2 }] },
    { key: 'c2', text: 'Fix the bug', status: 'in_progress', startedAt: 2, tools: [] },
  ],
};
const state: State = {
  workers: [advisor, worker, shell, linked], links, cut: ['advisor|ext-42'],
  activity: [{ at: 1764480000000, text: 'api-fix started' }], steps: { w1: track },
};

const events: Record<string, StateEvent> = {
  snapshot: { t: 'snapshot', state, needs, queued: { w1: 2 }, version: '0.7.0' },
  worker: { t: 'worker', worker },
  removed: { t: 'removed', id: 'w1' },
  links: { t: 'links', links, cut: [] },
  needs: { t: 'needs', needs },
  pulse: { t: 'pulse', from: 'advisor', to: 'w1' },
  activity: { t: 'activity', item: { at: 1764480002000, text: 'sent to api-fix' } },
  queued: { t: 'queued', id: 'w1', count: 1 },
  steps: { t: 'steps', id: 'w1', track },
  host: { t: 'host', id: 'mac-mini', state: 'up', latencyMs: 12 },
};

const dir = join(import.meta.dir, '../crates/ac-client/tests/fixtures');
mkdirSync(dir, { recursive: true });
for (const [name, ev] of Object.entries(events)) writeFileSync(join(dir, `event-${name}.json`), JSON.stringify(ev, null, 2) + '\n');
const { t: _t, ...body } = events.snapshot as Extract<StateEvent, { t: 'snapshot' }>;
writeFileSync(join(dir, 'snapshot.json'), JSON.stringify(body, null, 2) + '\n');
console.log(`wrote ${Object.keys(events).length + 1} fixtures to ${dir}`);
