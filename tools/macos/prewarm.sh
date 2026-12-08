#!/bin/sh
# Pre-translate and pre-compile all created pipelines for a title into the
# on-disk DXIL and Metal binary archive caches before playing.
#
# Usage:
#   tools/macos/prewarm.sh /path/to/your/title/executable.exe [extra run.sh args...]
#
# Optional environment overrides:
#   MACBOX_PREWARM_TIMEOUT=600   max seconds to wait (default: 600)
#   MACBOX_KEYS='30:Enter:0.6'   auto-advance past a title screen during prewarm
#   MACBOX_CACHE_DIR=...         custom DXIL shader cache path
#   MACBOX_METAL_CACHE=...       custom Metal binary archive cache path
set -eu
cd "$(dirname "$0")/../.."
d() { eval "[ -n \"\${$1+x}\" ]" || export "$1=$2"; }
if [ -f "$PWD/.env" ]; then
    while IFS= read -r _line || [ -n "$_line" ]; do
        _line="${_line%"$(printf '\r')"}"
        case "$_line" in
            ''|'#'*) continue ;;
            export\ *) _line="${_line#export }" ;;
        esac
        case "$_line" in
            *=*)
                _k="${_line%%=*}"
                _v="${_line#*=}"
                _k="${_k#"${_k%%[![:space:]]*}"}"
                _k="${_k%"${_k##*[![:space:]]}"}"
                case "$_v" in
                    \"*\") _v="${_v#\"}"; _v="${_v%\"}" ;;
                    \'*\') _v="${_v#\'}"; _v="${_v%\'}" ;;
                esac
                case "$_k" in
                    ''|[0-9]*|*[!A-Za-z0-9_]*) continue ;;
                esac
                d "$_k" "$_v"
                ;;
        esac
    done < "$PWD/.env"
    unset _line _k _v
fi
if [ $# -ge 1 ]; then
    EXE="$1"
    shift
elif [ -n "${MACBOX_EXE:-}" ]; then
    EXE="$MACBOX_EXE"
else
    echo "Usage: $0 /path/to/your/title/executable.exe [extra run.sh args...]" >&2
    exit 1
fi
TIMEOUT="${MACBOX_PREWARM_TIMEOUT:-600}"
LOG="$(mktemp -t macbox-prewarm.XXXXXX.log)"
trap 'rm -f "$LOG"' EXIT

echo "macbox prewarm: launching with MACBOX_PREWARM_ALL=1 (timeout=${TIMEOUT}s)..."
echo "macbox prewarm: waiting for title to create and compile all pipelines..."

MACBOX_GPU="${MACBOX_GPU:-metal}" \
MACBOX_PREWARM_ALL=1 \
MACBOX_LOG=info \
MACBOX_METAL_RETINA=0 \
MACBOX_WINDOW_MAX="${MACBOX_WINDOW_MAX:-1280x720}" \
  tools/macos/run.sh run --execute "$EXE" "$@" >"$LOG" 2>&1 &
PID=$!

IS_TTY=0
[ -t 1 ] && IS_TTY=1

fmt_time() {
    t="$1"
    if [ "$t" -ge 60 ]; then
        printf '%dm%02ds' "$((t / 60))" "$((t % 60))"
    else
        printf '%ds' "$t"
    fi
}

parse_log() {
    awk '
        {
            gsub(/\033\[[0-9;]*m/, "")
            lines++
        }
        /prewarm progress/ {
            if (match($0, /done=[0-9]+/)) done = substr($0, RSTART + 5, RLENGTH - 5) + 0
            if (match($0, /total=[0-9]+/)) total = substr($0, RSTART + 6, RLENGTH - 6) + 0
            if (match($0, /waiting=[0-9]+/)) waiting = substr($0, RSTART + 8, RLENGTH - 8) + 0
            if (match($0, /made=\[[0-9, ]+\]/)) {
                made = substr($0, RSTART + 5, RLENGTH - 5)
                gsub(/ /, "", made)
            }
            if (match($0, /refused=\[[0-9, ]+\]/)) {
                ref = substr($0, RSTART + 8, RLENGTH - 8)
                gsub(/ /, "", ref)
            }
        }
        /pipelines=\[[0-9, ]+\]/ {
            if (match($0, /pipelines=\[[0-9, ]+\]/)) {
                pipes = substr($0, RSTART + 10, RLENGTH - 10)
                gsub(/ /, "", pipes)
            }
        }
        /host pipelines all made/ {
            all_made = 1
        }
        END {
            printf "%d %d %d %s %s %s %d %d\n",
                done + 0, total + 0, waiting + 0,
                (made != "" ? made : "-"),
                (ref != "" ? ref : "-"),
                (pipes != "" ? pipes : "-"),
                all_made + 0, lines + 0
        }
    ' "$LOG" 2>/dev/null || echo "0 0 0 - - - 0 0"
}

render_bar() {
    pct="$1"
    awk -v pct="$pct" 'BEGIN {
        w = 28
        fill = int((pct * w + 50) / 100)
        if (fill < 0) fill = 0
        if (fill > w) fill = w
        out = ""
        for (i = 0; i < w; i++) out = out (i < fill ? "█" : "░")
        printf "[%s]", out
    }'
}

ELAPSED=0
IDLE=0
COMPILE_START=""
LAST_SIG=""
LAST_PRINT_AT=0
DONE=0
TOTAL=0
WAITING=0
MADE="-"
REFUSED="-"
PIPES="-"
ALL_MADE=0
COMPLETED=0

while kill -0 "$PID" 2>/dev/null && [ "$ELAPSED" -lt "$TIMEOUT" ]; do
    sleep 1
    ELAPSED=$((ELAPSED + 1))

    set -- $(parse_log)
    DONE="$1"
    TOTAL="$2"
    WAITING="$3"
    MADE="$4"
    REFUSED="$5"
    PIPES="$6"
    ALL_MADE="$7"
    LINES="$8"

    if [ "$TOTAL" -gt 0 ] && [ "$DONE" -gt 0 ] && [ -z "$COMPILE_START" ]; then
        COMPILE_START=$((ELAPSED - 1))
    fi

    SIG="${DONE}:${TOTAL}:${WAITING}:${PIPES}:${ALL_MADE}"
    if [ "$SIG" != "$LAST_SIG" ] || [ "$WAITING" -gt 0 ]; then
        IDLE=0
        LAST_SIG="$SIG"
    elif [ "$TOTAL" -gt 0 ] || [ "$PIPES" != "-" ]; then
        IDLE=$((IDLE + 1))
    fi

    ELAPSED_FMT="$(fmt_time "$ELAPSED")"
    if [ "$TOTAL" -gt 0 ]; then
        PCT=$((DONE * 100 / TOTAL))
        [ "$PCT" -gt 100 ] && PCT=100
        BAR="$(render_bar "$PCT")"
        EXTRA=""
        if [ "$MADE" != "-" ]; then
            EXTRA="  made:$MADE"
        elif [ "$PIPES" != "-" ]; then
            EXTRA="  made:$PIPES"
        fi
        if [ "$WAITING" -gt 0 ]; then
            RATE_ETA=""
            if [ -n "$COMPILE_START" ] && [ "$ELAPSED" -gt "$COMPILE_START" ] && [ "$DONE" -gt 0 ]; then
                C_ELAPSED=$((ELAPSED - COMPILE_START))
                RATE_ETA=$(awk -v d="$DONE" -v w="$WAITING" -v dt="$C_ELAPSED" 'BEGIN {
                    r = d / dt
                    if (r > 0.05) {
                        eta = int(w / r + 0.5)
                        if (eta >= 60) printf "  %.1f/s  ETA %dm%02ds", r, int(eta / 60), eta % 60
                        else printf "  %.1f/s  ETA %ds", r, eta
                    }
                }')
            fi
            STATUS=$(printf '%s %3d%%  %d/%d  queue:%d%s%s  (%s)' \
                "$BAR" "$PCT" "$DONE" "$TOTAL" "$WAITING" "$RATE_ETA" "$EXTRA" "$ELAPSED_FMT")
        else
            STATUS=$(printf '%s %3d%%  %d/%d  flushing caches (%d/20s)%s  (%s)' \
                "$BAR" "$PCT" "$DONE" "$TOTAL" "$IDLE" "$EXTRA" "$ELAPSED_FMT")
        fi
    else
        case $((ELAPSED % 4)) in
            0) SP="|" ;;
            1) SP="/" ;;
            2) SP="-" ;;
            3) SP="\\" ;;
        esac
        if [ "$LINES" -le 1 ]; then
            PHASE="building / starting Wine..."
        else
            PHASE="loading title & discovering pipelines..."
        fi
        if [ "$PIPES" != "-" ]; then
            PHASE="$PHASE  made:$PIPES"
        fi
        STATUS=$(printf '  [%s] %s  (%s)' "$SP" "$PHASE" "$ELAPSED_FMT")
    fi

    if [ "$IS_TTY" -eq 1 ]; then
        printf '\r\033[K%s' "$STATUS"
    else
        KEY_SIG="${DONE}:${TOTAL}:${WAITING}:${PHASE:-}"
        if [ "$KEY_SIG" != "${LAST_LOG_SIG:-}" ] || [ $((ELAPSED - LAST_PRINT_AT)) -ge 5 ]; then
            printf '%s\n' "$STATUS"
            LAST_LOG_SIG="$KEY_SIG"
            LAST_PRINT_AT="$ELAPSED"
        fi
    fi

    # Stop cleanly once no pipelines remain queued and idle for 20s so binary
    # archive shards finish flushing to disk.
    if [ "$IDLE" -ge 20 ] && { [ "$ALL_MADE" -eq 1 ] || { [ "$TOTAL" -gt 0 ] && [ "$WAITING" -eq 0 ]; }; }; then
        COMPLETED=1
        break
    fi
done

[ "$IS_TTY" -eq 1 ] && printf '\n'

if [ "$COMPLETED" -eq 1 ]; then
    SUMMARY="done=$DONE/$TOTAL"
    [ "$MADE" != "-" ] && SUMMARY="$SUMMARY made=$MADE"
    [ "$REFUSED" != "-" ] && SUMMARY="$SUMMARY refused=$REFUSED"
    echo "macbox prewarm: all created pipelines compiled ($SUMMARY) in $(fmt_time "$ELAPSED")!"
elif [ "$ELAPSED" -ge "$TIMEOUT" ]; then
    echo "macbox prewarm: timed out after ${TIMEOUT}s (done=$DONE/$TOTAL waiting=$WAITING); saving whatever finished." >&2
else
    echo "macbox prewarm: process exited early after $(fmt_time "$ELAPSED") (done=$DONE/$TOTAL waiting=$WAITING)." >&2
    if [ -s "$LOG" ]; then
        echo "--- last 25 log lines ---" >&2
        tail -n 25 "$LOG" >&2
    fi
fi

kill -TERM "$PID" 2>/dev/null || true
wait "$PID" 2>/dev/null || true
if [ "$COMPLETED" -eq 0 ] && [ "$DONE" -eq 0 ]; then
    exit 1
fi
echo "macbox prewarm: done. Your shader and Metal caches are now warm."
