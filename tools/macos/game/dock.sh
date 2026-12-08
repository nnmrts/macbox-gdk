#!/bin/sh
# dock: teleports to the water-test spot at the dock, facing across the bay,
# the camera at a fixed spot behind,
# noon, sunny, clock stopped; waits for the screen to fade back in and checks
# the player is still there.
. "$(dirname "$0")/lib.sh"
X=-2356.133 Y=-5510.714 Z=3.3 HEADING=0.2
at_dock() {
	py -c "import sys,re;m=re.search(r'pos (\S+) (\S+)',open(sys.argv[1]).read());sys.exit(0 if m and abs(float(m[1])-$X)<1 and abs(float(m[2])-$Y)<1 else 1)" "$(run_dir)/frames/cmd.out"
}
i=0
while :; do
	i=$((i + 1))
	cmd "tp $X $Y $Z\n" '^teleported\|^error'
	sleep 0.8
	cmd 'pos\n' '^pos \|^error'
	at_dock && break
	[ $i -ge 10 ] && die "the teleport did not hold: $(grep pos "$(run_dir)/frames/cmd.out")"
done
cmd "time 12 0\npauseclock 1\nweather sunny\nheading $HEADING\nclock\n" '^clock [0-9]'
i=0
while :; do
	i=$((i + 1))
	cmd 'ncall 0x0430B50DC8065BD9\n' '^ret\|^error'
	grep -q '^ret 0x1' "$(run_dir)/frames/cmd.out" && break
	[ $i -ge 30 ] && die "the screen never faded back in"
	sleep 0.5
done
# The view: a scripted camera at a fixed spot behind the player, across the
# bay (angles in radians), whatever camera the save or the spawn left.
set_cam -2355.77 -5512.79 4.39 -0.05 0 0.14 50
cmd 'pos\n' '^pos \|^error'
at_dock || die "moved off the dock after the teleport: $(grep pos "$(run_dir)/frames/cmd.out")"
echo "at the dock: $(grep '^pos' "$(run_dir)/frames/cmd.out")"
