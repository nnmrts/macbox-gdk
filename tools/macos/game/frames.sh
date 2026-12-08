#!/bin/sh
# frames FILE.mov: extracts every frame (160x90) and its time into the folder
# named after the file (FILE/00001.png ..., FILE/times.txt). Prints the folder.
. "$(dirname "$0")/lib.sh"
d=${1%.mov}
rm -rf "$d"
mkdir -p "$d"
ffmpeg -v error -i "$1" -vf scale=160:90 -fps_mode passthrough "$d/%05d.png" || die "ffmpeg failed"
ffprobe -v error -select_streams v -show_entries frame=pts_time -of csv=p=0 "$1" > "$d/times.txt"
echo "$d"
