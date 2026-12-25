#!/bin/sh
# Starts ScreenBridge for screenbridge.service and makes a start that hangs a failure systemd can act on.
# `distrobox enter` can hang at login while the service still counts as "active", so nothing ever retried
# (Steam Deck, 2026-12-22). The app writes $XDG_RUNTIME_DIR/screenbridge.ready once it runs; without that file in
# time, this stops the container and ends with an error, and systemd (Restart=always) starts it again.
#   service.sh             run by the service
#   service.sh install     once per machine: adds a drop-in to the existing screenbridge.service and restarts it
#   service.sh uninstall   removes the drop-in
# Environment: SB_BOX (container, "screenbridge"), SB_READY_SECS (90).
set -u
box=${SB_BOX:-screenbridge}
app=$HOME/.local/opt/screenbridge
drop=$HOME/.config/systemd/user/screenbridge.service.d
run=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
ready=$run/screenbridge.ready

case ${1:-run} in
install)
    systemctl --user cat screenbridge.service >/dev/null || exit 1
    # Older versions never write the file, so they would be restarted forever.
    grep -q screenbridge.ready "$app/screenbridge" || { echo "Update ScreenBridge here first (0.3.0-beta.10 or later)."; exit 1; }
    mkdir -p "$drop"
    [ "$(realpath "$0")" = "$(realpath -m "$app/service.sh")" ] || cp "$0" "$app/service.sh"
    chmod +x "$app/service.sh"
    cat >"$drop/recover.conf" <<EOF
[Unit]
StartLimitIntervalSec=0
[Service]
ExecStart=
ExecStart=%h/.local/opt/screenbridge/service.sh
Restart=always
RestartSec=5
EOF
    systemctl --user daemon-reload && systemctl --user restart screenbridge.service && echo "Installed. Log: journalctl --user -u screenbridge"
    exit
    ;;
uninstall)
    rm -f "$drop/recover.conf"
    systemctl --user daemon-reload && systemctl --user restart screenbridge.service
    exit
    ;;
run) ;;
*) echo "usage: $0 [install|uninstall]"; exit 2 ;;
esac

rm -f "$ready"
distrobox enter "$box" -- "$app/screenbridge" &
pid=$!
trap 'kill "$pid" 2>/dev/null; wait "$pid"; exit 0' TERM INT
n=0
until [ -e "$ready" ]; do
    kill -0 "$pid" 2>/dev/null || { wait "$pid"; code=$?; echo "ended before it was up (exit $code)"; exit 1; }
    if [ "$n" -ge "${SB_READY_SECS:-90}" ]; then
        echo "not up after $n s: stopping the container so the next start is clean"
        kill "$pid" 2>/dev/null
        timeout 30 distrobox stop --yes "$box" </dev/null
        kill -9 "$pid" 2>/dev/null
        exit 1
    fi
    sleep 1
    n=$((n + 1))
done
echo "up after $n s"
wait "$pid"
