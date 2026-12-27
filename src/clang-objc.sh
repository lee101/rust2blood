#!/bin/sh
set -eu
output=
previous=
for argument do
    case "$argument" in
        -c|-E|-S|--version|-###) exec "$R2B_CLANG" "$@" ;;
    esac
    if [ "$previous" = "-o" ]; then output=$argument; fi
    previous=$argument
done
case "$output" in
    executable|*/executable)
        "$R2B_CLANG" "$@" -ObjC
        test -x "$output"
        : > "$R2B_LINK_PROOF"
        ;;
    *) exec "$R2B_CLANG" "$@" ;;
esac
