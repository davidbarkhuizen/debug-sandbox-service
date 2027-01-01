#!/bin/bash
# In the place of ssh, for tests/connect.rs. What it does is in the folder of the file
# that it gets by -F:
#   configuration  what it answers to -G
#   errors, lines  what it prints
#   holds          if this is there, it goes on until it is killed
# It writes its number to `started`.
set -euo pipefail
reads=
if [[ $1 == -G ]]; then reads=1; fi
while [[ $1 != -F ]]; do shift; done
folder=${2%/*}
if [[ $reads ]]; then exec cat "$folder/configuration"; fi
echo $$ >>"$folder/started"
cat "$folder/errors" >&2
cat "$folder/lines"
if [[ -e $folder/holds ]]; then exec sleep 600; fi
exit 255
