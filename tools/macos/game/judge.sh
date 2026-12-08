#!/bin/sh
# judge 'VAR=value ...' ['VAR=value ...' ...]: for each setting (one quoted
# argument, its variables space-separated; "" for the defaults), launches the
# title and asks you at once in a dialog whether it flickers, while the dock
# view (scene) is set up behind it. Answer whenever you can tell; the setup
# and the game are stopped then. Answers go to $GAME_OUT/judge.log and are
# printed.
. "$(dirname "$0")/lib.sh"
[ $# -ge 1 ] || die "usage: judge 'VAR=value ...' ..."
for cfg in "$@"; do
	name=${cfg:-defaults}
	before=$(cat "$GAME_OUT/current" 2>/dev/null)
	# shellcheck disable=SC2086 # one setting's variables, split on spaces
	sh "$GAME/scene.sh" $cfg >/dev/null 2>&1 &
	setup=$!
	# The new run's window.
	k=0
	until [ "$(cat "$GAME_OUT/current" 2>/dev/null)" != "$before" ] && [ -n "$(window_rect)" ]; do
		sleep 0.5
		k=$((k + 1))
		[ $k -ge 1200 ] && break
	done
	answer=$(osascript -e "set r to display dialog \"Flicker with $name?\" with title \"judge\" buttons {\"Unsure\", \"Clean\", \"Flicker\"} giving up after 1800" \
		-e 'if gave up of r then return "no answer"' -e 'return button returned of r' 2>/dev/null)
	[ -n "$answer" ] || answer="no answer"
	echo "$(date +%H:%M:%S) $name: $answer ($(run_dir))" | tee -a "$GAME_OUT/judge.log"
	pkill -P $setup 2>/dev/null
	kill $setup 2>/dev/null
	pkill -f 'game/(scene|world|dock|photo|launch)[.]sh' 2>/dev/null
	stop_game
done
