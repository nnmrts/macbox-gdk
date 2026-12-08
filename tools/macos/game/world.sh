#!/bin/sh
# world [SECONDS]: presses A every 3 s past the start screens and loading
# until the game is in the world with the normal camera (the spawn's
# overhead camera over), then returns. Gives up after SECONDS (600).
. "$(dirname "$0")/lib.sh"
t0=$(date +%s)
i=0
ok=0
while :; do
	sleep 1
	i=$((i + 1))
	el=$(($(date +%s) - t0))
	[ $el -gt "${1:-600}" ] && die "not in the world after ${1:-600} s"
	game_running || die "the game is not running"
	# A position; no loading screen (GET_IS_LOADING_SCREEN_ACTIVE = 0); the
	# screen faded in (IS_SCREEN_FADED_IN = 1); the normal camera
	# (IS_GAMEPLAY_CAM_RENDERING = 1): a teleport during the spawn's
	# overhead camera is undone when that camera ends.
	f=$(run_dir)/frames
	: > "$f/cmd.out"
	printf 'pos\nncall 0x6F9A64F38E2B40A7\nncall 0x0430B50DC8065BD9\nncall 0xB7CB1BED799F158E\n' > "$f/cmd"
	k=0
	while [ $k -lt 15 ] && [ "$(grep -c '^ret \|^error' "$f/cmd.out")" -lt 3 ]; do
		sleep 0.1
		k=$((k + 1))
	done
	if grep -qE '^pos -?[0-9]{2,}' "$f/cmd.out" && [ "$(grep '^ret' "$f/cmd.out" | awk '{print $2}' | tr '\n' ' ')" = "0x0 0x1 0x1 " ]; then
		ok=$((ok + 1))
		[ $ok -ge 2 ] && break
	else
		ok=0
	fi
	[ $((i % 3)) -eq 0 ] && press Enter 0.3
done
echo "in the world after ${el}s: $(grep '^pos' "$f/cmd.out")"
