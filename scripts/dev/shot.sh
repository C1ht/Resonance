#!/bin/bash
# shot.sh <out.png> <pid>: screenshot only the window owned by that pid.
G=$(hyprctl clients -j | python3 -c "
import json,sys
c=next((c for c in json.load(sys.stdin) if c.get('pid')==$2), None)
print('' if not c else '%d,%d %dx%d'%(c['at'][0],c['at'][1],c['size'][0],c['size'][1]))")
[ -n "$G" ] && echo "shot $G" && grim -g "$G" "$1"
