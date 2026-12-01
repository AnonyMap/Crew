#!/usr/bin/env bash
# Smoke-test a built Crew AppImage end to end.
#
#   packaging/smoke.sh dist/Crew-*-x86_64.AppImage [artifacts-dir]
#
# Optional:
#   SMOKE_HERMES=/path/to/hermes        a real Hermes Agent for the local-process backend
#   SMOKE_IMAGE=<image> SMOKE_DOCKER_ARGS="..."   a Hermes container image for the container backend
# Without them the Hermes-backed steps are skipped (and reported).
set -uo pipefail
APP="$(readlink -f "$1")"
ART="${2:-$(mktemp -d)}"
mkdir -p "$ART"
HERE="$(cd "$(dirname "$0")" && pwd)"
export APPIMAGE_EXTRACT_AND_RUN=1
PASS=0; FAIL=0; SKIP=0
ok() { echo "PASS  $1"; PASS=$((PASS+1)); }
bad() { echo "FAIL  $1"; FAIL=$((FAIL+1)); }
skip() { echo "SKIP  $1"; SKIP=$((SKIP+1)); }
check() { local name="$1"; shift; if "$@" >/dev/null 2>&1; then ok "$name"; else bad "$name"; fi; }
free_port() { python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }

WORK="$(mktemp -d)"
export CREW_HOME="$WORK/crew"
mkdir -p "$WORK/bin"
printf '#!/bin/sh\nexec "%s" "$@"\n' "$APP" > "$WORK/bin/crew"; chmod +x "$WORK/bin/crew"
export PATH="$WORK/bin:$PATH"

# --- packaging basics
check "--version" bash -c "\"$APP\" --version | grep -q '^crew '"
EXTRACT="$WORK/extract"; mkdir -p "$EXTRACT"; (cd "$EXTRACT" && "$APP" --appimage-extract >/dev/null 2>&1)
BIN="$EXTRACT/squashfs-root/usr/bin/crew"
MAXG=$(objdump -T "$BIN" 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)
if [[ -n "$MAXG" ]] && printf '%s\nGLIBC_2.31\n' "$MAXG" | sort -V -C; then ok "glibc floor ($MAXG <= 2.31)"; else bad "glibc floor ($MAXG)"; fi
LIBS=$(ldd "$BIN" | awk '{print $1}' | grep -v -E 'linux-vdso|ld-linux|libc.so|libm.so|libpthread|libdl|librt|libgcc_s' || true)
if [[ -z "$LIBS" ]]; then ok "links only glibc"; else bad "extra libraries: $LIBS"; fi
check "desktop entry + icon" test -f "$EXTRACT/squashfs-root/crew.desktop" -a -f "$EXTRACT/squashfs-root/crew.png"
check "doctor on a fresh profile" bash -c "crew doctor | grep -q 'bots:      0'"
check "headless gui falls back" bash -c "env -u DISPLAY -u WAYLAND_DISPLAY \"$APP\" | grep -q 'No display'"
check "create bots" bash -c "crew new-bot Chief --primary --label 'Chief of Staff' --job 'Coordinate the team.' && crew new-bot Ledger --label Expenses --job 'Receipts.'"
check "bots listed" bash -c "crew bots | grep -q '★ Chief'"
check "routines CLI" bash -c "crew routines ledger"

# --- real Hermes (local process)
LLM_PORT=$(free_port)
python3 -I "$HERE/mock_llm.py" "$LLM_PORT" >/dev/null 2>&1 & LLM_PID=$!
sleep 0.5
check "provider set + tested" crew provider "http://127.0.0.1:$LLM_PORT/v1" mock-model --key sk-smoke --label Mock --test
if [[ -n "${SMOKE_HERMES:-}" && -x "${SMOKE_HERMES:-}" ]]; then
    HPORT=$(free_port)
    crew backend local --hermes "$SMOKE_HERMES" --port "$HPORT" >/dev/null
    OUT=$(timeout 240 "$APP" send ledger "hello from the smoke test" 2>&1)
    echo "$OUT" | grep -q "Echo: hello from the smoke test" && ok "DM through real Hermes" || bad "DM through real Hermes: $OUT"
    check "per-bot Hermes profile written" test -f "$CREW_HOME/hermes/profiles/ledger/SOUL.md"
    OUT=$(timeout 240 "$APP" send chief 'TOOL mcp__crew__message_bot {"bot": "ledger", "message": "total the receipts"}' 2>&1)
    echo "$OUT" | grep -q "Ledger answered handoff" && ok "handoff over the real MCP bridge" || bad "handoff: $OUT"
    VICTIM="$CREW_HOME/workspace/smoke-victim"; mkdir -p "$VICTIM"
    timeout 240 "$APP" send ledger "TOOL terminal {\"command\": \"rm -rf $VICTIM\"}" >"$ART/deny.log" 2>&1
    [[ -d "$VICTIM" ]] && grep -q "denied" "$ART/deny.log" && ok "approval denied without --yes" || bad "approval deny: $(cat "$ART/deny.log")"
    timeout 240 "$APP" send ledger "TOOL terminal {\"command\": \"rm -rf $VICTIM\"}" --yes >"$ART/allow.log" 2>&1
    [[ ! -d "$VICTIM" ]] && ok "approval allowed with --yes" || bad "approval allow: $(cat "$ART/allow.log")"
    check "hermes status" bash -c "crew hermes status | grep -q answers"

    # --- GUI under Xvfb: launch, type a message, see the reply land
    if command -v Xvfb >/dev/null && python3 -c 'import Xlib' 2>/dev/null; then
        DNUM=$((90 + RANDOM % 100))
        Xvfb ":$DNUM" -screen 0 1400x900x24 >/dev/null 2>&1 & XPID=$!
        sleep 1
        DISPLAY=":$DNUM" "$APP" >"$ART/gui.log" 2>&1 & GPID=$!
        sleep 8
        if kill -0 $GPID 2>/dev/null; then
            ok "GUI starts under Xvfb"
        else
            wait $GPID; CODE=$?
            bad "GUI starts (exit $CODE): $(tail -15 "$ART/gui.log")"
        fi
        DISPLAY=":$DNUM" import -window root "$ART/gui-start.png" 2>/dev/null
        DISPLAY=":$DNUM" python3 "$HERE/xdrive.py" focus Crew click 600 775 sleep 0.3 type "hello from the window" key Return sleep 8
        DISPLAY=":$DNUM" import -window root "$ART/gui-reply.png" 2>/dev/null
        python3 - "$CREW_HOME/crew.db" <<'PY' && ok "GUI chat round trip" || bad "GUI chat round trip"
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
rows = [r[0] for r in c.execute("select text from messages where text like '%hello from the window%'")]
sys.exit(0 if any(t.startswith("Echo:") for t in rows) and "hello from the window" in rows else 1)
PY
        kill $GPID $XPID 2>/dev/null; wait $GPID $XPID 2>/dev/null
    else
        skip "GUI (needs Xvfb and python3-xlib)"
    fi
    crew hermes down >/dev/null 2>&1
else
    skip "real Hermes steps (set SMOKE_HERMES)"
fi

# --- container backend
if [[ -n "${SMOKE_IMAGE:-}" ]] && command -v docker >/dev/null; then
    export CREW_HOME="$WORK/crew-container"
    crew new-bot Chief --primary >/dev/null
    crew provider "http://127.0.0.1:$LLM_PORT/v1" mock-model --key sk-smoke >/dev/null
    CPORT=$(free_port)
    crew backend container --image "$SMOKE_IMAGE" --port "$CPORT" >/dev/null
    python3 - "$CREW_HOME/config.toml" "${SMOKE_DOCKER_ARGS:-}" "smoke-$$" <<'PY'
import sys, re
p, extra, name = sys.argv[1:4]
s = open(p).read()
s = re.sub(r'extra_args = ".*"', 'extra_args = "%s"' % extra, s)
s = re.sub(r'name = "crew-hermes"', 'name = "crew-%s"' % name, s)
open(p, "w").write(s)
PY
    OUT=$(timeout 300 "$APP" send chief "hello container" 2>&1)
    if echo "$OUT" | grep -q "Echo: hello container"; then
        ok "DM through containerized Hermes"
    else
        bad "container: $OUT"
        # Diagnostics for the image: its environment, Hermes version, the config Crew wrote and
        # what the container logged.
        {
            echo "== image env"; docker image inspect --format '{{json .Config.Env}}' "$SMOKE_IMAGE"
            echo "== entrypoint"; docker image inspect --format '{{json .Config.Entrypoint}} {{json .Config.Cmd}} user={{.Config.User}}' "$SMOKE_IMAGE"
            echo "== container env"; docker inspect --format '{{json .Config.Env}}' "crew-smoke-$$" 2>&1
            echo "== hermes version"; docker exec "crew-smoke-$$" hermes --version 2>&1 | head -3
            echo "== root config.yaml (keys masked)"; sed -E 's/(key|Authorization|api_key)(: *).*/\1\2***/' "$CREW_HOME/hermes/config.yaml" 2>&1
            echo "== files in the home"; ls -la "$CREW_HOME/hermes" 2>&1 | head -40
            echo "== container logs"; docker logs --tail 200 "crew-smoke-$$" 2>&1
        } > "$ART/container-diagnostics.txt" 2>&1
        sed -n '1,400p' "$ART/container-diagnostics.txt"
    fi
    check "container stops" crew hermes down
    docker rm -f "crew-smoke-$$" >/dev/null 2>&1
else
    skip "container backend (set SMOKE_IMAGE)"
fi

kill $LLM_PID 2>/dev/null
echo
echo "smoke: $PASS passed, $FAIL failed, $SKIP skipped (artifacts in $ART)"
[[ $FAIL -eq 0 ]]
