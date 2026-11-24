"""Running metrics for the learnings store, so each iteration run is comparable.

Run from anywhere: `uv run python -I scripts/learnings-metrics.py [--prs]`.

Reads the live store with `spacetime sql --format json` (its SQL rejects GROUP BY, so
everything is aggregated here). `--prs` also fetches the body of every PR that an
`exit_session` trajectory recorded since 2026-08-21 and counts breaches of the PR-body
rules in `plugin/skills/wrap-up/references/pr.md` (needs `gh`).

It always prints the repeated-mistakes section too: from the MCP trajectories, the share
of learnings-tool calls refused for their arguments, per ISO week, and the error classes
that the most distinct tasks hit in the last 14 days. This is the outcome signal: a
mistake many tasks repeat, and whether a change makes it fall.
"""

import collections
import datetime
import glob
import json
import os
import re
import subprocess
import sys

SERVER = os.environ.get("DISPATCH_SPACETIME_NICKNAME", "local")
DB = "dispatch"
TRAJ = os.path.expanduser("~/.local/share/dispatch/trajectories/*.jsonl")
RULES_FROM = "2026-08-21"  # b1c78a32 added the PR-body rules to the wrap-up skill
PROSE_RULE_AT = "2026-10-28 17:26"  # 215c89e2: pr.md says PR bodies are prose, no bullet lists

# Run 5 (task 94228) moved these user-scoped entries to repo scope in place, keeping their
# ids. The store keeps only the current scope, so a retrieval before this time is read
# with the scope the entry had then (user); otherwise the rescope would rewrite history.
RESCOPED_AT = "2026-10-22 11:30"
# Run 7 (task 98511) did the same for #565 and #500 on 2026-10-28; read it with the same table.
RESCOPED_FROM_USER = {
    565, 500,
    574, 578, 579, 580, 598, 599, 600, 601, 606, 614, 617, 621, 630, 632, 633, 637, 670,
    671, 683, 700, 701, 724, 737, 742, 767, 770, 772, 775, 776, 777, 780, 791, 831, 4107,
    12292, 12304, 69635, 69637,
}


def scope_at(learning, retrieval):
    """The (scope, scope_ref) a learning had when the retrieval happened."""
    if learning["id"] in RESCOPED_FROM_USER and retrieval["retrieved_at"] < (
        "2026-10-28 18:00" if learning["id"] in (565, 500) else RESCOPED_AT
    ):
        return "user", None
    return learning["scope"], opt(learning["scope_ref"])


def table(name):
    out = subprocess.run(
        ["spacetime", "sql", "-s", SERVER, "--format", "json", DB, f"select * from {name}"],
        capture_output=True, text=True, check=True,
    ).stdout
    res = json.loads(out)[0]
    cols = [e["name"]["some"] for e in res["schema"]["elements"]]
    return [dict(zip(cols, row)) for row in res["rows"]]


def iso_week(ts):
    """The ISO week of a store or trajectory timestamp, as "2026-W44"."""
    y, w, _ = datetime.date.fromisoformat(ts[:10]).isocalendar()
    return f"{y}-W{w:02d}"


def share(counts, n):
    total = sum(counts)
    return round(100 * sum(sorted(counts, reverse=True)[:n]) / total) if total else 0


def store_metrics():
    L, R = table("learnings"), table("learning_retrievals")
    by = {r["id"]: r for r in L}
    hits = collections.Counter(r["learning_id"] for r in R)
    src = collections.Counter(r["source"] for r in R)
    rated = {r["id"] for r in L if r["upvote_count"] != 0}
    month = collections.Counter(r["created_at"][:7] for r in L)
    cutoff = (datetime.datetime.now() - datetime.timedelta(days=30)).strftime("%Y-%m-%d")
    m = {
        "learnings": len(L),
        "by status": dict(collections.Counter(r["status"] for r in L)),
        "never upvoted": sum(1 for r in L if r["upvote_count"] == 0),
        "negative score": sum(1 for r in L if r["upvote_count"] < 0),
        "created per month": dict(sorted(month.items())[-4:]),
        "retrieval rows": len(R),
        "tasks with retrievals": len({r["task_id"] for r in R}),
        "retrievals by source": dict(src),
        "total upvotes": sum(r["upvote_count"] for r in L),
        "top-10 upvote share %": share([max(r["upvote_count"], 0) for r in L], 10),
        "top-30 upvote share %": share([max(r["upvote_count"], 0) for r in L], 30),
        "top-50 retrieval share %": share(list(hits.values()), 50),
        "dangling retrieval ids": sum(1 for i in hits if i not in by),
        "retrieved 20+, never upvoted": sum(
            1 for i, c in hits.items() if c >= 20 and i in by and i not in rated
        ),
        "unrated and older than 30 days": sum(
            1 for r in L if r["upvote_count"] == 0 and r["created_at"][:10] < cutoff
        ),
    }
    for k, v in m.items():
        print(f"{k}: {v}")
    off_scope_metrics(L, R)


def opt(v):
    """A SpacetimeDB Option column: [0, value] is Some, [1, []] is None."""
    return v[1] if isinstance(v, list) and len(v) == 2 and v[0] == 0 else None


def repo_ref_covers(ref, repo):
    """Mirror of `repo_ref_covers` in src/embeddings.rs: equal, or a parent directory."""
    return ref == repo or repo.startswith(ref.rstrip("/") + "/")


def off_scope_metrics(L, R):
    """Share of repo/epic-scoped retrievals outside the task's scope union.

    learnings.allium says retrieval returns user + the task's repo + the task's epic.
    Before 2026-10-16 the ranker only left others unboosted. Rows on deleted tasks
    cannot be judged and are skipped, so read this as a ratio, not a count.

    The store keeps only a task's current epic, and a task can move after its prompt was
    built (run 12: five tasks created in epic 57346 moved to an epic made six hours
    later read as 12 leaks). So an epic-scoped row is judged against the epic the task
    was created in, when a create_task trajectory names one, as well as the current
    epic. A row whose task's current epic was created after the retrieval, with no
    creation epic known, cannot be judged: it is skipped and counted.
    """
    by = {r["id"]: r for r in L}
    tasks = {t["id"]: t for t in table("tasks")}
    epic_made = {e["id"]: e["created_at"] for e in table("epics")}
    born_in = creation_epics()
    weeks = collections.defaultdict(lambda: [0, 0, 0])
    for r in R:
        l, t = by.get(r["learning_id"]), tasks.get(r["task_id"])
        if not l or not t:
            continue
        sc, ref = scope_at(l, r)
        if sc not in ("repo", "epic"):
            continue
        if sc == "repo":
            inside = repo_ref_covers(ref, t["repo_path"])
        else:
            epics = {str(t["epic_id"])}
            if t["id"] in born_in:
                epics.add(str(born_in[t["id"]]))
            elif epic_made.get(t["epic_id"], "") > r["retrieved_at"]:
                weeks[iso_week(r["retrieved_at"])][2] += 1
                continue
            inside = ref in epics
        c = weeks[iso_week(r["retrieved_at"])]
        c[0] += 1
        c[1] += not inside
    print("repo/epic-scoped retrievals outside the task's scope, per week (off/rows, moved-task rows skipped):")
    for wk in sorted(weeks)[-4:]:
        n, off, skipped = weeks[wk]
        print(f"  {wk}  {off:>5}/{n:<5} {100 * off // max(n, 1)}%   skipped {skipped}")


def creation_epics():
    """task id -> the epic_id its create_task call named, from the MCP trajectories.

    Tasks the operator made in the TUI have no such call; they are left out.
    """
    out = {}
    for f in glob.glob(TRAJ):
        for line in open(f):
            if '"create_task"' not in line and '"task_create"' not in line:
                continue
            try:
                e = json.loads(line)
            except ValueError:
                continue
            epic = (e.get("args") or {}).get("epic_id")
            m = re.search(r"Task (\d+) \(", json.dumps(e.get("result")))
            if epic is not None and m:
                out[int(m.group(1))] = epic
    return out


LEARNING_TOOLS = ("query_learnings", "record_learning", "rate_learning")


# Trajectories keep the names the agent called. The tools were renamed
# (ADR 0002), so both spellings are in the logs; count them as one.
RENAMED = {
    "learning_search": "query_learnings",
    "learning_record": "record_learning",
    "learning_rate": "rate_learning",
}


def trajectory_events():
    for f in glob.glob(TRAJ):
        for line in open(f):
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if isinstance(e, dict):
                e["method"] = RENAMED.get(e.get("method"), e.get("method"))
            yield e


def rated_pairs(e):
    """(learning_id, verdict) pairs of one rate_learning event: the old call
    carried one in its args, the new one carries a `ratings` list."""
    args = e.get("args") or {}
    if isinstance(args.get("ratings"), list):
        return [(r.get("learning_id"), r.get("verdict")) for r in args["ratings"] if isinstance(r, dict)]
    return [(args.get("learning_id"), args.get("verdict"))]


def error_text(e):
    r = e.get("result")
    return r["error"] if isinstance(r, dict) and isinstance(r.get("error"), str) else None


def mistakes_metrics():
    weeks = collections.defaultdict(lambda: collections.Counter())
    classes = collections.defaultdict(set)
    recent = (datetime.datetime.now() - datetime.timedelta(days=14)).strftime("%Y-%m-%d")
    for e in trajectory_events():
        err = error_text(e)
        if e["method"] in LEARNING_TOOLS:
            c = weeks[iso_week(e["timestamp"])]
            c[e["method"]] += 1
            c[e["method"] + " bad"] += bool(err and err.startswith("Invalid arguments"))
        if err and e["timestamp"][:10] >= recent:
            classes[(e["method"], re.sub(r"\d+", "N", err)[:90])].add(e["task_id"])
    print("learnings-tool calls refused for their arguments, per week (bad/calls):")
    print("  week      " + "  ".join(f"{t:>16}" for t in LEARNING_TOOLS))
    for wk in sorted(weeks)[-4:]:
        c = weeks[wk]
        print(f"  {wk}  " + "  ".join(f"{c[t + ' bad']:>7}/{c[t]:<8}" for t in LEARNING_TOOLS))
    print(f"errors hit by the most distinct tasks since {recent}:")
    for (method, msg), tasks in sorted(classes.items(), key=lambda kv: -len(kv[1]))[:8]:
        print(f"  {len(tasks):>4} tasks  {method}: {msg}")


def user_scope_metrics():
    """User-scoped injection rows no agent rated helped, per week.

    Injected entries are rated at wrap-up almost by default, so an injection row without
    a `helped` verdict is the best "this did not apply here" signal there is. User scope
    is the only scope that spans repos, so this is where repo-specific facts leak. Read it
    with the top-30 share: a few entries cause most of it.
    """
    L, R, tasks = table("learnings"), table("learning_retrievals"), {t["id"]: t for t in table("tasks")}
    by = {r["id"]: r for r in L}
    helped, raters = set(), set()
    for e in trajectory_events():
        if e["method"] == "rate_learning":
            raters.add(e["task_id"])
            for learning_id, verdict in rated_pairs(e):
                if verdict == "helped":
                    helped.add((e["task_id"], learning_id))
    weeks = collections.defaultdict(lambda: [0, 0, 0, 0])
    per_entry = collections.Counter()
    for r in R:
        l = by.get(r["learning_id"])
        if r["source"] != "prompt_injection" or not l or scope_at(l, r)[0] != "user":
            continue
        if r["task_id"] not in tasks:
            continue
        c = weeks[iso_week(r["retrieved_at"])]
        c[0] += 1
        rated = r["task_id"] in raters
        c[2] += rated
        if (r["task_id"], r["learning_id"]) not in helped:
            c[1] += 1
            c[3] += rated
            per_entry[r["learning_id"]] += 1
    print("user-scoped injection rows with no helped verdict, per week (unhelped/rows):")
    print("  (all rows; then only rows on tasks that rated something, where 'no helped' is a")
    print("   real signal. Before run 8 there was no 'not_applicable' verdict, so an unrated")
    print("   task counts as unhelped; verdict_coverage_metrics splits the two from W45.)")
    for wk in sorted(weeks)[-4:]:
        n, bad, rn, rbad = weeks[wk]
        print(f"  {wk}  {bad:>5}/{n:<5} {100 * bad // n}%   rated tasks only {rbad:>4}/{rn:<4} {100 * rbad // max(rn, 1)}%")
    total = sum(per_entry.values())
    top = sum(v for _, v in per_entry.most_common(30))
    print(f"  top-30 entries cause {100 * top // max(total, 1)}% of the unhelped rows ({total} rows)")


NOT_APPLICABLE_FROM = "2026-10-29"  # run 8 (task 98645) added the not_applicable verdict


def verdict_coverage_metrics():
    """Injected (task, learning) pairs by the task's standing verdict, per week, all scopes.

    The outcome signal run 8 added: before it, "no helped" mixed "read, did not fit" with
    "never rated". Read the split: mostly not_applicable means a precision problem (rescope
    or prune those entries); mostly unrated means agents skip rating (a prompt problem).
    """
    R, V = table("learning_retrievals"), table("learning_verdicts")
    standing = {(v["task_id"], v["learning_id"]): v["verdict"] for v in V}
    pairs = {}
    for r in R:
        if r["source"] == "prompt_injection" and r["retrieved_at"] >= NOT_APPLICABLE_FROM:
            pairs.setdefault((r["task_id"], r["learning_id"]), iso_week(r["retrieved_at"]))
    # Columns from the verdicts present, so a new verdict cannot drop out of the total.
    kinds = sorted({"helped", "wrong", "not_applicable"} | set(standing.values())) + ["unrated"]
    weeks = collections.defaultdict(collections.Counter)
    na = collections.Counter()
    for key, wk in pairs.items():
        v = standing.get(key, "unrated")
        weeks[wk][v] += 1
        if v == "not_applicable":
            na[key[1]] += 1
    print(f"injected (task, learning) pairs by standing verdict, since {NOT_APPLICABLE_FROM}:")
    print("  week      " + "".join(f"{k:>16}" for k in kinds))
    for wk in sorted(weeks)[-4:]:
        c, n = weeks[wk], sum(weeks[wk].values())
        print(f"  {wk}  " + "".join(f"{c[k]:>8}/{n:<4}{100 * c[k] // n:>3}%" for k in kinds))
    if na:
        print("  most often not_applicable: " + ", ".join(f"#{i} ({n})" for i, n in na.most_common(10)))


OFF_TOPIC_VERDICTS_TO_MUTE = 3  # the dispatch mute's threshold; task 98686 added it, task 99427 removed it
MUTE_FROM = "2026-11-08"


def mute_metrics():
    """(learning, repo) pairs the per-repo dispatch mute leaves out right now.

    `core.allium: Learning.off_topic_in_repo`: 3+ not_applicable verdicts from tasks in
    that repo and no helped. Reads every verdict whose task still exists; a board reads only
    verdicts on tasks its user holds, so this is an upper bound on any one board's mute.
    Watch two things: the mute's reach (entries, repos), and whether the not_applicable
    share of injected pairs falls in the weeks after MUTE_FROM.
    """
    V, T = table("learning_verdicts"), table("tasks")
    repo = {t["id"]: t["repo_path"] for t in T}
    counts = collections.defaultdict(collections.Counter)
    for v in V:
        if v["task_id"] in repo:
            counts[(v["learning_id"], repo[v["task_id"]])][v["verdict"]] += 1
    muted = sorted(
        (k for k, c in counts.items()
         if c["not_applicable"] >= OFF_TOPIC_VERDICTS_TO_MUTE and c["helped"] == 0),
        key=lambda k: -counts[k]["not_applicable"],
    )
    repos = collections.Counter(os.path.basename(r) for _, r in muted)
    print(f"muted from dispatch injection now (since {MUTE_FROM}): {len(muted)} (learning, repo) pairs,"
          f" {len({l for l, _ in muted})} learnings; by repo: {dict(repos.most_common())}")


DUPLICATES_DELETED_AT = "2026-11-14 17:30"  # UTC, as the store keeps it; run 10 (task 99042) deleted 10 copies of always-loaded rules


def repo_helped_metrics():
    """Rated-only helped share of injected pairs, per repo, before and after a cut point.

    The whole-store share mixes repos, and the repo mix shifts week to week (Scala repos
    arrived after the mute), which hid the mute's effect in dispatch. Read the dispatch row:
    the not_applicable share is the precision signal, helped is the usefulness signal.
    """
    R, V, T = table("learning_retrievals"), table("learning_verdicts"), table("tasks")
    standing = {(v["task_id"], v["learning_id"]): v["verdict"] for v in V}
    repo = {t["id"]: os.path.basename(t["repo_path"]) for t in T}
    pairs = {}
    for r in R:
        if r["source"] == "prompt_injection" and r["retrieved_at"] >= NOT_APPLICABLE_FROM:
            pairs.setdefault((r["task_id"], r["learning_id"]), r["retrieved_at"])
    cuts = [("before mute", NOT_APPLICABLE_FROM, MUTE_FROM + " 12:42"),
            ("mute, dups kept", MUTE_FROM + " 12:42", DUPLICATES_DELETED_AT),
            ("dups deleted", DUPLICATES_DELETED_AT, "9999")]
    print("rated-only verdict share of injected pairs, top repos (helped / not_applicable of rated):")
    for name, lo, hi in cuts:
        c = collections.defaultdict(collections.Counter)
        for (t, l), ts in pairs.items():
            if lo <= ts < hi and (t, l) in standing:
                c[repo.get(t, "?")][standing[(t, l)]] += 1
        rows = sorted(c.items(), key=lambda kv: -sum(kv[1].values()))[:3]
        cells = "   ".join(
            f"{r} {k['helped']}/{sum(k.values())} {100 * k['helped'] // sum(k.values())}% h,"
            f" {100 * k['not_applicable'] // sum(k.values())}% na" for r, k in rows)
        print(f"  {name:16} {cells or '(no rated pairs yet)'}")


WRAP_UP_METHODS = {"wrap_up", "session_wrap-up", "exit_session", "session_exit"}
# 5491dc74 (2026-11-14) cut the wrap-up skill's rating step to "knowledge you acted on";
# the board reinstalled it on 2026-11-16. Run 11 (task 99185) put not_applicable back.
RATING_STEP_TRIMMED_AT = "2026-11-16"


def wrap_up_rating_metrics():
    """Of the tasks that ran the wrap-up closing sequence, the share that rated every entry
    injected into their prompt, per ISO week of the first injection.

    This is the rate the verdict signal depends on: an injected entry left unrated is
    neither helped nor not_applicable, so it cannot mute an off-topic entry. Before the
    trim it was about 90%; the two days after, 51%. Tasks that never called a wrap-up tool
    (quick tasks, runbook cards the operator closed) are left out: the skill never ran.
    """
    R, V, T = table("learning_retrievals"), table("learning_verdicts"), table("tasks")
    status = {t["id"]: t["status"] for t in T}
    rated = {(v["task_id"], v["learning_id"]) for v in V}
    injected = collections.defaultdict(set)
    first = {}
    for r in R:
        if r["source"] == "prompt_injection" and r["retrieved_at"] >= NOT_APPLICABLE_FROM:
            injected[r["task_id"]].add(r["learning_id"])
            first[r["task_id"]] = min(first.get(r["task_id"], r["retrieved_at"]), r["retrieved_at"])
    wrapped = set()
    for f in glob.glob(TRAJ):
        for line in open(f):
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if e.get("method") in WRAP_UP_METHODS:
                wrapped.add(e.get("task_id"))
    weeks = collections.defaultdict(lambda: [0, 0])
    for t, ls in injected.items():
        if t not in wrapped or status.get(t) != "done":
            continue
        w = weeks[iso_week(first[t])]
        w[0] += 1
        w[1] += all((t, l) in rated for l in ls)
    print(f"wrapped-up done tasks that rated every injected entry (skill trimmed {RATING_STEP_TRIMMED_AT}):")
    for wk in sorted(weeks)[-4:]:
        n, k = weeks[wk]
        print(f"  {wk}  {k:>4}/{n:<4}{100 * k // n:>3}%")


def pr_metrics():
    prs = {}
    for f in glob.glob(TRAJ):
        for line in open(f):
            try:
                e = json.loads(line)
            except ValueError:
                continue
            url = (e.get("args") or {}).get("pr_url")
            if e.get("method") in ("exit_session", "session_exit") and url and e["timestamp"][:10] >= RULES_FROM:
                prs[url] = (e["task_id"], e["timestamp"])
    fetched = impl = taskid = plan = 0
    bullets = collections.Counter()  # (after the prose rule?, has a bullet) -> PRs
    for url, (task, ts) in prs.items():
        r = subprocess.run(["gh", "pr", "view", url, "--json", "body"], capture_output=True, text=True)
        if r.returncode:
            continue
        body = json.loads(r.stdout)["body"] or ""
        fetched += 1
        impl += bool(re.search(r"Implements\s+#\d+", body))
        taskid += bool(re.search(rf"#{task}\b", body))
        plan += bool(re.search(r"(?im)^#+\s*test plan", body))
        bullets[(ts.replace("T", " ")[:16] >= PROSE_RULE_AT, bool(re.search(r"(?m)^\s*(?:[-*]|\d+\.)\s", body)))] += 1
    print(f"PRs since {RULES_FROM}: {len(prs)} recorded, {fetched} fetched")
    print(f"breaches: 'Implements #N' {impl}, task id {taskid}, Test plan section {plan}")
    for after in (False, True):
        n = bullets[(after, True)] + bullets[(after, False)]
        print(f"PRs with a bullet or numbered list, {'after' if after else 'before'} the prose rule: {bullets[(after, True)]}/{n}")


if __name__ == "__main__":
    store_metrics()
    mistakes_metrics()
    user_scope_metrics()
    verdict_coverage_metrics()
    mute_metrics()
    repo_helped_metrics()
    wrap_up_rating_metrics()
    if "--prs" in sys.argv:
        pr_metrics()
