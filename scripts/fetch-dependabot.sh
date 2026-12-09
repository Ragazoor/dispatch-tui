#!/usr/bin/env bash
# fetch-dependabot.sh — outputs open dependency-update PRs as a FeedItem JSON
# array for use as a dispatch feed_command.
#
# Prerequisites: gh CLI (https://cli.github.com/) and jq must be in PATH.
#
# Usage:
#   1. Set REPOS in repos.conf to your list of "owner/repo" slugs.
#   2. Set BOT_AUTHORS in bots.conf to your bots' logins, in gh's app form
#      ("app/<slug>"). This is the SAME file fetch-reviews.sh's bot-author pass
#      reads: a bot login is deployment-specific (a self-hosted Renovate app is
#      named after the org that installed it), and one repo can carry PRs from
#      several bots at once — a Renovate rollout that has not finished still
#      has open Dependabot PRs. One pass runs per login.
#   3. Set feed_command on your Dependabot epic to the path of this script.
#      Example: /home/you/scripts/fetch-dependabot.sh
#
# Output format (FeedItem):
#   [{"external_id":"dep:owner/repo#42","title":"#42 Bump foo","description":"...","url":"...","status":"backlog","tag":"dependabot"}]

# ---------------------------------------------------------------------------
# Repositories: edit repos.conf in the same directory (SSOT), or set REPOS
# directly below as a fallback when repos.conf is not present.
REPOS=()

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [[ -f "$SCRIPT_DIR/repos.conf" ]]; then
  # shellcheck source=repos.conf
  source "$SCRIPT_DIR/repos.conf"
fi
declare -A seen_repo=()
unique_repos=()
for repo in ${REPOS[@]+"${REPOS[@]}"}; do
  [[ -n "${seen_repo[$repo]+x}" ]] && continue
  seen_repo[$repo]=1
  unique_repos+=("$repo")
done
REPOS=(${unique_repos[@]+"${unique_repos[@]}"})

# Bot logins: edit bots.conf in the same directory (SSOT, shared with
# fetch-reviews.sh). An absent or empty BOT_AUTHORS falls back to
# app/kognic-renovate rather than emitting nothing — an existing copy of this
# script predates bots.conf and must keep emitting what it emitted before.
BOT_AUTHORS=()
# Read for the overlap check below and nothing else.
RELEASE_BOT_AUTHORS=()
if [[ -f "$SCRIPT_DIR/bots.conf" ]]; then
  # shellcheck source=bots.conf
  source "$SCRIPT_DIR/bots.conf"
fi

# Validate BOT_AUTHORS before anything uses it. bots.conf documents exactly
# ONE entry form -- gh search's app form, "app/<slug>" -- and every reader of
# that file misreads any other form SILENTLY: an entry written the other
# natural way, "dependabot[bot]", matches no PR author and returns nothing
# from gh, and the symptom is indistinguishable from "this bot has no open
# PRs". A malformed entry is a typo in a hand-edited config file: it will not
# fix itself, and every cycle it survives produces a board that looks complete
# and is not. So it fails the whole run rather than degrading the emission --
# an empty board is a question the user asks, a subtly wrong one is not. Every
# offender is reported, so a conf with three typos costs one fix round-trip.
# The check lives HERE rather than in bots.conf because the conf is installed
# create-new-only and an existing deployment's copy is never rewritten by
# setup. See BotsConf.AMalformedEntryIsFatal in docs/specs/feed-scripts.allium.
bad_bot_authors=0
if [[ ${#BOT_AUTHORS[@]} -gt 0 ]]; then
  for author in "${BOT_AUTHORS[@]}"; do
    if [[ ! "$author" =~ ^app/[A-Za-z0-9._-]+$ ]]; then
      echo "fetch-dependabot: bots.conf - BOT_AUTHORS entry \"$author\" is not in gh's app form (\"app/<slug>\"), so it matches no PR author and no gh query. Write it as \"app/<slug>\", e.g. \"app/dependabot\"." >&2
      bad_bot_authors=1
    fi
  done
fi
# A bot on both lists is fatal: the two lists claim opposite things about it.
# Compared as configured (before the fallback below), case-insensitively. See
# BotsConf.ABotOnBothListsIsFatal in docs/specs/feed-scripts.allium.
bad_overlap=0
if [[ ${#BOT_AUTHORS[@]} -gt 0 && ${#RELEASE_BOT_AUTHORS[@]} -gt 0 ]]; then
  for author in "${BOT_AUTHORS[@]}"; do
    for rel in "${RELEASE_BOT_AUTHORS[@]}"; do
      if [[ "${author,,}" == "${rel,,}" ]]; then
        echo "fetch-dependabot: bots.conf - \"$author\" is listed in both BOT_AUTHORS and RELEASE_BOT_AUTHORS (as \"$rel\"); a bot opens either dependency bumps or releases. Remove it from one list." >&2
        bad_overlap=1
      fi
    done
  done
fi
# Both checks have run, so a conf with a typo and an overlap names both.
if [[ $bad_bot_authors -ne 0 || $bad_overlap -ne 0 ]]; then
  exit 1
fi

if [[ ${#BOT_AUTHORS[@]} -eq 0 ]]; then
  # The fallback never names a bot RELEASE_BOT_AUTHORS lists: a release bot's
  # PRs are not dependency bumps, whatever the empty list defaults to. See
  # BotsConf.TheFallbackNeverNamesAReleaseBot in docs/specs/feed-scripts.allium.
  fallback_is_release_bot=0
  for rel in "${RELEASE_BOT_AUTHORS[@]}"; do
    if [[ "${rel,,}" == "app/kognic-renovate" ]]; then
      fallback_is_release_bot=1
    fi
  done
  if [[ $fallback_is_release_bot -eq 0 ]]; then
    BOT_AUTHORS=("app/kognic-renovate")
  fi
fi
# ---------------------------------------------------------------------------

if [[ ${#REPOS[@]} -eq 0 ]]; then
  echo "[]"
  exit 0
fi

result="[]"
# Open PRs listed per (repo x bot). gh's own default (30) would cut silently.
PR_LIMIT=100

for repo in "${REPOS[@]}"; do
  # Probe repo existence/auth first — `gh pr list --author <bot>` silently
  # returns [] on 404/SSO failures, so we'd never see auth issues.
  probe=$(gh api "/repos/$repo" --jq '.full_name' 2>&1)
  status=$?
  if [ $status -ne 0 ]; then
    echo "fetch-dependabot: $repo — repo unreachable (exit $status): $probe" >&2
    continue
  fi

  # One pass per configured bot. A PR has exactly one author, so the passes
  # cannot emit the same external_id twice and no dedup is needed. A failing
  # pass skips that bot only — one bot missing from an org must not cost the
  # cards the other bot raised in the same repo.
  for author in "${BOT_AUTHORS[@]}"; do
    raw=$(gh pr list \
      --repo "$repo" \
      --author "$author" \
      --state open \
      --limit "$PR_LIMIT" \
      --json number,title,body,url 2>&1)
    status=$?
    if [ $status -ne 0 ]; then
      echo "fetch-dependabot: $repo ($author) — gh pr list failed (exit $status): $raw" >&2
      continue
    fi
    # A listing that fills its limit has dropped PRs past the cut; say so, so
    # the cycle syncs additively instead of removing their cards.
    if ! count=$(printf '%s' "$raw" | jq length); then
      echo "fetch-dependabot: $repo ($author) — jq could not count the listing: $raw" >&2
      continue
    fi
    if [[ $count -ge $PR_LIMIT ]]; then
      echo "fetch-dependabot: $repo ($author) — $PR_LIMIT open PRs listed, the limit; PRs past it are missing" >&2
    fi

    items=$(printf '%s' "$raw" | jq --arg repo "$repo" '[.[] | {
        external_id: ("dep:" + $repo + "#" + (.number | tostring)),
        title: ("#" + (.number | tostring) + " " + .title),
        description: ((.body // "") | .[0:500]),
        url: .url,
        status: "backlog",
        tag: "dependabot",
        labels: [($repo | split("/") | last)]
      }]') || {
      echo "fetch-dependabot: $repo ($author) — jq failed on output: $raw" >&2
      continue
    }

    result=$(printf '%s\n%s' "$result" "$items" | jq -s 'add // []')
  done
done

echo "$result"
