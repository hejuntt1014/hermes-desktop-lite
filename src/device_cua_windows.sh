#!/bin/bash
# Hermes keeps its heartbeat and log on disk. Only the driver's IPC argument
# needs the Win32 pipe namespace; every command for the session shares it.
args=("$@")
# @pointer-mode@
pipe_prefix='\\.\pipe\hermes-lite-hcua-'
if [[ $shared_pointer == 1 ]]; then
    pipe_prefix='\\.\pipe\hermes-lite-shared-hcua-'
    [[ $1 == serve ]] && args+=(--no-overlay)
elif [[ $1 == serve && $HERMES_LITE_CURSOR_THEME == io.hermeslite.cursor.aurora ]]; then
    args+=(--cursor-theme "$HERMES_LITE_CURSOR_THEME")
fi
for ((i=0; i+1<$#; i++)); do
    if [[ ${args[i]} == --socket && ${args[i+1]} =~ /hcua-([[:xdigit:]]{10})\.sock$ ]]; then
        args[i+1]="$pipe_prefix${BASH_REMATCH[1]}"
        break
    fi
done
if [[ $1 == call && ( $2 == get_window_state || $2 == get_desktop_state ) ]]; then
    # The driver canonicalizes the PNG name to \\?\C:\...; Hermes subsequently
    # reads that file with Bash utilities. Convert only that JSON string.
    if [[ -x $HERMES_LITE_CUA_HELPER ]]; then
        "$HERMES_LITE_CUA_EXECUTABLE" "${args[@]}" | "$HERMES_LITE_CUA_HELPER" --device-screenshot-result "$3"
        codes=("${PIPESTATUS[@]}")
        (( codes[0] != 0 )) && exit "${codes[0]}"
        exit "${codes[1]}"
    fi
    "$HERMES_LITE_CUA_EXECUTABLE" "${args[@]}" | awk '{
        if (match($0, /"screenshot_file_path"[[:space:]]*:[[:space:]]*"/)) {
            begin = RSTART + RLENGTH
            rest = substr($0, begin)
            endquote = index(rest, "\"")
            if (endquote) {
                path = substr(rest, 1, endquote - 1)
                gsub(/\\\\/, "/", path)
                if (substr(path,1,8) == "//?/UNC/") path = "//" substr(path,9)
                else if (substr(path,1,4) == "//?/") path = substr(path,5)
                $0 = substr($0,1,begin-1) path substr(rest,endquote)
            }
        }
        print
    }'
    exit "${PIPESTATUS[0]}"
fi
exec "$HERMES_LITE_CUA_EXECUTABLE" "${args[@]}"
