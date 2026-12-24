#!/usr/bin/env bash
# Records vectors/palette from Android's own Palette.kt and ArtPalette.kt, with the real Compose classes, on a desktop Java.
#   run.sh ANDROID_SOURCE [files FOLDER | pictures FIRST LAST]
# Needs java, the Gradle cache of an Android build (it only reads it) and a scratch folder in $OUT.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); src=$1/app/src/main/java/eu/bradshaw/seidr/ui; shift
OUT=${OUT:-$(mktemp -d)}; mkdir -p "$OUT/k" "$OUT/lib"
G=$HOME/.gradle/caches/modules-2/files-2.1
jar() { find "$G/$1" -name "$2" | sort | tail -1; }
aar() { local a; a=$(jar "$1" "$2"); unzip -p "$a" classes.jar >"$OUT/lib/$(basename "$a" .aar).jar"; }
if [[ ! -e $OUT/done ]]; then
    aar androidx.compose.ui/ui-graphics-android/1.12.1 '*.aar'; aar androidx.compose.ui/ui-util-android/1.12.1 '*.aar'
    aar androidx.compose.ui/ui-unit-android/1.12.1 '*.aar'; aar androidx.compose.ui/ui-geometry-android/1.12.1 '*.aar'
    aar androidx.compose.ui/ui-android '*.aar'; aar androidx.compose.material3/material3-android '*.aar'
    aar androidx.compose.runtime/runtime-android '*.aar'
    cp "$(jar androidx.collection/collection-jvm '*[0-9].jar')" "$(jar org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm '*[0-9].jar')" "$OUT/lib/"
    cp "$here/k/Main.kt" "$src/theme/Palette.kt" "$src/theme/ArtPalette.kt" "$OUT/k/"
    # Two pure functions out of a Compose file, and the choices' hues out of an enum full of Android resources.
    {
        echo 'package eu.bradshaw.seidr.ui.player'
        echo 'import androidx.compose.material3.ColorScheme; import androidx.compose.ui.graphics.Color; import androidx.compose.ui.graphics.lerp; import kotlin.math.floor'
        grep 'const val STEPS' "$src/player/SchemeFade.kt"
        grep 'fun stepOf' "$src/player/SchemeFade.kt"
        sed -n '/^internal fun lerpScheme/,/^}/p' "$src/player/SchemeFade.kt"
    } >"$OUT/k/Fade.kt"
    sed -nE 's/^ +([A-Z]+)\(R\.string\.[a-z_]+, ([0-9.]+)\).*/\1 \2/p' "$src/theme/Theme.kt" | tr A-Z a-z >"$OUT/hues.txt"
    K=org.jetbrains.kotlin
    compiler=$(for a in kotlin-compiler-embeddable kotlin-stdlib kotlin-script-runtime kotlin-daemon-embeddable; do jar $K/$a/2.4.21 "$a-2.4.21.jar"; done; jar $K/kotlin-reflect 'kotlin-reflect-*[0-9].jar'; jar org.jetbrains/annotations 'annotations-*[0-9].jar'; ls "$OUT"/lib/kotlinx-coroutines*)
    java -Xmx900m -cp "$(paste -sd: <<<"$compiler")" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect -nowarn \
        -cp "$(jar $K/kotlin-stdlib/2.4.21 'kotlin-stdlib-2.4.21.jar'):$(ls "$OUT"/lib/*.jar | paste -sd:)" -d "$OUT/classes" "$OUT"/k/*.kt
    cp "$(jar $K/kotlin-stdlib/2.4.21 'kotlin-stdlib-2.4.21.jar')" "$OUT/lib/"
    touch "$OUT/done"
fi
run() { (cd "$OUT"; java -Xmx900m -cp "classes:$(ls lib/*.jar | paste -sd:)" vectors.MainKt "$@"); }
if (($#)); then run "$@"; else
    run palette >"$here/../palette.txt"
    run pictures 1 600 >"$here/../pictures.txt"
fi
