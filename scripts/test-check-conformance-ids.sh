#!/usr/bin/env bash
# test-check-conformance-ids.sh — behavioural test for
# scripts/check-conformance-ids.sh. Hermetic: each case runs the checker against
# a fixture repo in a temp dir.
#
# Run from the repo root:  bash scripts/test-check-conformance-ids.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
CHECKER="$SCRIPT_DIR/check-conformance-ids.sh"
WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

failures=0

# $1 expected exit status, $2 file body (placed in the conformance dir), $3 label.
expect() {
    local want="$1" body="$2" label="$3"
    rm -rf "${WORKDIR:?}/tests"
    mkdir -p "$WORKDIR/tests/memory_caller_conformance"
    printf '%s\n' "$body" >"$WORKDIR/tests/memory_caller_conformance/case.rs"
    local got=0 out
    out="$(cd "$WORKDIR" && bash "$CHECKER" 2>&1)" || got=$?
    if [[ "$got" != "$want" ]]; then
        echo "FAIL: $label (expected exit $want, got $got)" >&2
        echo "  output: $out" >&2
        failures=$((failures + 1))
    fi
}

expect 1 'assert_eq!(r, m, "both sides hand out the same task id");' \
    "the old create-closure assertion is rejected"
expect 1 'assert_eq!(a_real, a_mem, "generated epic id");' \
    "a generated-id message is rejected"
expect 1 'assert_eq!(
    epic_scoped_real, epic_scoped_mem,
    "generated epic-scoped learning id"
);' "a rustfmt-wrapped assertion is rejected"
expect 0 'assert_eq!(r, m, "both sides must refuse in the same words");' \
    "an unrelated 'same' message passes"
expect 0 'assert_eq!(shape(&rows_real), shape(&rows_mem), "task shape");' \
    "a shape comparison passes"
expect 0 'assert_eq!(r, m /* allow-cross-store-id: ids are seeded equal */, "same task id");' \
    "an annotated assertion passes"
expect 0 'let x = 1; // the same id, in a comment' \
    "prose outside an assertion passes"
expect 1 'let task = real.create_task(row.clone()).await.unwrap();
assert_eq!(task, mem.create_task(row).await.unwrap());' \
    "a twin create compared to an unaligned real id is rejected"
expect 1 'let a = real.create_epic(x.clone()).await.unwrap();
mem.align_next_epic_id(a.0);
assert_eq!(a, mem.create_epic(x).await.unwrap());
let b = p.real.create_epic(y.clone()).await.unwrap();
assert_eq!(p.mem.create_epic(y).await.unwrap(), b);' \
    "an align for an earlier create does not cover a later one"
expect 0 'let task = real.create_task(row.clone()).await.unwrap();
mem.align_next_task_id(task.0);
assert_eq!(task, mem.create_task(row).await.unwrap());' \
    "a twin create after an align passes"

# The unaligned-create rule: whatever the receiver, however rustfmt wraps it,
# and whatever happens to the ids afterwards.
expect 1 'let task = real
    .create_task(row.clone(), "operator".to_string())
    .await
    .unwrap();
assert_eq!(task, mem.create_task(row).await.unwrap());' \
    "a rustfmt-wrapped real create with no align is rejected"
expect 1 'let r = p.real.create_task(row.clone()).await.unwrap();
let m = p.mem.create_task(row).await.unwrap();
assert!(r == m);' \
    "ids bound to variables and compared with assert! are rejected"
expect 1 'let r = store_a.create_epic(x.clone()).await.unwrap();
let m = store_b.create_epic(x).await.unwrap();' \
    "a pair with no align is rejected whatever the receivers are named"
expect 1 'let a = real.create_task(x.clone()).await.unwrap();
mem.align_next_epic_id(a.0);
let b = mem.create_task(x).await.unwrap();' \
    "an align of another kind does not cover a create"
expect 1 'let a = real.create_task(x.clone()).await.unwrap();
let b = real.create_task(y.clone()).await.unwrap();
mem.align_next_task_id(a.0);
mem.create_task(x).await.unwrap();
mem.create_task(y).await.unwrap();' \
    "two creates with one align are rejected"
expect 1 'let a = real.create_task_signalled(x.clone()).await.unwrap();
let b = mem.create_task_signalled(x).await.unwrap();' \
    "create_task_signalled is a task create"
expect 1 'let a = real.create_learning(x.clone()).await.unwrap();
let b = mem.create_learning(x).await.unwrap();' \
    "a learning pair with no align is rejected"
expect 0 'let a = real
    .create_task(x.clone())
    .await
    .unwrap();
mem.align_next_task_id(a.0);
let b = mem
    .create_task(x)
    .await
    .unwrap();
let c = real.create_task(y.clone()).await.unwrap();
mem.align_next_task_id(c.0);
mem.create_task(y).await.unwrap();' \
    "aligned pairs pass, wrapped or not"
expect 0 'assert!(real.create_task(bad.clone()).await.is_err());
let why = mem
    .create_task(bad)
    .await
    .expect_err("refused")
    .to_string();
real.create_epic(e).await.unwrap_err();' \
    "creates that expect a refusal make no id and pass"
expect 0 'async fn one() {
    let a = real.create_task(x).await.unwrap();
}
async fn two() {
    let b = real.create_task(y).await.unwrap();
}' \
    "each function starts afresh"
expect 0 'let a = real.create_task(x.clone()).await.unwrap();
// allow-unaligned-create: the two ids are kept apart on purpose
let b = mem.create_task(x).await.unwrap();' \
    "an annotated twin create passes"

expect 1 'let a = real.create_work_package(x.clone()).await.unwrap();
assert_eq!(a, mem.create_work_package(x).await.unwrap());' \
    "an assertion over a work-package create, which no align covers, is rejected"
expect 0 'let a = real.create_work_package(x.clone()).await.unwrap();
let b = mem.create_work_package(x).await.unwrap();
assert!(is_newest(&rows_real, a) && is_newest(&rows_mem, b));' \
    "work-package ids each checked on their own side pass"
expect 1 'let a = real.create_task(x.clone()).await.unwrap();
// mem.align_next_task_id(a.0);
let b = mem.create_task(x).await.unwrap();' \
    "a commented-out align does not count"

# A scan that reads nothing fails rather than passing.
rm -rf "${WORKDIR:?}/tests"
mkdir -p "$WORKDIR/tests"

if (cd "$WORKDIR" && bash "$CHECKER"  >/dev/null 2>&1); then
    echo "FAIL: a tree without tests/memory_caller_conformance/ passed" >&2
    failures=$((failures + 1))
fi

mkdir -p "$WORKDIR/tests/memory_caller_conformance"

if (cd "$WORKDIR" && bash "$CHECKER"  >/dev/null 2>&1); then
    echo "FAIL: an empty conformance directory passed" >&2
    failures=$((failures + 1))
fi

if [[ "$failures" != 0 ]]; then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "check-conformance-ids self-test: ok"
