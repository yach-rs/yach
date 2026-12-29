#!/usr/bin/env bash
# Regenerates the landing-page screenshots from a freshly seeded `showcase` QA session.
# Run from the repository root after `make build`: make qa-showcase
# Click coordinates are window pixels at 1440x900; update them here when the interface moves.
set -euo pipefail

export SESSION_DIR="${SESSION_DIR:-showcase-$(date +%Y-%m-%d)}"
SHOTS=".tmp/sessions/$SESSION_DIR/screenshots"
OUT="docs/design/shipped/marketing"
trap 'make qa-stop >/dev/null 2>&1 || true' EXIT

click() { make qa-click X="$1" Y="$2" >/dev/null; }
capture() { make --no-print-directory qa-capture LABEL="$1" 2>/dev/null | sed -n 's/^Captured [^:]*: //p'; }

rm -rf ".tmp/sessions/$SESSION_DIR"
make qa-start PROFILE=showcase WIDTH=1440 HEIGHT=900 >/dev/null
# Restart from the persisted state: the seeding session would show every chat turn twice.
make qa-stop >/dev/null
make qa-start WIDTH=1440 HEIGHT=900 >/dev/null
# Presenting the earned-Bill celebration records it as shown; restart once more for a clean dashboard.
make qa-key KEYS=escape >/dev/null
make qa-stop >/dev/null
make qa-start WIDTH=1440 HEIGHT=900 >/dev/null
for _ in 1 2 3 4 5 6 7 8; do make qa-key KEYS=escape >/dev/null; done

HERO=$(capture hero)                                       # project dashboard
click 1206 388; click 55 479; click 707 88; click 1195 326 # 1042 chat: tools, Workbooks, filed plan
RECEIPTS=$(capture receipts)
click 1399 151                                             # close the document viewer
click 64 17                                                # back to the project dashboard
click 1206 592; click 24 596; click 24 538; click 844 88   # Fix duration parsing: tools, Builds
click 1265 398; click 1178 264; BUILDS=$(capture builds)   # the failed run's log
click 64 17; click 1206 541; click 24 479; click 700 88    # Rewrite the README: tools, Tasks
TASKS=$(capture tasks)
click 150 17; click 1150 50; click 134 555                 # Workshop, Work, Formal Delivery
click 1195 789; make qa-type TEXT="What should we change about how this project works?" >/dev/null
make qa-key KEYS=enter >/dev/null; sleep 4; DESCRIBE=$(capture describe)

mkdir -p "$OUT"
magick "$HERO" -crop 2880x1710+0+0 +repage -resize 2000x "$OUT/hero.png"
magick "$DESCRIBE" -resize 2000x "$OUT/describe.png"
magick "$DESCRIBE" -crop 950x1060+1930+200 +repage "$OUT/research.png"
magick "$BUILDS" -crop 2880x1340+0+230 +repage -resize 2000x "$OUT/builds.png"
magick "$BUILDS" -crop 700x520+2190+230 +repage "$OUT/builds-zoom.png"
magick "$TASKS" -crop 2880x1340+0+230 +repage -resize 2000x "$OUT/tasks.png"
magick "$TASKS" -crop 700x720+2190+230 +repage "$OUT/tasks-zoom.png"
magick "$RECEIPTS" -crop 2880x1340+0+230 +repage -resize 2000x "$OUT/receipts.png"
echo "Updated $OUT; run seite build to refresh the site."
