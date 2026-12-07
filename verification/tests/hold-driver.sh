#!/bin/sh
# The runner passes state.json as $1. Keep the private GUI session alive until
# cancellation so its process-group cleanup can be checked end to end.
test -f "$1" || exit 2
exec sleep 120
