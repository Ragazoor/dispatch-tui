#!/usr/bin/env bash
# fetch-reviews.sh — outputs every open PR you are involved with as a single,
# deduped FeedItem JSON array, for use as a dispatch feed_command.
#
# Prerequisites: gh CLI (https://cli.github.com/) and jq must be in PATH.
#
# Setup:
#   1. Copy this file to scripts/local/fetch-reviews.sh
#   2. Edit repos.conf in the same directory (the REPOS array) to list the
#      "owner/repo" slugs you want review-related PR activity for. This is
#      the same SSOT fetch-cve.sh reads, so reviews and CVEs stay scoped to
#      one repo list. Feeds My/Team/Bots exactly as before.
#   3. Optionally edit org.conf in the same directory (the ORGS array) to
#      list GitHub org slugs you want review activity for. This is a
#      SEPARATE scope: it re-runs the three personal review queries against
#      whole orgs instead of the repo list, and every match routes to My
#      Reviews only (it never widens Team Reviews or Bots).
#   4. Edit teams.conf in the same directory (the TEAMS array of
#      "<org>/<team-slug>" entries) to list the teams whose review requests
#      belong in Team Reviews. It is the ONLY source of Team Reviews: with
#      no teams listed, Team Reviews stays empty.
#   5. Point the parent "Reviews" epic's feed_command at the local copy.
#      There is NO scope argument — the dispatch role router (feed_role =
#      reviews_parent) splits the single emission into My / Team / Bots
#      sub-epics using the per-PR `signals` this script attaches.
#
# What it emits:
#   ONE FeedItem array covering the union of these open-PR searches, each PR
#   tagged with the signal(s) that matched it:
#     - user-review-requested:@me   -> signal "direct-request" (direct only)
#     - reviewed-by:@me             -> signal "reviewed"
#     - commenter:@me -author:@me   -> signal "commented" (excludes your own PRs)
#   These three are scoped by repos.conf's REPOS list. All three are run
#   again, scoped by org.conf's ORGS list instead, and every match from
#   that pass carries a single shared signal so it always lands in My
#   Reviews:
#     - reviewed-by:@me | commenter:@me -author:@me
#                                   (per org)  -> signal "org-review"
#     - user-review-requested:@me   (per org)  -> signal "direct-request",
#       the same signal its repo-scoped twin emits. It states a fact the other
#       two do not — a review is pending from you personally — and that fact is
#       what brings an already-approved PR back. Routing is unchanged: both
#       signals yield My Reviews and both lose to the bot rule.
#   review-requested:@me is run in NEITHER scope: it matches PRs requested
#   from ANY team you belong to, and team membership is not the same as
#   wanting the team's review work.
#
#   Team requests come from a TEAM-scoped pass instead, one search per team
#   in teams.conf, org-wide (the PRs of a team live wherever the team works,
#   not only in repos.conf's repos):
#     - team-review-requested:<org>/<team>  (--owner <org>)
#                                   -> signal "team-request"
#   It is the only producer of team-request, so Team Reviews is exactly
#   "PRs that ask one of my listed teams for review". A misspelt team makes
#   gh fail ("is not a valid team name"); the failure is reported on stderr
#   like any other failed search.
#
#   A fifth pass covers bot-authored PRs you have NO review involvement with,
#   which the review queries above can never reach:
#     - --author <bot>            (gh pr list, per bot in bots.conf, per repo in
#                                  repos.conf) -> signal "author-bot"
#   Bot logins go in bots.conf (the BOT_AUTHORS array) because they are
#   deployment-specific: a self-hosted Renovate app is named after the org
#   that installed it (e.g. app/kognic-renovate, not app/renovate). The pass
#   also queries RELEASE_BOT_AUTHORS, and is skipped only when both lists are
#   absent or empty. It emits "author-bot" rather than a new
#   signal because dispatch's router already maps {author-bot} to Bots, and a
#   bot PR you HAVE reviewed still merges to one item and stays in My Reviews
#   (engagement wins over the bot rule). Repo-scoped only — org-wide bot
#   authorship would sweep in every dependency PR in the org.
#
#   Plus per-PR author signals: "author-bot" when the author login ends in
#   "[bot]" (Renovate/Dependabot), "author-me" when the author is the gh user.
#
#   A FINAL pass, after dedup, attaches each PR's CI status as a label:
#     - "ci:pass"    the head commit's check rollup succeeded and every check
#                    the base branch requires reported
#     - "ci:fail"    the rollup failed or errored
#     - "ci:pending" the rollup is running, or expected but not started — which
#                    includes a required check that never reported (a path
#                    filter the PR misses), as GitHub shows it
#   A PR with NO checks gets NO ci label: absence means "nothing ran", which is
#   distinct from all three and must not be collapsed into "pass". `gh search
#   prs --json` exposes no check field at all, so this is a separate request —
#   ONE batched `gh api graphql` per poll over every deduped PR, not one call
#   per PR. A passing PR then needs its base branch's classic protection, one
#   REST read per distinct (repo, base) among the passing PRs. A failed fetch
#   degrades to no ci label, never a wrong one, and never fails the emission.
#
#   That SAME batched request also resolves where your own review of each PR
#   stands, and appends one more signal:
#     - "approved"   your LATEST OPINIONATED review on the PR is an approval.
#                    An opinionated review approves or requests changes; a
#                    plain comment is neither and does not displace an earlier
#                    approval. A dismissed approval does not count.
#   Dispatch's ExcludeFromReviews rule drops an "approved" PR that carries
#   neither direct-request nor team-request: you already approved it and nobody
#   has asked you to look again, so it is not review work. The decision lives
#   in the runtime, not here — this script only states the fact.
#   It is not derivable from the searches: `reviewed-by:@me` matches an
#   approval and a changes-requested review identically. It needs your login,
#   so a failed `gh api user` SKIPS the resolution (no approved signal on any
#   item that cycle) rather than guessing. A failed request degrades to no
#   signal, never a wrong one — which errs toward showing a PR, so no failure
#   can hide outstanding review work.
#
#   A PR matched by several searches appears ONCE, with its signals merged
#   (unioned) — the dedup groups by URL and unions the signal arrays.
#
#   Bot-authored PRs are INCLUDED (Renovate/Dependabot are no longer excluded).
#   A PR authored by one of bots.conf's RELEASE_BOT_AUTHORS gets tag
#   "release-please" (checked first); one authored by one of BOT_AUTHORS gets
#   tag "dependabot"; every other PR gets tag "pr-review", INCLUDING one
#   authored by a bot that is on neither list — an unlisted release bot's PR is
#   not a dependency update and must not get the dependency runbook, and
#   "release-please" is only ever earned by being named, never derived from
#   the "[bot]" suffix. Draft PRs are INCLUDED, with a "draft"
#   label appended so the TUI card shows it.
#
# Output format (FeedItem):
#   [{"external_id":"review:org/repo#42","title":"#42 PR title","description":"...","url":"...","status":"backlog","tag":"pr-review","labels":["@author","repo","ci:pass"],"signals":["team-request","reviewed"]}]
#
# Routing is handled by dispatch, not here. The signal vocabulary is the wire
# contract with the role router (see docs/specs/feeds.allium, enum Signal).

set -euo pipefail

# ---------------------------------------------------------------------------
# Repositories to search for the review-related queries: edit repos.conf in
# the same directory (the REPOS array — SSOT shared with fetch-cve.sh). Falls
# back to skipping those queries when repos.conf is absent or lists no repos.
REPOS=()

# Organisations to search for the org-scoped review queries ONLY: edit
# org.conf in the same directory (the ORGS array). Falls back to skipping
# those queries when org.conf is absent or lists no orgs.
ORGS=()

# Teams for the team-scoped pass: edit teams.conf in the same directory (the
# TEAMS array of "<org>/<team-slug>" entries). Falls back to skipping that
# pass, and so to an empty Team Reviews, when teams.conf is absent or empty.
TEAMS=()

# Bot author logins for the bot-author pass: edit bots.conf in the same
# directory (the BOT_AUTHORS array), using gh search's app form, e.g.
# "app/kognic-renovate". Falls back to skipping that pass when bots.conf is
# absent or lists no authors — note fetch-dependabot.sh reads the SAME list and
# treats an empty one differently (it falls back to app/kognic-renovate), so a
# change here is not local to this script.
BOT_AUTHORS=()

# Release bot logins (bots.conf's RELEASE_BOT_AUTHORS, same app form). Their
# open PRs join the bot-author pass and earn tag "release-please".
RELEASE_BOT_AUTHORS=()

# Node ids per batched CI-status query. GraphQL `nodes(ids: [...])` caps at 100;
# 50 leaves headroom and keeps the argument list well inside any command-line
# limit. Raising it reduces calls per poll, never correctness.
CI_BATCH=50

# Branch-protection reads in flight at once (check_required_checks).
CLASSIC_PARALLEL=8

# Per-repo cap on the bot-author pass. Applied to each (repo x author) call
# individually — see search_bot_prs for why it is not one capped multi-repo
# query.
BOT_LIMIT=20

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [[ -f "$SCRIPT_DIR/repos.conf" ]]; then
  # shellcheck source=repos.conf
  source "$SCRIPT_DIR/repos.conf"
fi
if [[ -f "$SCRIPT_DIR/org.conf" ]]; then
  # shellcheck source=org.conf
  source "$SCRIPT_DIR/org.conf"
fi
if [[ -f "$SCRIPT_DIR/teams.conf" ]]; then
  # shellcheck source=teams.conf
  source "$SCRIPT_DIR/teams.conf"
fi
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
      echo "fetch-reviews: bots.conf - BOT_AUTHORS entry \"$author\" is not in gh's app form (\"app/<slug>\"), so it matches no PR author and no gh query. Write it as \"app/<slug>\", e.g. \"app/dependabot\"." >&2
      bad_bot_authors=1
    fi
  done
fi
# RELEASE_BOT_AUTHORS is validated the same way; every offender in both lists
# is reported before the exit.
if [[ ${#RELEASE_BOT_AUTHORS[@]} -gt 0 ]]; then
  for author in "${RELEASE_BOT_AUTHORS[@]}"; do
    if [[ ! "$author" =~ ^app/[A-Za-z0-9._-]+$ ]]; then
      echo "fetch-reviews: bots.conf - RELEASE_BOT_AUTHORS entry \"$author\" is not in gh's app form (\"app/<slug>\"), so it matches no PR author and no gh query. Write it as \"app/<slug>\", e.g. \"app/kognic-gha-release-bot\"." >&2
      bad_bot_authors=1
    fi
  done
fi
# A bot on both lists is fatal: the two lists claim opposite things about it.
# Compared case-insensitively, as an author is matched. See
# BotsConf.ABotOnBothListsIsFatal in docs/specs/feed-scripts.allium.
if [[ ${#BOT_AUTHORS[@]} -gt 0 && ${#RELEASE_BOT_AUTHORS[@]} -gt 0 ]]; then
  for author in "${BOT_AUTHORS[@]}"; do
    for rel in "${RELEASE_BOT_AUTHORS[@]}"; do
      if [[ "${author,,}" == "${rel,,}" ]]; then
        echo "fetch-reviews: bots.conf - \"$author\" is listed in both BOT_AUTHORS and RELEASE_BOT_AUTHORS (as \"$rel\"); a bot opens either dependency bumps or releases. Remove it from one list." >&2
        bad_bot_authors=1
      fi
    done
  done
fi
if [[ $bad_bot_authors -ne 0 ]]; then
  exit 1
fi
# ---------------------------------------------------------------------------

# The author logins that earn tag "dependabot", derived from BOT_AUTHORS.
#
# BOT_AUTHORS holds gh's app form ("app/<slug>") and a PR author login is
# "<slug>[bot]", so the translation happens once here rather than per PR. An
# empty list stays empty, and to_feed_items falls back to the "[bot]" suffix
# when it is.
#
# WHY the tag follows this list rather than the "[bot]" suffix, and why an
# empty list falls back: FetchReviews.TagFromAuthorConfig and "WHICH BOT EARNS
# WHICH RUNBOOK" in docs/specs/feed-scripts.allium.
DEP_BOT_LOGINS='[]'
if [[ ${#BOT_AUTHORS[@]} -gt 0 ]]; then
  DEP_BOT_LOGINS="$(jq -nc \
    '[$ARGS.positional[] | sub("^app/"; "") + "[bot]" | ascii_downcase]' \
    --args "${BOT_AUTHORS[@]}")"
fi

# The author logins that earn tag "release-please", derived the same way. Never
# falls back to the "[bot]" suffix: the tag is earned by being named.
REL_BOT_LOGINS='[]'
if [[ ${#RELEASE_BOT_AUTHORS[@]} -gt 0 ]]; then
  REL_BOT_LOGINS="$(jq -nc \
    '[$ARGS.positional[] | sub("^app/"; "") + "[bot]" | ascii_downcase]' \
    --args "${RELEASE_BOT_AUTHORS[@]}")"
fi

repo_flags=()
for repo in "${REPOS[@]}"; do
  repo_flags+=(--repo "$repo")
done

owner_flags=()
for org in "${ORGS[@]}"; do
  owner_flags+=(--owner "$org")
done

# The gh user's login. Needed for the author-me signal AND for the approved
# signal, which is skipped entirely without it.
# Soft-fails to empty so a transient `gh api` error degrades those signals
# rather than the feed — but it SAYS SO on stderr. Silence here would hide the
# one explanation for your own PRs and your approved PRs reappearing on the
# board; FeedCommandStderrOnSuccess surfaces the line without failing the cycle.
if ! ME="$(gh api user -q .login 2>/dev/null)"; then
  echo "fetch-reviews: gh api user failed - no author-me or approved signal this cycle" >&2
  ME=""
fi

# Normalised once here, not per comparison: GitHub logins are case-preserving
# but unique case-insensitively, so an exact match would miss your own PRs
# whenever the two spellings differ in case. Same "normalise at the source"
# shape as DEP_BOT_LOGINS above.
ME_LC="$(printf '%s' "$ME" | tr '[:upper:]' '[:lower:]')"

# The results one review search returns. One call spans every repo (or org),
# keeping the review passes inside GitHub's search rate limit.
SEARCH_LIMIT=100

# Run one `gh search prs` query for the given qualifier, scoped by the given
# scope flags (repo_flags or owner_flags), and print a FeedItem JSON array on
# stdout, tagging every PR with the supplied signal plus any per-PR author
# signals. Usage: search_prs <qualifier> <signal> <scope_flags_name>
search_prs() {
  local qualifier="$1"
  local signal="$2"
  local -n scope_flags="$3"
  local raw

  if [[ ${#scope_flags[@]} -eq 0 ]]; then
    echo "[]"
    return 0
  fi

  # `$qualifier` is one or more bare GitHub search terms (e.g.
  # "review-requested:@me" or "commenter:@me -author:@me"). They go AFTER `--`
  # so a leading-dash term like `-author:@me` isn't parsed as a gh flag, and
  # are deliberately left unquoted so a multi-term qualifier word-splits into
  # separate search terms instead of one mangled `commenter:"@me -author:@me"`.
  # Capture stdout only; let gh's stderr flow to the feed log so a warning
  # on a successful exit can't corrupt the JSON we hand to jq.
  # shellcheck disable=SC2086  # intentional word-splitting of $qualifier
  if ! raw=$(gh search prs \
    --state=open \
    "${scope_flags[@]}" \
    --json id,number,title,body,url,repository,isDraft,author \
    --limit "$SEARCH_LIMIT" \
    -- $qualifier); then
    # Fail the whole emission: an empty array here would read as "no PRs" and
    # the reconcile would delete tasks that a rate-limited cycle merely could
    # not see. The non-zero exit trips the degraded-emission guards instead.
    echo "fetch-reviews: gh search prs ($qualifier) failed" >&2
    return 1
  fi
  # One call covers every repo (or org), so a full page means PRs past the cut
  # are missing. Say so: the stderr line makes the cycle sync additively, so
  # their cards are kept. Not a "notice:", which would not taint the cycle.
  if [[ $(printf '%s' "$raw" | jq length) -ge $SEARCH_LIMIT ]]; then
    echo "fetch-reviews: gh search prs ($qualifier) returned $SEARCH_LIMIT PRs, the limit; PRs past it are missing" >&2
  fi

  printf '%s' "$raw" | to_feed_items "$signal"
}

# Map a `gh search prs --json …` array on stdin to a FeedItem array on stdout,
# tagging every PR with $1 plus any per-PR author signals. Shared by the
# review passes and the bot-author pass so both emit an identical item shape.
to_feed_items() {
  local signal="$1"

  jq --arg signal "$signal" --arg me_lc "$ME_LC" --argjson dep_bots "$DEP_BOT_LOGINS" --argjson rel_bots "$REL_BOT_LOGINS" '[
    .[] |
    (.author.login // "") as $login |
    ($login | test("\\[bot\\]$")) as $is_bot |
    # $is_bot (above) says who wrote it and routes to Bots; $is_dep_bot says
    # which runbook fits it. Different questions, so different tests.
    (if ($dep_bots | length) == 0
     then $is_bot
     else (($dep_bots | index($login | ascii_downcase)) != null)
     end) as $is_dep_bot |
    # A release bot is named by RELEASE_BOT_AUTHORS and nothing else; checked
    # before the dependency test so the empty-BOT_AUTHORS suffix fallback never
    # hands a listed release bot the dependency runbook.
    (($rel_bots | index($login | ascii_downcase)) != null) as $is_rel_bot |
    {
      # Transient: the GraphQL node id of this PR, used to key the batched
      # CI-status lookup and STRIPPED before the array is emitted.
      # Underscore-prefixed so it cannot be mistaken for a FeedItem field.
      # NOTE: no apostrophes in this jq program -- it sits inside a
      # single-quoted bash string, and one would close it.
      _pr_id: .id,
      external_id: ("review:" + .repository.nameWithOwner + "#" + (.number | tostring)),
      title: ("#" + (.number | tostring) + " " + .title),
      description: ((.body // "") | .[0:500]),
      url: .url,
      status: "backlog",
      tag: (if $is_rel_bot then "release-please" elif $is_dep_bot then "dependabot" else "pr-review" end),
      labels: (
        (if $login != "" then ["@\($login)"] else [] end)
        + [.repository.name]
        + (if .isDraft then ["draft"] else [] end)
      ),
      signals: (
        [$signal]
        + (if $is_bot then ["author-bot"] else [] end)
        # Against ME_LC, normalised once at the source.
        + (if ($me_lc != "" and ($login | ascii_downcase) == $me_lc)
           then ["author-me"] else [] end)
      )
    }
  ]'
}

# Team-scoped pass: one search per teams.conf entry ("<org>/<team-slug>"),
# scoped to that team's org. The only producer of the team-request signal.
search_team_prs() {
  local team
  local -a team_owner_flags

  if [[ ${#TEAMS[@]} -eq 0 ]]; then
    echo "notice: fetch-reviews: TEAMS is empty - Team Reviews stays empty. List \"<org>/<team-slug>\" entries in teams.conf to fill it." >&2
  fi
  for team in ${TEAMS[@]+"${TEAMS[@]}"}; do
    team_owner_flags=(--owner "${team%%/*}")
    search_prs "team-review-requested:$team" "team-request" team_owner_flags
  done
}

# Bot-author pass: emit every open PR authored by one of BOT_AUTHORS or
# RELEASE_BOT_AUTHORS in one of
# REPOS, whether or not you are involved in reviewing it. Signal is
# "author-bot", which dispatch's router maps to the Bots sub-epic.
#
# ONE query per (repo x author), deliberately: --limit caps a single call, so
# one multi-repo call would cap the pass as a WHOLE and let a repo with a large
# bot backlog starve every other repo out of the emission. The cost is
# len(REPOS) * len(authors) calls per poll. Newest-first so the cap keeps the
# freshest bumps.
#
# `gh pr list`, NOT `gh search prs`: those calls, fired back to back after the
# review searches, exhausted GitHub's REST search pool (30/min plus
# secondary burst limits) every busy cycle. `gh pr list --author` searches
# through GraphQL, a separate budget. It differs from `gh search prs` in three
# ways the pass absorbs here:
#   - it reports a bot author as "app/<slug>" (is_bot true), not "<slug>[bot]";
#     rewritten so to_feed_items tags and labels the PR as the review passes do;
#   - it has no repository field; filled from the repo queried;
#   - it returns [] and exits 0 for a repo it cannot see, so each repo is
#     probed first and an unreachable one is skipped LOUDLY — the stderr line
#     makes the cycle sync additively instead of removing that repo's cards.
# See FetchReviews.BotAuthorPass in docs/specs/feed-scripts.allium.
search_bot_prs() {
  local repo author raw probe

  local all_authors=(${BOT_AUTHORS[@]+"${BOT_AUTHORS[@]}"} ${RELEASE_BOT_AUTHORS[@]+"${RELEASE_BOT_AUTHORS[@]}"})
  if [[ ${#all_authors[@]} -eq 0 || ${#REPOS[@]} -eq 0 ]]; then
    echo "[]"
    return 0
  fi

  for repo in "${REPOS[@]}"; do
    if ! probe=$(gh api "repos/$repo" --jq .full_name 2>&1); then
      echo "fetch-reviews: $repo unreachable, skipping its bot PRs: $probe" >&2
      continue
    fi

    for author in "${all_authors[@]}"; do
      if ! raw=$(gh pr list \
        --repo "$repo" \
        --author "$author" \
        --state open \
        --limit "$BOT_LIMIT" \
        --search sort:created-desc \
        --json id,number,title,body,url,isDraft,author); then
        echo "fetch-reviews: gh pr list (author $author in $repo) failed" >&2
        continue
      fi

      printf '%s' "$raw" | jq --arg repo "$repo" '[
        .[]
        | .repository = {name: ($repo | split("/")[1]), nameWithOwner: $repo}
        | if (.author.is_bot // false) and ((.author.login // "") | startswith("app/"))
          then .author.login = ((.author.login | sub("^app/"; "")) + "[bot]")
          else . end
      ]' | to_feed_items "author-bot"
    done
  done
}

# GraphQL for the batched per-PR state lookup. One request covers up to
# CI_BATCH PRs. `commits(last:1)` is the PR's head commit; its
# statusCheckRollup is null when nothing ran, which is a distinct outcome from
# any state and must stay distinct (no label, not "pass").
#
# `reviews(last:1, author:$login, states:[APPROVED,CHANGES_REQUESTED])` is your
# latest OPINIONATED review: the states filter is what makes a later plain
# comment not displace an earlier approval, and what makes a dismissed approval
# (state DISMISSED) stop counting. It is the ONLY thing this query adds
# beyond CI status.
#
# Note what this query does NOT ask for: the PR's pending-reviewer list. "A
# review is currently requested from me" is already a fact the searches
# produce — direct-request from user-review-requested:@me, team-request from
# the teams.conf pass's team-review-requested — so fetching it again here would be a second
# derivation of one fact, bought with a bounded list scan that multiplies the
# rate-limit cost of every batch.
#
# The CI half of the selection, shared by both queries below so a change to how
# the rollup is read happens in ONE place. The queries differ only in whether
# they also ask for the review state.
#
# A succeeded rollup is not yet a pass: it lists only the checks that
# reported, so a check the base branch requires whose workflow never ran is
# absent from it. The base branch's rules and the reported check names come
# along for check_required_checks. One page each; a longer list cannot be
# compared in full and gets no label.
PR_CI_FIELDS='id baseRefName repository{nameWithOwner} baseRef{rules(first:100){pageInfo{hasNextPage} nodes{parameters{... on RequiredStatusChecksParameters{requiredStatusChecks{context}}}}}} commits(last:1){nodes{commit{statusCheckRollup{state contexts(first:100){pageInfo{hasNextPage} nodes{... on CheckRun{name} ... on StatusContext{context}}}}}}}'

PR_STATE_QUERY="query(\$ids:[ID!]!,\$login:String!){nodes(ids:\$ids){... on PullRequest{${PR_CI_FIELDS}reviews(last:1,author:\$login,states:[APPROVED,CHANGES_REQUESTED]){nodes{state}}}}}"

# The same lookup without the review fields, used when the `gh api user` login
# lookup soft-failed. CI status does not need the login; the review state does,
# and is SKIPPED rather than guessed at.
CI_ONLY_QUERY="query(\$ids:[ID!]!){nodes(ids:\$ids){... on PullRequest{${PR_CI_FIELDS}}}}"

# Map the deduped FeedItem array on $1 to a JSON object
# {node_id: {ci: <label or null>, signals: [...]}} on stdout, batching CI_BATCH
# ids per `gh api graphql` call.
#
# Every failure mode degrades to a MISSING entry, never a wrong one: a failed
# request, an unresolvable id, a null rollup and an upstream state this script
# does not recognise all leave the PR with no ci label and no review-state
# signals. That is the honest reading — "we do not know" looks like "nothing
# ran", and both are better than a green badge on a red PR. For the signals the
# direction matters too: a missing "approved" shows a PR that is settled, which
# is strictly safer than hiding one that is not.
fetch_pr_state() {
  local items="$1" acc='{}' raw i j
  local -a ids=() args=()

  # `|| true`: an items array with no _pr_id (nothing emitted) is not an error.
  mapfile -t ids < <(printf '%s' "$items" | jq -r '.[]._pr_id // empty' || true)
  if [[ ${#ids[@]} -eq 0 ]]; then
    printf '%s' "$acc"
    return 0
  fi

  for ((i = 0; i < ${#ids[@]}; i += CI_BATCH)); do
    args=()
    for ((j = i; j < i + CI_BATCH && j < ${#ids[@]}; j++)); do
      args+=(-F "ids[]=${ids[j]}")
    done
    if [[ -n "$ME" ]]; then
      args+=(-f "query=$PR_STATE_QUERY" -f "login=$ME")
    else
      args+=(-f "query=$CI_ONLY_QUERY")
    fi

    if ! raw=$(gh api graphql "${args[@]}"); then
      echo "fetch-reviews: gh api graphql (pr state) failed" >&2
      continue
    fi

    acc=$(jq -n --argjson acc "$acc" --argjson raw "$raw" '
      $acc + ([
        $raw.data.nodes[]?
        | select(. != null and .id != null)
        | {
            key: .id,
            value: {
              ci: (
                .commits.nodes[0].commit.statusCheckRollup.state
                | if   . == "SUCCESS"                    then "ci:pass"
                  elif . == "FAILURE" or . == "ERROR"    then "ci:fail"
                  elif . == "PENDING" or . == "EXPECTED" then "ci:pending"
                  else null end
              ),
              signals: (
                if (.reviews.nodes[0].state // "") == "APPROVED"
                then ["approved"] else [] end
              ),
              # What check_required_checks compares a pass against; null
              # where a list cannot be read in full.
              req: (
                (.commits.nodes[0].commit.statusCheckRollup.contexts) as $ctx
                | {
                    repo: .repository.nameWithOwner,
                    base: .baseRefName,
                    rules: (
                      if .baseRef == null or .baseRef.rules.pageInfo.hasNextPage
                      then null
                      else [.baseRef.rules.nodes[] | (.parameters.requiredStatusChecks? // [])[].context]
                      end
                    ),
                    reported: (
                      if $ctx == null or $ctx.pageInfo.hasNextPage then null
                      else [$ctx.nodes[] | .name // .context] end
                    )
                  }
              )
            }
          }
        | if .value.ci != "ci:pass" then del(.value.req) else . end
        # Keep the map SPARSE. A node that resolved to neither a ci label nor a
        # signal is indistinguishable to the consumer from one that is absent,
        # and acc is re-serialised and re-parsed once per batch.
        | select(.value.ci != null or (.value.signals | length) > 0)
      ] | from_entries)
    ')
  done

  check_required_checks "$acc"
}

# Downgrade each "ci:pass" in the state map on $1 whose base branch requires
# a check that did not report: to "ci:pending" when the requirement is known
# to be unmet, to no label when it cannot be read in full. Classic branch
# protection is invisible to GraphQL for a non-admin, so it is one REST read
# per distinct (repo, base) among the passing PRs. Strips the transient req.
check_required_checks() {
  local acc="$1" classic='{}' pair repo base raw
  local -a pairs=() unreadable=()

  mapfile -t unreadable < <(printf '%s' "$acc" | jq -r '
    [.[] | .req // empty | select(.rules == null or .reported == null)
     | "\(.repo) \(.base)"] | unique[]')
  for pair in ${unreadable[@]+"${unreadable[@]}"}; do
    echo "fetch-reviews: cannot read the required checks of $pair in full for some of its passing PRs; those get no ci label" >&2
  done

  mapfile -t pairs < <(printf '%s' "$acc" | jq -r '
    [.[] | .req // empty | select(.rules != null and .reported != null)
     | "\(.repo) \(.base)"] | unique[]')

  # One gh call takes seconds and a poll can need dozens, so they run
  # CLASSIC_PARALLEL at a time to keep the cycle inside the feed timeout.
  local dir k
  dir=$(mktemp -d)
  for ((k = 0; k < ${#pairs[@]}; k++)); do
    pair="${pairs[k]}"
    repo="${pair%% *}"
    base="${pair#* }"
    base=$(jq -rn --arg b "$base" '$b | @uri')
    {
      if gh api "repos/$repo/branches/$base" >"$dir/$k" 2>"$dir/$k.err"; then
        echo 0 >"$dir/$k.rc"
      else
        echo "$?" >"$dir/$k.rc"
      fi
    } &
    if (((k + 1) % CLASSIC_PARALLEL == 0)); then wait; fi
  done
  wait

  for ((k = 0; k < ${#pairs[@]}; k++)); do
    pair="${pairs[k]}"
    if [[ "$(cat "$dir/$k.rc")" == 0 ]] &&
      raw=$(jq -c '.protection.required_status_checks.contexts // []' "$dir/$k"); then
      classic=$(jq -nc --argjson c "$classic" --arg k "$pair" --argjson v "$raw" '$c + {($k): $v}')
    else
      echo "fetch-reviews: cannot read the required checks of $pair (branch protection); its passing PRs get no ci label: $(cat "$dir/$k.err")" >&2
    fi
  done
  rm -rf "$dir"

  printf '%s' "$acc" | jq -c --argjson classic "$classic" '
    map_values(
      if .req then
        .req as $r
        | $classic["\($r.repo) \($r.base)"] as $c
        | if $r.rules == null or $r.reported == null or $c == null then .ci = null
          elif ((($r.rules + $c) | unique) - $r.reported | length) > 0 then .ci = "ci:pending"
          else . end
        | del(.req)
      else . end
    )
    | with_entries(select(.value.ci != null or (.value.signals | length) > 0))'
}

# Run every search, then dedup by URL MERGING the signal arrays (a PR matched
# by several queries keeps all its signals). NOT unique_by, which would drop
# all but one object and lose the other queries' signals.
deduped=$({
  # Command substitutions do not inherit errexit outside POSIX mode, so ask
  # for it here: a failed search must abort this group, and pipefail then
  # carries the failure out through the assignment.
  set -e
  # No repo-scoped review-requested:@me: it is team-inclusive (any team I am
  # in). Team requests come only from the teams.conf pass below.
  search_prs "user-review-requested:@me" "direct-request" repo_flags
  search_prs "reviewed-by:@me" "reviewed" repo_flags
  search_prs "commenter:@me -author:@me" "commented" repo_flags
  # The same three personal qualifiers again, org-scoped.
  #
  # user-review-requested:@me keeps its OWN signal here rather than
  # collapsing into "org-review". It states a fact the other two do not — a
  # review is pending from me personally, right now — and that fact is what
  # rescues an already-approved PR from being hidden. Collapsed, an org-wide
  # re-request after my approval would be indistinguishable from "I once
  # commented on this", and the card would never come back. Routing is
  # unchanged: direct-request and org-review both yield My Reviews, and both
  # lose to the bot rule identically.
  search_prs "user-review-requested:@me" "direct-request" owner_flags
  search_prs "reviewed-by:@me" "org-review" owner_flags
  search_prs "commenter:@me -author:@me" "org-review" owner_flags
  # PRs that ask one of the teams in teams.conf for review, org-wide.
  search_team_prs
  # Bot-authored PRs regardless of review involvement, repo-scoped only.
  search_bot_prs
} | jq -s 'add
  | group_by(.url)
  | map(.[0] + {signals: (map(.signals[]) | unique)})')

# Attach the CI label and the review-state signals, then strip the transient
# node id. `del` runs on every item whether or not the lookup resolved it, so
# _pr_id never reaches the wire format.
printf '%s' "$deduped" | jq --argjson state "$(fetch_pr_state "$deduped")" '
  map(
    (._pr_id // "") as $id
    | del(._pr_id)
    | ($state[$id] // {}) as $s
    | (if ($s.ci // null) then .labels += [$s.ci] else . end)
    | .signals = ((.signals + ($s.signals // [])) | unique)
  )'
