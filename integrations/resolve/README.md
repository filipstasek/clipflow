# DaVinci Resolve bridge (works with the free version)

ClipFlow can install these scripts for you (Settings → Editor integration), or copy them manually to:

- Windows: `%APPDATA%\Blackmagic Design\DaVinci Resolve\Support\Fusion\Scripts\Edit\`
- macOS: `~/Library/Application Support/Blackmagic Design/DaVinci Resolve/Fusion/Scripts/Edit/`

Then in Resolve: **Workspace → Scripts → Edit →**

- **ClipFlow - Send Timeline** — exports the current timeline to `~/ClipFlow/bridge/inbox`. In ClipFlow press *Load from editor*.
- **ClipFlow - Import Result** — imports the newest ClipFlow result from `~/ClipFlow/bridge/outbox` as a new timeline.

The free version runs scripts from this menu (external scripting needs Studio). Without the scripts the same works manually: *File → Export → Timeline → FCPXML* and *File → Import → Timeline*.

Premiere Pro: *File → Export → Final Cut Pro XML* → open in ClipFlow; import results with *File → Import*.
