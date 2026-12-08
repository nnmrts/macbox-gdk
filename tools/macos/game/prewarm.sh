#!/bin/sh
# prewarm [VAR=value ...]: fills the shader caches for these settings before a
# measured run (a cold cache makes the title stall in loading until its own
# watchdog ends it). Runs the title with MACBOX_PREWARM_ALL=1 into the world,
# relaunching after a crash (what was compiled stays cached), until a run
# reaches the world and nothing new was translated for 30 s. Then stops it.
. "$(dirname "$0")/lib.sh"
translated() { grep -c 'shader translated' "$(run_dir)/renderer.log"; }
for try in 1 2 3 4 5 6; do
	sh "$GAME/launch.sh" MACBOX_PREWARM_ALL=1 "$@" || die "launch failed"
	if sh "$GAME/world.sh" 600 >/dev/null 2>&1; then
		n=$(translated); quiet=0
		while [ $quiet -lt 6 ] && game_running; do
			sleep 5
			m=$(translated)
			if [ "$m" = "$n" ]; then quiet=$((quiet + 1)); else quiet=0; n=$m; fi
		done
		if game_running; then
			echo "prewarmed (try $try, $n translated in the last run)"
			stop_game
			exit 0
		fi
	fi
	echo "try $try: the game ended while compiling ($(translated) translated); again"
	stop_game
done
die "still not warm after 6 tries"
