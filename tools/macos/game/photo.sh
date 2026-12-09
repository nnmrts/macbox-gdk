#!/bin/sh
# photo: opens photo mode from the pause menu and hides its UI, so the
# picture holds still. Checks each step on in-game screenshots.
. "$(dirname "$0")/lib.sh"
# measure panel|hints FILE: a check's numbers on an in-game screenshot.
# The capture saves frames at half the backbuffer, whose size depends on the
# window and Retina, so the boxes below are on a 1280x720 picture and get
# scaled to the screenshot, and pixel counts are scaled back to 1280x720.
# panel: the pause menu's panel, flat dark grey (mean about 32, spread about
#   1); a game view spreads 20-40 and a faded screen has mean 0. Prints
#   "MEAN SPREAD WxH".
# hints: photo mode's button hints (white text down the right edge, above
#   the bottom row the pause menu also has): bright pixels there, about 1800
#   with the UI shown, 0 hidden or in the pause menu. Prints "COUNT WxH".
measure() { py -c '
import sys
from PIL import Image, ImageStat
kind, path = sys.argv[1:3]
im = Image.open(path).convert("L")
w, h = im.size
x0, y0, x1, y1 = {"panel": (20, 450, 340, 650), "hints": (1020, 440, 1270, 670)}[kind]
c = im.crop((round(x0 * w / 1280), round(y0 * h / 720), round(x1 * w / 1280), round(y1 * h / 720)))
if kind == "panel":
    s = ImageStat.Stat(c)
    print("%d %d %dx%d" % (s.mean[0], s.stddev[0], w, h))
else:
    n = sum(c.histogram()[236:])
    print("%d %dx%d" % (round(n * 1280 * 720 / (w * h)), w, h))
' "$1" "$2" || die "could not read the screenshot $2"; }
shot() {
	game_running || die "the game is not running"
	f=$(game_shot) || exit 1
}
sleep 2
# Options opens the pause menu. Look a few times before pressing again: a second
# Options closes it.
i=0
while :; do
	i=$((i + 1))
	press Options 0.4
	k=0
	while [ $k -lt 3 ]; do
		k=$((k + 1))
		sleep 1.5
		shot
		m=$(measure panel "$f") || exit 1
		set -- $m
		[ "$1" -ge 20 ] && [ "$1" -le 50 ] && [ "$2" -lt 8 ] && break 2
	done
	[ $i -ge 3 ] && die "the pause menu never opened after $i Options presses: its panel area has mean $1 and spread $2 (the panel: mean 20-50, spread under 8) on the $3 screenshot $f"
done
i=0
while :; do
	i=$((i + 1))
	press Square 0.4
	# Look a few times before pressing again: Square in photo mode restores
	# its defaults.
	k=0
	while [ $k -lt 4 ]; do
		k=$((k + 1))
		sleep 1.5
		shot
		m=$(measure hints "$f") || exit 1
		set -- $m
		[ "$1" -ge 500 ] && shown=$1 && break 2
	done
	[ $i -ge 2 ] && die "photo mode never opened after $i Square presses: $1 bright pixels where its button hints go (shown: about 1800, need 500) on the $2 screenshot $f"
done
# Triangle hides the UI. (No L3: it would reset the camera dock.sh placed.)
# Hidden: the hints' bright pixels fall to under a third of the count with
# them shown (a bright sky there alone gives a few hundred).
press Triangle 0.4
sleep 1.5
shot
m=$(measure hints "$f") || exit 1
set -- $m
[ $(($1 * 3)) -lt "$shown" ] || die "photo mode's UI still shows after Triangle: $1 bright pixels where its button hints go (shown: $shown; hidden: under a third of that) on the $2 screenshot $f"
echo "photo mode, UI hidden ($f)"
