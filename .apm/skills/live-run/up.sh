#!/bin/sh
# up.sh DIR APP [FOLDER]: the window on a hidden display, with settings of its own and a scripted model
set -e
D=$(realpath -m "$1"); APP=$(realpath "$2"); HERE=$(dirname "$(realpath "$0")")
SHOWN=${SHOWN:-98}; MODEL=${MODEL:-18298}
[ ! -e "$D/app.pid" ] || { echo "Something runs in $D already. Use down.sh first." >&2; exit 1; }
mkdir -p "$D/home" "$D/config" "$D/data" "$D/shots"
FOLDER=${3:-$D/home/parcel}
if [ -z "$3" ] && [ ! -d "$FOLDER" ]; then
  mkdir -p "$FOLDER"; echo hello > "$FOLDER/hello.txt"
  git -C "$FOLDER" init -q -b main; git -C "$FOLDER" add .
  git -C "$FOLDER" -c user.name=Test -c user.email=test@example.org commit -qm "First"
fi
# Libraries and programs that this computer lacks. They are beside those that turn.sh uses.
. "$(sed -n 's/^\. //p' "$(git -C "$(dirname "$(readlink -f "$0")")" rev-parse --path-format=absolute --git-common-dir)/../target/dev/turn.sh")"
TOOLS=$(dirname "$R")
[ -e "/tmp/.X11-unix/X$SHOWN" ] && { echo "Display $SHOWN is taken, set SHOWN." >&2; exit 1; }
curl -s -m1 "127.0.0.1:$MODEL/v1/models" >/dev/null && { echo "Port $MODEL is taken, set MODEL." >&2; exit 1; }
echo "$SHOWN" > "$D/shown"
setsid "$TOOLS/Xvfb.p" ":$SHOWN" -screen 0 1600x1000x24 -nolisten tcp -extension Composite -noreset > "$D/display.log" 2>&1 &
echo $! > "$D/display.pid"
setsid python3 "$HERE/model.py" "$MODEL" > "$D/model.log" 2>&1 &
echo $! > "$D/model.pid"
# The driver cannot take pictures on Linux.
cat > "$D/shot.sh" <<P
export DISPLAY=:$SHOWN PATH="$PATH" LD_LIBRARY_PATH="$LD_LIBRARY_PATH"
export MAGICK_CODER_MODULE_PATH="$(echo "$R"/usr/lib/x86_64-linux-gnu/ImageMagick-*/modules-Q16/coders)"
export MAGICK_CONFIGURE_PATH="$R/etc/ImageMagick-6"
import-im6.q16 -window "\$(xdotool search --onlyvisible --name debil | tail -1)" "png:\$1"
P
sleep 2
[ -e "$D/config/settings.json" ] || cat > "$D/config/settings.json" <<P
{"appearance": "light", "default_agent": "demo", "agents": [{"id": "demo", "name": "Demo model", "backend": "open_ai",
 "base_url": "http://127.0.0.1:$MODEL/v1", "model": "demo-model", "stored_key": false, "enabled": true}]}
P
# The socket has a short name, since the system allows only about 100 letters.
SOCKET=$(mktemp -d /tmp/debil-live-XXXXXX)/window; echo "$SOCKET" > "$D/socket"
# No way to the desktop, the keyring and the logins of the person.
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS XDG_CONFIG_HOME XDG_DATA_HOME CLAUDE_CONFIG_DIR CODEX_HOME SSH_AUTH_SOCK
export XDG_RUNTIME_DIR="$(dirname "$SOCKET")" HOME="$D/home" DISPLAY=":$SHOWN" DEBIL_CONFIG_DIR="$D/config" DEBIL_DATA_DIR="$D/data"
export VK_ICD_FILENAMES="$TOOLS/lvp.json" GPUI_KIT_DRIVER="socket:$SOCKET" GPUI_KIT_DRIVER_SIZE=1440x900 PATH="$TOOLS/fake:$PATH"
cd "$D/home"
setsid "$APP" "$FOLDER" > "$D/app.log" 2>&1 &
echo $! > "$D/app.pid"
for _ in $(seq 60); do [ -S "$SOCKET" ] && echo "The window is there." && exit 0; sleep 1; done
echo "No window after a minute:" >&2; tail -5 "$D/app.log" >&2; exit 1
