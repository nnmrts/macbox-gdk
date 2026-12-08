#!/bin/sh
# scene [VAR=value ...]: launch, into the world, the dock, photo mode: the
# still view the flicker checks use.
G=$(dirname "$0")
sh "$G/launch.sh" "$@" && sh "$G/world.sh" && sh "$G/dock.sh" && sh "$G/photo.sh"
