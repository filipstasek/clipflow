"""ClipFlow · Import Result  (DaVinci Resolve, free or Studio)

Run from Workspace → Scripts → Edit → "ClipFlow - Import Result".
Imports the newest timeline ClipFlow wrote to ~/ClipFlow/bridge/outbox
(silence cuts or multicam edit) as a NEW timeline. Your original timeline
is never modified.
"""
import glob
import os


def get_resolve():
    try:
        return app.GetResolve()  # noqa: F821
    except NameError:
        pass
    try:
        return bmd.scriptapp("Resolve")  # noqa: F821
    except NameError:
        import DaVinciResolveScript as dvr  # type: ignore

        return dvr.scriptapp("Resolve")


def main():
    outbox = os.path.join(os.path.expanduser("~"), "ClipFlow", "bridge", "outbox")
    files = sorted(glob.glob(os.path.join(outbox, "*.fcpxml")), key=os.path.getmtime)
    if not files:
        print("[ClipFlow] Nothing to import yet — export to Resolve from ClipFlow first.")
        return
    path = files[-1]
    resolve = get_resolve()
    project = resolve.GetProjectManager().GetCurrentProject()
    pool = project.GetMediaPool()
    name = os.path.splitext(os.path.basename(path))[0]
    tl = pool.ImportTimelineFromFile(path, {"timelineName": name, "importSourceClips": True})
    if tl:
        project.SetCurrentTimeline(tl)
        print("[ClipFlow] Imported '%s'." % name)
        # Subtitles written next to the timeline are imported into the media pool;
        # drag them onto a subtitle track to keep them editable.
        srt = os.path.splitext(path)[0] + ".srt"
        if os.path.exists(srt):
            pool.ImportMedia([srt])
            print("[ClipFlow] Subtitles added to the Media Pool: %s" % os.path.basename(srt))
    else:
        print("[ClipFlow] Import failed. Use File > Import > Timeline and choose: %s" % path)


main()
