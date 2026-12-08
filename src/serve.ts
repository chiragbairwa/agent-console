import { loadConfig, getToken } from './store';
import { Registry } from './workers';
import { Tmux } from './tmux';
import { startServer } from './server';
import { ADVISOR_PROMPT, REVIEWER_PROMPT, ensureAdvisor } from './advisor';
import { Digest } from './digest';
import { uiCommand } from './appwindow';
import { migrateConfigDir, serverPath } from './paths';
import { portFree } from './doctor';
import { homedir } from 'node:os';
import { HostPool, TmuxPool } from './hostpool';
import { defaultSockDir } from './ssh';

/** How hooks and MCP call back into this program: the compiled binary, or bun + this source file. */
export function selfCommand(): string[] {
  const compiled = import.meta.path.startsWith('/$bunfs');
  return compiled ? [process.execPath] : [process.execPath, new URL('./cli.ts', import.meta.url).pathname];
}

export async function serve(args: string[]): Promise<number> {
  // tmux, claude and the hooks inherit this PATH (see withUserBins and loginShellPath).
  // Do this before anything spawns: a launcher start has no PATH from the shell profile.
  if (process.platform !== 'win32') process.env.PATH = await serverPath();
  // Move the old config folder before anything opens a file in it. A free port means that no other console uses it.
  if (!process.env.AC_CONFIG_DIR && await portFree(Number(process.env.AC_PORT ?? loadConfig().port))) {
    try {
      const moved = migrateConfigDir(homedir());
      if (moved) console.log(`Moved the config folder to ${moved}. The old path is a link to it.`);
    } catch (e) { console.error(`The config folder was not moved: ${(e as Error).message}. The old folder stays in use.`); }
  }
  const cfg = loadConfig();
  const port = Number(process.env.AC_PORT ?? cfg.port);
  const token = getToken();
  const tmux = new Tmux(process.env.AC_TMUX_SOCKET ?? 'agent-console');
  const url = `http://127.0.0.1:${port}`;
  const hosts = new HostPool(cfg.hosts ?? [], { consolePort: port, sockDir: defaultSockDir() });
  const pool = new TmuxPool(tmux, hosts);
  const reg = new Registry(pool, cfg, { hosts, bin: selfCommand(), url, token, advisorPrompt: ADVISOR_PROMPT, reviewerPrompt: REVIEWER_PROMPT });
  await reg.discover();
  await tmux.configure(); // sessions from before a restart get the current options too
  const server = startServer({ reg, cfg, token, port, tmux, pool, hosts });
  hosts.connectAuto().catch(e => console.error(`host connect: ${(e as Error).message}`));
  try { await ensureAdvisor(reg, cfg); } catch (e) { console.error(`advisor did not start: ${(e as Error).message}`); }

  const open = `${url}/?token=${token}`;
  console.log(`Ayojak: ${open}`);
  console.log(`Sessions: tmux -L ${tmux.socket} ls`);
  // After a restart the old tab reconnects by itself (it retries every 2 s) and keeps its canvas.
  // Open a new tab only when no page came back.
  if (!args.includes('--no-open')) {
    void waitForPage(() => server.subscriberCount('state'), 4000).then(back => {
      if (back) console.log('An open page reconnected; no new tab.');
      else { const ui = uiCommand(open); Bun.spawn(ui.cmd, { stdin: 'ignore', stdout: 'ignore', stderr: 'ignore' }).unref(); console.log(`Opened the ${ui.kind === 'desktop' ? 'desktop app' : 'browser'}.`); }
    });
  }

  const poll = setInterval(() => reg.pollLinked(), 3000);
  const digest = new Digest(reg);
  const digestTimer = cfg.advisorDigestMin > 0
    ? setInterval(() => { void digest.tick().catch(e => console.error(`status check: ${(e as Error).message}`)); }, cfg.advisorDigestMin * 60_000)
    : undefined;
  const shutdown = () => {
    clearInterval(poll); clearInterval(digestTimer);
    // Close the ssh links first, but wait at most 3 s.
    const links = Promise.allSettled(hosts.all().map(l => l.disconnect()));
    void Promise.race([links, Bun.sleep(3000)]).finally(() => { reg.flush(); server.stop(true); process.exit(0); });
  };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
  return 0;
}

/** Resolves true as soon as count() > 0, or false after ms. */
export async function waitForPage(count: () => number, ms: number): Promise<boolean> {
  const end = Date.now() + ms;
  while (Date.now() < end) { if (count() > 0) return true; await Bun.sleep(100); }
  return count() > 0;
}

