#!/bin/sh
# The voices that run on this computer saying hello, for the voice cards of the Studio.
# Needs their models (`veecut voices` shows whether they are here) and an ffmpeg with libopus.
#   VEECUT_HOME=~/.veecut scripts/voice-samples.sh target/debug/veecut
set -eu
veecut=$1
out=$(dirname "$0")/../crates/veecut-engine/assets/voices
wav=$(mktemp -d)
trap 'rm -r "$wav"' EXIT
hello() {
    file=$(echo "$1" | tr 'A-Z ' 'a-z-')
    "$veecut" say "$2" --voice "$1" --out "$wav/$file.wav" > /dev/null
    ffmpeg -v error -y -i "$wav/$file.wav" -ac 1 -af loudnorm=I=-18:TP=-2 -ar 48000 \
        -c:a libopus -b:a 28k -application voip -map_metadata -1 -bitexact "$out/$file.ogg"
}
for name in Harper Zoey Delia Everly Easton Miles Sterling Maeve Hugh "Old Mortlake"; do
    hello "$name" "Hi, I'm $name. This is how your video will sound."
done
for name in Ximena Rodrigo Ananya Arjun Minjun Meilin Thiago Thaddeus Willow Tala; do
    hello "$name" "Hello, ako si $name. Ganito ang magiging boses ng video mo."
done
