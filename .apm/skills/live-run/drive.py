"""drive.py DIR COMMAND...: tells the window what to do, one line each, and prints what it answers.

click X Y | click label:Save | type TEXT | key ctrl-p | find role:button | shot NAME
"""
import json
import pathlib
import socket
import subprocess
import sys

folder = pathlib.Path(sys.argv[1]).resolve()
line = socket.socket(socket.AF_UNIX)
line.settimeout(90)
line.connect((folder / "socket").read_text().strip())
answers = line.makefile("rw")
for command in sys.argv[2:]:
    name = command.removeprefix("shot ")
    if name != command:
        picture = folder / "shots" / f"{name}.png"
        subprocess.run(["sh", folder / "shot.sh", picture], check=True)
        print(picture)
        continue
    answers.write(command + "\n")
    answers.flush()
    said = json.loads(answers.readline())
    if "elements" in said:
        for one in said["elements"]:
            place = one["bounds"]
            print(one["label"], int(place["x"] + place["width"] / 2), int(place["y"] + place["height"] / 2))
    else:
        print(command[:60], "=>", json.dumps(said)[:300])
    if not said.get("ok", True):
        sys.exit(1)
