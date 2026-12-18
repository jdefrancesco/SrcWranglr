#!/usr/bin/env bash
# Builds docs/screenshots/slideshow.webp, the README's feature tour, from the
# screens `make screenshots` draws (in the folder given, by default
# target/screenshots/png): each one fitted on a same-size frame with a
# caption bar.
# Needs ImageMagick (magick) and libwebp (img2webp): brew install imagemagick webp
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
source_dir="$(cd "${1:-$here/../../target/screenshots/png}" && pwd)"

readonly WIDTH=1600
readonly HEIGHT=1088
readonly CAPTION_HEIGHT=88
readonly MARGIN=20
readonly SECONDS_PER_SLIDE_MS=4000
readonly BACKGROUND='#24262b'
readonly BAR='#17181b'
readonly FONT='/System/Library/Fonts/Supplemental/Arial.ttf'
readonly BOLD='/System/Library/Fonts/Supplemental/Arial Bold.ttf'

# screenshot | title | description
readonly SLIDES=(
  "trail.png|Trail view|Callers on the left, the symbol in the middle, what it calls and uses on the right, beside its source"
  "call-hierarchy.png|Call hierarchy|Who calls whom, as a tree from any function"
  "race-finding.png|Races and lock misuse|Shared data two threads write with no lock held at both places, explained"
  "ipc.png|IPC & Capabilities|Every IPC call grouped by mechanism, each a click from its code"
  "fuzz-targets.png|Fuzz Targets|Functions worth fuzzing, best first, with the reasons"
  "harness.png|Fuzz harnesses|libFuzzer and AFL++ harnesses, a dictionary and a Makefile, drafted for you"
  "semgrep-rule.png|Semgrep rules from code|Find More Like This… drafts a rule from the line you're reading"
  "trace.png|Value traces|A risky call traced back to the command line, step by step"
  "agent.png|AAVR agent|The agent works through SrcWranglr's analysis; each command waits for your approval"
)

frames=$(mktemp -d)
trap 'rm -rf "$frames"' EXIT

image_height=$((HEIGHT - CAPTION_HEIGHT - 2 * MARGIN))
image_width=$((WIDTH - 2 * MARGIN))
count=${#SLIDES[@]}
index=0
for slide in "${SLIDES[@]}"; do
  IFS='|' read -r file title description <<<"$slide"
  index=$((index + 1))
  magick -size "${WIDTH}x${HEIGHT}" "xc:${BACKGROUND}" \
    \( "$source_dir/$file" -resize "${image_width}x${image_height}" \) \
    -gravity center -geometry "+0-$((CAPTION_HEIGHT / 2))" -composite \
    -fill "$BAR" -draw "rectangle 0,$((HEIGHT - CAPTION_HEIGHT)) ${WIDTH},${HEIGHT}" \
    -gravity southwest \
    -font "$BOLD" -pointsize 26 -fill white -annotate "+32+46" "$title" \
    -font "$FONT" -pointsize 19 -fill '#c9ccd1' -annotate "+32+18" "$description" \
    -gravity southeast -pointsize 17 -fill '#8a8f98' -annotate "+32+46" "${index} / ${count}" \
    "$frames/$(printf '%02d' "$index").png"
done

img2webp -loop 0 -d "$SECONDS_PER_SLIDE_MS" -lossy -q 82 -m 6 "$frames"/*.png -o "$here/slideshow.webp"
echo "wrote $here/slideshow.webp"
