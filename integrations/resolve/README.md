# DaVinci Resolve integration (free and Studio)

ClipFlow installs these scripts for you (Settings → Editor integration → *Install Resolve scripts*), or copy them to:

- `ClipFlow.lua` → `…/Fusion/Scripts/Utility/` (listed under *Workspace → Scripts* on every page)
- the two `.py` file-bridge scripts → `…/Fusion/Scripts/Edit/`

where `…` is `%APPDATA%\Blackmagic Design\DaVinci Resolve\Support` on Windows and `~/Library/Application Support/Blackmagic Design/DaVinci Resolve` on macOS.

Restart Resolve once after installing.

## Live link — `ClipFlow.lua` (recommended)

In Resolve: **Workspace → Scripts → ClipFlow**. It connects silently in the background — no window. Run it again (or press *Disconnect* in ClipFlow's Settings) to disconnect; it also stops by itself when ClipFlow has been closed for 15 minutes. Want a small status window instead? Set `SHOW_WINDOW = true` near the end of `ClipFlow.lua`. ClipFlow then works on the timeline that is open in Resolve:

| In ClipFlow | What happens in Resolve |
|---|---|
| Silence cuts → *Resolve timeline* → *Analyze timeline* | Nothing — ClipFlow reads which recordings sit where and mixes them itself (pick the audio tracks to listen to) |
| Silence cuts → *Apply cuts in Resolve* | Builds a **new** timeline with only the kept ranges (all tracks) |
| Transcription → *Resolve timeline* | Same mix, transcribed; times match the timeline |
| Captions → *Add to “…” in Resolve* | Adds styled **Text+** clips on a new video track |
| Multicam → *Use “…”* | Reads cameras (video tracks), microphones (audio tracks) and sync offsets |
| Multicam → *Build edit in Resolve* | Builds a **new** timeline with the chosen camera per shot, all audio kept |

Your original timeline is never changed: cuts and multicam edits are new timelines; captions go on a new track.

Notes:

- Captions need a **Text+ title in the Media Pool** once (drag *Text+* from *Effects → Titles* into the Media Pool). ClipFlow uses it as the template.
- Resolve renders only when the timeline has audio without a file behind it (compound clips, generated audio); that render changes the Deliver page settings to audio only and removes its job afterwards.
- New timelines contain clips from the Media Pool; effects and grades applied to timeline clips are not copied.
- The script is plain Lua (built into Resolve), so no Python installation is needed. It talks to ClipFlow through `~/ClipFlow/bridge/live` — no network.

## File bridge (fallback)

- **ClipFlow - Send Timeline** exports the current timeline as FCPXML to `~/ClipFlow/bridge/inbox` (ClipFlow: *Load from Resolve*).
- **ClipFlow - Import Result** imports the newest ClipFlow result from `~/ClipFlow/bridge/outbox` as a new timeline. These two need Python 3 installed for Resolve.

Without any script: *File → Export → Timeline → FCPXML* and *File → Import → Timeline*.

## Premiere Pro

*File → Export → Final Cut Pro XML* → *Open timeline XML…* in ClipFlow; bring results back with *File → Import*. Captions: import the SRT as a caption track.

## Tests

`luajit test/run.lua` runs the script's actions against a mock of the Resolve API (`test/mock_resolve.lua`). It checks the logic, not Resolve itself — please report anything that behaves differently in Resolve.
