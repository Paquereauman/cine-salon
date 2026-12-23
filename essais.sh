#!/usr/bin/env bash
# Petites vidéos d'essai aux formats courants : bash essais.sh dossier
set -euo pipefail
mkdir -p "$1"
make() { ffmpeg -v error -y -f lavfi -i testsrc2=s=1280x720:r=24:d=6 -f lavfi -i sine=d=6 -shortest "${@:2}" "$1"; }
hevc=(-c:v libx265 -preset ultrafast -pix_fmt yuv420p10le -x265-params log-level=none)
h264=(-c:v libx264 -preset ultrafast -pix_fmt yuv420p)
make "$1/hevc10-eac3.mkv" "${hevc[@]}" -c:a eac3
make "$1/hdr-ac3.mkv" "${hevc[@]}" -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -c:a ac3
make "$1/h264-dts.mkv" "${h264[@]}" -c:a dca -strict -2 -ac 2 -ar 48000
make "$1/h264-aac.mp4" "${h264[@]}" -c:a aac
make "$1/mpeg2-flac.mkv" -c:v mpeg2video -c:a flac
# Assez longue pour le test de fluidité, à part pour ne pas rallonger les autres essais.
ffmpeg -v error -y -f lavfi -i testsrc2=s=640x360:r=24:d=60 -f lavfi -i sine=d=60 -shortest "${h264[@]}" -c:a aac "$(dirname "$1")/long.mkv"
# Le son marche, mais aucun décodeur ne connaît cette image.
LC_ALL=C sed 's#V_MPEGH/ISO/HEVC#V_MPEGH/ISO/XXXX#' "$1/hevc10-eac3.mkv" > "$1/illisible.avi_"
