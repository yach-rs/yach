#!/usr/bin/env bash
# Regenerates the six silent 24-fps H.264 MP4 proof clips from a freshly seeded `full` QA session.
# Run from the repository root after `make build`: make qa-clips
# Window coordinates are logical pixels at 1440x900 (rendered at 2880x1800 HiDPI).
set -euo pipefail

export SESSION_DIR="${SESSION_DIR:-clips-$(date +%Y-%m-%d)}"
OUT="docs/design/shipped/marketing/clips"
trap 'make qa-stop >/dev/null 2>&1 || true' EXIT

click() { make qa-click X="$1" Y="$2" >/dev/null; }
move_to() { make qa-move X="$1" Y="$2" >/dev/null; }
press() { make qa-key KEYS="$1" >/dev/null; }
type_text() { make qa-type TEXT="$1" >/dev/null; }
pause() { make qa-wait MS="$1" >/dev/null; }
rec_start() { make qa-record-start OUTPUT="$OUT/$1.mp4" FPS=24 >/dev/null; }
rec_stop() { make --no-print-directory qa-record-stop; }

mkdir -p "$OUT"
make qa-stop >/dev/null 2>&1 || true
rm -rf ".tmp/sessions/$SESSION_DIR"
make qa-start PROFILE=full WIDTH=1440 HEIGHT=900 >/dev/null
# Restart from persisted state so seeded chat transcripts are not duplicated.
make qa-stop >/dev/null
make qa-start WIDTH=1440 HEIGHT=900 >/dev/null
pause 2000
press escape

# Pre-open Fix duration parsing and 1042: Push Status Updates and let all five Chat tabs finish
# reconnecting so no clip starts on "Loading saved transcript...".
# Resulting 5-tab strip at Y=55:
#   165 = 1046: Seconds in Durations (showcase)
#   370 = Fix duration parsing (showcase)
#   575 = 1042: Push Status Updates (showcase)
#   775 = 1047: Retry Backoff Config (codex)
#   975 = Should negative durations... (Debate room)
click 64 17; pause 400
click 1205 653; pause 600
click 64 17; pause 400
click 1205 452; pause 600
click 165 55; pause 400
click 775 55; pause 400
click 975 55; pause 3800

# ---------------------------------------------------------------------------
# Clip 01 — Managed Build vs. /tmp Command Improvisation
# ---------------------------------------------------------------------------
click 64 17; pause 800
move_to 720 420
rec_start "01-managed-builds"
pause 1400
click 1205 653; pause 1000                                 # Fix duration parsing -> Open chat
click 24 547; click 24 605; pause 1000                     # Expand recorded build tool calls
click 844 97; pause 1400                                   # Open Builds rail (failed + passed runs)
click 1265 407; pause 900                                  # Open failed test run (exit 2)
click 1178 273; pause 2600                                 # Inspect stdout failure (42 passed; 1 failed)
click 844 97; pause 400; click 844 97; pause 1000          # Return to Builds list
click 1265 355; pause 900                                  # Open passing test run (exit 0)
click 1178 273; pause 2800                                 # Inspect green stdout receipt
click 844 97; pause 400; click 844 97; pause 2400          # Hold on both recorded runs side-by-side
rec_stop

# ---------------------------------------------------------------------------
# Clip 03 — Cross-Harness @ Agent Cross-Talk (recorded before Clip 02 adds a stage tab)
# ---------------------------------------------------------------------------
click 94 17; pause 600
click 775 55; pause 900                                    # Select 1047: Retry Backoff Config (codex)
move_to 450 420
rec_start "03-cross-harness-crosstalk"
pause 1600
click 400 790
type_text "@1046"
pause 1200                                                 # Show live @ recipient picker
press enter
type_text " Ask how parse_duration handles negative values like -5s."
press enter
pause 3000                                                 # 1047 (codex) queues direct message to 1046
click 165 55; pause 3400                                   # Switch to 1046 (showcase) receiving & replying
click 775 55; pause 3400                                   # Switch back to 1047 (codex) confirming reply
rec_stop

# ---------------------------------------------------------------------------
# Clip 04 — Live Multi-Agent Debate Room & Structured Review Findings
# ---------------------------------------------------------------------------
click 975 55; pause 900                                    # Select live Debate room tab
move_to 500 320
rec_start "04-structured-reviews-and-gates"
pause 2600                                                 # Inspect live Debate room + Proposal 1
click 427 427; pause 2000                                  # View Proposal 1 detail
press escape; pause 500
click 165 55; pause 900                                    # Switch to 1046: Seconds in Durations
click 863 97; pause 1000                                   # Open Findings rail
click 1220 295; pause 1600                                 # Open review detail (4 typed findings)
click 1220 540; pause 1600                                 # Open Finding 04 decision detail
click 1205 216; pause 2600                                 # Adjudicate Finding 04 -> Fix
rec_stop

# ---------------------------------------------------------------------------
# Clip 02 — Fresh-Stage Context Handoff (Zero Scrollback Bloat)
# ---------------------------------------------------------------------------
click 64 17; pause 800
move_to 720 420
rec_start "02-clean-stage-context"
pause 1400
click 1205 452; pause 900                                  # 1042: Push Status Updates -> Open chat
click 55 488; click 707 97; pause 1200                     # Expand filing tools + open Workbooks
click 1195 335; pause 2600                                 # Inspect filed Push notifications plan
click 1399 160; pause 600                                  # Close document viewer
click 707 97; pause 600                                    # Close Workbooks rail
click 610 97; pause 3800                                   # Click Approve -> advance to fresh Plan session
click 400 790
type_text "Draft the stage steps from the loaded decision."
press enter
pause 4400                                                 # Fresh Plan session loads workbook bundle
rec_stop

# ---------------------------------------------------------------------------
# Clip 05 — File Impact Overview & Visual Task Dependencies
# ---------------------------------------------------------------------------
click 64 17; pause 900
move_to 720 500
rec_start "05-file-impact-and-tasks"
pause 1300
click 1323 603; pause 1100                                 # Rewrite the README -> Open ticket
click 995 55; pause 1600                                   # Switch to Work tab (Task DAG)
click 380 360; pause 1300                                  # Inspect Rewrite the install steps task
click 640 360; pause 1300                                  # Inspect Add a quick start task
click 1080 55; pause 1600                                  # Switch to Files tab (Overview multi-state bars)
click 70 354; pause 1800                                   # Expand Markdown file bucket
click 1322 202; pause 2800                                 # Switch to Tree (translucent task-weight tinting)
rec_stop

# ---------------------------------------------------------------------------
# Clip 06 — Workshop Researcher & Reusable Process Assets
# ---------------------------------------------------------------------------
click 150 17; pause 800
click 1150 55; pause 2600                                  # Workshop -> Work (let Vera connect)
click 135 97; pause 600                                    # Ensure Phases room selected
move_to 500 400
rec_start "06-workshop-researcher"
pause 1200
click 134 555; pause 1600                                  # Select Formal Delivery (4 phases)
click 1195 789
type_text "What should we change about how this project works?"
press enter
pause 3800                                                 # Vera analyzes finished tickets & proposes 3 upgrades
click 205 97; pause 1600                                   # Inspect reusable Tasks schemas room
click 343 97; pause 2000                                   # Inspect reusable Builds room
click 135 97; pause 2400                                   # Return to Formal Delivery (Projects · 1)
rec_stop

echo "Updated 6 MP4 proof clips in $OUT."
