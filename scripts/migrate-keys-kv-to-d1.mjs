#!/usr/bin/env node
// One-time copy of encrypted provider keys from KV (provider-keys:<id>) to D1.
// KV entries are left untouched as a rollback copy. No plaintext exists here.
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const wrangler = fileURLToPath(new URL('../node_modules/wrangler/bin/wrangler.js', import.meta.url));
const env = { ...process.env, WRANGLER_HIDE_BANNER: 'true' };
const db = process.env.D1_DATABASE || 'DB';
const kv = process.env.CONFIG_BINDING || 'CONFIG';
const prefix = 'provider-keys:';

if (process.argv.includes('--help')) {
  console.log('Usage: node scripts/migrate-keys-kv-to-d1.mjs');
  console.log('Env: D1_DATABASE=DB CONFIG_BINDING=CONFIG');
  process.exit(0);
}
if (process.argv.length > 2) {
  console.error('This script takes no arguments. Set D1_DATABASE/CONFIG_BINDING instead.');
  process.exit(2);
}

function run(args) {
  const r = spawnSync(process.execPath, [wrangler, ...args], { encoding: 'utf8', env });
  if (r.status !== 0) {
    // Do not print stdout/stderr: a failed command may echo stored ciphertext.
    throw new Error(`wrangler ${args[0]} ${args[1] || ''} failed with status ${r.status}`);
  }
  return r.stdout;
}

const sql = value => `'${String(value).replaceAll("'", "''")}'`;
const identifier = value => /^[A-Za-z0-9_.-]{1,128}$/.test(value);
const base64 = value => /^[A-Za-z0-9+/]+={0,2}$/.test(value);

function validate(provider, key) {
  if (!identifier(provider) || !identifier(key.label)) throw new Error('invalid provider or label');
  if (typeof key.enabled !== 'boolean') throw new Error('invalid enabled flag');
  if (typeof key.masked !== 'string' || key.masked.length !== 12) throw new Error('invalid masked value');
  if (typeof key.nonce !== 'string' || !base64(key.nonce)) throw new Error('invalid nonce');
  if (typeof key.ciphertext !== 'string' || key.ciphertext.length > 5500 || !base64(key.ciphertext)) {
    throw new Error('invalid ciphertext');
  }
}

const listed = JSON.parse(run(['kv', 'key', 'list', '--binding', kv, '--remote', '--prefix', prefix]));
const names = listed.map(x => x.name).filter(name => typeof name === 'string' && name.startsWith(prefix));
let providers = 0;
let keys = 0;

for (const name of names) {
  const provider = name.slice(prefix.length);
  if (!identifier(provider)) throw new Error('invalid provider key name');
  const raw = run(['kv', 'key', 'get', name, '--binding', kv, '--remote', '--text']);
  const rows = JSON.parse(raw);
  if (!Array.isArray(rows) || rows.length > 32) throw new Error('invalid KV key document');
  for (const key of rows) {
    validate(provider, key);
    const statement =
      'INSERT OR IGNORE INTO provider_keys ' +
      '(provider, label, enabled, masked, nonce, ciphertext, updated_at) VALUES (' +
      [sql(provider), sql(key.label), key.enabled ? 1 : 0, sql(key.masked), sql(key.nonce), sql(key.ciphertext), Date.now()].join(', ') +
      ')';
    run(['d1', 'execute', db, '--remote', '--yes', '--command', statement]);
    console.log(`migrated ${provider}/${key.label}`);
    keys++;
  }
  providers++;
}

console.log(`done: ${keys} keys from ${providers} providers (KV left intact)`);
