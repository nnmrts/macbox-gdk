#!/bin/sh
# launch [VAR=value ...]: stops a running game, starts a new run with the
# given environment (after the defaults below), and returns once its window
# is up. The run's files go to a new folder in ~/Library/Caches/macbox-gdk/game/runs.
. "$(dirname "$0")/lib.sh"
stop_game
d=$GAME_OUT/runs/$(date +%Y%m%d-%H%M%S)
mkdir -p "$d/frames"
: > "$d/keys"
echo "$d" > "$GAME_OUT/current"
cd "$ROOT"
# Triangle at 16 s and Cross at 26 s get past the start screens.
env MACBOX_KEYMAP=console MACBOX_DIAGNOSTICS=1 MACBOX_LOG=info MACBOX_PROMPTS=playstation \
	MACBOX_WINDOW_MAX=1280x720 MACBOX_KEYS='16:Triangle:0.5,26:Cross:0.5' "$@" \
	MACBOX_KEYS_FILE="$d/keys" MACBOX_CAPTURE="$d/frames" \
	tools/macos/run.sh > "$d/renderer.log" 2>&1 &
# run.sh builds, then execs Wine: this pid is the game from start to end.
# (Matching names raced: between the build and Wine, neither showed.)
pid=$!
t0=$(date +%s)
gone=0
while [ -z "$(window_rect)" ]; do
	sleep 0.5
	el=$(($(date +%s) - t0))
	if kill -0 "$pid" 2>/dev/null || game_running; then gone=0; else gone=$((gone + 1)); fi
	if [ $gone -ge 6 ]; then
		tail -5 "$d/renderer.log" >&2
		die "the game ended before its window came up (log: $d/renderer.log)"
	fi
	[ $el -gt 600 ] && die "no window after 600 s"
done
echo "window up after $(($(date +%s) - t0))s; run $d"
