#!/bin/sh
# census [FRAMES] [all|HASH,...]: in the running game, logs for FRAMES (16)
# frames every indirect call (pipeline, count, first records) and the
# pipelines bound; prints those log lines (also kept in the run folder as
# census.txt). The second word also logs those pipelines' tables.
. "$(dirname "$0")/lib.sh"
d=$(run_dir)
log=$d/renderer.log
before=$(wc -l < "$log")
echo "${1:-16} $2" > "$d/frames/census"
k=0
while [ -f "$d/frames/census" ] && [ $k -lt 100 ]; do sleep 0.1; k=$((k + 1)); done
[ -f "$d/frames/census" ] && die "the census was not picked up"
k=0
until tail -n +$((before + 1)) "$log" | grep -q 'census: pipelines bound these frames'; do
	sleep 0.5
	k=$((k + 1))
	[ $k -ge 120 ] && die "the census did not finish"
done
sleep 1
tail -n +$((before + 1)) "$log" | sed 's/\x1b\[[0-9;]*m//g' | grep -E 'census|frame presented' > "$d/census.txt"
echo "$d/census.txt: $(grep -c 'census indirect' "$d/census.txt") indirect calls"
