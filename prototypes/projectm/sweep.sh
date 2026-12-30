#!/usr/bin/env bash
# sweep.sh gl|gles list out w h frames   (env passes through EXTRA)
S=/tmp/claude-1000/s/468696002863/scratchpad/pmwork; cd "$(dirname "$0")"; mkdir -p $S/$3
SDK_ARGS="--no-documents-portal --device=dri --filesystem=$S --env=PM_API=$1 --env=LD_LIBRARY_PATH=$PWD/build/prefix-$1/lib $EXTRA" \
 ../../tools/sdk.sh ${PM_BIN:-$PWD/target/release/pmproto} sweep $2 $S/pack/textures $S/$3 $4 $5 $6
