#!/bin/sh
# intro [VAR=value ...]: launches, presses A every 3 s past the start
# screens, records the first INTRO_SECONDS (20) of the window (the start of the intro
# movie and its flipping), stops the game and reports the
# movie's flips (frames that repeat an older one).
. "$(dirname "$0")/lib.sh"
sh "$GAME/launch.sh" "$@" || exit 1
secs=${INTRO_SECONDS:-20}
(
	i=0
	while [ $i -lt $((secs / 3)) ]; do
		sleep 3
		press Cross 0.3
		i=$((i + 1))
	done
) &
o=$GAME_OUT/recordings
mkdir -p "$o"
name=intro-$(basename "$(run_dir)")
r=$(picture_rect) || die "no game window"
screencapture -x -v -V"$secs" -R"$r" "$o/$name.mov"
wait
stop_game
d=$(sh "$GAME/frames.sh" "$o/$name.mov")
py "$GAME/analyze/flips.py" "$d"
echo "run log: $(run_dir)/renderer.log"
