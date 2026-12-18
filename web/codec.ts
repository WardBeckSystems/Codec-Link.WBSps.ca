/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * The state of the CODEC rack in the XTM: a copy of GET /api/codec, and the POSTs that change a link.
 *
 * Why a separate file: the face (index.ts) draws the rack, and this file talks to the Tap. The Tap runs the links
 * (this repo's rust/): each link's send side codes a flow to a far address, its receive side writes
 * `wbs-codec-rx-<n>`.
 */

import { ShownTimer } from '../../src/modules/visible-loop';
import { tapBase } from '../../src/core/tap-base';

/** The Tap's address. Why: the Tap serves /api/codec on this machine. */
const DAEMON = tapBase();

export type CodecName = 'opus' | 'mp3' | 'aac' | 'ac3';
export type TransportName = 'rtp' | 'http';

/** The counts of one side, as GET /api/codec gives them in `.tx.stats` / `.rx.stats`. */
export interface SideStats {
  running: boolean; live: boolean; error: string; packets: number; kbps_now: number; lost: number; late: number;
  loss: number; net_jitter_ms: number; buffer_ms: number; slips: number; concealed: number; dbfs: number[];
  /** AC-3 send: the dialnorm in the stream now (AGILE moves it); null for the other codecs */
  dialnorm_now?: number | null;
}
/** The send side of a link. Why: the SEND half of an M429 module is drawn from it. */
export interface LinkTx {
  on: boolean; src: string; codec: CodecName; transport: TransportName; kbps: number; host: string; port: number;
  mount: string; has_password: boolean; ttl: number;
  /** AC-3: dialnorm 1–31 (ATSC A/52 5.4.2.8), 24 by default (A/85 section 6) */
  dialnorm: number;
  /** AC-3: FIXED (A/85 7.3), PRESET (7.4: one of four, switched by automation) or AGILE (7.5: it follows the M437
   *  PROGRAMME loudness of the input) */
  dialmode: 'fixed' | 'preset' | 'agile';
  /** AC-3 PRESET: the dialnorms A … D, and the one in use (null outside PRESET) */
  presets?: number[];
  preset?: 'A' | 'B' | 'C' | 'D' | null;
  stats: SideStats;
}
/** The receive side of a link. Why: the RECEIVE half of an M429 module is drawn from it. */
export interface LinkRx {
  on: boolean; codec: CodecName; transport: TransportName; port: number; group: string; url: string; jitter_ms: number;
  flow: string; stats: SideStats;
}
/** One link, one M429 module. */
export interface Link { n: number; name: string; tx: LinkTx; rx: LinkRx }
/** The whole reply of GET /api/codec. Why: the face reads all its values from this one object. */
export interface CodecLinks { model: string; links: Link[]; kbps: number[]; gstreamer: { launch: string; missing: string[] } }

/** The number of links. Why: it must agree with LINKS in rust/src/lib.rs (a rack of ten). */
export const LINKS = 10;

/** Gives empty counts. Why: the face draws before the first reply. */
const quiet = (): SideStats => ({ running: false, live: false, error: '', packets: 0, kbps_now: 0, lost: 0, late: 0, loss: 0, net_jitter_ms: 0, buffer_ms: 0, slips: 0, concealed: 0, dbfs: [] });

/** Gives the rack before the first reply, and when the Tap does not answer: every link at its default. */
export const fresh = (): CodecLinks => ({
  model: 'M429',
  links: Array.from({ length: LINKS }, (_, k) => {
    const port = 5200 + 2 * k;
    return {
      n: k + 1, name: '',
      tx: { on: false, src: '', codec: 'opus' as const, transport: 'rtp' as const, kbps: 128, host: '', port, mount: '/live', has_password: false, ttl: 16, dialnorm: 24, dialmode: 'fixed' as const, stats: quiet() },
      rx: { on: false, codec: 'opus' as const, transport: 'rtp' as const, port, group: '', url: '', jitter_ms: 60, flow: `wbs-codec-rx-${k + 1}`, stats: quiet() },
    };
  }),
  kbps: [32, 48, 64, 96, 128, 160, 192, 256, 320],
  gstreamer: { launch: '', missing: [] },
});

/** A change to one link: `{link, name?, tx?: {…}, rx?: {…}}`, as POST /api/codec takes it. */
export interface LinkChange {
  link: number; name?: string;
  tx?: Partial<Omit<LinkTx, 'stats' | 'has_password'>> & { password?: string };
  rx?: Partial<Omit<LinkRx, 'stats' | 'flow'>>;
}

/**
 * Polls GET /api/codec each 200 ms while the rack shows, and sends changes with POST /api/codec.
 *
 * Why: the face shows each link's state and levels. The polls stop when the rack is hidden ("lazy off screen").
 */
class CodecState {
  a: CodecLinks = fresh();
  online = false;
  /** The last error of a POST (a bad address): shown once on the module, until the next change. */
  refused: Record<number, string> = {};
  private listeners = new Set<() => void>();
  private meters = new Set<() => void>();
  private shape = '';
  private timer = new ShownTimer(200, () => void this.poll());
  private busy = false;

  /** Adds a listener for a change other than the levels. Why: the face draws the rack again only then. */
  onChange(cb: () => void): () => void { this.listeners.add(cb); return () => this.listeners.delete(cb); }
  /** Adds a listener that runs after each poll. Why: the meters move with each poll. */
  onLevels(cb: () => void): () => void { this.meters.add(cb); return () => this.meters.delete(cb); }
  /** Calls each change listener. Why: one place tells the face to draw the rack again. */
  private emit(): void { this.listeners.forEach((cb) => cb()); }
  /** Polls only while `el` shows on the screen. Why: hidden views must not load the Tap. */
  watch(el: Element): void { this.timer.watch(el); }

  /**
   * Gets GET /api/codec once. When the Tap does not answer, the rack goes to its defaults and offline.
   *
   * Why: the timer calls this each 200 ms. `busy` stops a second poll while one is open.
   */
  async poll(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      this.a = await (await fetch(`${DAEMON}/api/codec`, { cache: 'no-store' })).json();
      this.online = true;
    } catch {
      if (this.online) { this.online = false; this.a = fresh(); this.shape = ''; this.emit(); }
      return;
    } finally { this.busy = false; }
    // The shape leaves out what moves all the time; the face draws the rack again only when the shape changes.
    const moving = new Set(['dbfs', 'kbps_now', 'packets', 'buffer_ms', 'net_jitter_ms', 'loss', 'lost', 'late', 'concealed']);
    const shape = JSON.stringify(this.a, (k, v) => (moving.has(k) ? undefined : v));
    if (shape !== this.shape) { this.shape = shape; this.emit(); }
    this.meters.forEach((cb) => cb());
  }

  /**
   * Sends a change of one link with POST /api/codec. A refused change (a bad address) shows on the module.
   *
   * Why: the Tap checks every field; the reply is the new state.
   */
  set(change: LinkChange): void {
    if (!this.online) return;
    delete this.refused[change.link];
    void fetch(`${DAEMON}/api/codec`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(change) })
      .then(async (r) => {
        const v = await r.json().catch(() => null);
        if (r.ok && v?.links) this.a = v;
        else this.refused[change.link] = String(v?.error ?? v?.refused ?? `refused (${r.status})`);
      })
      .catch(() => {})
      .finally(() => { this.shape = ''; this.emit(); void this.poll(); });
  }
}

/** The one CODEC state of the XTM. Why: all modules of the rack share one poll. */
export const codec = new CodecState();
