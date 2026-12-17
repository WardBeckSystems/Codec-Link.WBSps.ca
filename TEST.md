# Test: M429 CODEC LINK

## Automated test

Run this command in the XTM ([XTM.WBSps.ca](https://github.com/WardBeckSystems/XTM.WBSps.ca)):

```sh
node tools/module-test.mjs Codec-Link.WBSps.ca
```

The command uses [test/module-test.json](test/module-test.json). It checks these items:

| Check | What it checks |
|---|---|
| `cargo test -p wbs-codec` | The unit tests and the loopback tests below. |
| The XTM, headless, on MOIP → CODEC | 10 M429 modules, each with SEND and RECEIVE |
| `GET /api/codec` (only when the Tap answers) | The keys `model`, `links`, `kbps`, `gstreamer` |

Unit tests:
- RTP: packets round-trip, and padding and the extension are skipped. The RFC 4571 framing survives a cut at any byte.
- The tracker: a lost packet is counted and repeated with its own number and time. Opus counts loss but gets no
  repeat. A late packet is dropped, and the numbers wrap. A long outage is not filled.
- Opus: frames round-trip, and a lost frame is concealed (FEC and PLC).
- The jitter buffer: jittered frames pass, a fixed frame does not grow with a burst, and empty and full each count one.
- The pipelines, base64, the source request, an HTTP source streaming to a server on this machine, the field
  checks, and a status that never gives the password.

The loopback tests (the issue's "done when"):
- Each codec sends at 128 kb/s, in real time, a log sweep from 100 Hz to 10 kHz with a burst at 1.5 s. It goes over
  real UDP on this machine, through the receive core and the 60 ms jitter buffer.
- From 3 s on, 2 % of the packets are lost.
- Each test checks: the delay of the burst is less than 250 ms; the buffer never runs empty (no stall); and the sweep
  still plays at the end.
- An HTTP test: an MP3 stream from a stream server on this machine decodes 2 s of the sweep.
- Without GStreamer, the MP3, AAC and HTTP tests say so and pass. Opus needs nothing.

Run the delay tests at normal priority, one at a time, so the timing is fair:

```sh
cargo test -p wbs-codec --no-run   # then run the test binary that it names:
target/debug/deps/wbs_codec-<hash> --nocapture --test-threads=1 loopback
```

## Test by hand

You need a Tap with this plugin, GStreamer for MP3 and AAC, and a second machine or a far codec.

1. Open MOIP → CODEC. Make sure that ten M429 modules show.
2. Link 1: set INPUT to a tone flow, TO to `<the other machine>:5200`, FORMAT to `OPUS 128`, and press SEND. The lamp
   goes green and the upper bars move.
3. On the other machine's Tap, set link 1 FROM to `5200` and FORMAT to OPUS, and press RECEIVE. OUT shows `LINK 1` in
   green, the lower bars move, and the router lists `wbs-codec-rx-1`.
4. Do the same with MP3 128 and AAC 128.
5. Add 2 % loss on the path (on Linux, with root: `tc qdisc add dev <if> root netem loss 2%`). The tone plays with no
   stall. LOSS shows about 2 %, and SLIP stays absent.
6. HTTP: set TO to `HTTP://SOURCE:<password>@<server>:8000/LIVE.MP3` with MP3 128. Make sure that the stream plays in a
   web player. On a second link, set FROM to the stream URL, and make sure that the audio comes back.

Last automated run, 2026-12-13, on a loaded machine (load average over 40), at 128 kb/s with the 60 ms buffer:

| Codec | End-to-end delay | Loss after 3 s | Underruns (stalls) |
|---|---|---|---|
| Opus | 82 ms | 4 of 400 packets | 0 |
| AAC | 132 ms | 4 of 373 | 0 |
| MP3 | 191 ms | 4 of 329 | 0 |
| AC-3 | 136 ms | 2 of 248 | 0 |

The HTTP MP3 stream decoded 2 s of the sweep. All 24 tests pass.

Last test by hand: not done yet.
