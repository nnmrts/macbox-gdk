#!/bin/sh
# Shared by the game scripts in this folder (sourced, not run). Run them
# through `cargo xtask game <command> [args]`, or directly.
#
# A run keeps its files in $GAME_OUT/runs/<time>: the renderer log, the
# live keys file, and the frames folder the in-game capture and the trainer
# command channel use. $GAME_OUT/current names the latest run.

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
GAME=$ROOT/tools/macos/game
# Outside the source tree: the runtime refuses game-derived data inside it.
GAME_OUT=${GAME_OUT:-$HOME/Library/Caches/macbox-gdk/game}
mkdir -p "$GAME_OUT/runs" "$GAME_OUT/bin"
export WINEPREFIX=${WINEPREFIX:-$HOME/Library/Caches/macbox-gdk/wineprefix}
export WINEDEBUG=${WINEDEBUG:--all}
WINESERVER=$ROOT/target/wine-cx/bin/wineserver

# The window's title bar: the picture starts this far below the window's top.
TITLE_BAR=28

die() { echo "FAIL: $*" >&2; exit 1; }

# The latest run's folder.
run_dir() {
	[ -f "$GAME_OUT/current" ] || die "no run yet (cargo xtask game launch)"
	cat "$GAME_OUT/current"
}

game_running() { pgrep -f 'gdk-run[.]exe' >/dev/null; }

# Ends the game and Wine's server.
stop_game() {
	"$WINESERVER" -k 2>/dev/null
	sleep 1
	pkill -9 -f 'gdk-run[.]exe' 2>/dev/null
	return 0
}

# The game window's rect on screen: x y width height (nothing if none).
window_rect() {
	bin=$GAME_OUT/bin/winpos
	if [ ! -x "$bin" ] || [ "$GAME/winpos.swift" -nt "$bin" ]; then
		swiftc -O -o "$bin" "$GAME/winpos.swift" 2>/dev/null || die "could not build winpos"
	fi
	"$bin" | awk -F'|' 'NR == 1 { print $3 }'
}

# The picture's rect (the window without its title bar), as screencapture -R takes it.
picture_rect() {
	set -- $(window_rect)
	[ -n "$1" ] || return 1
	echo "$1,$(($2 + TITLE_BAR)),$3,$(($4 - TITLE_BAR))"
}

# press BUTTON [SECONDS]: holds a PS5 pad button (Cross, Circle, Square,
# Triangle, Options, Create, L1, R1, L3, R3, DpadUp...) in the running game
# (live keys file).
press() {
	d=$(run_dir)
	echo "$1" > "$d/keys"
	sleep "${2:-0.4}"
	: > "$d/keys"
}

# cmd 'LINES' PATTERN [TENTHS]: sends trainer commands (printf format) and
# waits up to TENTHS tenths of a second (60) for a reply line matching
# PATTERN. The replies are in $(run_dir)/frames/cmd.out.
cmd() {
	f=$(run_dir)/frames
	: > "$f/cmd.out"
	printf "$1" > "$f/cmd"
	k=0
	while [ $k -lt "${3:-60}" ] && ! grep -q "$2" "$f/cmd.out"; do
		sleep 0.1
		k=$((k + 1))
	done
}

cmd_out() { cat "$(run_dir)/frames/cmd.out"; }

# A new in-game screenshot: prints the file name once a frame newer than the
# last one exists in the frames folder.
game_shot() {
	f=$(run_dir)/frames
	b=$(ls -t "$f" | grep '^frame-[0-9]*.png' | head -1)
	touch "$f/go"
	k=0
	while [ $k -lt 100 ]; do
		n=$(ls -t "$f" | grep '^frame-[0-9]*.png' | head -1)
		[ -n "$n" ] && [ "$n" != "$b" ] && break
		sleep 0.05
		k=$((k + 1))
	done
	[ -n "$n" ] && [ "$n" != "$b" ] || die "no new in-game screenshot in $f after 5 s"
	sleep 0.2
	echo "$f/$n"
}

# Python for the image checks: PIL only, isolated mode.
py() { python3 -I -W ignore "$@"; }

# Waits (up to 600 s) until compile-on-load has nothing left: its last
# drain logged remaining=0, or none was logged for 20 s. Draws whose
# pipeline is still compiling are dropped, which would look like flicker.
wait_compiled() {
	log=$(run_dir)/renderer.log
	k=0
	while [ $k -lt 600 ]; do
		last=$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep 'compile-on-load' | tail -1)
		case "$last" in
			*'remaining=0'*) return 0 ;;
			'') [ $k -ge 20 ] && return 0 ;;
		esac
		t=$(echo "$last" | cut -c1-19)
		[ -n "$t" ] && [ $(($(date -u +%s) - $(date -j -u -f '%Y-%m-%dT%H:%M:%S' "$t" +%s))) -ge 20 ] && return 0
		sleep 1
		k=$((k + 1))
	done
	echo "compile-on-load still busy after 600 s" >&2
}

# The rendered camera (GET_FINAL_RENDERED_CAM_COORD, _ROT order 2):
# "x y z pitch roll yaw", angles in radians, yaw counter-clockwise from +y.
final_cam() {
	cmd 'ncall 0x13D4BE90ACAD1FDA\nncall 0x7A22D9359FD97A42 2\n' '^ret 0x[0-9a-f]* 0x[0-9a-f]* 0x0 0x0$' 30
	sleep 0.3
	grep -q '^error' "$(run_dir)/frames/cmd.out" && die "final_cam: $(grep '^error' "$(run_dir)/frames/cmd.out")"
	grep '^ret' "$(run_dir)/frames/cmd.out" | py -c '
import sys, struct
f = lambda u: struct.unpack("<f", struct.pack("<I", u & 0xffffffff))[0]
v = []
for l in sys.stdin:
    c = [int(x, 16) for x in l.split()[1:]]
    v += [f(c[0]), f(c[0] >> 32), f(c[1])]
print(" ".join("%.3f" % x for x in v[:6]))'
}

# set_cam X Y Z PITCH ROLL YAW FOV: a scripted camera there, rendered,
# angles in radians; fails unless the rendered camera is then there. One
# camera per run: created once (CREATE_CAMERA_WITH_PARAMS
# "DEFAULT_SCRIPTED_CAMERA"), its handle kept in the run folder, then only
# moved (SET_CAM_COORD, SET_CAM_ROT, SET_CAM_FOV) while DOES_CAM_EXIST says
# it is still there; the title has room for a limited number of cameras.
set_cam() {
	cells=$(py -c '
import sys, struct
b = lambda x: struct.unpack("<I", struct.pack("<f", float(x)))[0]
x, y, z, p, r, w, fov = sys.argv[1:8]
print("0x%x 0x%x 0x%x 0x%x 0x%x" % (b(x) | b(y) << 32, b(z), b(p) | b(r) << 32, b(w), b(fov)))' "$@")
	read -r xy z pr w fv <<CELLS
$cells
CELLS
	hf=$(run_dir)/cam.handle
	h=$(cat "$hf" 2>/dev/null)
	if [ -n "$h" ]; then
		cmd "ncall 0x89B028FBEAC52BA8 $h\n" '^ret\|^error'
		v=$(awk '/^ret/ {print $2}' "$(run_dir)/frames/cmd.out")
		[ "$(py -c 'import sys; print(int(sys.argv[1], 16) & 0xff if len(sys.argv) > 1 else 0)' $v)" = 1 ] || h=
	fi
	if [ -n "$h" ]; then
		cmd "ncall 0x611B6219061182BE $h $xy $z 0\nncall 0xF52878E69C20597E $h $pr $w 2 0\nncall 0x77262BD6D89991A6 $h $fv\nncall 0x9EC7FF3778D6A435 $h 1\n" '^ret.*\n*' 30
		sleep 0.3
	else
		cmd "ncall 0xD81D29F467466460 0x19286a9 $xy $z $pr $w $fv 1 2\n" '^ret\|^error'
		h=$(awk '/^ret/ {print $2}' "$(run_dir)/frames/cmd.out")
		[ -n "$h" ] && [ "$h" != 0x0 ] || die "set_cam: no camera: $(tail -1 "$(run_dir)/frames/cmd.out")"
		h=$(py -c 'import sys; print(hex(int(sys.argv[1], 16) & 0xffffffff))' "$h")
		# -1: no room for another camera (only a restart frees them).
		[ "$h" != 0xffffffff ] || die "set_cam: the title made no camera (handle -1: out of cameras)"
		echo "$h" > "$hf"
	fi
	cmd 'ncall 0x1B6BD1B0CCD7EE98 1 0 0 1 0 0\n' '^ret\|^error'
	grep -q '^error' "$(run_dir)/frames/cmd.out" && die "set_cam: $(grep '^error' "$(run_dir)/frames/cmd.out")"
	# Right after a teleport the old camera can still be the one drawn for
	# a few frames: read it back for up to 5 s.
	tries=0
	while :; do
		sleep 0.5
		got=$(final_cam)
		py -c '
import sys
want = [float(v) for v in sys.argv[1:7]]; got = [float(v) for v in sys.argv[-1].split()]
sys.exit(0 if all(abs(a - b) < 0.02 for a, b in zip(want, got)) else 1)' "$@" "$got" && break
		tries=$((tries + 1))
		[ $tries -lt 10 ] || die "set_cam: the rendered camera is at $got, not $* (after 5 s)"
	done
	echo "camera at $got"
}

# calls N 'LINES': sends trainer commands (printf format) and waits up to 6 s
# for N reply lines; fails on an error reply or fewer replies.
calls() {
	f=$(run_dir)/frames
	: > "$f/cmd.out"
	printf "$2" > "$f/cmd"
	k=0
	while [ $k -lt 60 ] && [ "$(grep -c '^ret\|^error' "$f/cmd.out")" -lt "$1" ]; do
		sleep 0.1
		k=$((k + 1))
	done
	grep -q '^error' "$f/cmd.out" && die "trainer: $(grep '^error' "$f/cmd.out")"
	[ "$(grep -c '^ret' "$f/cmd.out")" -ge "$1" ] || die "trainer: $(grep -c '^ret' "$f/cmd.out") of $1 replies after 6 s"
}

# The cells of the Nth reply, from 1.
reply() { awk -v n="$1" '/^ret/ && ++k == n { print $2, $3, $4, $5 }' "$(run_dir)/frames/cmd.out"; }

# An entity is two cells; the car helpers write one as a single word, A:B.
cells_of() { echo "${1%:*} ${1#*:}"; }

# The player's ped (PLAYER_PED_ID), as two cells.
player_ped() {
	calls 1 'ncall 0x6471F11FF69D8A77\n'
	reply 1 | awk '{ print $1, $2 }'
}

# The player's last vehicle (GET_PLAYERS_LAST_VEHICLE): prints its handle,
# A:B; fails unless DOES_ENTITY_EXIST says it is there.
last_car() {
	calls 1 'ncall 0xF4F4E615D069188D\n'
	h=$(reply 1 | awk '{ print $1 ":" $2 }')
	[ "$h" != 0x0:0x0 ] || die "last_car: the player has no last vehicle"
	calls 1 "ncall 0xD1F0E9882BD42914 $(cells_of "$h")\n"
	[ "$(reply 1 | awk '{ print $1 }')" = 0x1 ] || die "last_car: $h does not exist"
	echo "$h"
}

# Model keys are 64-bit (GET_ENTITY_MODEL gives one); a 32-bit name hash is
# not a model here. Entities are only created through the async create
# natives, which need a script task type token and a pinned task the
# trainer can't provide, so a car is moved, not spawned: place_car
# HANDLE X Y Z HEADING puts car HANDLE there (SET_ENTITY_COORDS,
# SET_ENTITY_HEADING, SET_VEHICLE_ON_GROUND_PROPERLY), heading in radians
# counter-clockwise from +y; fails unless it then stands within 1 m of X Y.
place_car() {
	v=$(cells_of "$1")
	shift
	cells=$(py -c '
import sys, struct
b = lambda x: struct.unpack("<I", struct.pack("<f", float(x)))[0]
x, y, z, h = sys.argv[1:5]
print("0x%x 0x%x 0x%x 0x%x" % (b(x) | b(y) << 32, b(z), b(h), b(-1.0)))' "$@")
	read -r xy z hd m1 <<CELLS
$cells
CELLS
	calls 4 "ncall 0xF9F5FD94F97BC258 $v $xy $z 0 0 0 0 $m1\nncall 0xBA3B9AE430D463F9 $v $hd\nncall 0xFE1F80AD8D9CCCDA $v 0 0 0\nncall 0x6C660BB25792A0F9 $v 0\n"
	got=$(reply 4 | py -c '
import sys, struct
f = lambda u: struct.unpack("<f", struct.pack("<I", u & 0xffffffff))[0]
c = [int(x, 16) for x in sys.stdin.read().split()]
print("%.3f %.3f %.3f" % (f(c[0]), f(c[0] >> 32), f(c[1])))')
	py -c '
import sys
x, y = float(sys.argv[1]), float(sys.argv[2]); g = [float(v) for v in sys.argv[3].split()]
sys.exit(0 if (g[0] - x) ** 2 + (g[1] - y) ** 2 < 1 else 1)' "$1" "$2" "$got" || die "place_car: the car is at $got, not $1 $2"
	echo "car at $got"
}

# enter_car HANDLE: the player into car HANDLE's driver seat
# (SET_PED_INTO_VEHICLE, seat -1); fails unless IS_PED_IN_VEHICLE then says so.
enter_car() {
	p=$(player_ped)
	v=$(cells_of "$1")
	calls 1 "ncall 0x61E3F9C208A4F29D $p $v 0xffffffffffffffff\n"
	k=0
	while :; do
		calls 1 "ncall 0xD86446245C11B5F8 $p $v 0 0 0\n"
		[ "$(reply 1 | awk '{ print $1 }')" = 0x1 ] && return 0
		k=$((k + 1))
		[ $k -lt 20 ] || die "enter_car: the player is not in $1 after 2 s"
		sleep 0.1
	done
}

# car_lights HANDLE on|full|off: car HANDLE's engine on (SET_VEHICLE_ENGINE_ON,
# instantly) and its headlights forced on (SET_VEHICLE_LIGHTS 2), on with
# full beam (SET_VEHICLE_FULLBEAM), or forced off (SET_VEHICLE_LIGHTS 1).
car_lights() {
	v=$(cells_of "$1")
	case "$2" in
		on) calls 3 "ncall 0x3465D18749B305EB $v 1 1 0\nncall 0x9408EC238C9C66B2 $v 0\nncall 0x6AD351829D60F5F1 $v 2\n" ;;
		full) calls 3 "ncall 0x3465D18749B305EB $v 1 1 0\nncall 0x6AD351829D60F5F1 $v 2\nncall 0x9408EC238C9C66B2 $v 1\n" ;;
		off) calls 2 "ncall 0x9408EC238C9C66B2 $v 0\nncall 0x6AD351829D60F5F1 $v 1\n" ;;
		*) die "car_lights: on, full or off, not '$2'" ;;
	esac
}
