# ClipFlow for Premiere Pro

A small CEP extension that links Premiere Pro (2021 or newer, macOS and Windows, Apple Silicon included) to the ClipFlow app.

## Install

In ClipFlow: **Settings → Editor integration → Install Premiere extension**, then restart Premiere Pro once.

That copies this folder to
- macOS: `~/Library/Application Support/Adobe/CEP/extensions/com.clipflow.premiere`
- Windows: `%APPDATA%\Adobe\CEP\extensions\com.clipflow.premiere`

and allows unsigned extensions for your user (`PlayerDebugMode = 1` for CSXS 9–14, the same switch every unsigned panel needs). ClipFlow refreshes the installed copy after each update.

## Use

Nothing to start: the extension runs hidden whenever Premiere is open. **Window → Extensions → ClipFlow** shows whether ClipFlow is connected and has a Disconnect / Connect button.

With a sequence open, every ClipFlow page gets a **Premiere timeline** source:

| ClipFlow | In Premiere |
|---|---|
| Silence cuts → *Apply cuts in Premiere* | a new sequence with the cuts, all tracks, original media |
| Transcription | works on the sequence's audio (ClipFlow mixes the clips itself; nothing is rendered in Premiere) |
| Multicam → *Use “sequence”* → *Build edit in Premiere* | cameras = video tracks, mics = audio tracks; a new sequence with the camera switches on V1 and the audio unchanged |
| Captions → *Add to “sequence” in Premiere* | a subtitle caption track (style it with Premiere's caption styles) |

New sequences are imported from FCP7 XML files ClipFlow writes to `~/ClipFlow/bridge/premiere`. Your original sequence is never changed.

## Troubleshooting

- **ClipFlow says Premiere is not connected:** restart Premiere once after installing. Open *Window → Extensions → ClipFlow*: if the panel says *Disconnected*, press *Connect*.
- **The ClipFlow menu item is missing:** click *Install Premiere extension* again (it also re-enables unsigned extensions), then restart Premiere.
- **Speed changes / nested sequences:** clips are read at normal speed; nest-free sequences work best.

## Files

- `CSXS/manifest.xml` — two extensions: the hidden bridge (starts with Premiere) and the status panel
- `bridge.js` — file protocol shared with the Resolve script (`request.json` → `response-<id>.json`, `heartbeat.json`)
- `host.jsx` — ExtendScript: reads the sequence, imports sequences and captions
- `test/run.js` — `node test/run.js` runs both against a Premiere mock
