#!/usr/bin/env bash
# Exercise the real client against a loopback HTTP fixture on a private X server.
set -euo pipefail
cd "$(dirname "$0")/.."
if (($# == 0)); then set -- light dark; fi
for theme in "$@"; do
    case "$theme" in
        light|dark) ;;
        *) echo 'Usage: scripts/live-rest.sh [light|dark] ...' >&2; exit 2 ;;
    esac
done
if [[ -z ${RUNE_TEST_BIN:-} ]]; then cargo build --locked --bin desktop; fi
for theme in "$@"; do
    echo "Running native smoke test: $theme"
    # Keep the private server ready between app processes and their X11 probes.
    xvfb-run -a -s '-screen 0 1440x900x24 -nolisten tcp -noreset' \
        env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u PYTHONOPTIMIZE RUNE_CPU_FIRST=only \
        NO_PROXY='*' no_proxy='*' python3 - "$theme" <<'PY'
import contextlib, http.server, json, os, sqlite3, statistics, subprocess, sys, tempfile, threading, time
from pathlib import Path

theme = sys.argv[1]
other = "light" if theme == "dark" else "dark"
out = Path("target/live-rest") / theme
out.mkdir(parents=True, exist_ok=True)
(out / "failure.png").unlink(missing_ok=True)
calls, auth_headers, release = [], [], threading.Event()
# Debug binaries running under CPU emulation may take longer to present inputs.
step_delay = float(os.getenv("RUNE_TEST_STEP_DELAY", "0.12"))

class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        auth_headers.append(self.headers.get("Authorization"))
        calls.append((self.command, self.path, body))
        if self.path == "/redirect":
            self.send_response(301)
            self.send_header("Location", "/users")
            self.end_headers()
            return
        if self.path == "/slow":
            release.wait(10)
            return
        data = b'{"message":"RESPONSE_ONLY","count":2}'
        mime = "application/json"
        if self.path == "/schema" and b"__schema" in body:
            data = json.dumps({"data":{"__schema":{"queryType":{"name":"Root"},"types":[
                {"name":"Root","fields":[{"name":"hello","type":{"name":"String"}}]}
            ]}}}).encode()
        if self.path == "/red.png":
            import base64
            mime = "image/png"
            data = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==")
        self.send_response(201 if self.command == "POST" else 200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_POST = do_GET

def x(*args):
    return subprocess.check_output(["xdotool", *map(str, args)], timeout=15).decode().strip()

def key(chord):
    x("key", "--delay", 30, chord)
    time.sleep(step_delay)

def click(xpos, ypos, button=1):
    x("mousemove", xpos, ypos, "click", button)
    time.sleep(step_delay)

def type_text(text):
    x("type", "--delay", 18, text)
    time.sleep(max(.15, step_delay))

def paste_url(url):
    # Exercise Rune's own X11 clipboard, without another clipboard utility.
    key("ctrl+l")
    key("ctrl+a")
    type_text(url)
    key("ctrl+a")
    key("ctrl+x")
    key("ctrl+v")

def capture(name):
    time.sleep(max(.2, step_delay))
    path = out / (name + ".png")
    subprocess.run(["magick", "import", "-silent", "-window", window, path], check=True, timeout=8)
    return path

def snapshot():
    with contextlib.closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
        row = conn.execute("SELECT snapshot FROM workspace WHERE id=1").fetchone()
        return json.loads(row[0]) if row else {}

def checkpoints():
    with contextlib.closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
        return [json.loads(row[0]) for row in conn.execute("SELECT draft FROM checkpoints")]

def discard_edits():
    key("ctrl+q")
    key("Tab")  # Keep editing → Discard and quit
    key("Return")
    wait_for("clean close", lambda: not checkpoints())

def wait_for(description, predicate, timeout=6):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(.08)
    raise RuntimeError(f"Timed out waiting for {description}. Observed {calls}")

def gray(file, crop):
    return subprocess.check_output(["magick", file, "-crop", crop, "+repage",
                                    "-depth", "8", "gray:-"])

def painted():
    # A mapped X11 window can still be blank while Rune starts its renderer.
    pixels = subprocess.check_output(["magick", "import", "-silent", "-window", window,
                                      "-crop", "400x80+0+0", "-depth", "8", "gray:-"], timeout=8)
    return len(set(pixels)) > 8

def check_theme(choice, name):
    assert json.loads(preference.read_text()) == choice
    frame = capture(name)
    # No portal: System should use the synthetic KDE preference below.
    expected = other if choice == "system" else choice
    shade = statistics.median(gray(frame, "1440x900+0+0"))
    assert (shade > 180 if expected == "light" else shade < 80), (frame, shade)

def switch_theme(choice, name):
    before = list(calls)
    key("ctrl+k")
    type_text("Appearance: " + choice.title())
    key("Return")
    wait_for(choice, lambda: json.loads(preference.read_text()) == choice)
    check_theme(choice, name)
    assert calls == before, calls

def inspect_timings(name, crop):
    def pixels(file):
        return gray(file, crop)
    count = len(calls)
    original = pixels(out / (name + ".png"))
    key("ctrl+shift+i")
    opened = pixels(capture(name + "-timings"))
    assert sum(abs(a-b) > 40 for a,b in zip(original,opened)) > 100, name
    key("ctrl+shift+i")
    closed = pixels(capture(name + "-closed"))
    assert sum(abs(a-b) > 40 for a,b in zip(original,closed)) < 100, name
    assert len(calls) == count

def completed(name, status):
    wait_for(name, lambda: [item["status"] for item in snapshot().get("history", [])] == status)
    frame = capture(name)
    if status[0] in ("200", "201"):
        # Leave room for wider elapsed-time labels on slower machines.
        # This strip still isolates the green status from the response text.
        rgb = subprocess.check_output(["magick", frame, "-crop", "235x215+870+240",
                                       "+repage", "-depth", "8", "rgb:-"])
        assert sum(g > r+35 and g > b+15 for r,g,b in zip(*[iter(rgb)]*3)) > 12, frame

@contextlib.contextmanager
def app():
    global window
    window = None
    with (out / "app.log").open("ab") as log:
        proc = subprocess.Popen([os.getenv("RUNE_TEST_BIN", "target/debug/desktop")], stdout=log, stderr=log)
        try:
            window = x("search", "--sync", "--onlyvisible", "--pid", proc.pid).splitlines()[0]
            x("windowfocus", window, "windowsize", window, 1440, 900)
            wait_for("first painted frame", painted, timeout=15)
            yield proc
        except Exception:
            if window and proc.poll() is None:
                # A stale window can make ImageMagick wait for a manual selection.
                # Preserve the original failure if the window is already gone.
                with contextlib.suppress(subprocess.SubprocessError):
                    capture("failure")
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=5)

with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
    # Isolate local GTK/KDE and GSettings fallbacks as well as the portal.
    os.environ.update(RUNE_API_DATA_DIR=tmp, XDG_RUNTIME_DIR=tmp, HOME=tmp,
                      XDG_CONFIG_HOME=tmp, XDG_CURRENT_DESKTOP="KDE", GSETTINGS_BACKEND="memory",
                      DBUS_SESSION_BUS_ADDRESS="unix:path="+tmp+"/no-bus")
    background = "245,245,245" if other == "light" else "20,20,20"
    (Path(tmp) / "kdeglobals").write_text(f"[Colors:Window]\nBackgroundNormal={background}\n")
    preference = Path(tmp) / "appearance.json"
    preference.write_text(json.dumps(theme))
    db = Path(tmp) / "workspace.sqlite3"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    path = "/users?limit=2&role=member"
    current = theme
    for choice in (other, "system", theme):
        with app() as proc:
            check_theme(current, "appearance-start-" + current)
            switch_theme(choice, "appearance-live-" + choice)
            key("ctrl+q")
            assert proc.wait(timeout=6) == 0
        current = choice
    with app():
        check_theme(theme, "appearance-restored")
        assert not calls, calls
        for _ in range(16):
            key("ctrl+t")
        # Check the moving thumb, not tab labels or pointer hover effects.
        def thumb_center(name):
            pixels = gray(capture(name), "970x5+345+71")
            track = statistics.median(pixels)
            xs = [i % 970 for i, shade in enumerate(pixels) if abs(shade-track) > 40]
            assert len(xs) > 200, name
            return sum(xs) / len(xs)

        x("mousemove", 680, 55)
        end = thumb_center("tabs-end")
        x("click", "--repeat", 8, "--delay", 70, 4)
        time.sleep(.5)
        assert thumb_center("tabs-left") < end - 100

    # Opening the local example must only stage a draft, even on a compact display.
    for width, height, left, top in [(1440, 900, 780, 640), (760, 540, 340, 460)]:
        with app():
            x("windowsize", window, width, height)
            time.sleep(.25)
            key("ctrl+Return")
            capture(f"00-required-{width}")
            click(left, top)
            wait_for("local example", lambda: any(r["url"] == "http://localhost:3000/users?limit=10"
                                                  for r in checkpoints()))
            assert not calls and not snapshot().get("history")
            discard_edits()

    with app() as first:
        check_theme(theme, "00-start")
        paste_url(base+path)
        key("ctrl+Return")
        completed("01-get", ["200"])
        assert calls == [("GET", path, b"")]
        # The two query rows put the divider at y=305. It should follow the
        # pointer before release, then persist the size and reset on double-click.
        x("mousemove", 845, 305, "mousedown", 1)
        for y in (358, 398, 433):
            x("mousemove", 845, y)
            time.sleep(.1)
        frame = capture("01a-divider-held")
        # The grip must contrast with both surfaces at the pointer's new y.
        grip = gray(frame, "16x11+837+428")
        for edge in (grip[:16], grip[-16:]):
            assert all(abs(a-b) > 40 for a,b in zip(grip[80:96], edge)), frame
        assert snapshot()["split"] == 0
        x("mouseup", 1)
        wait_for("divider save", lambda: snapshot()["split"] == 354)
        x("click", "--repeat", 2, "--delay", 75, 1)
        wait_for("divider reset", lambda: snapshot()["split"] == 0)
        key("ctrl+s")
        key("ctrl+a")
        type_text("Local users")
        capture("02-save")
        key("Return")
        wait_for("save", lambda: snapshot().get("requests"))
        key("ctrl+q")
        assert first.wait(timeout=6) == 0

    saved = snapshot()
    request, = saved["requests"]
    assert request["name"] == "Local users" and request["url"] == base+path
    assert request["id"] == saved["active"] and saved["tabs"] == [request["id"]]
    assert "RESPONSE_ONLY" not in db.read_bytes().decode(errors="ignore")
    with app():
        key("ctrl+t")
        click(319,60,2)  # Close a background tab without selecting it
        wait_for("middle-click close", lambda: snapshot()["tabs"] == [])
        key("ctrl+shift+t")
        wait_for("reopen", lambda: snapshot()["tabs"] == [request["id"]])
        click(155,541,3)
        capture("02a-tree-menu")
        click(215,132,3)  # Leave the request label exposed beside this menu
        click(143,160,3)
        capture("02b-request-menu")
        click(181,206)  # Rename (below Export)
        type_text("Local team")
        key("Return")
        wait_for("context rename", lambda: snapshot()["requests"][0]["name"] == "Local team")
        paste_url(base+"/edited")
        key("ctrl+r")
        key("ctrl+Return")
        wait_for("collection run", lambda: len(calls) >= 2)
        assert calls == [("GET", path, b"")]*2, calls  # saved URL, not /edited
        capture("02c-saved-run")
        key("ctrl+Return")
        wait_for("saved rerun", lambda: len(calls) >= 3)
        assert calls == [("GET", path, b"")]*3, calls
        key("ctrl+w")  # close the runner; the request draft must survive
        click(316,59,2)
        capture("02d-unsaved-close")
        key("Escape")
        key("ctrl+s")
        wait_for("retained draft", lambda: snapshot()["requests"][0]["url"] == base+"/edited")
        paste_url(base+path)
        key("ctrl+s")
        wait_for("restore URL", lambda: snapshot()["requests"][0]["url"] == base+path)
    with app():
        key("ctrl+Return")
        completed("03-restored", ["200","200"])
        assert calls == [("GET", path, b"")]*4, calls
        inspect_timings("03-restored", "265x310+1160+368")
        assert snapshot()["history"][0]["request_id"] == request["id"]
        key("ctrl+t")
        paste_url(base+"/slow")
        key("ctrl+Return")
        wait_for("delayed request", lambda: calls[-1][1] == "/slow")
        # Switching should preserve the unsaved URL and the cancellable attempt.
        switch_theme("system", "04-system-pending")
        switch_theme(theme, "04-restored-pending")
        wait_for("pending draft", lambda: any(r["url"] == base+"/slow" for r in checkpoints()))
        key("Escape")
        completed("04-cancelled", ["Cancelled","200","200"])
        release.set()
        paste_url(base+"/users")
        click(287,126)  # method
        click(295,193)  # POST
        click(505,158)  # Body
        click(337,193)  # JSON
        click(348,234)
        type_text('{"name":"Eli"}')
        key("ctrl+Return")
        completed("05-post", ["201","Cancelled","200","200"])
        assert calls[-1] == ("POST", "/users", b'{"name":"Eli"}'), calls[-1]
        discard_edits()
    with app() as secret_edit:
        click(229,129)  # collection menu
        capture("06-collection-menu")
        click(126,188)  # New folder
        type_text("People")
        key("Return")
        wait_for("child folder", lambda: "My collection/People" in snapshot()["folders"])
        click(107,154,3)
        click(148,293)  # Rename from the folder context menu
        type_text("Accounts")
        key("Return")
        wait_for("rename", lambda: "My collection/Accounts" in snapshot()["folders"])

        click(168,132)  # collection workbench
        click(340,216)
        type_text("My API")
        click(452,60,2)
        capture("06a-unsaved-collection")
        key("Escape")  # Keep editing, description must persist below
        click(470,138)  # collection variables
        click(323,244)
        click(345,233)
        type_text("host")
        click(894,233)
        type_text(base)
        key("ctrl+s")
        wait_for("description and variables", lambda: snapshot()["folder_details"].get("My collection") ==
                 {"description":"My API","variables":[["host",base]]})
        capture("06a-collection-variables")
        click(378,138)  # Authorization
        click(389,202)
        click(335,268)  # Bearer
        click(560,203)
        type_text("{{api_token}}")
        key("ctrl+s")
        wait_for("parent auth", lambda: "My collection" in snapshot()["folder_auth"])
        click(228,153)
        click(132,186)  # New request in Accounts
        click(353,158)
        paste_url("{{host}}/inherited")
        key("ctrl+Return")
        capture("07-missing-parent-secret")
        assert all(path != "/inherited" for _, path, _ in calls), calls

        key("ctrl+e")  # Environments, session-only in the test
        click(640,429)  # Add variable beneath the empty-state instructions
        click(637,345)
        type_text("api_token")
        click(806,346)
        type_text("fixture123")
        click(950,346)
        click(988,665)
        key("ctrl+Return")
        wait_for("inherited bearer", lambda: calls[-1][1] == "/inherited")
        assert auth_headers[-1] == "Bearer fixture123"
        assert b"fixture123" not in db.read_bytes()
        capture("08-inherited")
        click(408,214)
        capture("09-auth-over-response")
        key("Escape")
        click(128,153)  # folder Overview
        capture("09a-folder")
        click(378,138)
        click(394,203)
        click(349,268)  # No auth
        key("ctrl+s")
        wait_for("folder auth", lambda: snapshot()["folder_auth"].get("My collection/Accounts",{}).get("scheme") == "None")
        click(441,62)  # return to the open request
        count = len(calls)
        key("ctrl+Return")
        wait_for("auth override", lambda: len(calls) > count)
        assert auth_headers[-1] is None
        capture("10-folder-override")
        click(285,158)  # return to Params
        paste_url("{{host}}/redirect")
        key("ctrl+Return")
        wait_for("301", lambda: snapshot()["history"][0]["status"] == "301")
        click(1240,263)
        capture("11-save-options")
        click(1178,296)
        dest = Path(tmp) / "redirect.http"
        type_text(str(dest))
        key("Return")
        wait_for("file", dest.exists)
        assert b"301 Moved Permanently" in dest.read_bytes()
        assert b"location: /users" in dest.read_bytes().lower()
        click(1240,263)
        click(1178,326)
        type_text("Users redirect")
        key("Return")
        wait_for("saved example", lambda: any((Path(tmp)/"examples").glob("*.rune-example")))
        discard_edits()
        # The synthetic session has no keyring. Discarding the request must
        # not also silently discard an unrelated failed credential write.
        capture("11a-unsaved-secret")
        assert secret_edit.poll() is None
        time.sleep(1)  # Read the warning past the autosave interval.
        key("Tab")  # Keep editing → Quit without saving
        key("Return")
        assert secret_edit.wait(timeout=6) == 0
        assert not checkpoints(), "a discarded request must not be recovered on restart"
        assert b"fixture123" not in db.read_bytes()
    with app():
        click(19,214)  # Saved examples in the rail
        click(495,342)
        capture("12-restored-example")
        click(995,621)  # Save to file from the reopened example
        restored = Path(tmp) / "restored.http"
        type_text(str(restored))
        key("Return")
        wait_for("reopened response bytes", restored.exists)
        assert restored.read_bytes() == dest.read_bytes()
        assert snapshot()["folder_details"]["My collection"]["variables"] == [["host",base]]
    with app():
        key("ctrl+t")
        x("windowsize", window, 760, 540)
        time.sleep(.3)
        key("ctrl+b")
        capture("13-compact-start")
        paste_url(base+"/compact?a=1&b=2&c=3&d=4&e=5&f=6")
        # With the sidebar open the last query row starts below the viewport.
        # Page down, scroll to the end and edit it through the pinned grid.
        click(740,194)
        x("mousemove",400,254,"click","--repeat",5,5)
        time.sleep(.3)
        click(477,252)
        key("ctrl+a")
        type_text("updated")
        click(614,97)  # Expand request: all six rows should now fit.
        expanded = capture("13a-compact-editor")
        checks = gray(expanded, "16x180+267+210")
        for y in range(6):
            row = checks[y*480:(y+1)*480]
            background = statistics.median(row)
            assert sum(abs(p-background) > 80 for p in row) > 50, expanded
        click(686,127)  # Send restores the split view.
        wait_for("compact GET", lambda: calls[-1][1].startswith("/compact"))
        assert calls[-1] == ("GET", "/compact?a=1&b=2&c=3&d=4&e=5&f=updated", b""), calls[-1]
        wait_for("compact response", lambda: snapshot()["history"][0]["status"] == "200")
        frame = capture("14-compact-get")
        # The keyring notification can expire while the timings view is open.
        # Compare the response body above it, including every JSON line.
        inspect_timings("14-compact-get", "420x110+285+374")
        rgb = subprocess.check_output(["magick", frame, "-crop", "180x36+420+308",
                                       "+repage", "-depth", "8", "rgb:-"])
        assert sum(g > r+35 and g > b+15 for r,g,b in zip(*[iter(rgb)]*3)) > 12, frame
        discard_edits()
    before = list(calls)
    with app() as protocols:
        for command, name, endpoint in [
            ("New gRPC request", "Saved RPC", base),
            ("New WebSocket request", "Saved socket", base.replace("http:", "ws:")+"/echo"),
        ]:
            key("ctrl+k")
            type_text(command)
            key("Return")
            paste_url(endpoint)
            key("ctrl+s")
            key("ctrl+a")
            type_text(name)
            key("Return")
            wait_for(name, lambda: any(r["name"] == name and r.get("protocol", {}).get("endpoint") == endpoint
                                       for r in snapshot()["requests"]))
        key("ctrl+q")
        assert protocols.wait(timeout=6) == 0
    with app():
        capture("15-reopened-socket")
        paste_url(base.replace("http:", "ws:")+"/updated")
        key("ctrl+s")
        wait_for("socket resave", lambda: any(r["name"] == "Saved socket" and
            r["protocol"]["endpoint"].endswith("/updated") for r in snapshot()["requests"]))
        key("ctrl+w")
        capture("16-reopened-grpc")
        paste_url(base.replace("http:", "grpc:"))
        key("ctrl+s")
        wait_for("RPC resave", lambda: any(r["name"] == "Saved RPC" and
            r["protocol"]["endpoint"].startswith("grpc:") for r in snapshot()["requests"]))
        assert calls == before, calls
    with app():
        rpc = next(r for r in snapshot()["requests"] if r["name"] == "Saved RPC")
        with contextlib.closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
            revisions = [json.loads(row[0]) for row in conn.execute(
                "SELECT draft FROM revisions WHERE request_id=? ORDER BY revision", (rpc["id"],))]
        assert [r["protocol"]["endpoint"] for r in revisions] == [base, base.replace("http:", "grpc:")]
        key("ctrl+k")
        type_text("Request versions")
        key("Return")
        capture("16a-request-versions")
        click(1018,312)  # Older
        capture("16b-version-diff")
        click(987,631)  # Restore as draft
        key("ctrl+s")
        key("ctrl+a")
        type_text("RPC copy")
        key("Return")
        wait_for("version restore", lambda: any(r["name"] == "RPC copy" and r["id"] != rpc["id"]
                 and r["protocol"]["endpoint"] == base for r in snapshot()["requests"]))
        copy = next(r for r in snapshot()["requests"] if r["name"] == "RPC copy")
        def trash_copy():
            key("ctrl+k")
            type_text("Move request to Trash")
            key("Return")
            key("Tab")
            key("Return")
            wait_for("trash", lambda: any(copy in row["requests"] for row in snapshot()["trash"]))
            assert copy not in snapshot()["requests"]

        trash_copy()
        capture("16c-undo")
        click(400,870)  # Undo in the notice
        wait_for("immediate undo", lambda: copy in snapshot()["requests"] and not snapshot()["trash"])
        key("ctrl+k")
        type_text("RPC copy")
        key("Return")
        trash_copy()
        assert calls == before, calls
    with app():
        key("ctrl+k")
        type_text("Trash")
        key("Return")
        capture("16c-trash")
        click(831,450)  # Restore the only row
        wait_for("restore from trash", lambda: copy in snapshot()["requests"] and not snapshot()["trash"])
    with app() as crash:
        key("ctrl+t")
        paste_url(base+"/recover")
        wait_for("untitled checkpoint", lambda: any(r["url"] == base+"/recover" for r in checkpoints()))
        crash.kill()
        crash.wait(timeout=5)
    originals = snapshot()["requests"]
    with app():
        capture("17-crash-recovery")
        key("Return")  # Restore as draft
        key("ctrl+s")
        key("ctrl+a")
        type_text("Recovered")
        key("Return")
        wait_for("recovered save", lambda: len(snapshot()["requests"]) == len(originals)+1 and not checkpoints())
        assert snapshot()["requests"][:-1] == originals
        assert snapshot()["requests"][-1]["url"] == base+"/recover"
        assert calls == before, calls
    with app():
        history = snapshot()["history"]
        key("ctrl+t")
        paste_url(base+"/red.png")
        key("ctrl+Return")
        wait_for("PNG", lambda: len(snapshot()["history"]) == len(history)+1)
        frame = capture("18-png")
        rgb = subprocess.check_output(["magick", frame, "-crop", "940x340+320+410",
                                       "+repage", "-depth", "8", "rgb:-"])
        assert sum(r > 230 and g < 20 and b < 20 for r,g,b in zip(*[iter(rgb)]*3)) > 100, frame
        x("windowsize", window, 760, 540)
        time.sleep(.3)
        key("ctrl+k")
        type_text("New GraphQL request")
        key("Return")
        paste_url(base+"/schema")
        key("ctrl+j")
        capture("19-schema")
        assert calls[-1][1] == "/red.png"
        key("Return")
        wait_for("explicit schema request", lambda: calls[-1][1] == "/schema")
        assert b"__schema" in calls[-1][2]
        capture("19a-fields")
        assert len(snapshot()["history"]) == len(history)+1
        key("Return")
        key("ctrl+Return")
        wait_for("completed GraphQL query", lambda: len(snapshot()["history"]) == len(history)+2)
        assert json.loads(calls[-1][2]) == {"query":"query { hello }"}
        capture("19b-completed")
    # A request's examples toggle sits one level inside its parent folder.
    # Keep this fixture independent of the collection and saved examples above.
    tree = Path(tmp) / "tree"
    (tree / "examples").mkdir(parents=True)
    (tree / "appearance.json").write_text(json.dumps(theme))
    os.environ["RUNE_API_DATA_DIR"] = str(tree)
    db = tree / "workspace.sqlite3"
    records = [dict(id=key, revision=1, method=method, name=name, url=base,
                    folder="Directory/Teams") for key, method, name in [
        ("one", "OPTIONS", "Capabilities"), ("two", "GET", "Members (2)")]]
    with sqlite3.connect(db) as conn:
        conn.execute("CREATE TABLE workspace (id INTEGER PRIMARY KEY, snapshot TEXT NOT NULL)")
        conn.execute("PRAGMA user_version=1")
        conn.execute("INSERT INTO workspace VALUES(1, ?)", (json.dumps(dict(
            requests=records, folders=["Directory", "Directory/Teams"],
            active="two", tabs=["two"])),))
    meta = [2, "Success", "Local", "200 OK", "json", False, False, 0, 2, "one"]
    (tree / "examples" / "success.rune-example").write_text(json.dumps(meta) + "\n{}")
    before = list(calls)
    with app():
        def tree_rows(name):
            x("mousemove", 1040, 760)
            return gray(capture(name), "200x72+45+166")

        closed = tree_rows("20-examples-closed")
        tabs = gray(out / "20-examples-closed.png", "900x34+255+42")
        click(67,154)  # The arrow collapses the folder without opening settings.
        collapsed = tree_rows("20-collapsed")
        assert collapsed != closed
        assert gray(out / "20-collapsed.png", "900x34+255+42") == tabs
        click(120,154)  # One click opens settings and keeps the folder collapsed.
        assert tree_rows("20-folder-settings") == collapsed
        settings_tabs = gray(out / "20-folder-settings.png", "900x34+255+42")
        assert settings_tabs != tabs
        click(67,154)
        assert tree_rows("20-expanded") != collapsed
        assert gray(out / "20-expanded.png", "900x34+255+42") == settings_tabs
        key("ctrl+w")
        assert tree_rows("20-back-to-request") == closed
        click(79,178)  # Collection x=55, folder x=67, request x=79.
        opened = tree_rows("20-examples-open")
        assert opened[24*200:] != closed[24*200:]
        click(79,178)
        assert tree_rows("20-examples-closed-again") == closed
        assert snapshot()["active"] == "two" and calls == before
    server.shutdown()
print(f"GET, save, middle-click, context menus, saved collection run, restart, resend, cancellation, JSON POST, workbench, inherited auth, file export, examples, compact editing, disconnected protocol restart, version retention, crash recovery, timings, PNG and GraphQL completion passed. Captures in {out}.")
PY
done
