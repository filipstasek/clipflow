"""ClipFlow · Send Timeline  (DaVinci Resolve, free or Studio)

Run from Workspace → Scripts → Edit → "ClipFlow - Send Timeline".
Exports the current timeline as FCPXML into the ClipFlow bridge folder
(~/ClipFlow/bridge/inbox). ClipFlow picks it up with "Load from editor" and
reads cameras, microphones and sync offsets from it — no file picking.
"""
import os
import re
import time


def get_resolve():
    try:
        return app.GetResolve()  # noqa: F821  (injected when run inside Resolve)
    except NameError:
        pass
    try:
        return bmd.scriptapp("Resolve")  # noqa: F821
    except NameError:
        import DaVinciResolveScript as dvr  # type: ignore

        return dvr.scriptapp("Resolve")


def main():
    resolve = get_resolve()
    project = resolve.GetProjectManager().GetCurrentProject()
    timeline = project.GetCurrentTimeline() if project else None
    if not timeline:
        print("[ClipFlow] Open a timeline first.")
        return
    inbox = os.path.join(os.path.expanduser("~"), "ClipFlow", "bridge", "inbox")
    os.makedirs(inbox, exist_ok=True)
    safe = re.sub(r"[^\w\- ]+", "_", timeline.GetName()).strip() or "timeline"
    path = os.path.join(inbox, "%s_%d.fcpxml" % (safe, int(time.time())))
    fmt = None
    for name in ("EXPORT_FCPXML_1_10", "EXPORT_FCPXML_1_9", "EXPORT_FCPXML_1_8"):
        fmt = getattr(resolve, name, None)
        if fmt is not None:
            break
    if fmt is None or not timeline.Export(path, fmt, resolve.EXPORT_NONE):
        print("[ClipFlow] Export failed. Use File > Export > Timeline > FCPXML and open it in ClipFlow.")
        return
    print("[ClipFlow] Sent '%s' to ClipFlow: %s" % (timeline.GetName(), path))


main()
