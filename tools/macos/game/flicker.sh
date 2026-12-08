#!/bin/sh
# flicker [VAR=value ...]: the dock photo-mode view (scene), then COUNT (100)
# shots 100 ms apart and the pixels that jump for one shot and come back
# (analyze/flick.py; its heat map is in the burst folder) and the frame
# rate meanwhile; stops the game.
. "$(dirname "$0")/lib.sh"
sh "$GAME/scene.sh" "$@" || { stop_game; exit 1; }
sleep 2
log=$(run_dir)/renderer.log
before=$(grep -c 'metal frame summary' "$log")
d=$(sh "$GAME/burst.sh" "flicker-$(basename "$(run_dir)")" "${COUNT:-100}" 100)
# The game's own frame rate while the shots were taken (5 s summaries).
fps=$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep 'metal frame summary' | tail -n +$((before + 1)) | sed -E 's/.* fps=([0-9.]+).*/\1/' | tr '\n' ' ')
stop_game
py "$GAME/analyze/flick.py" "$d" | grep -v 'spike pixels per frame'
echo "fps while shooting: $fps"
echo "shots: $d"
