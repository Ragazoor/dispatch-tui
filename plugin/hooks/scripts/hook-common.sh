# hook-common.sh — sourced by task-status-hook and pr-gate-hook.

# Capture occurrence before parsing stdin or waiting on another hook call.
# EPOCHREALTIME is a Bash 5 builtin. Older shells already require jq here.
stamp_hook_time() {
    local instant
    if [[ -n "${EPOCHREALTIME:-}" ]]; then
        instant=${EPOCHREALTIME/./}
        DISPATCH_HOOK_TIME_MS=${instant:0:13}
    else
        DISPATCH_HOOK_TIME_MS=$(jq -nr 'now * 1000 | floor')
    fi
    export DISPATCH_HOOK_TIME_MS
}

# The data directory these hooks write in: the board's, which it publishes on
# its tmux session, then the operator's, then the default. Empty when none
# names one (AHookThatResolvesNoTaskSaysSo in docs/specs/agent-health.allium).
data_dir() {
    local data="${DISPATCH_BOARD_DATA_DIR:-${DISPATCH_DATA_DIR:-}}"
    if [ -z "$data" ]; then
        case "${XDG_DATA_HOME:-}" in
            /*) data="$XDG_DATA_HOME/dispatch" ;;
            *) case "${HOME:-}" in /*) data="$HOME/.local/share/dispatch" ;; esac ;;
        esac
    fi
    echo "$data"
}

# Says that no task id resolved, on stderr and in hooks.log in the data
# directory, where the operator can read it. $1 says what the hook skipped;
# CWD is the payload's.
no_task() {
    local name="${0##*/}"
    local line="$name: no task id (missing or invalid DISPATCH_TASK_ID UUIDv7); $1"
    local data size
    data=$(data_dir)
    echo "$line" >&2
    if [ -z "$data" ]; then
        echo "$name: no data directory (\$HOME is not absolute); hooks.log not written" >&2
        return
    fi
    local log="$data/hooks.log"
    if [ -f "$log" ] && size=$(wc -c <"$log") && [ "$size" -ge 262144 ] \
        && ! mv -f "$log" "$log.1"; then
        echo "$name: cannot move $log aside" >&2
    fi
    if ! printf '%s %s (cwd %s)\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" "${CWD:-?}" >>"$log"; then
        echo "$name: cannot append to $log" >&2
    fi
}

dispatch_uuid() {
    [[ "$1" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$ ]]
}

# Publish a complete file atomically. Concurrent starts may only confirm the
# same binding. A different harness conversation needs a new Dispatch UUID.
bind_conversation() (
    local key="${DISPATCH_SESSION_ID:-}" dir="$HOME/.local/state/dispatch/bindings" temp
    dispatch_uuid "$key" && [[ "$1" =~ ^[A-Za-z0-9_][A-Za-z0-9_-]*$ ]] || {
        echo "invalid Dispatch session UUID or harness conversation id" >&2
        exit 1
    }
    umask 077
    mkdir -p "$dir" || exit 1
    # Keep the original one-line token readable by older boards. Publish
    # the harness separately, with the same write-once guarantee.
    local suffix value
    for suffix in "" ".harness"; do
        value=$1
        if [[ -n "$suffix" ]]; then value=$2; fi
        temp=$(mktemp "$dir/.binding.XXXXXXXX") || exit 1
        trap 'rm -f "$temp"' EXIT
        printf '%s\n' "$value" > "$temp" || exit 1
        if ! ln "$temp" "$dir/$key$suffix" 2>/dev/null && ! cmp -s "$temp" "$dir/$key$suffix"; then
            echo "cannot bind Dispatch session $key to a different conversation or harness" >&2
            exit 1
        fi
        rm -f "$temp"
    done
    rm -f "$HOME/.local/state/dispatch/first-resume/$key"
)
