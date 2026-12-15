// What the hub's page needs of a key (as in hub/protocol/src/lib.rs): making one, the values derived from
// it, and opening the session list's sealed labels. The key itself never reaches the hub.
// Nothing here touches the page, so noise.test.mjs can check it against tamale.

const encode = (s) => new TextEncoder().encode(s);

const KEY = /^thk_[a-z2-7]{52}$/;
const BASE32 = 'abcdefghijklmnopqrstuvwxyz234567';

export function fromBase64(value) {
  const binary = atob(value.replace(/-/g, '+').replace(/_/g, '/'));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

export function toBase64Url(bytes) {
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

const toHex = (bytes) => [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');

function encodeKey(bytes) {
  let out = 'thk_';
  let buffer = 0;
  let bits = 0;
  for (const byte of bytes) {
    buffer = ((buffer << 8) | byte) & 0xfff;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out += BASE32[(buffer >> bits) & 31];
    }
  }
  return out + BASE32[(buffer << (5 - bits)) & 31];
}

/** The bytes of a key, or null if `text` isn't one. A key has one spelling, as in tamale. */
function decodeKey(text) {
  if (!KEY.test(text)) return null;
  const out = new Uint8Array(32);
  let buffer = 0;
  let bits = 0;
  let at = 0;
  for (const c of text.slice(4)) {
    buffer = ((buffer << 5) | BASE32.indexOf(c)) & 0xfff;
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      out[at++] = (buffer >> bits) & 0xff;
    }
  }
  return (buffer & ((1 << bits) - 1)) === 0 ? out : null;
}

/** A new key, made here so the hub never sees it. */
export function newKey() {
  return encodeKey(crypto.getRandomValues(new Uint8Array(32)));
}

/** Whether `text` is a key. */
export function isKey(text) {
  return decodeKey(text) !== null;
}

async function derive(secret, info, bits) {
  const key = await crypto.subtle.importKey('raw', secret, 'HKDF', false, ['deriveBits']);
  const params = { name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array(0), info: encode(info) };
  return new Uint8Array(await crypto.subtle.deriveBits(params, key, bits));
}

/** The id a session names its key by. */
export async function machineId(psk) {
  return toHex(await derive(psk, 'tamale-hub mid', 128));
}

/**
 * What a key means here: the auth value that proves it to the hub, the handshake's secret,
 * the id sessions name it by, and the id the hub's key list names it by.
 */
export async function fromKey(text) {
  const bytes = decodeKey(text);
  if (!bytes) throw new Error('Not a key.');
  const auth = toHex(await derive(bytes, 'tamale-hub auth', 256));
  const psk = await derive(bytes, 'tamale-hub e2e', 256);
  const hash = await crypto.subtle.digest('SHA-256', encode(auth));
  return {
    auth,
    psk,
    mid: await machineId(psk),
    id: toHex(new Uint8Array(hash)).slice(0, 16),
  };
}

/** Opens a label sealed for session `sid`; throws if the key or anything else is wrong. */
export async function unseal(psk, sid, kind, sealed) {
  const bytes = fromBase64(sealed);
  const key = await crypto.subtle.importKey('raw', await derive(psk, 'tamale-hub meta', 256), 'AES-GCM', false, ['decrypt']);
  const plain = await crypto.subtle.decrypt(
    { name: 'AES-GCM', iv: bytes.subarray(0, 12), additionalData: encode(`${sid}${kind}`) },
    key,
    bytes.subarray(12),
  );
  return JSON.parse(new TextDecoder().decode(plain));
}

/**
 * A session as the list shows it, with its opened labels. Only what labels are for comes from
 * them: they're written by whichever machine holds the key, and shouldn't get to say what the
 * session's address is, or anything else the hub vouches for.
 */
export function withLabels(session, label, status) {
  const text = (value) => (typeof value === 'string' ? value : '');
  return {
    ...session,
    host: text(label.host),
    cwd: text(label.cwd),
    title: text(status.title),
    model: text(status.model) || text(label.model),
    chef: label.chef === true,
    // What kind of session it is besides one in a project, and where it stands in a few
    // words ("T-3 · working"): what the list files it under and says of it.
    factory: label.factory === true,
    prs: label.prs === true,
    dev: label.dev === true,
    worker: label.worker === true,
    // A machine's standby, which is there to be asked for sessions and isn't one: the list
    // leaves it out (`listable`).
    standby: label.standby === true || session.standby === true,
    note: text(status.note),
    needs: status.needs === true,
    encrypted: true,
  };
}

// ---- the list: what it calls each session, where it puts it, and what it says of it. The
// desktop app's list does the same (web/src/rail.rs): keep the two in step.

/**
 * The sessions there are to show. A standby isn't one: it's what a machine keeps on the hub
 * so that the desktop app on another can start a session there. The hub leaves standbys out
 * unless they're asked for, which this page doesn't; one from a hub older than that is told
 * by its label.
 */
export const listable = (sessions) => sessions.filter((s) => s.standby !== true);

/** What a session is up to, as its dot says it. Waiting for the user is one thing to see. */
export const stateOf = (s) => (!s.online ? 'offline' : s.approval || s.needs ? 'approval' : s.busy ? 'busy' : 'idle');

/** What kind of session it is: '' for an ordinary one, in a project. */
export const kindOf = (s) => (s.chef ? 'chef' : s.prs ? 'prs' : s.factory ? 'factory' : s.dev ? 'dev' : s.worker ? 'worker' : '');

/** The last two parts of a path: enough to tell projects apart in a narrow list. */
export function shortPath(path) {
  const parts = (path || '').split('/').filter(Boolean);
  return parts.length > 2 ? parts.slice(-2).join('/') : path || '';
}

/** A path's last part: the project's folder. */
const folderOf = (path) => shortPath(path).split('/').pop() || '';

export function titleOf(s) {
  if (s.chef) return 'tamale chef';
  if (s.factory) return 'tamale factory';
  if (s.prs) return 'Pull requests';
  return s.title || folderOf(s.cwd) || 'New session';
}

/**
 * The list's order, which only depends on what sessions are and where: rows that move when
 * one gets busy would be under the pointer one moment and gone the next, and would change
 * what Alt+1 means. The dots say what's going on. A chef, which looks after all the others,
 * comes first; then each machine, by name, with its pull requests first, then its factory,
 * its devs, and its other sessions. Gone ones sink, each to the end of its own machine's.
 */
export function ordered(sessions) {
  const rank = (s) => (s.prs ? 0 : s.factory ? 1 : s.dev ? 2 : 3);
  const by = (s) => (s.chef
    ? [0, '', 0, 0, '', s.sid]
    : [1, s.host || '', rank(s), s.online ? 0 : 1, s.cwd || '', s.sid]);
  return [...sessions].sort((a, b) => {
    const [x, y] = [by(a), by(b)];
    const i = x.findIndex((v, n) => v !== y[n]);
    return i < 0 ? 0 : x[i] < y[i] ? -1 : 1;
  });
}

/**
 * The machine a session is listed under, by name. `null` for a chef, which stands above
 * them all. Each machine is the work of one place, with a factory of its own.
 */
export function groupOf(s) {
  if (s.chef) return null;
  return s.host || 'Another machine';
}

/**
 * What a machine's heading says of it: whether it's connected (any of its sessions is),
 * what runs there ("factory · 2 devs · 3 sessions"), and how many wait for the user.
 */
export function machineOf(name, sessions) {
  const on = sessions.filter((s) => groupOf(s) === name);
  const count = (n, one, many) => (n === 0 ? '' : n === 1 ? `1 ${one}` : `${n} ${many}`);
  const what = [
    on.some((s) => s.prs) ? 'pull requests' : '',
    on.some((s) => s.factory) ? 'factory' : '',
    count(on.filter((s) => s.dev).length, 'dev', 'devs'),
    count(on.filter((s) => !s.prs && !s.factory && !s.dev).length, 'session', 'sessions'),
  ];
  return {
    online: on.some((s) => s.online),
    what: what.filter(Boolean).join(' · '),
    waiting: on.filter((s) => stateOf(s) === 'approval').length,
  };
}

/**
 * The line under a session's title: what it's doing or where it stands, then where it is.
 * It's under its machine's name, so that isn't said again. A dev is called by its ticket,
 * so the line says which project it's in; one with no ticket is called by its project
 * already, and the factory and the pull requests by what they are.
 */
export function metaOf(s) {
  const state = stateOf(s);
  const under = s.prs || s.factory || s.dev;
  const where = under ? (s.dev && s.title ? folderOf(s.cwd) : '') : shortPath(s.cwd);
  const line = (...parts) => parts.filter(Boolean).join(' · ');
  if (state === 'offline') return line('Offline', where);
  if (s.approval) return line('Needs approval', under ? where : '');
  if (s.note) return line(s.note, where);
  if (s.factory) return line(state === 'busy' ? 'Working' : 'The board and its devs', where);
  if (s.prs && state !== 'busy') return 'None need you';
  if (state === 'busy') return line('Working', where);
  return line(where, s.model);
}

/**
 * Whether a session is really under `held`, the key whose `mid` it gives. A session's `mid` is
 * only what it says of itself, and a page handed `held`'s secret could use it. The hub says
 * which key it let the session in with.
 */
export function ticketFits(held, ticket) {
  return Boolean(held) && held.mid === ticket.mid && held.id === ticket.id;
}

/** `text` as a QR code's rows of booleans, true for dark. */
export async function qrRows(text) {
  const { default: qrcode } = await import('./qrcode.js');
  const code = qrcode(0, 'M');
  code.addData(text, 'Byte');
  code.make();
  const size = code.getModuleCount();
  return Array.from({ length: size }, (_, y) => Array.from({ length: size }, (_, x) => code.isDark(y, x)));
}

/** QR rows as an SVG document, with the quiet zone a scanner needs. */
export function qrSvg(rows) {
  const quiet = 4;
  const size = rows.length + quiet * 2;
  let path = '';
  rows.forEach((row, y) => row.forEach((dark, x) => {
    if (dark) path += `M${x + quiet} ${y + quiet}h1v1h-1z`;
  }));
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}" shape-rendering="crispEdges">`
    + `<rect width="${size}" height="${size}" fill="#fff"/><path d="${path}" fill="#000"/></svg>`;
}
