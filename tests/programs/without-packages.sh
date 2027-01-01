#!/bin/bash
# In the place of bwrap: the same, but Python has no packages of the system. The
# first two arguments are --args and a number.
exec /usr/bin/bwrap "$1" "$2" --tmpfs /usr/lib/python3/dist-packages "${@:3}"
