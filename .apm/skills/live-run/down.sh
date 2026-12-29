#!/bin/sh
# down.sh DIR: ends what up.sh has started there. Settings, sessions and pictures stay.
D=$(realpath "$1")
for part in app model display; do
  [ ! -e "$D/$part.pid" ] || kill "$(cat "$D/$part.pid")" 2>/dev/null
  rm -f "$D/$part.pid"
done
case "$(cat "$D/socket" 2>/dev/null)" in /tmp/debil-live-*/window) rm -r "$(dirname "$(cat "$D/socket")")";; esac
rm -f "$D/socket" "$D/shown"
