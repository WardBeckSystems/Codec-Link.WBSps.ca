/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * The face of the CODEC rack (MOIP → CODEC): ten M429 Codec Link modules, one for each link of the Tap.
 *
 * Why: the user asked for it (XTM.WBSps.ca#123, the DSP audit of 2026-12-13; the model number M429 and the repo name
 * Codec-Link.WBSps.ca are the user's, 2026-12-13): MP3 / AAC / Opus to and from one far address over the internet,
 * for a remote commentary position, a return feed, an IFB over the internet or a station's web stream. This file
 * draws the modules and sends the clicks; codec.ts holds the state.
 *
 * One M429 (top to bottom):
 * - NAME: yellow, the user's label (8 characters). Click it to type.
 * - SEND: INPUT (the flow it sends; click for the list), TO (the far end: HOST:PORT for RTP, or
 *   HTTP://HOST:PORT/MOUNT for a streaming server; click to type), FORMAT (codec and kb/s; click for the list), the
 *   lamp (green while it sends, red on an error) and the SEND key.
 * - RECEIVE: FROM (PORT, GROUP:PORT, or an HTTP stream URL; click to type), FORMAT (the codec it expects; HTTP finds
 *   it by itself; its list also sets JITTER, the buffer in ms, which the pointer shows), the lamp and the RECEIVE key; the bars (the pair it
 *   sends, then the pair it receives), and OUT: the
 *   flow `wbs-codec-rx-<n>` for the router, green while audio comes, with "<n> SLIP" and the loss in red only when
 *   there are some.
 * - The model number M429 top right; the brand top left by theme.
 *
 * MP3 and AAC, and HTTP, need GStreamer on the Tap's machine; without it such a module shows a dot alarm.
 */

import { registerApiHover, type ApiTarget } from '../../src/app/api-hover';
import { dotName, twoLines, setDotAlarm } from '../../src/views/xtm/lib/dot-name';
import { openDotMenu, dotMenuOpenFrom, closeDotMenu, type DotChoice } from '../../src/views/xtm/lib/dot-select';
import { openDotKeyboard } from '../../src/views/xtm/lib/dot-keyboard';
import { racks } from '../../src/audio/engine/racks';
import { Pod22Rack8 } from '../../src/meters/pod22';
import { codec, type Link, type LinkChange, type CodecName } from './codec';
import './codec.css';

/** Escapes text for HTML. Why: addresses and flow names go into innerHTML. */
const esc = (v: unknown): string =>
  String(v ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]!));
/** The width of each dot-matrix screen, in characters. Why: all screens on the module have the same width. */
const COLS = 8;
/** The model number top right. Why: the user's number for the Codec Link Module (2026-12-13). */
const MODEL = 'M429';
/** The jitter buffer steps offered, ms. Why: a LAN needs 20, a good internet path 60, a poor one 200 or more. */
const JITTERS = [20, 40, 60, 80, 120, 200, 500, 1000];

/** Gives a value on one row, or two when it is longer than one row of 8. Why: addresses are often longer. */
const two = (text: string, colour: 'yellow' | 'green' | 'red'): string =>
  `<span class="cdc-two">${twoLines(text, COLS).filter((t, i) => i === 0 || t).map((t) => dotName(t || ' ', COLS, '', colour)).join('')}</span>`;

/**
 * Gives the four bar slots of a link: the pair it sends, then the pair it receives. Why: one meter for the module
 * (the micro POD-22 bars in pairs), so the module fits the rack's height.
 */
const bars = (n: number): string =>
  `<div class="rc-tx-bars cdc-bars" data-cdc-bars="${n}">${[0, 2].map((c) => `<span class="rc-tx-pair" title="${c ? 'RECEIVE' : 'SEND'}"><div class="rc-tx-bar" data-meter-ch="${c}"></div><div class="rc-tx-bar" data-meter-ch="${c + 1}"></div></span>`).join('')}</div>`;

/** Gives the TO text of the send side, as the keyboard edits it. Why: one screen sets RTP or HTTP and the address. */
export function toText(l: Link): string {
  const t = l.tx;
  if (!t.host) return '';
  return t.transport === 'http' ? `HTTP://${t.host}:${t.port}${t.mount}` : `${t.host}:${t.port}`;
}

/**
 * Reads a TO text: HOST:PORT (RTP), or HTTP://[SOURCE:PASSWORD@]HOST[:PORT]/MOUNT (a streaming server source, port
 * 8000 by default). Gives the send fields, or null when it is neither.
 *
 * Why: the keyboard types capitals; host names and mount points are kept in small letters (the API takes any).
 */
export function parseTo(text: string): LinkChange['tx'] | null {
  const s = text.trim();
  const h = /^HTTP:\/\/(?:[^:@/\s]*:([^@/\s]*)@)?([^:/\s]+)(?::(\d{1,5}))?(\/\S*)?$/i.exec(s);
  if (h) {
    const tx: NonNullable<LinkChange['tx']> = { transport: 'http', host: h[2]!.toLowerCase(), port: +(h[3] ?? 8000), mount: (h[4] ?? '/live').toLowerCase() };
    if (h[1] !== undefined) tx.password = h[1];
    return tx.port! > 0 && tx.port! < 65536 ? tx : null;
  }
  const r = /^([^:/\s]+):(\d{1,5})$/.exec(s);
  return r && +r[2]! > 0 && +r[2]! < 65536 ? { transport: 'rtp', host: r[1]!.toLowerCase(), port: +r[2]! } : null;
}

/** Gives the FROM text of the receive side. Why: one screen sets the port, a group, or an HTTP URL. */
export function fromText(l: Link): string {
  const r = l.rx;
  if (r.transport === 'http') return r.url.toUpperCase();
  return r.group ? `${r.group}:${r.port}` : String(r.port);
}

/** Reads a FROM text: PORT, GROUP:PORT, or an HTTP(S) URL. Gives the receive fields, or null. */
export function parseFrom(text: string): LinkChange['rx'] | null {
  const s = text.trim();
  if (/^HTTPS?:\/\/\S+$/i.test(s)) return { transport: 'http', url: s.replace(/^HTTPS?:\/\/[^/]+/i, (m) => m.toLowerCase()).replace(/(\/[^?]*)/, (m) => m.toLowerCase()) };
  const g = /^(?:(\d{1,3}(?:\.\d{1,3}){3}):)?(\d{4,5})$/.exec(s);
  return g && +g[2]! >= 1024 && +g[2]! < 65536 ? { transport: 'rtp', group: g[1] ?? '', port: +g[2]! } : null;
}

/** Gives the lamp class and its tip of one side. Why: lit = live, red = an error, dark = off. */
function lamp(on: boolean, live: boolean, error: string, what: string): [string, string] {
  if (!on) return ['', `${what}: off`];
  if (live) return ['lit', `${what}: live`];
  return error ? ['bad', `${what}: ${error}`] : ['', `${what}: waiting`];
}

/** Tells if a side needs GStreamer: MP3, AAC, or HTTP. Why: only those show the NO GSTREAMER alarm. */
const needsGst = (c: CodecName, t: string): boolean => c !== 'opus' || t === 'http';

/**
 * Gives the HTML of one M429 module.
 *
 * Why: the face draws the rack again from the state at each change. Without a Tap, the module is idle (NO TAP).
 */
function linkHtml(l: Link): string {
  const on = codec.online;
  const idle = on ? '' : ' ir-idle';
  const t = l.tx, r = l.rx, ts = t.stats, rs = r.stats;
  const inName = !on ? 'NO TAP' : t.src ? (racks.flows.find((f) => f.id === t.src)?.label || t.src) : 'NO INPUT';
  const to = toText(l) || 'NOT SET';
  const fmt = `${t.codec.toUpperCase()} ${t.kbps}${t.codec === 'ac3' ? ` ${t.dialmode === 'agile' ? 'AG' : t.preset ? `P${t.preset}` : 'DN'}${t.stats.dialnorm_now ?? (t.preset ? t.presets?.['ABCD'.indexOf(t.preset)] : t.dialnorm)}` : ''}`;
  const [txLamp, txTip] = lamp(t.on, ts.live, codec.refused[l.n] || ts.error, 'SEND');
  const [rxLamp, rxTip] = lamp(r.on, rs.live, rs.error, 'RECEIVE');
  const rxFmt = r.transport === 'http' ? 'AUTO' : r.codec.toUpperCase();
  const lossPct = Math.round(rs.loss * 1000) / 10;
  const extra = [rs.slips > 0 ? `${rs.slips} SLIP` : '', r.on && lossPct > 0 ? `${lossPct}% LOSS` : ''].filter(Boolean);
  const gstMissing = codec.a.gstreamer.missing.length > 0 && ((t.on && needsGst(t.codec, t.transport)) || (r.on && needsGst(r.codec, r.transport)));
  const rxTitle = `${r.flow}: the MXL flow it writes, for the router. ${rs.packets} packets, ${rs.kbps_now} kb/s, ${rs.lost} lost, ${rs.late} late, network jitter ${rs.net_jitter_ms} ms, buffer ${rs.buffer_ms} ms${rs.concealed ? `, ${rs.concealed} samples concealed` : ''}`;
  return `<section class="wbs-mod ir-mod cdc-mod" data-cdc="${l.n}" aria-label="M429 Codec Link ${l.n}">
    <div class="wbs-mod-top"><span>WBS</span><i class="wbs-screw"></i><span>${MODEL}</span></div>
    <div class="wbs-mod-grp${idle}" data-title="NAME">
      <span class="cdc-screen" data-cdc-name role="button" tabindex="0" title="${esc(`${l.name || 'no label'}: click to type a label`)}">${dotName(l.name || ' ', COLS, '', 'yellow')}</span>
    </div>
    <div class="wbs-mod-grp${idle}" data-title="SEND">
      <span class="cdc-screen" data-cdc-src role="button" tabindex="0" title="${esc(t.src ? `${t.src}: click to pick the flow to send` : 'Pick the flow to send')}">${dotName(inName, COLS, '', ts.live ? 'green' : 'red')}</span>
      <span class="cdc-screen" data-cdc-to role="button" tabindex="0" title="${esc(`TO ${to}: HOST:PORT (RTP) or HTTP://HOST:PORT/MOUNT (a streaming server); click to type`)}">${two(to, ts.live ? 'green' : 'red')}</span>
      <span class="cdc-screen" data-cdc-fmt role="button" tabindex="0" title="${esc(`${fmt} kb/s over ${t.transport.toUpperCase()}: click to pick`)}">${dotName(fmt, COLS, '', 'red')}</span>
      <div class="cdc-row"><i class="cdc-lamp ${txLamp}" title="${esc(`${txTip}${ts.live ? `, ${ts.kbps_now} kb/s` : ''}`)}"></i>
        <button type="button" class="wbs-key${t.on ? ' active' : ''}" data-cdc-send aria-pressed="${t.on}" title="${esc(t.on ? 'Sending: press to stop' : 'Send the input to the far end')}">SEND</button></div>
    </div>
    <div class="wbs-mod-grp${idle}" data-title="RECEIVE">
      <span class="cdc-screen" data-cdc-from role="button" tabindex="0" title="${esc(`FROM ${fromText(l)}: PORT, GROUP:PORT, or an HTTP stream URL; click to type`)}">${two(fromText(l), rs.live ? 'green' : 'red')}</span>
      <span class="cdc-screen" data-cdc-rxfmt role="button" tabindex="0" title="${esc(`${r.transport === 'http' ? 'HTTP: the codec is found by itself' : `${rxFmt}: the codec it expects`}; JITTER ${r.jitter_ms} ms (the buffer against the network's jitter, above one frame: more is safer and later). Click to pick either`)}">${dotName(rxFmt, COLS, '', 'red')}</span>
      <div class="cdc-row"><i class="cdc-lamp ${rxLamp}" title="${esc(rxTip)}"></i>
        <button type="button" class="wbs-key${r.on ? ' active' : ''}" data-cdc-receive aria-pressed="${r.on}" title="${esc(r.on ? 'Receiving: press to stop' : 'Receive from the far end')}">RECEIVE</button></div>
    </div>
    <div class="wbs-mod-grp cdc-meter${idle}">${bars(l.n)}</div>
    <div class="wbs-mod-grp${idle}" data-title="OUT" title="${esc(rxTitle)}">${dotName(`LINK ${l.n}`, COLS, '', rs.live ? 'green' : 'red')}${extra.map((x) => `<span class="cdc-extra">${dotName(x, COLS, '', 'red')}</span>`).join('')}</div>
    ${gstMissing ? '<div class="wbs-mod-grp cdc-alarm"></div>' : ''}
    <div class="wbs-mod-does">CODEC LINK</div>
  </section>`;
}

/**
 * The view of the CODEC rack: it draws the modules, moves the meters and handles the clicks.
 *
 * Why: the XTM shows this view under MOIP → CODEC.
 */
export class CodecView {
  private meters = new Map<string, Pod22Rack8>();

  constructor(private el: HTMLElement) {}

  /** Connects the view to the state, starts the polls while the view shows and draws the rack. */
  build(): this {
    codec.onChange(() => this.render());
    codec.onLevels(() => this.levels());
    codec.watch(this.el);
    racks.watch(this.el); // The INPUT list needs the MXL flows.
    this.render();
    this.el.addEventListener('click', (e) => this.click(e));
    this.el.addEventListener('keydown', (e) => { if ((e.key === 'Enter' || e.key === ' ') && (e.target as HTMLElement).matches('[role="button"]')) this.click(e); });
    registerApiHover((el) => this.apiOf(el));
    return this;
  }

  /** Draws all modules again. It does nothing while a dot menu or keyboard is open. Why: it would close them. */
  private render(): void {
    if (document.querySelector('.dm-menu, .dm-kbd')) return;
    this.el.innerHTML = `<div class="wbs-bay ir-bay cdc-bay">${codec.a.links.map(linkHtml).join('')}</div>`;
    this.meters = new Map([...this.el.querySelectorAll<HTMLElement>('[data-cdc-bars]')].map((h) => [h.dataset.cdcBars!, new Pod22Rack8(h, 8, true)]));
    this.el.querySelectorAll('.cdc-alarm').forEach((a) => setDotAlarm(a, `NO GSTREAMER: ${codec.a.gstreamer.missing.join(', ')}`, COLS));
    this.levels();
  }

  /** Moves the meters to the levels of the last poll. Why: a side that is not live shows no level (−120). */
  private levels(): void {
    const side = (on: boolean, db: number[]) => [0, 1].map((c) => (on ? db[c] ?? -120 : -120));
    for (const l of codec.a.links) {
      const tx = l.tx.stats, rx = l.rx.stats;
      const db = [...side(tx.live, tx.dbfs), ...side(rx.live, rx.dbfs)];
      this.meters.get(String(l.n))?.render(tx.live || rx.live ? { peak: db, rms: db } : null);
    }
  }

  /** Opens a dot menu from `anchor`, or closes it when it is open from there. Why: every screen list works alike. */
  private menu(e: Event, anchor: HTMLElement, choices: DotChoice[], now: string, pick: (v: string) => void, label: string): void {
    e.preventDefault();
    if (dotMenuOpenFrom(anchor)) { closeDotMenu(); return; }
    openDotMenu(anchor, choices, now, pick, undefined, label);
  }

  /** Handles a click (or Enter / Space) on a module. Why: one listener serves all modules, after each drawing. */
  private click(e: Event): void {
    const t = e.target as HTMLElement;
    const m = t.closest<HTMLElement>('[data-cdc]');
    if (!codec.online || !m) return;
    const n = +m.dataset.cdc!, l = codec.a.links[n - 1]!;
    const at = (sel: string) => t.closest<HTMLElement>(sel);
    if (at('[data-cdc-send]')) { codec.set({ link: n, tx: { on: !l.tx.on } }); return; }
    if (at('[data-cdc-receive]')) { codec.set({ link: n, rx: { on: !l.rx.on } }); return; }
    if (at('[data-cdc-name]')) { openDotKeyboard({ title: `M429 LINK ${n} NAME`, value: l.name, max: 8, done: (v) => codec.set({ link: n, name: v }) }); return; }
    if (at('[data-cdc-to]')) {
      openDotKeyboard({ title: `LINK ${n} TO: HOST:PORT OR HTTP://HOST:PORT/MOUNT`, value: toText(l).toUpperCase(), max: 64, done: (v) => {
        const tx = parseTo(v);
        if (tx) codec.set({ link: n, tx }); else { codec.refused[n] = `TO: ${v} is not HOST:PORT or HTTP://HOST:PORT/MOUNT`; this.render(); }
      } });
      return;
    }
    if (at('[data-cdc-from]')) {
      openDotKeyboard({ title: `LINK ${n} FROM: PORT, GROUP:PORT OR HTTP://…`, value: fromText(l), max: 96, done: (v) => {
        const rx = parseFrom(v);
        if (rx) codec.set({ link: n, rx });
      } });
      return;
    }
    const src = at('[data-cdc-src]');
    if (src) {
      // No CODEC LINK flows in the list: a link's own receive sent back out makes a loop.
      const choices: DotChoice[] = [{ value: '', label: 'NO INPUT' }, ...racks.flows
        .filter((f) => !f.id.startsWith('wbs-codec-rx') && f.rate === 48000)
        .map((f) => ({ value: f.id, label: `${f.label || f.id}${f.channels ? ` (${f.channels})` : ''}`, title: f.id }))];
      this.menu(e, src, choices, l.tx.src, (v) => codec.set({ link: n, tx: { src: v } }), `LINK ${n} input`);
      return;
    }
    const fmt = at('[data-cdc-fmt]');
    if (fmt) {
      const choices: DotChoice[] = (['opus', 'mp3', 'aac', 'ac3'] as const).flatMap((c) => codec.a.kbps
        .filter((k) => (c === 'opus' ? k <= 256 : k >= 64))
        .map((k) => ({ value: `${c} ${k}`, label: `${c.toUpperCase()} ${k}`, title: `${c.toUpperCase()} at ${k} kb/s` })));
      // AC-3: then its dialnorm, 1–31 (ATSC A/52 5.4.2.8); it must equal the loudness of what is sent (A/53, A/85 7.3)
      // FIXED keeps the number; AGILE (A/85 7.5) starts from it and follows the M437 PROGRAMME loudness of the input
      const dn: DotChoice[] = l.tx.codec === 'ac3' ? [
        { value: 'mode fixed', label: 'DIALNORM FIXED', title: 'FIXED (A/85 7.3): the dialnorm set here' },
        { value: 'mode agile', label: 'DIALNORM AGILE', title: 'AGILE (A/85 7.5): it follows the PROGRAMME loudness of the input, when out of ±2 dB' },
        // PRESET (A/85 7.4): four dialnorms loaded ahead; automation (or a LOGIC block) switches them; DIALNORM n then sets the one in use
        ...(['A', 'B', 'C', 'D'] as const).map((p, i) => ({
          value: `preset ${p}`, label: `PRESET ${p} ${l.tx.presets?.[i] ?? ''}`.trim(), title: `PRESET ${p} (A/85 7.4): dialnorm ${l.tx.presets?.[i] ?? '?'}; DIALNORM n then sets it` })),
        ...Array.from({ length: 31 }, (_, i) => 31 - i).map((d) => ({
          value: `dn ${d}`, label: `DIALNORM ${d}`, title: `dialnorm ${d}: the content is at −${d} LKFS${d === 24 ? ' (A/85 target)' : ''}` }))] : [];
      this.menu(e, fmt, [...choices, ...dn], `${l.tx.codec} ${l.tx.kbps}`, (v) => {
        const [c, k] = v.split(' ');
        codec.set({ link: n, tx: c === 'dn' ? { dialnorm: +k! } : c === 'mode' ? { dialmode: k as 'fixed' | 'agile' } : c === 'preset' ? { preset: k as 'A' } : { codec: c as CodecName, kbps: +k! } });
      }, `LINK ${n} format`);
      return;
    }
    const rxFmt = at('[data-cdc-rxfmt]');
    if (rxFmt) {
      // One list: the codec it expects (RTP only; HTTP finds it by itself), then the JITTER steps.
      const codecs: DotChoice[] = l.rx.transport === 'rtp' ? (['opus', 'mp3', 'aac', 'ac3'] as const).map((c) => ({ value: c, label: c.toUpperCase() })) : [];
      const jitters: DotChoice[] = JITTERS.map((j) => ({ value: `j${j}`, label: `JITTER ${j} MS`, title: `The jitter buffer: ${j} ms above one frame` }));
      this.menu(e, rxFmt, [...codecs, ...jitters], l.rx.transport === 'rtp' ? l.rx.codec : `j${l.rx.jitter_ms}`, (v) =>
        codec.set({ link: n, rx: v.startsWith('j') ? { jitter_ms: +v.slice(1) } : { codec: v as CodecName } }), `LINK ${n} receive format`);
    }
  }

  /** Gives the API call of the control under the pointer (null: not one of this rack). Why: the API hover. */
  private apiOf(el: Element): ApiTarget | null {
    if (!this.el.contains(el)) return null;
    const h = el as HTMLElement, m = h.closest<HTMLElement>('[data-cdc]');
    if (!m) return null;
    const n = +m.dataset.cdc!, l = codec.a.links[n - 1]!, i = n - 1;
    const module = `M429 CODEC LINK ${n}`, does = 'MP3 / AAC / Opus to and from one far address';
    const post = (control: string, value: string, range: string, body: Record<string, unknown>, read: string): ApiTarget =>
      ({ module, does, control, value, range, method: 'POST', path: '/api/codec', body: { link: n, ...body }, read: `/api/codec → .links[${i}].${read}` });
    const d = h.dataset ?? {};
    if (d.cdcSend !== undefined) return post('SEND', String(l.tx.on), 'true | false', { tx: { on: !l.tx.on } }, 'tx.on');
    if (d.cdcReceive !== undefined) return post('RECEIVE', String(l.rx.on), 'true | false', { rx: { on: !l.rx.on } }, 'rx.on');
    if (d.cdcName !== undefined) return post('NAME', l.name, 'up to 8 characters', { name: l.name }, 'name');
    if (d.cdcSrc !== undefined) return post('INPUT', l.tx.src || 'nothing', 'a 48 kHz flow id', { tx: { src: l.tx.src || '<flow id>' } }, 'tx.src');
    if (d.cdcTo !== undefined) return post('TO', toText(l) || 'nothing', 'rtp: host, port · http: host, port, mount, password', { tx: { transport: l.tx.transport, host: l.tx.host || '<far end>', port: l.tx.port } }, 'tx.host');
    if (d.cdcFmt !== undefined) return post('FORMAT', `${l.tx.codec} ${l.tx.kbps}`, `opus | mp3 | aac | ac3; ${codec.a.kbps.join(', ')} kb/s; dialnorm 1 … 31, fixed | preset A … D | agile`, { tx: { codec: l.tx.codec, kbps: l.tx.kbps, dialnorm: l.tx.dialnorm, dialmode: l.tx.dialmode, preset: l.tx.preset ?? null } }, 'tx.codec');
    if (d.cdcFrom !== undefined) return post('FROM', fromText(l), 'rtp: port 1024 … 65535, group · http: url', { rx: { transport: l.rx.transport, port: l.rx.port } }, 'rx.port');
    if (d.cdcRxfmt !== undefined) return post('RECEIVE FORMAT, JITTER', `${l.rx.codec}, ${l.rx.jitter_ms} ms`, 'opus | mp3 | aac | ac3; 20 … 2000 ms', { rx: { codec: l.rx.codec, jitter_ms: l.rx.jitter_ms } }, 'rx.codec');
    return null;
  }
}
