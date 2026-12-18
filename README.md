# M429 CODEC LINK

<!-- made:top -->
| Module | What it does | Live module | Archive document | Core code |
|---|---|---|---|---|
| **M429 Codec Link Module** | MP3, AAC, AC-3 AND OPUS OVER THE INTERNET | [#codec](https://xtm.wbsps.ca/#codec) | new module | [wbs-codec](https://github.com/WardBeckSystems/M429-Codec-Link.WBSps.ca/tree/main/rust/src) |
<!-- /made:top -->

MP3, AAC and Opus to and from one far address over the internet, for the Ward-Beck Audio Tap and the XTM
([XTM.WBSps.ca#123](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/123)).

On a broadcast job: a remote commentary position, a return feed to the studio, an IFB over the internet, or a stream
to a station's web player.

The XTM shows it under **MOIP → CODEC**: ten M429 modules, one for each link.

Each link has two sides:

- **SEND:** any 48 kHz flow (its first two channels; a mono flow goes to both) is coded and sent. It goes over RTP to
  one far address (unicast), or to a multicast group. It can also go over HTTP as a source on a streaming server.
- **RECEIVE:** RTP on a UDP port (unicast, or a multicast group that it joins), or an HTTP stream URL. The audio is
  decoded and goes through a jitter buffer. It is then written on the Tap's clock into the flow **`wbs-codec-rx-<n>`**
  (48 kHz, 2 channels), for the router.

## Front

<!-- made:front -->
<img src="docs/front.png" alt="The front of the M429 Codec Link Module" height="560">
<!-- /made:front -->

## In its bucket

<!-- made:bucket -->
<img src="docs/bucket.png" alt="The whole bucket: CODEC in the XTM" width="100%">
<!-- /made:bucket -->

## Its board

<!-- made:board -->
Hold the model number M429 for 0.6 s: the board opens.

<img src="docs/pcb.png" alt="The board: IN, GUIDE, CIRCUIT, SETTINGS, OUT" width="100%">
<!-- /made:board -->

## How to use

<!-- made:use -->
Open the XTM at [#codec](https://xtm.wbsps.ca/#codec). The [Ward-Beck Audio Tap](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap) must run on the same computer.

1. PICK the source at the top SEND screen.
2. TYPE the far address:port below, like 10.0.0.5:5004.
3. PICK the codec on the screen below it.
4. PUSH SEND. Its lamp turns green.
5. TYPE your port at the top RECEIVE screen.
6. PUSH RECEIVE. Its lamp turns green with audio.
7. WATCH LINK turn green at OUT.
<!-- /made:use -->

The steps are in [module.json](module.json). At the far end, the port at FROM is the port that you set at TO. Both ends
use the same codec. Start with OPUS: it needs no GStreamer. To receive only, do the RECEIVE steps alone. The received
sound is in the flow `wbs-codec-rx-<n>`, for the router. If the sound stops or SLIP counts up, pick more JITTER.

RTP and the HTTP send side have no encryption: the audio, and the password of an HTTP source, go in the clear.

## Controls

| Control | What it does |
|---|---|
| NAME (yellow) | The user's label, 8 characters. Click it to type. |
| SEND: INPUT | The flow that it sends; green while it sends. Click it for the list. |
| SEND: TO | The far end: `HOST:PORT` for RTP, or `HTTP://[SOURCE:PASSWORD@]HOST[:PORT]/MOUNT` for a streaming server (port 8000 by default). Click it to type. Host names and mount points are kept in small letters; set a password with capitals and small letters through the API. |
| SEND: FORMAT | Codec and kb/s (OPUS 32 … 256, MP3 / AAC / AC3 64 … 320). AC3 adds its DIALNORM, 1 … 31 (24 by default), shown as `DN24`. Click it for the list. |
| Lamp, SEND | The lamp is green while it sends and red on an error (the pointer gives it). |
| The bars | What it sends, and below them what it receives (the micro POD-22 bars). |
| RECEIVE: FROM | `PORT`, `GROUP:PORT` (multicast), or an `HTTP://…` stream URL. Click it to type. |
| RECEIVE: FORMAT | The codec it expects over RTP. HTTP shows AUTO, because the stream says what it is. |
| JITTER | The buffer in ms: in the receive FORMAT list, and on the pointer. |
| Lamp, RECEIVE | Green while audio comes, red on an error. |
| OUT | `LINK n`, green while audio comes. Under it, in red only when there are some: "n SLIP" and "x % LOSS". The pointer gives the packets, kb/s, lost, late, network jitter, buffer and concealed samples. |

If MP3, AAC or HTTP is on and GStreamer lacks a part, the module shows a NO GSTREAMER dot alarm with the part.

## Ins and outs

<!-- made:io -->
In: audio; out: audio.
<!-- /made:io -->

## API

<!-- made:api -->
The Tap answers on `http://localhost:8467`. The answers below are from a Tap with no settings, cut where "…" stands. Send a body with `curl -s localhost:8467/<route> -d '<body>'`.

**`GET /api/codec`**: every link's settings (no password) and counts; what GStreamer lacks.

```json
{
  "model": "M429",
  "links": [{ "name": "", "tx": { "…": "11 keys" }, "rx": { "…": "9 keys" }, "n": 1 }, "… 9 more"],
  "kbps": [32, 48, "… 7 more"],
  "gstreamer": { "launch": "/usr/bin/gst-launch-1.0", "missing": [] }
}
```

**`POST /api/codec`**. The answer is the new state, as `GET` gives it.

```jsonc
{"link":1,"name":"REMOTE 1"}
```
<!-- /made:api -->

| Method and path | Body | Answer |
|---|---|---|
| `GET /api/codec` | | `{model, links: [{n, name, tx: {on, src, codec, transport, kbps, host, port, mount, has_password, ttl, stats}, rx: {on, codec, transport, port, group, url, jitter_ms, flow, stats}}], kbps, gstreamer: {launch, missing}}`. `stats`: `{running, live, error, packets, kbps_now, lost, late, loss, net_jitter_ms, buffer_ms, slips, concealed, dbfs}`. The password is never given. |
| `POST /api/codec` | `{"link": n, "name"?, "tx"?: {…}, "rx"?: {…}}`, any of the fields above (`tx.password` too) | The new GET answer. A side whose settings changed starts again. A bad field gives 400 `{"error"}` and changes nothing. Saved in `codec.json` beside the Tap log. |

Codecs: `opus`, `mp3`, `aac`, `ac3`. `tx.dialnorm`: 1 … 31 (AC-3 only; 0 is refused). Transports: `rtp`, `http`. Bit rates: 32, 48, 64, 96, 128, 160, 192, 256, 320 kb/s.

## Hooks and handles

<!-- made:hooks -->
### DSP and engine

Crate [`wbs-codec`](https://github.com/WardBeckSystems/M429-Codec-Link.WBSps.ca/tree/main/rust/src)

| Public item | What it does |
|---|---|
| `enum Codec` | The codec of a link. |
| `fn name(self) -> &'static str` (`Codec`) | Gives the name in the API. |
| `fn parse(s: &str) -> Option<Codec>` (`Codec`) | Reads a name of the API. |
| `enum Transport` | How a link travels. |
| `fn name(self) -> &'static str` (`Transport`) | Gives the name in the API. |
| `fn parse(s: &str) -> Option<Transport>` (`Transport`) | Reads a name of the API. |
| `struct TxCfg` | The send settings of a link. |
| `struct RxCfg` | The receive settings of a link. |
| `struct LinkCfg` | The settings of one link. |
| `fn default_for(n: usize) -> LinkCfg` (`LinkCfg`) | Gives the default of link `n`: both sides off, Opus over RTP at 128 kb/s, port 5200 + 2 (n − 1), jitter 60 ms. |
| `fn rx_flow(n: usize) -> String` | Gives the flow id of link `n`'s receive side. |
| `fn plug()` | Registers the CODEC LINK plugin and starts the links that codec.json has on. |
| `const LINKS: usize = 10` | The number of links. |
| `fn status() -> Value` | Gives GET /api/codec. |

### Face

| Export | File | What it is |
|---|---|---|
| `const LINKS` | [web/codec.ts](web/codec.ts) | The number of links. |
| `const fresh` | [web/codec.ts](web/codec.ts) | Gives the bucket before the first reply, and when the Tap does not answer: every link at its default. |
| `const codec` | [web/codec.ts](web/codec.ts) | The one CODEC state of the XTM. |
| `toText(l)` | [web/index.ts](web/index.ts) | Gives the TO text of the send side, as the keyboard edits it. |
| `parseTo(text)` | [web/index.ts](web/index.ts) | Reads a TO text: HOST:PORT (RTP), or HTTP://[SOURCE:PASSWORD@]HOST[:PORT]/MOUNT (a streaming server source, port 8000 by default). |
| `fromText(l)` | [web/index.ts](web/index.ts) | Gives the FROM text of the receive side. |
| `parseFrom(text)` | [web/index.ts](web/index.ts) | Reads a FROM text: PORT, GROUP:PORT, or an HTTP(S) URL. |
| `class CodecView` | [web/index.ts](web/index.ts) | The view of the CODEC bucket: it draws the modules, moves the meters and handles the clicks. |

`data-*` handles (the code looks for them): `data-cdc`, `data-cdc-bars`, `data-cdc-fmt`, `data-cdc-from`, `data-cdc-name`, `data-cdc-receive`, `data-cdc-rxfmt`, `data-cdc-send`, `data-cdc-src`, `data-cdc-to`.

`data-*` marks (the face writes them; the XTM's shell or CSS reads them): `data-meter-ch`, `data-title`.
<!-- /made:hooks -->

## Build with it

<!-- made:build -->
The crate `wbs-codec` is a member of the workspace of the [Ward-Beck Audio Tap](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap), where this repo is `modules/Codec-Link.WBSps.ca`. It builds there, not alone. Another crate of the workspace uses it with:

```toml
[dependencies]
wbs-codec = { path = "../../Codec-Link.WBSps.ca/rust" }
```

The example [rust/examples/use_it.rs](rust/examples/use_it.rs):

```rust
//! Makes the settings of an M429 link in code: MP3 at 192 kb/s to a far codec. It sends nothing.

use wbs_codec::{rx_flow, Codec, LinkCfg, TxCfg};

fn main() {
    let first = LinkCfg::default_for(1); // both sides off, Opus over RTP
    let link = LinkCfg {
        name: "REMOTE".into(),
        tx: TxCfg { codec: Codec::Mp3, kbps: 192, host: "codec.example".into(), ..first.tx.clone() },
        ..first
    };
    println!("{} sends {} to {}:{}", link.name, link.tx.codec.name(), link.tx.host, link.tx.port);
    println!("its receive side writes the flow {}", rx_flow(1));
    assert_eq!((link.tx.port, rx_flow(1).as_str()), (5200, "wbs-codec-rx-1"));
}
```

Build and test:

```sh
git clone --recurse-submodules https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap && cd Ward-Beck-Audio-Tap
cargo test -p wbs-codec
cargo run -p wbs-codec --example use_it

# the face, in the XTM
git clone --recurse-submodules https://github.com/WardBeckSystems/XTM.WBSps.ca && cd XTM.WBSps.ca
npm install && npx vite
```
<!-- /made:build -->

## Reuse it

<!-- made:reuse -->
- **As a Tap plugin**: `wbs-codec` plugs into the Audio Tap. Put it in the dependencies of `host/`; the host finds its `plug()`. Leave it out, and the Tap runs without it.
- **As a face**: the XTM mounts this repo as `Codec-Link.WBSps.ca/`. The face imports the parts that it shares (the module shell, the dot screens) from the `src/` of the XTM, so it runs inside the XTM or a page with that folder.
- **Licence**: Apache 2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). Keep the notices. Ward-Beck Systems is a trademark; the licence does not cover the name.
<!-- /made:reuse -->

- **As a link, with no code:** send `POST /api/codec` to the Tap. The received audio is an ordinary flow, so each module
  that takes a flow can use it.
- **In Rust:** the crate `wbs-codec` is a plugin of the Audio Tap and builds in its workspace. `plug()` registers it and
  starts the links that `codec.json` has on; `status()` gives the same answer as `GET /api/codec`. The settings types
  (`LinkCfg`, `TxCfg`, `RxCfg`, `Codec`, `Transport`) are public. The codecs, the RTP code and the jitter buffer are private
  to the crate. [rust/examples/use_it.rs](rust/examples/use_it.rs) makes the settings of a link.

## Test

<!-- made:test -->
The tests and the procedure by hand: [TEST.md](TEST.md). From the XTM's folder:

```sh
node tools/module-test.mjs Codec-Link.WBSps.ca
```
<!-- /made:test -->

See [TEST.md](TEST.md).

## Decisions (XTM.WBSps.ca#123)

These were taken 2026-12-13 (2026|59) so the work could finish. Say so in the issue to overturn any of them.

| Question | Decision | Why |
|---|---|---|
| Model number and repo | **M429 Codec Link Module**, `Codec-Link.WBSps.ca` | The user's numbering (2026-12-13). M429 is a free number in the M42x range of the catalogue. |
| Opus | In the Tap itself (libopus, crate `opus-codec`): 20 ms stereo frames, in-band FEC, PLC | It needs no GStreamer, so an Opus link runs on every Tap. FEC and PLC rebuild a lost frame. It is the same codec as WEB RTC. |
| MP3 and AAC | Through a `gst-launch-1.0` child that only codes (PCM in, RTP or the stream out, and back) | The Tap has no MP3 or AAC encoder of its own. A child process, as in the Tap's GStreamer streamer, links nothing. The network, the loss counts and the repeats stay in the Tap, so every codec is counted the same way. |
| A lost MP3 / AAC packet | Replaced by a repeat of the last packet, with the lost sequence number and time (up to 8 in a row) | MP3 and AAC decoders conceal nothing on a stream. Without the repeat, each loss would shorten the audio and drain the jitter buffer (a click, then a stall). A longer gap is an outage: the buffer empties and starts again, and the face shows a slip. |
| RTP payloads | MP3: RFC 2250 (static type 14, one 24 ms frame per packet). AAC-LC: RFC 3640 mpeg4-generic AAC-hbr, type 97, config 1190 (48 kHz stereo). Opus: RFC 7587, type 96. AC-3: RFC 4184, type 98, one 32 ms frame per packet. | These are the common formats of codec-to-codec links. Type 14 needs no SDP. One MP3 frame per packet keeps the delay down, and one loss costs 24 ms, not 72. |
| HTTP send | A source with HTTP PUT and Basic authorization (user `source`), the protocol of the common open-source streaming servers. MP3, ADTS AAC, or Ogg Opus. | A station's web player listens to a streaming server, not to RTP. |
| Jitter buffer | 60 ms above one frame by default, 20 … 2000 ms for each link (JITTER) | The test result below is at 60 ms. A poor path needs more. |
| Ports | Link n sends to and listens on 5200 + 2 (n − 1) by default (5200 … 5218) | These are clear of AES67's 5004, and each link has its own. |
| Ten links | One bucket of ten M429 | The house rule: every bucket is ten modules wide. |

## GStreamer (for MP3, AAC and HTTP)

The Tap uses the `gst-launch-1.0` that its GStreamer streamer found. Otherwise it uses `WBS_GST_LAUNCH`, or the PATH.
The parts it needs:

- MP3: `lamemp3enc`, plus `mpg123audiodec` or `avdec_mp3`.
- AAC: `avenc_aac`, `voaacenc` or `fdkaacenc`, plus `avdec_aac` or `fdkaacdec`.
- AC-3: `avenc_ac3`, plus `avdec_ac3` or `a52dec`; `rtpac3pay` and `rtpac3depay`.
- RTP: `rtpstreampay` / `rtpstreamdepay`, `rtpmpapay` / `rtpmpadepay`, `rtpmp4gpay` / `rtpmp4gdepay`.
- HTTP: `decodebin`, plus `oggmux` / `opusenc` for Ogg Opus.

On Debian or Ubuntu, these are the packages `gstreamer1.0-plugins-good`, `gstreamer1.0-plugins-ugly` and
`gstreamer1.0-libav`. On Windows and macOS, use the official GStreamer installer, with its complete set of plugins.

`GET /api/codec` → `gstreamer.missing` lists what is missing.

## Install in the Tap and the XTM

This repository is a submodule of the Tap at `modules/Codec-Link.WBSps.ca` and of the XTM at `Codec-Link.WBSps.ca`.

- Tap: `Cargo.toml` member `modules/Codec-Link.WBSps.ca/rust` and
  `wbs-codec = { path = "modules/Codec-Link.WBSps.ca/rust" }`; `host/Cargo.toml` `wbs-codec.workspace = true`.
  The host's build.rs plugs it in.
- XTM: the view loads `Codec-Link.WBSps.ca/web/index.ts` when the folder is there (`import.meta.glob`). Without it,
  the XTM has no CODEC key.

## Files

| File | Its one job |
|---|---|
| `rust/src/lib.rs` | The API, the checks of each field, the ten links |
| `rust/src/link.rs` | The engine: the send and receive cores, their threads, the flow |
| `rust/src/rtp.rs` | The RTP header, the RFC 4571 framing to the child, the tracker (loss, jitter, repeats) |
| `rust/src/opus.rs` | Opus in the Tap: the packets, the decode with FEC and PLC |
| `rust/src/gst.rs` | The GStreamer child: the pipelines, the parts found |
| `rust/src/net.rs` | UDP send and receive, the HTTP source and the HTTP stream reader |
| `rust/src/fifo.rs` | The jitter buffer |
| `rust/src/store.rs` | codec.json |
| `rust/src/loopback_tests.rs` | The issue's "done when", on this machine |
| `rust/examples/use_it.rs` | The smallest program that uses the settings types |
| `web/index.ts` | The face: ten M429 modules |
| `web/codec.ts` | The state: the poll of /api/codec and the POSTs |
| `web/codec.css` | The face's layout |

## AC-3 and dialnorm (ATSC)

AC-3 (ATSC A/52) carries **dialnorm** in every frame: how far the content's loudness is below full scale, 1 … 31
(A/52 section 5.4.2.8). ATSC A/53 Part 5 requires it to equal the loudness of what is sent; ATSC A/85 says how.

| What A/85:2026-07 says | What this module does |
|---|---|
| Without other agreement, the Target Loudness is −24 LKFS (section 6) | DIALNORM 24 by default |
| Fixed dialnorm: one value, all content brought to it (section 7.3) | DIALNORM FIXED: the number set by hand stays |
| Preset dialnorm: a few values loaded ahead, switched by automation for content of known loudness (section 7.4) | DIALNORM PRESET A … D (24, 27, 21, 31 at first): the automation switches them with POST `{"link": n, "tx": {"preset": "B"}}`, or a LOGIC block. DIALNORM n then sets the preset in use. Each switch starts the encoder again: a short gap (7.4.2) |
| Agile dialnorm: it follows the content's measured loudness (section 7.5) | DIALNORM AGILE: it follows the M437's PROGRAMME loudness of the input (dialogue-gated, `/api/programme?flow=`), once 30 s are counted and only when out of ±2 dB, at most once each 30 s. Each change starts the encoder again: a short gap |
| Gain after the content was measured moves dialnorm by the same dB (section 7.3.5) | Set DIALNORM to what leaves the Tap, not what came in |
| 0 is reserved; a decoder reads it as 31 (A/52 5.4.2.8) | 0 is refused |

The M437 Loudness measures the content the A/85 way and lights AGREE when the dialnorm this link sends is within ±2 dB
(Loudness.WBSps.ca, "PROGRAMME loudness and dialnorm"). The FORMAT screen reads `AC3 192 DN24`, `PB27` on PRESET B, or `AG27`
in AGILE (the dialnorm in the stream now).

Papers: [ATSC A/85](https://www.atsc.org/atsc-documents/a85-techniques-for-establishing-and-maintaining-audio-loudness-for-digital-television/)
(A/85:2026-07 and its Annex M quick reference), [ATSC A/52:2018](https://www.atsc.org/wp-content/uploads/2015/03/A52-2018.pdf).

## Licence

Apache License 2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)).
