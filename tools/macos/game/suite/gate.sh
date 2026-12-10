#!/bin/sh
# gate: the game test suite as a landing check. Runs `cargo xtask suite run
# --launch` on this checkout (the enabled spots and tests of spots.toml),
# closes the game afterwards and prints a short summary: pass/fail counts and
# the failing tests with their values. Exits 0 only when every test passed;
# 1 when a test failed or errored or the run broke; 2 when it refused to run
# (a setup error).
#
# With MACBOX_SUITE_RATCHET=1 it runs every test of the chosen spots (or
# MACBOX_SUITE_TESTS) and `cargo xtask suite ratchet check` decides instead:
# 0 when no test is worse than the baseline of accepted main runs, and the
# run then joins the baseline (`ratchet accept`); 1 when a test got worse; a
# refusal (2) when a test errored, the run broke off or the machine was busy
# (docs/suite.md, "The ratchet"). When tests are worse, it runs only those
# once more and blocks only if they are worse again.
#
# The owner's override: a line `<sha> [reason]` in the override file
# ($SOMMELIER_RUNS/landing.override) naming a commit of the batch makes the
# gate run the suite as usual but pass (the ratchet accepts the run); a line
# `<sha> skip [reason]` passes without running it.
#
# What it tells the hub: with SOMMELIER_BIN, SOMMELIER_URL and
# SOMMELIER_ORCH_TOKEN set (as in the lander's lander.env) it posts plain
# lines with `sommelier send CHAT ... --topic gate`: every owner override
# with its reason and what it overrode, one verdict line per batch, when it
# starts and stops waiting for the Mac, and the gated tests with those left
# out (gate-left-out.txt) whenever that list changes. Without them it posts
# nothing. A failed post never changes the verdict.
#
# Meant as Sommelier's repository check (docs/sommelier.md):
#   SOMMELIER_REPO_CHECK='sh tools/macos/game/suite/gate.sh'
#
# It never runs next to another game: it takes Sommelier's run lock (the
# folder $SOMMELIER_RUNS/.lock with pid, label and secs, the same lock its
# run-title.sh and the lander's hardware tests take). It waits, without a
# time limit, as long as:
#   - the hold file exists ($MACBOX_SUITE_HOLD, default ~/.macbox-suite-hold);
#   - Sommelier's pause file $SOMMELIER_RUNS/.pause exists;
#   - the game already runs (someone is playing);
#   - the run lock is taken by a live owner.
# Waiting holds up the lander, so nothing lands meanwhile, and no batch is
# blamed for it; a line every 10 minutes says why it waits. It refuses only
# when SOMMELIER_RUNS is not set or jq is missing.
# Every refusal prints exactly one line that starts with the fixed marker
#   macbox-gate: refused: <reason>
# so the lander can retry instead of splitting the batch: add
# `macbox-gate: refused` to LANDER_INFRA_PATTERNS (docs/sommelier.md). Output
# the gate relays from the suite has that marker defused, so only the gate's
# own refusal matches.
#
# Settings:
#   SOMMELIER_RUNS       Sommelier's runs folder (required: it holds the lock)
#   MACBOX_SUITE_SPOTS   spot ids, comma-separated (default: the enabled spots)
#   MACBOX_SUITE_TESTS   tests as spot:test, comma-separated (default: the
#                        enabled tests)
#   MACBOX_SUITE_ENV     extra launch environment, "VAR=value ..."
#   MACBOX_SUITE_RATCHET=1  judge by the ratchet (above)
#   MACBOX_SUITE_BASELINE   the ratchet's baseline file
#                        ($SOMMELIER_RUNS/suite-baseline.json)
#   MACBOX_SUITE_OVERRIDE   the owner's override file
#                        ($SOMMELIER_RUNS/landing.override)
#   MACBOX_GATE_BASE     where the batch starts for the override (origin/main)
#   MACBOX_SUITE_CONTENDED_CPU  other processes' CPU (percent of one core)
#                        above which a test counts as contended (200)
#   MACBOX_GATE_SECS     the run time written to the lock for Sommelier's
#                        watchdog (1500)
#   GAME_OUT             as in ../lib.sh; results and frames go to
#                        $GAME_OUT/suite/<time>/ and stay on this Mac
#   MACBOX_GATE_POLL     seconds between checks while it waits (60)
#   MACBOX_GATE_ASSUME_RUNNING=1  treat the game as running (tests the wait
#                        without a game)
#   SOMMELIER_BIN, SOMMELIER_URL, SOMMELIER_ORCH_TOKEN (a token file)
#                        where and as whom it posts (above)

ROOT=$(cd "$(dirname "$0")/../../../.." && pwd)
GAME_OUT=${GAME_OUT:-$HOME/Library/Caches/macbox-gdk/game}
HOLD=${MACBOX_SUITE_HOLD:-$HOME/.macbox-suite-hold}
SHA=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null)
SHORT=$(printf '%.12s' "$SHA")

# Posts one plain line to the hub (topic gate), or quietly nothing when the
# client, the hub or the token is not set. Fails (status 1) only for the
# caller's bookkeeping; the gate goes on either way.
post() {
	[ -n "${SOMMELIER_BIN:-}" ] && [ -x "$SOMMELIER_BIN" ] && [ -n "${SOMMELIER_URL:-}" ] && [ -n "${SOMMELIER_ORCH_TOKEN:-}" ] || return 1
	body=$(printf '%s' "$*" | tr '\n\t' '  ' | tr -d '\000-\037' | cut -c1-590)
	SOMMELIER_TOKEN_FILE=$SOMMELIER_ORCH_TOKEN perl -e 'alarm shift; exec @ARGV' 20 \
		"$SOMMELIER_BIN" send CHAT "$body" --topic gate >/dev/null 2>&1
}

# The batch's verdict on the hub: one line.
verdict() {
	post "gate $SHORT: $*"
}

# A path with ~ for the home folder (what the hub may see).
tildify() {
	case $1 in
	"$HOME"/*) printf '~/%s' "${1#"$HOME"/}" ;;
	*) printf '%s' "$1" ;;
	esac
}

refuse() {
	echo "macbox-gate: refused: $*"
	verdict "not judged: ${WHY:-$*}; the lander tries again"
	exit 2
}

# Relays suite output with the refusal marker defused (the lander matches it
# without regard to case).
relay() {
	sed 's/[Gg][Aa][Tt][Ee]: [Rr][Ee][Ff][Uu][Ss][Ee][Dd]/gate (relayed) refused/g'
}

# The same check as game_running in ../lib.sh.
game_running() {
	[ "${MACBOX_GATE_ASSUME_RUNNING:-0}" = 1 ] && return 0
	pgrep -f 'gdk-run[.]exe' >/dev/null
}

[ -n "${SOMMELIER_RUNS:-}" ] || refuse "SOMMELIER_RUNS is not set (the folder of Sommelier's run lock)"
command -v jq >/dev/null || refuse "jq is missing (it reads results.json)"
LOCK=$SOMMELIER_RUNS/.lock
RATCHET=${MACBOX_SUITE_RATCHET:-0}
BASELINE=${MACBOX_SUITE_BASELINE:-$SOMMELIER_RUNS/suite-baseline.json}
OVERRIDE=${MACBOX_SUITE_OVERRIDE:-$SOMMELIER_RUNS/landing.override}

xtask() {
	(cd "$ROOT" && cargo run --quiet --package xtask -- "$@")
}

# The tests this gate runs, comma-separated: MACBOX_SUITE_TESTS, else the
# enabled tests (in ratchet mode all tests) of the chosen spots.
gated_tests() {
	if [ -n "${MACBOX_SUITE_TESTS:-}" ]; then
		printf '%s\n' "$MACBOX_SUITE_TESTS"
		return
	fi
	xtask suite list 2>/dev/null | awk -v spots=",${MACBOX_SUITE_SPOTS:-}," -v all="$RATCHET" '
		/^\[/ {
			id = $0; sub(/^\[[a-z ]*\] /, "", id); sub(/:.*/, "", id)
			use = (spots == ",," ? $0 ~ /^\[on/ : index(spots, "," id ",") > 0)
			next
		}
		use && (all == 1 || $0 ~ /^ *\[on/) { t = $0; sub(/^ *\[[a-z ]*\] /, "", t); sub(/ .*/, "", t); print t }
	' | paste -s -d, -
}

# The gated tests and those left out with their reasons
# (gate-left-out.txt), posted when the list changed since the last post.
post_tests() {
	[ -n "${SOMMELIER_BIN:-}" ] && [ -n "${SOMMELIER_URL:-}" ] && [ -n "${SOMMELIER_ORCH_TOKEN:-}" ] || return 0
	left=$(sed -e '/^[[:space:]]*#/d' -e '/^[[:space:]]*$/d' "$ROOT/tools/macos/game/suite/gate-left-out.txt" 2>/dev/null \
		| awk '{ id = $1; $1 = ""; sub(/^ +/, ""); printf "%s%s (%s)", (n++ ? "; " : ""), id, $0 }')
	msg="gate tests: $(gated_tests | sed 's/,/, /g') | left out: ${left:-none}"
	last=$SOMMELIER_RUNS/gate-tests.posted
	[ "$(cat "$last" 2>/dev/null)" = "$msg" ] && return 0
	post "$msg" && printf '%s\n' "$msg" > "$last"
}

# The commit being gated, for the lander log (the sha to name in the
# override file).
echo "macbox-gate: gating $SHA"
post_tests
over=none
if [ -s "$OVERRIDE" ]; then
	over=$(xtask suite override --file "$OVERRIDE" --base "${MACBOX_GATE_BASE:-origin/main}" 2>&1 | tail -1)
	case $over in
	run\ * | skip\ * | none) ;;
	*)
		echo "suite: could not read the override file: $over" | relay
		over=none
		;;
	esac
fi
# `run|skip <sha> [reason]`.
OSHA=$(printf '%s\n' "$over" | awk '{ print $2 }')
OWHY=$(printf '%s\n' "$over" | cut -s -d' ' -f3-)
case $over in
skip\ *)
	echo "macbox-gate: overridden by owner for $OSHA (suite not run)"
	post "owner override for $OSHA: suite not run (skip). Reason: ${OWHY:-none given}"
	verdict "passed by owner override, suite not run"
	exit 0
	;;
esac

# The owner's override for a run that does not pass: say so, here and on
# the hub with what it overrode ($OVERRODE), and pass.
overridden() {
	reset=
	if [ "$RATCHET" = 1 ] && [ -s "${R:-}" ]; then
		xtask suite ratchet accept "$R" --baseline "$BASELINE" --reset-anchors 2>&1 | relay
		reset="; the ratchet accepted the run and moved its anchors to it"
	fi
	echo "macbox-gate: overridden by owner for $OSHA"
	post "owner override for $OSHA. Reason: ${OWHY:-none given}. It overrode: ${OVERRODE:-?}$reset"
	verdict "passed by owner override (blocked: ${OVERRODE:-?})"
	exit 0
}

# The override was not needed: say so.
not_needed() {
	echo "macbox-gate: overridden by owner for $OSHA (passed anyway)"
	post "owner override for $OSHA not needed: the run passed. Reason given: ${OWHY:-none}"
}

POLL=${MACBOX_GATE_POLL:-60}

# The first reason not to start a game, or nothing.
busy() {
	if [ -e "$HOLD" ]; then
		echo "the owner's hold file $(tildify "$HOLD") exists"
	elif [ -e "$SOMMELIER_RUNS/.pause" ]; then
		echo "Sommelier's pause file $(tildify "$SOMMELIER_RUNS/.pause") exists"
	elif game_running; then
		echo "the game is already running (someone is playing)"
	fi
}

# Waits until nothing keeps the game from starting, saying why every 10
# minutes here, and once on the hub when it starts and when it resumes.
wait_free() {
	since=0
	while why=$(busy) && [ -n "$why" ]; do
		[ $since = 0 ] && post "gate waiting: $why"
		[ $((since % 600)) -lt "$POLL" ] && echo "macbox-gate: waiting ($since s): $why"
		sleep "$POLL"
		since=$((since + POLL))
	done
	[ $since -gt 0 ] && post "gate resumed after $((since / 60)) min"
}
wait_free

# Sommelier's run lock, taken over from an owner that is gone, as in its
# run-title.sh.
mkdir -p "$SOMMELIER_RUNS"
waited=0
until mkdir "$LOCK" 2>/dev/null; do
	owner=$(cat "$LOCK/pid" 2>/dev/null)
	if [ -n "$owner" ] && ! kill -0 "$owner" 2>/dev/null; then
		rm -rf "$LOCK"
		continue
	fi
	label=$(cat "$LOCK/label" 2>/dev/null)
	[ $waited = 0 ] && post "gate waiting: the Mac's run lock is held by '$label'"
	[ $((waited % 600)) -lt 5 ] && echo "macbox-gate: waiting ($waited s): the run lock is held by '$label'"
	sleep 5
	waited=$((waited + 5))
done
[ $waited -gt 0 ] && post "gate resumed after $((waited / 60)) min"
echo $$ > "$LOCK/pid"
echo game-suite > "$LOCK/label"
echo "${MACBOX_GATE_SECS:-1500}" > "$LOCK/secs"
release() {
	[ "$(cat "$LOCK/pid" 2>/dev/null)" = $$ ] && rm -rf "$LOCK"
}
trap release EXIT
trap 'exit 130' INT TERM

# Someone may have started playing while this waited for the lock: wait
# again without holding it, then take it again.
while [ -n "$(busy)" ]; do
	release
	wait_free
	until mkdir "$LOCK" 2>/dev/null; do sleep 5; done
	echo $$ > "$LOCK/pid"
	echo game-suite > "$LOCK/label"
	echo "${MACBOX_GATE_SECS:-1500}" > "$LOCK/secs"
done

# A Wine session left over from an earlier run (an orphaned winedevice.exe)
# makes every new launch in the same prefix hang without a window: end it.
# Only this prefix; Wine apps in other prefixes are not touched.
ws=$(dirname "${WINE:-$ROOT/target/wine-cx/bin/wine}")/wineserver
[ -x "$ws" ] && WINEPREFIX=${WINEPREFIX:-$HOME/Library/Caches/macbox-gdk/wineprefix} "$ws" -k 2>/dev/null

# From here on the game is ours: close it however the run ends.
trap 'sh "$ROOT/tools/macos/game/stop.sh" >/dev/null 2>&1; release' EXIT

OUT=$GAME_OUT/suite/$(date +%Y%m%d-%H%M%S)
mkdir -p "$OUT"
cd "$ROOT" || exit 1
set -- suite run --launch --out "$OUT"
[ -n "${MACBOX_SUITE_SPOTS:-}" ] && set -- "$@" --spots "$MACBOX_SUITE_SPOTS"
if [ -n "${MACBOX_SUITE_TESTS:-}" ]; then
	set -- "$@" --tests "$MACBOX_SUITE_TESTS"
elif [ "$RATCHET" = 1 ]; then
	set -- "$@" --all-tests
fi
[ -n "${MACBOX_SUITE_ENV:-}" ] && set -- "$@" --env "$MACBOX_SUITE_ENV"
# Build the game first: the suite's launch builds too, but inside its wait for
# the game window, which a cold build in a fresh checkout outlasts.
if ! cargo build --quiet --release -p gdk-run --features diagnostics --target x86_64-pc-windows-gnullvm > "$OUT/build.log" 2>&1; then
	echo "suite: the game build failed, last lines of $OUT/build.log:"
	tail -5 "$OUT/build.log" | cut -c1-200 | relay
	OVERRODE="the game build failed"
	[ "$over" != none ] && overridden
	verdict "blocked: the game build failed"
	exit 1
fi
R=$OUT/results.json
if ! cargo run --quiet --package xtask -- "$@" > "$OUT/gate.log" 2>&1; then
	echo "suite: the run itself failed, last lines of $OUT/gate.log:"
	tail -5 "$OUT/gate.log" | cut -c1-200 | relay
	OVERRODE="the suite run broke off"
	[ "$over" != none ] && overridden
	verdict "blocked: the suite run broke off"
	exit 1
fi

[ -s "$R" ] || {
	echo "suite: no results.json in $OUT"
	OVERRODE="the run left no results"
	[ "$over" != none ] && overridden
	verdict "blocked: the run left no results"
	exit 1
}
jq -r '
	def limits: [
		(.limits.min // empty | "min \(.)"),
		(.limits.max // empty | "max \(.)"),
		(.limits.max_moving // empty | "max_moving \(.)")
	] | join(", ");
	[.spots[]? as $s | $s.tests[]? | . + {full: "\($s.id):\(.id)"}] as $t
	| def n(s): $t | map(select(.status == s)) | length;
	"suite \(.state // "unknown"): \(n("pass")) pass, \(n("fail")) fail, \(n("error")) error, \(n("info")) info",
	(.error // empty | "  run error: \(tostring | gsub("\n"; " ") | .[0:200])"),
	(.load // empty | "  load: others avg \(.others_avg // "?")% peak \(.others_peak // "?")%, load1 peak \(.load1_peak // "?"), memory free min \(.mem_free_min // "?")%, gpu peak \(.gpu_peak // "?")%, contended \(.contended | length) of \(.tests)"),
	($t[] | select(.status != "pass" and .status != "info")
		| "  \(.status // "?" | ascii_upcase) \(.full) value \(.value // "none")"
		+ (limits | if . == "" then "" else " (\(.))" end)
		+ ((.note // "") | tostring | if . == "" then "" else ": \(gsub("\n"; " ") | .[0:160])" end))
' "$R" | relay
echo "  results and frames: $OUT"

if [ "$RATCHET" != 1 ]; then
	jq -e '.state == "done"
		and ([.spots[]?.tests[]?] | length > 0)
		and all(.spots[]?.tests[]?; .status == "pass" or .status == "info")' "$R" >/dev/null
	rc=$?
	if [ $rc != 0 ]; then
		# The failing tests in a few words: test, status, value, limit.
		OVERRODE=$(jq -r '[.spots[]? as $s | $s.tests[]? | select(.status != "pass" and .status != "info")
			| "\($s.id):\(.id) \(.status // "?") value \(.value // "none")"
			+ ([(.limits.min // empty | "min \(.)"), (.limits.max // empty | "max \(.)"), (.limits.max_moving // empty | "max_moving \(.)")]
				| join(", ") | if . == "" then "" else " (limit \(.))" end)]
			| if length == 0 then "the run did not finish" else join("; ") end' "$R")
		[ "$over" != none ] && overridden
		verdict "blocked: $OVERRODE"
		exit $rc
	fi
	[ "$over" != none ] && not_needed
	verdict "passed"
	exit 0
fi

# The ratchet's verdict on results file $1, written to $2 and relayed;
# sets rc and RLOG.
judge() {
	RLOG=$2
	xtask suite ratchet check "$1" --baseline "$BASELINE" > "$RLOG" 2>&1
	rc=$?
	relay < "$RLOG"
}
# The tests (spot:test) a ratchet log names as worse, comma-separated.
worse_tests() {
	sed -n 's/^ratchet: worse than the baseline: //p' "$1" | tr ',' '\n' | awk 'NF { print $1 }' | sort -u | paste -s -d, -
}

judge "$R" "$OUT/ratchet.log"
RERUN=
if [ $rc = 10 ]; then
	# A block can be noise: run only the blocking tests once more, in the
	# same game while it still runs (else a fresh one), and block only if
	# they block again. The first run with the rerun's results of those
	# tests in their place is what gets judged and accepted.
	RERUN=$(worse_tests "$RLOG")
	echo "macbox-gate: the ratchet blocks on $RERUN; running those tests once more"
	set -- suite run --out "$OUT/rerun" --spots "$(printf '%s\n' "$RERUN" | tr ',' '\n' | cut -d: -f1 | sort -u | paste -s -d, -)" --tests "$RERUN"
	game_running || set -- "$@" --launch
	[ -n "${MACBOX_SUITE_ENV:-}" ] && set -- "$@" --env "$MACBOX_SUITE_ENV"
	mkdir -p "$OUT/rerun"
	if cargo run --quiet --package xtask -- "$@" > "$OUT/rerun/gate.log" 2>&1 && [ -s "$OUT/rerun/results.json" ] \
		&& jq --slurpfile b "$OUT/rerun/results.json" '
			([$b[0].spots[]? as $s | $s.tests[]? | {key: "\($s.id):\(.id)", value: (. + {rerun: true})}] | from_entries) as $new
			| .spots |= map(.id as $s | .tests |= map($new["\($s):\(.id)"] // .))
			| .rerun = ($new | keys)' "$R" > "$OUT/results-rerun.json"; then
		R=$OUT/results-rerun.json
		judge "$R" "$OUT/ratchet-rerun.log"
		case $rc in
		0) echo "macbox-gate: not worse on the rerun ($RERUN): passing" ;;
		10) echo "macbox-gate: worse again on the rerun: $(worse_tests "$RLOG"): blocking" ;;
		esac
	else
		echo "macbox-gate: the rerun broke off (log: $OUT/rerun/gate.log): blocking on the first run"
	fi
fi
blocked=$(sed -n 's/^ratchet: blocked: //p' "$RLOG" | tail -1)
infra=$(sed -n 's/^ratchet: could not judge: //p' "$RLOG" | tail -1 | cut -c1-300)
case $infra in
*"machine busy"*) WHY="machine busy (other apps used the CPU during the run)" ;;
?*) WHY="the run could not be judged (a test errored or the run did not finish)" ;;
esac
again=
[ -n "$RERUN" ] && again=" (also on a rerun of those tests)"
OVERRODE="${blocked:-$WHY}$again"
[ $rc != 0 ] && [ "$over" != none ] && overridden
case $rc in
0)
	xtask suite ratchet accept "$R" --baseline "$BASELINE" 2>&1 | relay
	[ "$over" != none ] && not_needed
	if [ -n "$RERUN" ]; then verdict "passed (not worse on a rerun of $RERUN)"; else verdict "passed"; fi
	exit 0
	;;
11) refuse "the suite could not be judged: $infra" ;;
*)
	verdict "blocked: $OVERRODE"
	exit 1
	;;
esac
