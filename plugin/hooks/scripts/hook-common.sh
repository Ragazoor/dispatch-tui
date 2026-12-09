# hook-common.sh — sourced by task-status-hook and pr-gate-hook.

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
# directory, where the operator can read it. $1 names the hook, $2 what it
# skipped; CWD is the payload's.
no_task() {
    local line="$1: no task id from DISPATCH_TASK_ID, the branch or the cwd; $2"
    local data size
    data=$(data_dir)
    echo "$line" >&2
    if [ -z "$data" ]; then
        echo "$1: no data directory (\$HOME is not absolute); hooks.log not written" >&2
        return
    fi
    local log="$data/hooks.log"
    if [ -f "$log" ]; then
        size=$(wc -c <"$log")
        if [ "$size" -ge 262144 ] && ! mv -f "$log" "$log.1"; then
            echo "$1: cannot move $log aside" >&2
        fi
    fi
    if ! printf '%s %s (cwd %s)\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" "${CWD:-?}" >>"$log"; then
        echo "$1: cannot append to $log" >&2
    fi
}
