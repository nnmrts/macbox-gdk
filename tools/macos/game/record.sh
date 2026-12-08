#!/bin/sh
# record NAME [SECONDS]: records the game's picture for SECONDS (30) into
# ~/Library/Caches/macbox-gdk/game/recordings/NAME.mov, then extracts its frames (160x90) with
# their times into ~/Library/Caches/macbox-gdk/game/recordings/NAME/. Prints the folder.
. "$(dirname "$0")/lib.sh"
[ -n "$1" ] || die "usage: record NAME [SECONDS]"
o=$GAME_OUT/recordings
mkdir -p "$o"
rm -rf "$o/$1" "$o/$1.mov"
r=$(picture_rect) || die "no game window"
screencapture -x -v -V"${2:-30}" -R"$r" "$o/$1.mov"
sh "$GAME/frames.sh" "$o/$1.mov"
