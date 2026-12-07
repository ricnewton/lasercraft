#!/usr/bin/env bash
# Keeps the Lasercraft project board in step with issues and pull requests,
# using your own gh login (it needs the `project` scope; GitHub Actions tokens
# cannot edit a user-owned project).
#
#   scripts/board-sync.sh            sync once; prints only what it moves
#   scripts/board-sync.sh --dry-run  print what it would move, change nothing
#   scripts/board-sync.sh --install  install a systemd user timer that syncs
#                                    every 15 minutes, and sync once
#
# Rules, applied only when a card's status differs:
#   closed issue                                   -> Done
#   open PR says "Part of #N" or "Refs #N"         -> In Progress
#   open draft PR says "Closes/Fixes/Resolves #N"  -> In Progress
#   open ready PR says "Closes/Fixes/Resolves #N"  -> In Review
#   PR closed unmerged since the last run, and no
#   open PR still names the issue                  -> Todo
# Open issues on no open PR keep their status, so a card moved by hand stays.
set -euo pipefail

repo=ricnewton/lasercraft owner=ricnewton number=1
project=PVT_kwHOAB7qO84BuuQ_ field=PVTSSF_lAHOAB7qO84BuuQ_zhsxXAE
declare -A option=([Todo]=f75ad846 [In Progress]=47fc9ee4 [In Review]=f5d1fb7b [Done]=98236657)

if [[ ${1:-} == --install ]]; then
  bin=$HOME/.local/bin/lasercraft-board-sync units=$HOME/.config/systemd/user
  install -Dm755 "$0" "$bin"
  mkdir -p "$units"
  cat >"$units/lasercraft-board-sync.service" <<EOF
[Unit]
Description=Sync the Lasercraft project board with issues and pull requests

[Service]
Type=oneshot
Environment=PATH=$(dirname "$(command -v gh)"):$(dirname "$(command -v jq)"):/usr/bin:/bin
ExecStart=$bin
EOF
  cat >"$units/lasercraft-board-sync.timer" <<EOF
[Unit]
Description=Sync the Lasercraft project board every 15 minutes

[Timer]
OnBootSec=2min
OnUnitActiveSec=15min
Persistent=true

[Install]
WantedBy=timers.target
EOF
  systemctl --user daemon-reload
  systemctl --user enable --now lasercraft-board-sync.timer
  systemctl --user start lasercraft-board-sync.service
  systemctl --user --no-pager status lasercraft-board-sync.service | head -n 6 || true
  exit
fi

state=${XDG_STATE_HOME:-$HOME/.local/state}/lasercraft-board-sync
mkdir -p "$state"
last_run=$(cat "$state/last-run" 2>/dev/null || date -u -d '1 day ago' +%Y-%m-%dT%H:%M:%SZ)
started=$(date -u +%Y-%m-%dT%H:%M:%SZ)

issue_refs='[scan("(?i)\\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\\s+#([0-9]+)")[0] | tonumber]'
part_refs='[scan("(?i)\\b(?:part of|refs?)\\s+#([0-9]+)")[0] | tonumber]'

items=$(gh project item-list "$number" --owner "$owner" --format json --limit 1000 \
  | jq '[.items[] | select(.content.type == "Issue" and .content.repository == "'"$repo"'")
         | {number: .content.number, id, status}]')
issues=$(gh issue list -R "$repo" --state all --limit 1000 --json number,state)
open_prs=$(gh pr list -R "$repo" --state open --limit 200 --json number,isDraft,body)
dropped=$(gh pr list -R "$repo" --state closed --limit 100 --search "closed:>=$last_run" \
  --json number,state,body | jq '[.[] | select(.state == "CLOSED")]')

# Wanted status per issue number, later rules winning: Todo < In Progress < In Review < Done.
wanted=$(jq -n --argjson open "$open_prs" --argjson dropped "$dropped" --argjson issues "$issues" '
  def refs($b): ($b // "") | {close: '"$issue_refs"', part: '"$part_refs"'};
  ($open | map(refs(.body) as $r | ($r.close + $r.part)[]) | unique) as $named
  | reduce ($dropped[] | refs(.body) | (.close + .part)[] | select(IN($named[]) | not)) as $n
      ({}; .[$n | tostring] = "Todo")
  | reduce ($open[] | . as $pr | refs($pr.body) as $r
      | ($r.part[] | [., "In Progress"]),
        ($r.close[] | [., if $pr.isDraft then "In Progress" else "In Review" end])) as [$n, $s]
      (.; if .[$n | tostring] == "In Review" then . else .[$n | tostring] = $s end)
  | reduce ($issues[] | select(.state == "CLOSED") | .number) as $n (.; .[$n | tostring] = "Done")')

jq -r --argjson wanted "$wanted" --argjson issues "$issues" '
  ($issues | map({(.number | tostring): .state}) | add) as $state
  | .[] | ($wanted[.number | tostring] // empty) as $s
  | select(.status != $s)
  # Leave an open issue that was moved to Done by hand where it is.
  | select(($state[.number | tostring] == "CLOSED") or .status != "Done")
  | [.number, .id, (.status // "none"), $s] | @tsv' <<<"$items" |
while IFS=$'\t' read -r n id from to; do
  [[ ${1:-} == --dry-run ]] && { echo "#$n: $from -> $to (dry run)"; continue; }
  gh project item-edit --id "$id" --project-id "$project" --field-id "$field" \
    --single-select-option-id "${option[$to]}" >/dev/null
  echo "#$n: $from -> $to"
done

[[ ${1:-} == --dry-run ]] || echo "$started" >"$state/last-run"
