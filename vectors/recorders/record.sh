#!/bin/bash
# Records vectors/ again from a copy of Android's source, and shows what's different.
#   vectors/recorders/record.sh ANDROID_SOURCE [OUT]
# ANDROID_SOURCE (a checkout or a frozen copy) is only read. OUT is where the files go: vectors/ itself unless said.
# COMMIT=… says which commit the source is, when it isn't a git checkout; otherwise it's docs/parity/android-commit.
# BOX=… is the distrobox with a JDK and the Android SDK (androidbuild); BOX= for none, when they're right here.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
android=$(cd "${1:?which Android source?}" && pwd)
out=$(realpath -m "${2:-$repo/vectors}")
commit=${COMMIT:-$(git -C "$android" rev-parse HEAD 2>/dev/null || cat "$repo/docs/parity/android-commit")}

work=$(mktemp -d "${XDG_CACHE_HOME:-$HOME/.cache}/seidr-recorders.XXXXXX")
trap 'rm -rf -- "${work:?}"' EXIT
# Without Android's own tests: some of them edit a real server or look for real speakers.
rsync -a --exclude=/app/src/test --exclude=/app/src/androidTest --exclude=/scripts --exclude=/docs --exclude=build --exclude=.gradle --exclude=.cxx --exclude=.git --exclude=/local.properties "$android/" "$work/"
sed -i 's|System.getProperty("user.home")|"/nonexistent"|' "$work/app/build.gradle.kts"
! grep -q 'user\.home' "$work/app/build.gradle.kts" || { echo "the build still reads the home folder (signing keys, the test server): look before running it" >&2; exit 1; }
tests="$work/app/src/test/java/eu/bradshaw/seidr/vectors"
mkdir -p "$tests" "$out"
cp "$here"/src/*.kt "$tests/"

# In a network of its own with nothing in it but loopback, so nothing recorded can reach anyone. Gradle then can't
# settle its locks with other Gradles either, so it has a home of its own and only reads the usual one's downloads.
cat > "$work/record" <<EOF
set -eo pipefail
ip link set lo up
export ANDROID_HOME="\$HOME/.android-sdk" SEIDR_TEST_SERVER=/nonexistent SEIDR_VECTORS_OUT='$out' SEIDR_VECTORS_COMMIT='${commit:0:8}'
cd '$work'
version=\$(sed -n 's|.*/\(gradle-[0-9.]*-bin\)\.zip\$|\1|p' gradle/wrapper/gradle-wrapper.properties)
export GRADLE_RO_DEP_CACHE="\$HOME/.gradle/caches"
"\$HOME"/.gradle/wrapper/dists/\$version/*/gradle-*/bin/gradle -g '$work/.gradle-home' --offline --no-daemon -q -Dorg.gradle.jvmargs="-Xmx2g -Dfile.encoding=UTF-8 -Duser.home=\$HOME" -Dorg.gradle.workers.max=1 \\
    -Pkotlin.compiler.execution.strategy=in-process :app:testDebugUnitTest --tests 'eu.bradshaw.seidr.vectors.*' 2>&1 | { grep -v '^w: ' || true; }
EOF
box=${BOX-androidbuild}
if ! ${box:+distrobox enter "$box" --} unshare -rn bash "$work/record"; then
    grep -h -A3 '<failure' "$work"/app/build/test-results/testDebugUnitTest/*.xml 2>/dev/null | cut -c1-300 || true
    echo "recording failed; $out may be half new" >&2
    exit 1
fi
if [ "$out" = "$repo/vectors" ]; then
    echo "Different from what's committed (apart from which commit it says):"
    git -C "$repo" diff --stat -I '^ "commit": ' -- vectors
    git -C "$repo" ls-files --others --exclude-standard -- vectors | sed 's/^/ new: /'
else echo "Recorded into $out"; fi
