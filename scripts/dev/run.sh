#!/bin/bash
# Test launcher for screenshots (debug build). Usage:
#   S=<sandbox dir> [W=1500 H=900] [BURST=n] [BIN=path] scripts/dev/run.sh <wait secs> <name> [ENV=val ...]
# Writes <sandbox>/<name>.png (BURST=n: n frames <name>-01.png… ~0.1 s apart, for animations). Sandboxed config/data (a mock session, volume 0) in $S.
# Safety: never takes keyboard focus or media keys, touches only the window of the
# process it started, and stops only that PID (never pkill by name: the user's
# installed Tauri app is also called "resonance").
set -u
: "${S:?set S to a sandbox dir (e.g. the session scratchpad)}"
WAIT=$1; NAME=$2; shift 2
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
DIR=$(dirname "$0")
mkdir -p "$S/rcfg/resonance-rust" "$S/rdata"
[ -f "$S/rcfg/resonance-rust/session.json" ] || cat > "$S/rcfg/resonance-rust/session.json" <<'J'
{"servers":[{"id":"mock","name":"Attic","url":"http://localhost:4533","username":"admin","token":"0123456789abcdef0123456789abcdef","salt":"abcdef"}],"active":"mock"}
J
[ -n "${SETTINGS:-}" ] && echo "$SETTINGS" > "$S/rcfg/resonance-rust/settings.json"
[ -f "$S/rcfg/resonance-rust/settings.json" ] || echo '{"theme":"dark","volume":0.0,"queue_open":false}' > "$S/rcfg/resonance-rust/settings.json"
PREV=$(hyprctl activewindow -j | python3 -c "import json,sys; print(json.load(sys.stdin).get('address',''))")
env XDG_CONFIG_HOME="$S/rcfg" XDG_DATA_HOME="$S/rdata" RESONANCE_NO_MPRIS=1 RESONANCE_NO_FOCUS=1 RESONANCE_NO_NOTIFY=1 RESONANCE_NO_TRAY=1 RESONANCE_NO_DISCORD=1 "$@" "${BIN:-$ROOT/target/debug/resonance}" > "$S/app.log" 2>&1 &
PID=$!
A=""
for i in $(seq 1 40); do
  sleep 0.2
  A=$(hyprctl clients -j | python3 -c "
import json,sys
print(next((c['address'] for c in json.load(sys.stdin) if c.get('pid')==$PID), ''))")
  [ -n "$A" ] && break
done
if [ -n "$A" ]; then
  hyprctl dispatch "hl.dsp.window.float({ window = \"address:$A\" })" >/dev/null
  [ -n "$PREV" ] && hyprctl dispatch "hl.dsp.focus({ window = \"address:$PREV\" })" >/dev/null
  hyprctl dispatch "hl.dsp.window.resize({ x = ${W:-1500}, y = ${H:-900}, exact = true, window = \"address:$A\" })" >/dev/null
  # keep it fully on screen (top-right of a 3440-wide monitor) so shots aren't clipped
  hyprctl dispatch "hl.dsp.window.move({ x = ${X:-$((3420 - ${W:-1500}))}, y = ${Y:-60}, exact = true, window = \"address:$A\" })" >/dev/null
  sleep "$WAIT"
  if [ -n "${BURST:-}" ]; then
    for k in $(seq -w 1 "$BURST"); do "$DIR/shot.sh" "$S/$NAME-$k.png" $PID >/dev/null; sleep 0.04; done
  else
    "$DIR/shot.sh" "$S/$NAME.png" $PID
  fi
fi
kill $PID 2>/dev/null
