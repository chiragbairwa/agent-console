import { describe, expect, test } from 'bun:test';
import { lstatSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { configDirIn, migrateConfigDir } from '../src/paths';

describe('config folder', () => {
  const cfg = join('/home/u', '.config');

  test('AC_CONFIG_DIR wins over both folders', () => {
    expect(configDirIn('/x', '/home/u', () => true)).toBe('/x');
  });

  test('a new install uses ~/.config/ayojak', () => {
    expect(configDirIn(undefined, '/home/u', () => false)).toBe(join(cfg, 'ayojak'));
  });

  test('the old folder is used only when the new one is missing', () => {
    expect(configDirIn(undefined, '/home/u', p => p.endsWith('agent-console'))).toBe(join(cfg, 'agent-console'));
    expect(configDirIn(undefined, '/home/u', () => true)).toBe(join(cfg, 'ayojak'));
  });
});

describe('migrateConfigDir', () => {
  test('moves the old folder and leaves a symlink that reaches the same files', () => {
    const home = mkdtempSync(join(tmpdir(), 'ac-mig-'));
    const old = join(home, '.config', 'agent-console');
    mkdirSync(join(old, 'sessions', 'w1'), { recursive: true });
    writeFileSync(join(old, 'token'), 't0k');

    const neu = join(home, '.config', 'ayojak');
    expect(migrateConfigDir(home, 'linux')).toBe(neu);
    expect(readFileSync(join(neu, 'token'), 'utf8')).toBe('t0k');
    expect(lstatSync(old).isSymbolicLink()).toBe(true);
    expect(readFileSync(join(old, 'token'), 'utf8')).toBe('t0k');
    expect(configDirIn(undefined, home)).toBe(neu);
    expect(migrateConfigDir(home, 'linux')).toBeNull(); // a second run does nothing
  });

  test('does nothing for a new install, when both folders exist, or on Windows', () => {
    const home = mkdtempSync(join(tmpdir(), 'ac-mig-'));
    expect(migrateConfigDir(home, 'linux')).toBeNull();
    mkdirSync(join(home, '.config', 'agent-console'), { recursive: true });
    expect(migrateConfigDir(home, 'win32')).toBeNull();
    mkdirSync(join(home, '.config', 'ayojak'), { recursive: true });
    expect(migrateConfigDir(home, 'linux')).toBeNull();
    expect(lstatSync(join(home, '.config', 'agent-console')).isDirectory()).toBe(true);
  });
});
