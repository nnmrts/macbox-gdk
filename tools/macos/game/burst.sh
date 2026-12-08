#!/bin/sh
# burst NAME [COUNT] [MS]: COUNT (30) screenshots of the game's picture, one
# started every MS (100) milliseconds, into ~/Library/Caches/macbox-gdk/game/bursts/NAME
# (00.png, 01.png, ...). Prints the folder.
. "$(dirname "$0")/lib.sh"
[ -n "$1" ] || die "usage: burst NAME [COUNT] [MS]"
d=$GAME_OUT/bursts/$1
rm -rf "$d"
mkdir -p "$d"
wait_compiled
r=$(picture_rect) || die "no game window"
n=${2:-30}
gap=$(py -c "print(${3:-100}/1000)")
i=0
while [ $i -lt "$n" ]; do
	screencapture -x -R"$r" "$(printf '%s/%02d.png' "$d" $i)" &
	i=$((i + 1))
	sleep "$gap"
done
wait
echo "$d"
