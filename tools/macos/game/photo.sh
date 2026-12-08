#!/bin/sh
# photo: opens photo mode from the pause menu and hides its UI, so the
# picture holds still. Checks each step on in-game screenshots.
. "$(dirname "$0")/lib.sh"
# The pause menu's panel is flat dark grey (mean about 32, spread about 1); a
# game view spreads 20-40 and a faded screen has mean 0. Prints the spread,
# or 99 when it is not that grey.
panel() { py -c "import sys;from PIL import Image,ImageStat;s=ImageStat.Stat(Image.open(sys.argv[1]).convert('L').crop((20,450,340,650)));print(int(s.stddev[0]) if 20<=s.mean[0]<=50 else 99)" "$1"; }
# Photo mode's button hints (white text down the right edge, above the
# bottom row the pause menu also has): bright pixels there, about 1800 with
# the UI shown, 0 hidden or in the pause menu.
hints() { py -c "import sys;from PIL import Image;print(sum(1 for v in Image.open(sys.argv[1]).convert('L').crop((1020,440,1270,670)).getdata() if v>235))" "$1"; }
sleep 2
i=0
while :; do
	i=$((i + 1))
	press Tab 0.4
	sleep 2
	f=$(game_shot)
	p=$(panel "$f")
	[ "$p" -lt 8 ] && break
	[ $i -ge 4 ] && die "the pause menu never opened (panel $p, $f)"
	sleep 1
done
i=0
while :; do
	i=$((i + 1))
	press X 0.4
	# Look a few times before pressing again: X in photo mode restores
	# its defaults.
	k=0
	while [ $k -lt 4 ]; do
		k=$((k + 1))
		sleep 1.5
		f=$(game_shot)
		h=$(hints "$f")
		[ "$h" -ge 500 ] && break 2
	done
	[ $i -ge 2 ] && die "photo mode never opened (hints $h, $f)"
done
# Y hides the UI. (No L3: it would reset the camera dock.sh placed.)
press Y 0.4
sleep 1.5
f=$(game_shot)
h=$(hints "$f")
[ "$h" -lt 100 ] || die "photo mode's UI still shows after Y (hints $h, $f)"
echo "photo mode, UI hidden"
