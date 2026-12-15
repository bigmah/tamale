// Run by `cargo test` (see `the_hub_page_agrees_with_this_code` in tamale's src/web/e2e.rs)
// with vectors tamale produced: the hub's page must derive and open what tamale does. (The
// session page's end of the channel is Rust, in web/src/e2e.rs, checked by its own tests.)
// Prints the QR code it drew and a key it made, for tamale to check.
import assert from 'node:assert/strict';
import {
  fromKey, groupOf, isKey, kindOf, listable, machineId, machineOf, metaOf, newKey, ordered, qrRows, qrSvg, stateOf, ticketFits, titleOf,
  toBase64Url, unseal, withLabels,
} from './seal.js';

const fromBase64 = (value) => Uint8Array.from(Buffer.from(value.replace(/-/g, '+').replace(/_/g, '/'), 'base64'));

const v = JSON.parse(process.argv[2]);
const psk = fromBase64(v.psk);

// What the hub's page derives from a key: the same as tamale and the hub.
const derived = await fromKey(v.key);
assert.equal(derived.auth, v.auth);
assert.deepEqual([...derived.psk], [...psk]);
assert.equal(derived.mid, v.mid);
assert.equal(derived.id, v.id);
assert.equal(toBase64Url(psk), v.psk);
assert.equal(await machineId(psk), v.mid);

// What counts as a key, as tamale decides it.
assert.equal(isKey(v.key), true);
assert.equal(isKey(v.key.slice(0, -1)), false);
assert.equal(isKey(`${v.key}a`), false);
assert.equal(isKey(v.key.toUpperCase()), false);
assert.equal(isKey(`thk_${'a'.repeat(51)}b`), false, 'spare bits set');
assert.equal(isKey('thv_abc'), false);
await assert.rejects(fromKey('thv_abc'));
assert.equal(v.spelling, v.key);
for (let i = 0; i < 50; i += 1) {
  const key = newKey();
  assert.equal(key.length, 56);
  assert.equal(isKey(key), true);
}

// The code the page draws for a key's link, which tamale's side reads back.
const rows = await qrRows(`https://tamale-hub.com/#${v.key}`);
assert.match(qrSvg(rows), /^<svg .*<\/svg>$/);

assert.deepEqual(await unseal(psk, v.sid, 'label', v.label), { host: 'h', cwd: '~/x' });
await assert.rejects(unseal(psk, v.sid, 'status', v.label), 'bound to its kind');
await assert.rejects(unseal(psk, 'f'.repeat(32), 'label', v.label), 'bound to its session');

// Labels say what they're for, and nothing else. They come from any machine with the key.
const row = { sid: 'real', open: '/open/real', online: true, approval: false, host: '', title: '' };
const shown = withLabels(
  row,
  { host: 'h', cwd: '~/x', model: 'label-model', sid: 'forged', open: 'javascript:alert(1)' },
  { title: 't', online: false, approval: true, encrypted: false },
);
const plain = { chef: false, factory: false, prs: false, dev: false, worker: false, standby: false, note: '', needs: false, encrypted: true };
assert.deepEqual(shown, {
  sid: 'real', open: '/open/real', online: true, approval: false,
  host: 'h', cwd: '~/x', title: 't', model: 'label-model', ...plain,
});
// Only a label that says so makes a chef, and only with `true`.
assert.equal(withLabels(row, { chef: true }, {}).chef, true);
assert.equal(withLabels(row, { chef: 'yes' }, {}).chef, false);
assert.equal(withLabels(row, { model: 'label' }, { model: 'status' }).model, 'status');
assert.deepEqual(
  withLabels(row, { host: 7, cwd: null }, { note: 3, needs: 'yes' }),
  { ...row, host: '', cwd: '', title: '', model: '', ...plain },
  'what isn\'t text does not break the list',
);
// What kind of session it is comes from its label, and where it stands from its status.
const dev = withLabels(row, { dev: true, host: 'h', cwd: '~/dev/api' }, { title: 'Rate limits', note: 'Your verdict · T-1', needs: true });
assert.deepEqual([dev.dev, dev.factory, dev.worker, dev.note, dev.needs], [true, false, false, 'Your verdict · T-1', true]);

// A standby says so in its label (or the hub says it, to whoever asked for standbys), and
// isn't a session to list: on a hub from before it left them out, the page does.
const standby = withLabels(row, { standby: true, host: 'mini', cwd: '~' }, {});
assert.equal(standby.standby, true);
assert.equal(withLabels(row, { standby: 'yes' }, {}).standby, false);
assert.equal(withLabels({ ...row, standby: true }, {}, {}).standby, true);
assert.deepEqual(listable([dev, standby, { sid: 'plain' }]).map((s) => s.sid), ['real', 'plain']);

// The list: a chef first, then each machine under its name, with its factory, its devs and
// then its other sessions. The desktop app's list does the same (web/src/rail.rs, which has
// these cases too).
const on = (sid, host, cwd, more = {}) => ({ sid, host, cwd, online: true, title: '', model: 'm', ...plain, ...more });
const list = ordered([
  on('s3', 'studio', '~/dev/notes'),
  on('d2', 'studio', '~/dev/web', { dev: true, note: 'Free' }),
  on('s1', 'laptop', '~/dev/tamale', { title: 'Fix the login bug', busy: true }),
  on('w1', 'laptop', '~/wt/rate-limits', { worker: true, title: 'Limit each client', busy: true }),
  on('f1', 'laptop', '~', { factory: true, note: '1 for your verdict · 1 working', needs: true, title: 'what needs me?' }),
  on('s2', 'laptop', '~/dev/gone', { online: false }),
  on('c1', 'studio', '~', { chef: true }),
  on('d1', 'laptop', '~/dev/api', { dev: true, title: 'Rate limits on search', note: 'Your verdict · T-1', needs: true }),
]);
assert.deepEqual(list.map((s) => s.sid), ['c1', 'f1', 'd1', 's1', 'w1', 's2', 'd2', 's3']);
assert.deepEqual(
  list.map(groupOf),
  [null, 'laptop', 'laptop', 'laptop', 'laptop', 'laptop', 'studio', 'studio'],
);
assert.deepEqual(list.map(kindOf), ['chef', 'factory', 'dev', '', 'worker', '', 'dev', '']);
assert.deepEqual(
  list.map(titleOf),
  ['tamale chef', 'tamale factory', 'Rate limits on search', 'Fix the login bug', 'Limit each client', 'gone', 'web', 'notes'],
);
// Waiting for the user is one thing to see, whether it's an approval, a verdict or a sign-in.
assert.deepEqual(list.map(stateOf), ['idle', 'approval', 'approval', 'busy', 'busy', 'offline', 'idle', 'idle']);
// Under its machine's name, a row doesn't say it again.
assert.deepEqual(list.slice(1).map(metaOf), [
  '1 for your verdict · 1 working',
  'Your verdict · T-1 · api',
  'Working · dev/tamale',
  'Working · wt/rate-limits',
  'Offline · dev/gone',
  'Free',
  'dev/notes · m',
]);
// Each machine says whether it's connected, what runs there, and what waits for the user.
assert.deepEqual(machineOf('laptop', list), { online: true, what: 'factory · 1 dev · 3 sessions', waiting: 2 });
assert.deepEqual(machineOf('studio', list), { online: true, what: '1 dev · 1 session', waiting: 0 });
assert.equal(machineOf('nas', [on('z', 'nas', '~', { online: false })]).online, false);
assert.equal(metaOf(on('f', 'laptop', '~', { factory: true })), 'The board and its devs');
assert.equal(metaOf(on('s', 'laptop', '~/dev/x', { approval: true, busy: true })), 'Needs approval');
assert.equal(metaOf(on('s', 'laptop', '~/dev/x', { note: 'Needs sign-in', needs: true })), 'Needs sign-in · dev/x');
assert.equal(groupOf(on('s', '', '~')), 'Another machine');
// The pull requests a machine keeps come before its factory, and say what needs the user.
const pulls = on('p1', 'laptop', '~', { prs: true, title: 'what needs me?', note: '2 need you · 1 new', needs: true });
assert.deepEqual(ordered([...list, pulls]).slice(0, 3).map(kindOf), ['chef', 'prs', 'factory']);
assert.deepEqual([titleOf(pulls), metaOf(pulls), stateOf(pulls)], ['Pull requests', '2 need you · 1 new', 'approval']);
assert.equal(machineOf('laptop', [...list, pulls]).what, 'pull requests · factory · 1 dev · 3 sessions');
assert.equal(metaOf(on('p', 'laptop', '~', { prs: true })), 'None need you');

// A session gets a key's secret only if the hub let it in with that key. Its `mid` isn't enough.
const held = { mid: v.mid, id: v.id };
assert.equal(ticketFits(held, { mid: v.mid, id: v.id }), true);
assert.equal(ticketFits(held, { mid: v.mid, id: 'another-key' }), false, 'borrowing the mid');
assert.equal(ticketFits(held, { mid: v.mid }), false);
assert.equal(ticketFits(held, { mid: 'other', id: v.id }), false);
assert.equal(ticketFits(undefined, { mid: v.mid, id: v.id }), false);

console.log(JSON.stringify({ rows, fresh: newKey() }));
