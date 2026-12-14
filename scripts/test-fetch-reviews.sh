#!/usr/bin/env bash
# test-fetch-reviews.sh — stub-gh shell test for scripts/fetch-reviews.sh.
#
# Puts a fake `gh` first on PATH that returns canned JSON per search qualifier,
# runs fetch-reviews.sh against it, and asserts the single-emission +
# signal-merging contract:
#   - a PR matched by two queries collapses to ONE item carrying BOTH signals
#   - bot-authored PRs (renovate/dependabot) are included with author-bot +
#     tag "dependabot" (no longer excluded)
#   - only a bot listed in bots.conf earns tag "dependabot"; another bot's PR
#     (a release bot) is included with tag "pr-review"
#   - an absent bots.conf falls the tag back to the "[bot]" login suffix
#   - a PR authored by the gh user carries the author-me signal
#   - draft PRs are included, with a "draft" label; non-draft PRs get no such
#     label
#   - the output parses as a JSON array
#   - a PR matched ONLY by org-scoped review queries (via org.conf) carries
#     the org-review signal and no repo-scoped one
#   - a bot PR matched ONLY by the bot-author pass (via bots.conf) carries
#     author-bot and nothing else, so route() sends it to Bots
#   - a bot PR matched by BOTH the bot-author pass and a review query merges
#     into one item carrying both signals (engagement precedence preserved)
#   - the bot-author pass is capped PER REPO: one `gh pr list` per (repo x
#     author), off the REST search pool,
#     with --limit 20 --search sort:created-desc; a busy repo cannot starve
#     a quiet one, and an unreachable repo is skipped loudly (task 77856)
#   - the bot-author pass is skipped entirely when bots.conf is absent
#   - the bot-author pass queries BOT_AUTHORS plus RELEASE_BOT_AUTHORS; a PR
#     by a RELEASE_BOT_AUTHORS bot gets tag "release-please" and author-bot,
#     matched case-insensitively (task 53281)
#   - release-please is never derived from the "[bot]" suffix: an unlisted
#     release bot stays pr-review, and a listed one is not handed dependabot
#     by the empty-BOT_AUTHORS suffix fallback
#   - the batched request also resolves review state: a PR whose latest
#     opinionated review by the user is an approval carries "approved"; a
#     changes-requested review, or no review at all, carries nothing
#   - a failed batched request, and a failed login lookup, both degrade to NO
#     approved signal rather than a wrong one, and the login failure says so
#     on stderr
#   - the org-scoped user-review-requested:@me pass emits "direct-request",
#     not "org-review", so an org-wide re-request can bring back a PR the
#     user already approved
#
# Run from the repo root:  bash scripts/test-fetch-reviews.sh
# Exits 0 on success, non-zero with a diagnostic on the first failed assertion.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REVIEWS_SCRIPT="$SCRIPT_DIR/fetch-reviews.sh"

WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

# --- Fake gh: dispatch on the search qualifier in its arguments. -----------
# NOTE: "user-review-requested:@me" contains "review-requested:@me" as a
# substring, so it MUST be matched first.
cat >"$WORKDIR/gh" <<'STUB'
#!/usr/bin/env bash
args="$*"

# CI-status pass: `gh api graphql` batching the deduped PRs' node ids. Checked
# before `api user` — "api graphql" does not contain "api user", but keeping the
# order explicit stops a future rename from silently reordering the match.
# Returns one node per REQUESTED id, so the test can assert the batch is one
# call covering every PR.
if [[ "$args" == *"api graphql"* ]]; then
  printf '%s\n' "$args" >>"$(dirname "$0")/gh-graphql.log"
  if [[ -n "${STUB_CI_FAIL:-}" ]]; then
    echo "stub: graphql unavailable" >&2
    exit 1
  fi
  # state per node id. PR_9 is deliberately absent -> null rollup -> no label.
  declare -A STATE=(
    [PR_1]=SUCCESS
    [PR_2]=FAILURE
    [PR_3]=PENDING
    [PR_4]=SUCCESS
    [PR_5]=ERROR
    [PR_7]=EXPECTED
    [PR_10]=SUCCESS
  )
  # The user's latest OPINIONATED review per node id. PR_5 is CHANGES_REQUESTED
  # to prove that is not read as an approval; the ids with exact-equality
  # signal assertions elsewhere (PR_3, PR_7, PR_9) are deliberately absent, so
  # they resolve to "reviewed, but not opinionatedly" and gain no signal.
  declare -A REVIEW=(
    [PR_1]=APPROVED
    [PR_2]=APPROVED
    [PR_5]=CHANGES_REQUESTED
  )
  # The base branch and what its required-status-check rules name, per node
  # id (ARequiredCheckThatNeverReportedIsPendingNotPassed). PR_4 has TWO such
  # rules, so the union is tested; PR_2 FAILS with a required check missing,
  # to prove only a pass is checked against the requirements.
  # PR_10 shares main with PR_1, so main must still be read once. PR_3
  # (PENDING) and PR_9 (no rollup) also miss a required check, and keep the
  # label their rollup gives.
  declare -A BASE=([PR_1]=main [PR_2]=hotfix [PR_4]=release [PR_10]=main)
  declare -A RULES=([PR_1]='[["build"]]' [PR_2]='[["gha-scala/build"]]' [PR_4]='[["build"],["gha-scala/build"]]'
    [PR_3]='[["gha-scala/build"]]' [PR_9]='[["gha-scala/build"]]')
  [[ "${STUB_REQ_CASE:-}" == nothing_required ]] && RULES[PR_1]='[]'
  # The checks that reported: check runs by name, plus PR_1's "lint" as a
  # commit status, which reports a context instead of a name.
  declare -A REPORTED=([PR_1]='[{"name":"build"},{"context":"lint"}]' [PR_10]='[{"name":"build"},{"name":"lint"}]')
  [[ "${STUB_REQ_CASE:-}" == unknown_state ]] && STATE[PR_1]=SOMETHING_NEW
  default_reported='[{"name":"build"}]'
  nodes=""
  for tok in $args; do
    [[ "$tok" == ids\[\]=* ]] || continue
    id="${tok#ids[]=}"
    st="${STATE[$id]:-}"
    if [[ -n "$st" ]]; then
      contexts_more=false
      [[ "${STUB_REQ_CASE:-}" == contexts_paged && "$id" == PR_1 ]] && contexts_more=true
      rollup="$(jq -nc --arg st "$st" --argjson reported "${REPORTED[$id]:-$default_reported}" --argjson more "$contexts_more" '
        {state: $st, contexts: {pageInfo: {hasNextPage: $more}, nodes: $reported}}')"
    else
      rollup="null"
    fi
    rules_more=false
    [[ "${STUB_REQ_CASE:-}" == rules_paged && "$id" == PR_1 ]] && rules_more=true
    base_ref="$(jq -nc --argjson rules "${RULES[$id]:-[]}" --argjson more "$rules_more" '
      {rules: {pageInfo: {hasNextPage: $more}, nodes: (
        [{type: "PULL_REQUEST", parameters: {}}]
        + [$rules[] | {type: "REQUIRED_STATUS_CHECKS",
                       parameters: {requiredStatusChecks: [.[] | {context: .}]}}]
        + [{type: "DELETION", parameters: null}])}}')"
    [[ "${STUB_REQ_CASE:-}" == no_base && "$id" == PR_1 ]] && base_ref=null
    # The review state is returned ONLY when the script sent a login — which
    # it does only when `gh api user` succeeded. That is what lets the
    # STUB_NO_USER case assert the resolution is skipped rather than guessed.
    # Composed with jq rather than string surgery, so adding a field here
    # cannot silently produce malformed JSON.
    if [[ "$args" == *"login="* ]]; then
      reviews="${REVIEW[$id]:-}"
    else
      reviews="-"
    fi
    node="$(jq -nc --arg id "$id" --argjson rollup "$rollup" --arg reviews "$reviews" \
      --arg base "${BASE[$id]:-main}" --argjson base_ref "$base_ref" '
      {id: $id, baseRefName: $base, baseRef: $base_ref,
       repository: {nameWithOwner: (if $id == "PR_7" then "otherorg/repo" else "testorg/repo" end)},
       commits: {nodes: [{commit: {statusCheckRollup: $rollup}}]}}
      + (if $reviews == "-" then {}
         elif $reviews == "" then {reviews: {nodes: []}}
         else {reviews: {nodes: [{state: $reviews}]}} end)
    ')"
    if [[ -n "$nodes" ]]; then nodes="$nodes,$node"; else nodes="$node"; fi
  done
  printf '{"data":{"nodes":[%s]}}\n' "$nodes"
  exit 0
fi

if [[ "$args" == *"api user"* ]]; then
  if [[ -n "${STUB_NO_USER:-}" ]]; then
    echo "stub: user lookup unavailable" >&2
    exit 1
  fi
  printf '%s\n' "ragge"
  exit 0
fi

# Classic branch protection of a base branch, read once per distinct
# (repo, base) among the succeeded PRs. testorg/repo's main requires "lint",
# which PR_1 reports; STUB_REQ_CASE=classic_extra adds "deploy", which nobody
# reports.
if [[ "$args" == "api repos/"*"/branches/"* ]]; then
  printf '%s\n' "$args" >>"$(dirname "$0")/gh-branches.log"
  if [[ "${STUB_REQ_CASE:-}" == branch_fail ]]; then
    echo "stub: HTTP 502" >&2
    exit 1
  fi
  contexts='[]'
  if [[ "$args" == "api repos/testorg/repo/branches/main"* ]]; then
    contexts='["lint"]'
    [[ "${STUB_REQ_CASE:-}" == classic_extra ]] && contexts='["lint","deploy"]'
    [[ "${STUB_REQ_CASE:-}" == nothing_required ]] && contexts='[]'
  fi
  jq -nc --argjson c "$contexts" '{name: "b", protected: true,
    protection: {enabled: true, required_status_checks: {enforcement_level: "everyone", contexts: $c}}}'
  exit 0
fi

# Repo probe the bot-author pass makes before listing a repo's bot PRs:
# `gh pr list --author` returns [] for a repo it cannot see, so the probe is
# what keeps an unreachable repo a loud failure. STUB_UNREACHABLE names a repo
# whose probe fails.
if [[ "$args" == "api repos/"* ]]; then
  printf '%s\n' "$args" >>"$(dirname "$0")/gh-probe.log"
  repo="${args#api repos/}"
  repo="${repo%% *}"
  if [[ -n "${STUB_UNREACHABLE:-}" && "$repo" == "$STUB_UNREACHABLE" ]]; then
    echo "stub: HTTP 404: Not Found (https://api.github.com/repos/$repo)" >&2
    exit 1
  fi
  printf '%s\n' "$repo"
  exit 0
fi

# Record every PR-listing invocation (search prs AND pr list) so the test can
# assert which pool each pass draws on, the per-repo cap and the sort.
printf '%s\n' "$args" >>"$(dirname "$0")/gh-args.log"

# Bot-author pass: `gh pr list --author app/<slug>`. Returns the REAL
# `gh pr list` shape, which differs from `gh search prs`: no repository field,
# and the bot author as {"is_bot":true,"login":"app/<slug>"} rather than
# "<slug>[bot]". The script must normalise both, so the tag and author-bot
# assertions below only pass if it does.
if [[ "$args" == "pr list"* ]]; then
  if [[ "$args" == *"--author app/busybot"* ]]; then
    # Starvation fixture: testorg/busy has a 25-PR bot backlog, testorg/quiet
    # has one. The stub HONOURS --limit as GitHub does, so a pass that capped
    # several repos with one --limit would let busy's backlog crowd quiet out.
    repo="$(sed -E 's/.*--repo ([^ ]+).*/\1/' <<<"$args")"
    limit="$(sed -E 's/.*--limit ([0-9]+).*/\1/' <<<"$args")"
    case "$repo" in
      testorg/busy) backlog=25 ;;
      testorg/quiet) backlog=1 ;;
      *) backlog=0 ;;
    esac
    n=$((backlog < limit ? backlog : limit))
    jq -nc --arg repo "$repo" --argjson n "$n" '
      [range(0; $n) | 100 + . | {
        id: ("PR_" + ($repo | split("/")[1]) + "_" + tostring),
        number: ., title: "Bump", body: "",
        url: ("https://github.com/" + $repo + "/pull/" + tostring),
        isDraft: false, author: {is_bot: true, login: "app/busybot"}
      }]'
  elif [[ "$args" == *"--author app/testbot"* ]]; then
    # Matched by NO review query, so the test can assert it lands with ONLY
    # the author-bot signal.
    cat <<'JSON'
[
  {"id":"PR_9","number":9,"title":"Bump unrelated dep","body":"","url":"https://github.com/testorg/repo/pull/9","isDraft":false,"author":{"is_bot":true,"login":"app/testbot"}}
]
JSON
  elif [[ "$args" == *"--author app/kognic-gha-release-bot"* ]]; then
    # A release bot listed in RELEASE_BOT_AUTHORS (task 53281). PR11 is
    # matched by NO review query, so it reaches the board only through the
    # bot-author pass querying the release list.
    cat <<'JSON'
[
  {"id":"PR_11","number":11,"title":"chore(master): release 9.0.1","body":"","url":"https://github.com/testorg/repo/pull/11","isDraft":false,"author":{"is_bot":true,"login":"app/kognic-gha-release-bot"}}
]
JSON
  elif [[ "$args" == *"--author app/dependabot"* ]]; then
    # PR3 is ALSO returned by reviewed-by:@me below, so the test can assert
    # the two passes merge into one item carrying both signals.
    cat <<'JSON'
[
  {"id":"PR_3","number":3,"title":"Bump lib","body":"","url":"https://github.com/testorg/repo/pull/3","isDraft":false,"author":{"is_bot":true,"login":"app/dependabot"}}
]
JSON
  else
    printf '%s\n' '[]'
  fi
  exit 0
fi

# A review search that fills its --limit (ReviewSearchesAreBoundedAndLoud).
if [[ -n "${STUB_SEARCH_FULL:-}" && "$args" == "search prs"* && "$args" == *"commenter:@me"* && "$args" != *"--owner"* ]]; then
  jq -nc '[range(100) | 1000 + . | {id: ("PR_F" + tostring), number: ., title: "Full", body: "",
    url: ("https://github.com/testorg/repo/pull/" + tostring),
    repository: {name: "repo", nameWithOwner: "testorg/repo"}, isDraft: false, author: {login: "zed"}}]'
  exit 0
fi

# Team-scoped pass (teams.conf): the ONLY producer of team-request. Checked
# before the org-scoped branch because it is also --owner scoped.
# "team-review-requested:" does not contain "review-requested:@me", so the
# order against the personal qualifiers does not matter.
if [[ "$args" == *"team-review-requested:testorg/ai-core-team"* ]]; then
  cat <<'JSON'
[
  {"id":"PR_1","number":1,"title":"Add feature","body":"d","url":"https://github.com/testorg/repo/pull/1","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"alice"}},
  {"id":"PR_2","number":2,"title":"Bump dep","body":"","url":"https://github.com/testorg/repo/pull/2","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"kognic-renovate[bot]"}},
  {"id":"PR_5","number":5,"title":"Draft PR","body":"","url":"https://github.com/testorg/repo/pull/5","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":true,"author":{"login":"bob"}}
]
JSON
  exit 0
elif [[ "$args" == *"team-review-requested:testorg/scala-core"* ]]; then
  # PR_1 is requested from BOTH teams: it must still appear once.
  cat <<'JSON'
[
  {"id":"PR_1","number":1,"title":"Add feature","body":"d","url":"https://github.com/testorg/repo/pull/1","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"alice"}}
]
JSON
  exit 0
elif [[ "$args" == *"team-review-requested:"* ]]; then
  printf '%s\n' '[]'
  exit 0
fi

if [[ "$args" == *"--owner"* ]]; then
  # Org-scoped pass. "user-review-requested:@me" must be checked before the
  # bare "review-requested:@me" (substring of the former).
  if [[ "$args" == *"user-review-requested:@me"* ]]; then
    # PR_7 is ALSO returned by the org-scoped reviewed-by:@me query below, so
    # the test can assert this pass contributes direct-request rather than
    # collapsing into org-review — which is what lets an org-wide re-request
    # bring back a PR the user has already approved.
    cat <<'JSON'
[
  {"id":"PR_7","number":7,"title":"Org-scoped review","body":"","url":"https://github.com/otherorg/repo/pull/7","repository":{"name":"repo","nameWithOwner":"otherorg/repo"},"isDraft":false,"author":{"login":"dave"}}
]
JSON
  elif [[ "$args" == *"reviewed-by:@me"* ]]; then
    # Exclusive to the ORG scope, so the test can assert no repo-scoped
    # signal (team-request/reviewed/commented) leaks onto it.
    cat <<'JSON'
[
  {"id":"PR_7","number":7,"title":"Org-scoped review","body":"","url":"https://github.com/otherorg/repo/pull/7","repository":{"name":"repo","nameWithOwner":"otherorg/repo"},"isDraft":false,"author":{"login":"dave"}}
]
JSON
  elif [[ "$args" == *"review-requested:@me"* ]]; then
    # This qualifier is team-inclusive and must NEVER be run org-scoped —
    # if fetch-reviews.sh regresses and calls it anyway, this PR would leak
    # into the output and the "PR8 never appears" assertion below catches it.
    cat <<'JSON'
[
  {"id":"PR_8","number":8,"title":"Team-only org PR","body":"","url":"https://github.com/otherorg/repo/pull/8","repository":{"name":"repo","nameWithOwner":"otherorg/repo"},"isDraft":false,"author":{"login":"eve"}}
]
JSON
  else
    printf '%s\n' '[]'
  fi
  exit 0
fi

if [[ "$args" == *"user-review-requested:@me"* ]]; then
  printf '%s\n' '[]'
elif [[ "$args" == *"review-requested:@me"* ]]; then
  # Team-inclusive: matches a request to ANY team the user is in. Team
  # requests come only from teams.conf now, so this must never run; if it
  # regresses, PR11 (a request to an unlisted team) leaks into the output.
  cat <<'JSON'
[
  {"id":"PR_11","number":11,"title":"Unlisted team PR","body":"","url":"https://github.com/testorg/repo/pull/11","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"frank"}}
]
JSON
elif [[ "$args" == *"reviewed-by:@me"* ]]; then
  cat <<'JSON'
[
  {"id":"PR_1","number":1,"title":"Add feature","body":"d","url":"https://github.com/testorg/repo/pull/1","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"alice"}},
  {"id":"PR_3","number":3,"title":"Bump lib","body":"","url":"https://github.com/testorg/repo/pull/3","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"dependabot[bot]"}},
  {"id":"PR_10","number":10,"title":"chore(master): release 8.21.10","body":"","url":"https://github.com/testorg/repo/pull/10","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"kognic-gha-release-bot[bot]"}}
]
JSON
elif [[ "$args" == *"commenter:@me"* ]]; then
  cat <<'JSON'
[
  {"id":"PR_4","number":4,"title":"My own PR","body":"","url":"https://github.com/testorg/repo/pull/4","repository":{"name":"repo","nameWithOwner":"testorg/repo"},"isDraft":false,"author":{"login":"Ragge"}}
]
JSON
else
  printf '%s\n' '[]'
fi
STUB
chmod +x "$WORKDIR/gh"

# --- Script copy + sibling repos.conf/org.conf/bots.conf so all scopes query.
cp "$REVIEWS_SCRIPT" "$WORKDIR/fetch-reviews.sh"
chmod +x "$WORKDIR/fetch-reviews.sh"
echo 'REPOS=("testorg/repo")' >"$WORKDIR/repos.conf"
echo 'ORGS=("testorg")' >"$WORKDIR/org.conf"
echo 'TEAMS=("testorg/ai-core-team" "testorg/scala-core")' >"$WORKDIR/teams.conf"
echo 'BOT_AUTHORS=("app/testbot" "app/dependabot" "app/kognic-renovate")' >"$WORKDIR/bots.conf"

output="$(PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh")"

fail() {
  echo "test-fetch-reviews: FAIL — $1" >&2
  echo "---- output ----" >&2
  printf '%s\n' "$output" >&2
  exit 1
}

assert() {
  local desc="$1" filter="$2"
  printf '%s' "$output" | jq -e "$filter" >/dev/null 2>&1 || fail "$desc"
}

# Output is a JSON array.
assert "output is a JSON array" 'type == "array"'

# Exactly seven PRs survive (PR1 deduped across two queries; draft PR5 now
# included; PR7 added by the org-scoped reviewed-by:@me query; PR9 added by
# the bot-author pass; PR3 returned by both reviewed-by and the bot-author
# pass collapses to one).
assert "exactly 8 items after dedup" 'length == 8'

# PR1 matched by review-requested AND reviewed-by -> one item, both signals.
assert "PR1 carries team-request" \
  'map(select(.url | endswith("/pull/1"))) | .[0].signals | index("team-request")'
assert "PR1 carries reviewed" \
  'map(select(.url | endswith("/pull/1"))) | .[0].signals | index("reviewed")'
assert "PR1 appears exactly once" \
  '[.[] | select(.url | endswith("/pull/1"))] | length == 1'
assert "PR1 keeps tag pr-review" \
  'map(select(.url | endswith("/pull/1"))) | .[0].tag == "pr-review"'

# Renovate bot PR included, author-bot + tag dependabot.
assert "renovate PR2 tagged dependabot" \
  'map(select(.url | endswith("/pull/2"))) | .[0].tag == "dependabot"'
assert "renovate PR2 carries author-bot" \
  'map(select(.url | endswith("/pull/2"))) | .[0].signals | index("author-bot")'

# Dependabot bot PR included, author-bot + tag dependabot.
assert "dependabot PR3 tagged dependabot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].tag == "dependabot"'
assert "dependabot PR3 carries author-bot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].signals | index("author-bot")'

# Self-authored PR carries author-me (so route() keeps it out of My Reviews).
# PR4's author login is "Ragge" while `gh api user` reports "ragge": GitHub
# logins are case-preserving but unique case-insensitively, so the match must
# not be case-sensitive.
assert "self-authored PR4 carries author-me despite a login case difference" \
  'map(select(.url | endswith("/pull/4"))) | .[0].signals | index("author-me")'
assert "self-authored PR4 carries commented" \
  'map(select(.url | endswith("/pull/4"))) | .[0].signals | index("commented")'

# Draft PR5 is included, and carries a "draft" label.
assert "draft PR5 included" \
  '[.[] | select(.url | endswith("/pull/5"))] | length == 1'
assert "draft PR5 carries draft label" \
  'map(select(.url | endswith("/pull/5"))) | .[0].labels | index("draft")'

# Non-draft PR1 does NOT carry a draft label.
assert "non-draft PR1 has no draft label" \
  'map(select(.url | endswith("/pull/1"))) | (.[0].labels | index("draft")) == null'

# PR7 is matched only by the org-scoped queries, so no repo-scoped signal may
# leak in. Its two org-scoped matches contribute DIFFERENT signals: reviewed-by
# collapses to org-review, while user-review-requested keeps direct-request —
# the fact that a review is pending from the user personally, which is what
# rescues an approved PR from being hidden.
assert "org-scoped-only PR7 carries org-review" \
  'map(select(.url | endswith("/pull/7"))) | .[0].signals | index("org-review")'
assert "org-scoped-only PR7 carries direct-request, not a collapsed org-review" \
  'map(select(.url | endswith("/pull/7"))) | .[0].signals | index("direct-request")'
assert "org-scoped-only PR7 carries no other signal" \
  'map(select(.url | endswith("/pull/7"))) | .[0].signals == ["direct-request","org-review"]'
assert "org-scoped-only PR7 keeps tag pr-review" \
  'map(select(.url | endswith("/pull/7"))) | .[0].tag == "pr-review"'

# PR8 is only returned by an org-scoped review-requested:@me call — a
# qualifier fetch-reviews.sh must NEVER run org-scoped (it also matches
# team-based requests). If it ever regresses and calls it, PR8 leaks in.
assert "team-inclusive org-scoped query never runs (PR8 absent)" \
  '[.[] | select(.url | endswith("/pull/8"))] | length == 0'

# --- Team-scoped pass (teams.conf) -----------------------------------------
# FetchReviews.TeamPassIsTheOnlyTeamRequestProducer in
# docs/specs/feed-scripts.allium.

# PR11 is only returned by a repo-scoped review-requested:@me — a request to a
# team the user is in but did not list. It must not reach Team Reviews.
assert "team-inclusive repo-scoped query never runs (PR11 absent)" \
  '[.[] | select(.url | endswith("/pull/11"))] | length == 0'
assert "PR5, requested only from a listed team, carries team-request" \
  'map(select(.url | endswith("/pull/5"))) | .[0].signals | index("team-request")'
assert "PR1, requested from both listed teams, appears once" \
  '[.[] | select(.url | endswith("/pull/1"))] | length == 1'
team_calls="$(grep -c 'team-review-requested:' "$WORKDIR/gh-args.log" || true)"
[[ "$team_calls" == "2" ]] ||
  fail "expected one team-review-requested search per listed team (2), got $team_calls"
while IFS= read -r line; do
  [[ "$line" == *"--owner testorg"* ]] ||
    fail "a team search must be scoped to its team's org: $line"
done < <(grep 'team-review-requested:' "$WORKDIR/gh-args.log")
if grep -E -- '(^| )review-requested:@me' "$WORKDIR/gh-args.log" | grep -qv 'user-review-requested'; then
  fail "the team-inclusive review-requested:@me qualifier must not run in any scope"
fi

# --- Bot-author pass (bots.conf) -------------------------------------------

# PR9 is matched by NO review query — only by --author app/testbot. It must
# carry author-bot and ONLY author-bot, which is what makes route() send it to
# Bots (RouteSignals rule 2) rather than the my_reviews fallback.
assert "bot-only PR9 included" \
  '[.[] | select(.url | endswith("/pull/9"))] | length == 1'
assert "bot-only PR9 carries author-bot" \
  'map(select(.url | endswith("/pull/9"))) | .[0].signals | index("author-bot")'
assert "bot-only PR9 carries no other signal" \
  'map(select(.url | endswith("/pull/9"))) | .[0].signals == ["author-bot"]'
assert "bot-only PR9 tagged dependabot" \
  'map(select(.url | endswith("/pull/9"))) | .[0].tag == "dependabot"'

# PR3 is returned by BOTH reviewed-by:@me and --author app/dependabot. It must
# collapse to one item carrying both signals — engagement then wins over the
# bot rule in route(), keeping a bot PR the user reviewed in My Reviews.
assert "PR3 appears exactly once across both passes" \
  '[.[] | select(.url | endswith("/pull/3"))] | length == 1'
assert "PR3 carries reviewed" \
  'map(select(.url | endswith("/pull/3"))) | .[0].signals | index("reviewed")'
assert "PR3 carries author-bot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].signals | index("author-bot")'

# The bot-author pass normalises `gh pr list`'s "app/<slug>" author form to
# the "<slug>[bot]" form `gh search prs` reports, so the label a card shows is
# the same whichever pass found it. PR9 is reached by the bot pass alone.
assert "bot-only PR9 is labelled with the [bot] login, not the app/ form" \
  'map(select(.url | endswith("/pull/9"))) | .[0].labels | index("@testbot[bot]")'
assert "no item carries an app/ author label" \
  'all(.labels | all(startswith("@app/") | not))'
# gh pr list has no repository field; the pass fills it from the queried repo.
assert "bot-only PR9 carries its repo label" \
  'map(select(.url | endswith("/pull/9"))) | .[0].labels | index("repo")'
assert "bot-only PR9 keyed by its repo" \
  'map(select(.url | endswith("/pull/9"))) | .[0].external_id == "review:testorg/repo#9"'

# The cap is PER REPO, not per query: every bot-author call carries exactly
# one --repo, --limit 20, and newest-first sorting. A single multi-repo call
# with one --limit would let a busy repo starve the others.
bot_calls="$(grep -c -- '--author app/' "$WORKDIR/gh-args.log" || true)"
[[ "$bot_calls" == "3" ]] ||
  fail "expected 3 bot-author calls (1 repo x 3 authors), got $bot_calls"
while read -r line; do
  # `gh pr list`, not `gh search prs`: the pass must stay off the REST search
  # pool, which its per-(repo x author) calls exhausted (task 77856).
  [[ "$line" == "pr list "* ]] ||
    fail "bot-author call must use gh pr list, not the search pool: $line"
  [[ "$line" == *"--state open"* ]] ||
    fail "bot-author call missing --state open: $line"
  [[ "$line" == *"--limit 20"* ]] ||
    fail "bot-author call missing --limit 20: $line"
  [[ "$line" == *"--search sort:created-desc"* ]] ||
    fail "bot-author call missing newest-first sort: $line"
  repo_count="$(grep -o -- '--repo' <<<"$line" | wc -l)"
  [[ "$repo_count" == "1" ]] ||
    fail "bot-author call must scope ONE repo, got $repo_count: $line"
done < <(grep -- '--author app/' "$WORKDIR/gh-args.log")

# Only the eight review searches (3 repo-scoped + 3 org-scoped + 1 per team
# in teams.conf) draw on the REST search pool, whatever the bot config. Before task 77856 the bot pass
# added one search per (repo x author) and tripped the secondary rate limit.
search_calls="$(grep -c '^search prs' "$WORKDIR/gh-args.log" || true)"
[[ "$search_calls" == "8" ]] ||
  fail "expected exactly 8 search-pool calls (the review searches), got $search_calls"

# Every repo is probed once before its bot PRs are listed, since gh pr list
# reads an unreachable repo as an empty one.
probe_calls="$(grep -c '^api repos/testorg/repo' "$WORKDIR/gh-probe.log" || true)"
[[ "$probe_calls" == "1" ]] ||
  fail "expected 1 repo probe (1 repo), got $probe_calls"

# --- Only a CONFIGURED dependency bot earns tag "dependabot" ---------------

# PR10 is authored by a release bot. Its login ends in "[bot]" exactly like
# Renovate's, but it is NOT in bots.conf, so it authored something other than a
# dependency update — here a release-please PR. It must NOT get the dependency
# review runbook, which would try to classify a bump the PR does not contain.
assert "release-bot PR10 included" \
  '[.[] | select(.url | endswith("/pull/10"))] | length == 1'
assert "release-bot PR10 tagged pr-review, not dependabot" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "pr-review"'

# The signal is a separate question from the tag: author-bot says who wrote the
# PR (which drives routing), the tag says which runbook fits it. A release bot
# is still a bot, so the signal stays on the login suffix.
assert "release-bot PR10 still carries author-bot" \
  'map(select(.url | endswith("/pull/10"))) | .[0].signals | index("author-bot")'

# The positive half: a bot that IS listed keeps the dependency tag.
assert "renovate PR2 is a configured dep bot, so stays dependabot" \
  'map(select(.url | endswith("/pull/2"))) | .[0].tag == "dependabot"'

# --- CI status label ------------------------------------------------------

# Every PR whose head commit has a check rollup carries exactly one ci: label,
# from the three-string vocabulary. SUCCESS -> pass, FAILURE and ERROR -> fail,
# PENDING and EXPECTED -> pending.
assert "PR1 (SUCCESS) carries ci:pass" \
  'map(select(.url | endswith("/pull/1"))) | .[0].labels | index("ci:pass")'
assert "PR2 (FAILURE) carries ci:fail" \
  'map(select(.url | endswith("/pull/2"))) | .[0].labels | index("ci:fail")'
assert "PR3 (PENDING) carries ci:pending" \
  'map(select(.url | endswith("/pull/3"))) | .[0].labels | index("ci:pending")'
assert "PR5 (ERROR) carries ci:fail" \
  'map(select(.url | endswith("/pull/5"))) | .[0].labels | index("ci:fail")'
assert "PR7 (EXPECTED) carries ci:pending" \
  'map(select(.url | endswith("/pull/7"))) | .[0].labels | index("ci:pending")'

# A succeeded rollup with a required check that never reported is pending,
# not passed (ARequiredCheckThatNeverReportedIsPendingNotPassed). PR4's base
# has two required-status-check rules; "gha-scala/build" never reported.
assert "PR4 (SUCCESS, required check missing) carries ci:pending" \
  'map(select(.url | endswith("/pull/4"))) | .[0].labels | index("ci:pending")'
assert "PR4 does not carry ci:pass" \
  'map(select(.url | endswith("/pull/4"))) | .[0].labels | index("ci:pass") == null'
# PR2 also misses a required check, but its rollup failed: the label stays fail.
assert "PR10 (SUCCESS, every required check reported) carries ci:pass" \
  'map(select(.url | endswith("/pull/10"))) | .[0].labels | index("ci:pass")'
assert "PR2 (FAILURE, required check missing) keeps ci:fail" \
  'map(select(.url | endswith("/pull/2"))) | .[0].labels | index("ci:fail")'

# Classic protection is read once per distinct (repo, base) among the
# succeeded PRs (PR1 on main, PR4 on release), not per PR and not for PR2's
# failed one.
sort "$WORKDIR/gh-branches.log" | cut -d' ' -f2 >"$WORKDIR/branches.sorted"
printf '%s\n' repos/testorg/repo/branches/main repos/testorg/repo/branches/release |
  diff - "$WORKDIR/branches.sorted" >/dev/null ||
  fail "expected one classic-protection read per succeeded (repo, base), got: $(cat "$WORKDIR/branches.sorted")"

# A PR with NO checks gets NO ci label — absence means "nothing ran", which
# must not be collapsed into pass.
assert "PR9 (no rollup) carries no ci label" \
  'map(select(.url | endswith("/pull/9"))) | [.[0].labels[] | select(startswith("ci:"))] | length == 0'

# Exactly one ci: label per item, never two.
assert "no item carries more than one ci: label" \
  'all([.labels[] | select(startswith("ci:"))] | length <= 1)'

# The draft label still comes first — the ci label is appended, so feed-ordered
# labels keep their meaning.
assert "PR5 keeps its draft label alongside ci:fail" \
  'map(select(.url | endswith("/pull/5"))) | .[0].labels | index("draft")'

# The transient node id used to key the CI lookup must not leak into the wire
# format.
assert "no item leaks the internal pr id field" \
  'all(has("_pr_id") | not)'

# ONE batched graphql call per poll covers every deduped PR — not one per PR.
graphql_calls="$(wc -l <"$WORKDIR/gh-graphql.log")"
[[ "$graphql_calls" == "1" ]] ||
  fail "expected 1 batched graphql call, got $graphql_calls"
for node in PR_1 PR_2 PR_3 PR_4 PR_5 PR_7 PR_9 PR_10; do
  grep -q "ids\[\]=$node" "$WORKDIR/gh-graphql.log" ||
    fail "batched graphql call omitted $node"
done

# --- The approved signal ---------------------------------------------------

# The user's latest opinionated review is an approval. Dispatch's
# ExcludeFromReviews rule is what drops the item; the script only states the
# fact, so the PR is still emitted here.
assert "PR1 (approved) carries the approved signal" \
  'map(select(.url | endswith("/pull/1"))) | .[0].signals | index("approved")'
assert "PR2 (approved) carries the approved signal" \
  'map(select(.url | endswith("/pull/2"))) | .[0].signals | index("approved")'

# A changes-requested review is opinionated but is NOT an approval.
assert "PR5 (changes requested) carries no approved signal" \
  'map(select(.url | endswith("/pull/5"))) | .[0].signals | index("approved") == null'

# No opinionated review by the user means no signal.
assert "PR4 (no review by me) carries no approved signal" \
  'map(select(.url | endswith("/pull/4"))) | .[0].signals | index("approved") == null'

# The pending review request is NOT re-derived here — direct-request and
# team-request already carry it, from the searches. Nothing should emit a
# "review-requested" signal.
assert "no item carries a review-requested signal" \
  'all(.signals | index("review-requested") == null)'

# --- A failed login lookup SKIPS the resolution rather than guessing -------

# One run, both streams: stderr to a file so the stdout assertions and the
# stderr assertion below observe the SAME execution.
: >"$WORKDIR/gh-graphql.log"
no_user_output="$(STUB_NO_USER=1 PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>"$WORKDIR/no-user.err")"
printf '%s' "$no_user_output" | jq -e 'length == 8' >/dev/null 2>&1 ||
  fail "a failed login lookup must not cost the emission its items"
printf '%s' "$no_user_output" |
  jq -e 'all(.signals | index("approved") == null)' >/dev/null 2>&1 ||
  fail "a failed login lookup must yield NO approved signal rather than a guess"
printf '%s' "$no_user_output" |
  jq -e 'all(.signals | index("author-me") == null)' >/dev/null 2>&1 ||
  fail "a failed login lookup must yield NO author-me signal either"
# CI status does not need the login, so it must survive the same failure.
printf '%s' "$no_user_output" |
  jq -e 'map(select(.url | endswith("/pull/1"))) | .[0].labels | index("ci:pass")' >/dev/null 2>&1 ||
  fail "a failed login lookup must not cost the CI label, which needs no login"
# ...and it must SAY SO. Silence here leaves a user with no explanation for
# their own and their approved PRs reappearing on the board.
grep -q "gh api user failed" "$WORKDIR/no-user.err" ||
  fail "a failed login lookup must write a diagnostic to stderr"

# --- A failed CI fetch degrades to no ci label, never a wrong one ----------

: >"$WORKDIR/gh-graphql.log"
ci_fail_output="$(STUB_CI_FAIL=1 PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>"$WORKDIR/ci-fail.err")"
grep -q "gh api graphql (pr state) failed" "$WORKDIR/ci-fail.err" ||
  fail "a failed CI fetch must write a diagnostic to stderr"
printf '%s' "$ci_fail_output" | jq -e 'length == 8' >/dev/null 2>&1 ||
  fail "a failed CI fetch must not cost the emission its items"
printf '%s' "$ci_fail_output" |
  jq -e 'all([.labels[] | select(startswith("ci:"))] | length == 0)' >/dev/null 2>&1 ||
  fail "a failed CI fetch must yield NO ci label rather than a wrong one"
printf '%s' "$ci_fail_output" | jq -e 'all(has("_pr_id") | not)' >/dev/null 2>&1 ||
  fail "a failed CI fetch must still strip the internal pr id field"
# The review-state signals ride the same request, so they degrade with it —
# toward VISIBLE (no "approved"), never toward hiding review work.
printf '%s' "$ci_fail_output" |
  jq -e 'all(.signals | index("approved") == null)' >/dev/null 2>&1 ||
  fail "a failed batched fetch must yield NO approved signal rather than a wrong one"

# --- Required checks: what cannot be read in full is no ci label -----------

# PR1's rollup succeeded and every requirement is met by default. Each case
# changes one input, and the label must follow.
pr1_ci() {
  local case="$1"
  : >"$WORKDIR/gh-branches.log"
  STUB_REQ_CASE="$case" PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>"$WORKDIR/req.err" |
    jq -c 'map(select(.url | endswith("/pull/1"))) | [.[0].labels[] | select(startswith("ci:"))]'
}
[[ "$(pr1_ci classic_extra)" == '["ci:pending"]' ]] ||
  fail "a classic-protection context that never reported must make PR1 ci:pending"
[[ "$(pr1_ci nothing_required)" == '["ci:pass"]' ]] ||
  fail "a base branch that requires nothing must leave PR1 ci:pass"
[[ "$(pr1_ci unknown_state)" == '[]' ]] ||
  fail "a rollup state outside CiLabel must leave PR1 with no ci label"
for case in branch_fail contexts_paged rules_paged no_base; do
  [[ "$(pr1_ci "$case")" == '[]' ]] ||
    fail "$case: requirements that cannot be read in full must leave PR1 with no ci label"
  grep -q "required checks" "$WORKDIR/req.err" ||
    fail "$case: an unreadable requirement must write a stderr line"
  if grep -q "No such file" "$WORKDIR/req.err"; then
    fail "$case: stderr must carry the reason, not a missing-file error: $(cat "$WORKDIR/req.err")"
  fi
done
# A failed classic read costs the succeeded PRs their label, not the others.
: >"$WORKDIR/gh-branches.log"
branch_fail_output="$(STUB_REQ_CASE=branch_fail PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>/dev/null)"
printf '%s' "$branch_fail_output" |
  jq -e 'map(select(.url | endswith("/pull/2"))) | .[0].labels | index("ci:fail")' >/dev/null 2>&1 ||
  fail "a failed classic-protection read must not cost a failed PR its ci:fail"

# --- Bot-author pass is inert without bots.conf ----------------------------

rm "$WORKDIR/bots.conf"
: >"$WORKDIR/gh-args.log"
output="$(PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh")"

assert "without bots.conf, back to 7 items" 'length == 7'
assert "without bots.conf, PR9 absent" \
  '[.[] | select(.url | endswith("/pull/9"))] | length == 0'
# PR3 still carries author-bot — that signal comes from the author login, not
# from the bot-author pass, and is what kept bot PRs routable before this pass
# existed. (jq's `unique` sorts, hence the ordering here.)
assert "without bots.conf, PR3 keeps its login-derived author-bot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].signals == ["author-bot","reviewed"]'

# An unconfigured deployment has not said which of its bots are dependency
# bots, so the tag falls back to the "[bot]" suffix — exactly what this script
# did before the list was consulted. The narrowing applies only once the
# deployment has named its dependency bots.
assert "without bots.conf, PR3 falls back to tag dependabot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].tag == "dependabot"'
assert "without bots.conf, the release bot falls back too" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "dependabot"'

if grep -q -- '--author app/' "$WORKDIR/gh-args.log"; then
  fail "bot-author pass ran without bots.conf"
fi

# ===========================================================================
# RELEASE_BOT_AUTHORS: FetchReviews.TagFromAuthorConfig in
# docs/specs/feed-scripts.allium.
# ===========================================================================

run_with_conf() {
  printf '%s\n' "$1" >"$WORKDIR/bots.conf"
  : >"$WORKDIR/gh-args.log"
  output="$(PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh")"
}

# --- A listed release bot's PRs get tag release-please ----------------------

run_with_conf 'BOT_AUTHORS=("app/testbot" "app/dependabot" "app/kognic-renovate")
RELEASE_BOT_AUTHORS=("app/kognic-gha-release-bot")'

# The bot-author pass queries BOTH lists: one call per (repo x author, either
# list), each capped per repo and newest-first.
bot_calls="$(grep -c -- '--author app/' "$WORKDIR/gh-args.log" || true)"
[[ "$bot_calls" == "4" ]] ||
  fail "expected 4 bot-author calls (1 repo x (3 dependency + 1 release) authors), got $bot_calls"
grep -q -- '--author app/kognic-gha-release-bot' "$WORKDIR/gh-args.log" ||
  fail "the bot-author pass did not query the RELEASE_BOT_AUTHORS bot"
while read -r line; do
  [[ "$line" == "pr list "* && "$line" == *"--limit 20"* && "$line" == *"--search sort:created-desc"* ]] ||
    fail "release bot-author call is not capped per repo newest-first: $line"
  repo_count="$(grep -o -- '--repo' <<<"$line" | wc -l)"
  [[ "$repo_count" == "1" ]] ||
    fail "release bot-author call must scope ONE repo, got $repo_count: $line"
done < <(grep -- '--author app/kognic-gha-release-bot' "$WORKDIR/gh-args.log")

# PR11 reaches the board through the bot-author pass alone.
assert "with a release list, 9 items (PR11 added by the release pass)" 'length == 9'
assert "release-only PR11 included once" \
  '[.[] | select(.url | endswith("/pull/11"))] | length == 1'
assert "release-only PR11 tagged release-please" \
  'map(select(.url | endswith("/pull/11"))) | .[0].tag == "release-please"'
assert "release-only PR11 carries author-bot and nothing else, so it routes to Bots" \
  'map(select(.url | endswith("/pull/11"))) | .[0].signals == ["author-bot"]'

# PR10 is the same bot's PR, reached through a review query.
assert "listed release-bot PR10 tagged release-please" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "release-please"'
assert "listed release-bot PR10 still carries author-bot" \
  'map(select(.url | endswith("/pull/10"))) | .[0].signals | index("author-bot")'

# The dependency tag logic is unchanged.
assert "with a release list, renovate PR2 stays dependabot" \
  'map(select(.url | endswith("/pull/2"))) | .[0].tag == "dependabot"'
assert "with a release list, dependabot PR3 stays dependabot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].tag == "dependabot"'
assert "with a release list, testbot PR9 stays dependabot" \
  'map(select(.url | endswith("/pull/9"))) | .[0].tag == "dependabot"'
assert "with a release list, human PR1 stays pr-review" \
  'map(select(.url | endswith("/pull/1"))) | .[0].tag == "pr-review"'
assert "only the release bot's PRs are tagged release-please" \
  '[.[] | select(.tag == "release-please") | .url | split("/") | last] | sort == ["10","11"]'

# --- The tag is matched case-insensitively, as an author is ----------------

run_with_conf 'BOT_AUTHORS=("app/testbot" "app/dependabot" "app/kognic-renovate")
RELEASE_BOT_AUTHORS=("app/Kognic-GHA-Release-Bot")'
assert "a mixed-case release entry still tags PR10 release-please" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "release-please"'

# --- An unlisted release bot stays pr-review --------------------------------
# The tag is earned only by being named; the "[bot]" suffix never earns it.

run_with_conf 'BOT_AUTHORS=("app/testbot" "app/dependabot" "app/kognic-renovate")
RELEASE_BOT_AUTHORS=("app/some-other-release-bot")'
assert "an unlisted release bot's PR10 stays pr-review" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "pr-review"'
assert "no item is tagged release-please when its author is not listed" \
  'all(.tag != "release-please")'
grep -q -- '--author app/some-other-release-bot' "$WORKDIR/gh-args.log" ||
  fail "the bot-author pass did not query the configured release bot"

# And with NO release list, nothing is ever tagged release-please, even though
# PR10's author login ends in "[bot]".
run_with_conf 'BOT_AUTHORS=("app/testbot" "app/dependabot" "app/kognic-renovate")'
assert "without RELEASE_BOT_AUTHORS, no item is tagged release-please" \
  'all(.tag != "release-please")'
assert "without RELEASE_BOT_AUTHORS, PR10 stays pr-review" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "pr-review"'

run_with_conf 'BOT_AUTHORS=()
RELEASE_BOT_AUTHORS=()'
assert "with both lists empty, no item is tagged release-please" \
  'all(.tag != "release-please")'
if grep -q -- '--author app/' "$WORKDIR/gh-args.log"; then
  fail "bot-author pass ran with both lists empty"
fi

# --- A listed release bot is not handed dependabot by the suffix fallback --
# With BOT_AUTHORS empty the dependabot tag falls back to the "[bot]" suffix,
# but the release list is checked FIRST.

run_with_conf 'BOT_AUTHORS=()
RELEASE_BOT_AUTHORS=("app/kognic-gha-release-bot")'
bot_calls="$(grep -c -- '--author app/' "$WORKDIR/gh-args.log" || true)"
[[ "$bot_calls" == "1" ]] ||
  fail "with only a release list, expected 1 bot-author call, got $bot_calls"
grep -q -- '--author app/kognic-gha-release-bot' "$WORKDIR/gh-args.log" ||
  fail "with BOT_AUTHORS empty, the pass must still query RELEASE_BOT_AUTHORS"
assert "with only a release list, 8 items (7 review-query PRs + release-only PR11)" \
  'length == 8'
assert "with BOT_AUTHORS empty, listed release bot PR10 is release-please, not dependabot" \
  'map(select(.url | endswith("/pull/10"))) | .[0].tag == "release-please"'
assert "with BOT_AUTHORS empty, release-only PR11 is release-please" \
  'map(select(.url | endswith("/pull/11"))) | .[0].tag == "release-please"'
assert "with BOT_AUTHORS empty, PR3 still falls back to dependabot" \
  'map(select(.url | endswith("/pull/3"))) | .[0].tag == "dependabot"'
assert "with BOT_AUTHORS empty, PR2 still falls back to dependabot" \
  'map(select(.url | endswith("/pull/2"))) | .[0].tag == "dependabot"'
assert "with BOT_AUTHORS empty, testbot PR9 is not swept in (not on either list)" \
  '[.[] | select(.url | endswith("/pull/9"))] | length == 0'

# ===========================================================================
# Task 77856: the bot-author pass moved off the REST search pool to
# `gh pr list`. The no-starvation guarantee must survive the move, and an
# unreachable repo must stay a loud failure.
# ===========================================================================

# --- One repo's bot backlog cannot starve another's -------------------------

printf '%s\n' 'REPOS=("testorg/busy" "testorg/quiet")' >"$WORKDIR/repos.conf"
: >"$WORKDIR/gh-probe.log"
run_with_conf 'BOT_AUTHORS=("app/busybot")'

assert "the busy repo is capped at 20 bot PRs" \
  '[.[] | select(.external_id | startswith("review:testorg/busy#"))] | length == 20'
assert "the quiet repo keeps its bot PR despite the busy repo's backlog" \
  '[.[] | select(.external_id | startswith("review:testorg/quiet#"))] | length == 1'
assert "the quiet repo's bot PR routes to Bots" \
  'map(select(.external_id == "review:testorg/quiet#100")) | .[0].signals == ["author-bot"]'
bot_calls="$(grep -c -- '--author app/busybot' "$WORKDIR/gh-args.log" || true)"
[[ "$bot_calls" == "2" ]] ||
  fail "expected 2 bot-author calls (2 repos x 1 author), got $bot_calls"
search_calls="$(grep -c '^search prs' "$WORKDIR/gh-args.log" || true)"
[[ "$search_calls" == "8" ]] ||
  fail "with 2 repos the search pool still sees only the 8 review searches, got $search_calls"

# --- An unreachable repo is skipped LOUDLY ----------------------------------
# gh pr list reads a repo it cannot see as one with no PRs. The probe turns
# that into a stderr line, so the cycle syncs additively and keeps the repo's
# bot cards instead of removing them.

printf '%s\n' 'BOT_AUTHORS=("app/busybot")' >"$WORKDIR/bots.conf"
: >"$WORKDIR/gh-args.log"
output="$(STUB_UNREACHABLE=testorg/busy PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>"$WORKDIR/unreachable.err")"
grep -q "testorg/busy" "$WORKDIR/unreachable.err" ||
  fail "an unreachable repo must write a diagnostic naming it to stderr"
assert "an unreachable repo contributes no bot PRs" \
  '[.[] | select(.external_id | startswith("review:testorg/busy#"))] | length == 0'
assert "an unreachable repo does not cost the other repos their bot PRs" \
  '[.[] | select(.external_id | startswith("review:testorg/quiet#"))] | length == 1'
if grep -q -- '--repo testorg/busy' <(grep -- '--author app/' "$WORKDIR/gh-args.log"); then
  fail "the bot-author pass listed PRs in a repo whose probe failed"
fi

# --- Team-scoped pass is inert without teams.conf --------------------------

rm "$WORKDIR/teams.conf"
: >"$WORKDIR/gh-args.log"
output="$(PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh")"
assert "without teams.conf, no item carries team-request" \
  'all(.signals | index("team-request") == null)'
if grep -q 'team-review-requested:' "$WORKDIR/gh-args.log"; then
  fail "team-scoped pass ran without teams.conf"
fi

# --- A review search at its limit warns -------------------------------------
# One call per qualifier over every repo is capped at 100; a PR past the cut
# would read as gone, so the script says so on stderr (the cycle then syncs
# additively instead of deleting cards).

output="$(PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>"$WORKDIR/below.err")"
if grep -q "limit" "$WORKDIR/below.err"; then
  fail "a review search below its limit must not warn"
fi
output="$(STUB_SEARCH_FULL=1 PATH="$WORKDIR:$PATH" bash "$WORKDIR/fetch-reviews.sh" 2>"$WORKDIR/full.err")"
grep -q "commenter:@me.*limit" "$WORKDIR/full.err" ||
  fail "a review search that fills its limit must warn on stderr, naming the qualifier"
assert "a full search still emits its PRs" \
  '[.[] | select(.title == "#1000 Full")] | length == 1'

echo "test-fetch-reviews: all assertions passed"
