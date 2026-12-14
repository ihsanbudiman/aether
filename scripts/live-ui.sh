#!/usr/bin/env bash
# Drive one real window on a private X display. Never inject input on the host display.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked --bin design-demo
xvfb-run -a -s '-screen 0 1440x900x24 -nolisten tcp' \
    env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET RUNE_CPU_FIRST=only \
    bash -euo pipefail <<'WINDOW'
out=target/live-ui
mkdir -p "$out"
target/debug/design-demo >"$out/app.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
window=$(timeout 12 xdotool search --sync --onlyvisible --pid "$pid" | head -1)
xdotool windowfocus "$window"
xdotool windowsize "$window" 1440 900
sleep 0.5

capture() {
    local file="$out/$1.png"
    xdotool mousemove 800 30
    sleep 0.25
    magick import -silent -window "$window" "$file"
    [[ $(magick identify -format '%wx%h' "$file") = 1440x900 ]]
    echo "Captured $file"
}
click() {
    xdotool mousemove "$1" "$2" click 1
}

capture 01-list-users
click 1390 350
capture 05-inspector
click 1390 350
click 467 51
capture 02-create-user
click 1375 124
click 388 157
capture 03-missing-token
click 510 279
capture 04-environments
click 993 561
capture 06-staging

WINDOW

out=target/live-ui
# Check a distinctive region of each state. Font rasterizers and antialiasing vary.
python3 - "$out" <<'PY'
from pathlib import Path
import subprocess, sys
def pixels(file, region):
    return subprocess.check_output(['magick', str(file), '-crop', region, '+repage',
        '-colorspace', 'gray', '-depth', '8', 'gray:-'])
for screen, region in [
    ('01', '510x450+265+410'), ('02', '250x120+720+560'),
    ('03', '400x35+500+205'), ('04', '110x30+945+545'),
    ('05', '270x75+1155+430'), ('06', '160x60+455+238')
]:
    ref = next(f for f in Path('design').glob(screen+'-*') if f.suffix in ('.png','.jpg'))
    a = pixels(ref, region)
    b = pixels(Path(sys.argv[1]) / (ref.stem+'.png'), region)
    # Check the presence of foreground content, avoiding brittle glyph comparisons.
    foreground = lambda xs: sum(x > 38 for x in xs)
    ratio = foreground(b) / max(1, foreground(a))
    if not 0.5 < ratio < 1.8:
        sys.exit(f'Unexpected content in {ref.stem}, inspect {region} ({ratio:.2f}x)')
# The former Save button sits over an empty part of the response after dismissal.
saved = pixels(Path(sys.argv[1]) / '06-staging.png', '100x23+945+550')
if max(saved) - min(saved) > 2:
    sys.exit('Environments dialog still visible after Save changes')
print('All six states reached. No dialog residue after Save changes.')
PY
