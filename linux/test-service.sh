#!/bin/sh
# service.sh against a fake distrobox: a start that works, one that hangs, one that fails. No container needed.
set -u
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
mkdir "$t/bin" "$t/run"
cat >"$t/bin/distrobox" <<'F'
#!/bin/sh
[ "$1" = stop ] && { echo "$@" >"$XDG_RUNTIME_DIR/stopped"; exit; }
case $MODE in
ok) sleep 1; touch "$XDG_RUNTIME_DIR/screenbridge.ready"; sleep 1 ;;
hang) trap '' TERM; exec sleep 60 ;;
fail) exit 7 ;;
esac
F
chmod +x "$t/bin/distrobox"
export HOME="$t" XDG_RUNTIME_DIR="$t/run" PATH="$t/bin:$PATH" SB_READY_SECS=3
bad=0
check() { # mode, wanted exit code, whether the container must have been stopped
    rm -f "$t/run/stopped"
    touch "$t/run/screenbridge.ready" # left by the previous run: must not count
    MODE=$1 timeout 20 sh "$here/service.sh" >"$t/out" 2>&1
    got=$?
    stopped=no; [ -e "$t/run/stopped" ] && stopped=yes
    if [ "$got" = "$2" ] && [ "$stopped" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: exit $got, stopped $stopped"; cat "$t/out"; bad=1; fi
}
check ok 0 no
check hang 1 yes
check fail 1 no
exit $bad
