#!/usr/bin/env bash
# Run inside tools/sdk.sh. Builds vendored libprojectM (copied, unmodified, to build/src) twice: desktop GL and GLES.
set -e
cd "$(dirname "$0")"
for v in gl gles; do
  es=OFF; [ $v = gles ] && es=ON
  cmake -S build/src -B build/$v -G Ninja -DCMAKE_BUILD_TYPE=RelWithDebInfo -DCMAKE_INSTALL_PREFIX="$PWD/build/prefix-$v" -DCMAKE_INSTALL_LIBDIR=lib \
    -DBUILD_SHARED_LIBS=ON -DENABLE_GLES=$es -DENABLE_PLAYLIST=OFF -DENABLE_SYSTEM_PROJECTM_EVAL=OFF -DENABLE_SYSTEM_GLM=OFF -DBUILD_TESTING=OFF -DCMAKE_DISABLE_FIND_PACKAGE_FLEX=TRUE -DCMAKE_DISABLE_FIND_PACKAGE_BISON=TRUE
  time ninja -C build/$v -j4 install
done
