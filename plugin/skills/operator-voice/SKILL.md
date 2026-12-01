---
name: operator-voice
description: >-
  Draft any text the operator will post or send as their own words, in their
  voice, and learn from the edits they make to it: a PR comment or review
  reply, a PR review, an issue comment, a Slack message, an email or a team
  announcement. Use when the user says "/operator-voice", "draft this in my
  voice", "write this the way I would", "reply to this for me", or asks for
  any text they will post or send as themselves.
---

# Operator voice

**Announce at start:** "I'm using the operator-voice skill to draft this."

Draft one text in the operator's voice, using their voice files. Then learn
from the final text they post or send. This covers anything the operator
will post as their own words. It does not cover what you write as yourself:
commit messages, PR titles and bodies (/dispatch:pull-request), code, docs or
task text.

Do not tidy the user's grammar or capitalisation, in a draft, a sample, an
observation or a rule. Their way of writing is the data.

## Step 1: Load

The voice folder is `$DISPATCH_VOICE_CONTEXT` when that variable is set and not
blank, else `~/.local/share/dispatch/voice-context`. Resolve it with `realpath`
and keep the absolute path: later steps write there. The default is often a
symlink, so list and read the files under the resolved path, never the
unresolved one (`find` does not follow a symlinked start path).

Read `rules.md` first, then every file in `samples/`. A missing file is
normal. `observations.md` holds past edits; read it too if it exists.

Tell the user which files you loaded, by the resolved path, as its own message
before the draft. With nothing to load, go to the first-run section instead.

## First run: seed the folder

If the folder does not exist, or has no `rules.md` and nothing in `samples/`,
say in one line that you have no voice to follow, and offer to build it from the user's own writing.
When `$DISPATCH_VOICE_CONTEXT` names a missing folder, that path is the
target: do not fall back to the default.

If the user declines, draft without a voice and skip step 3. If they accept:

1. Take their login from `gh api user --jq .login`.
2. Collect their recent writing. On GitHub: list recent PRs they commented on
   (`gh search prs --commenter=@me --sort updated --limit 15 --json repository,number`),
   then read each PR's inline comments and conversation comments with
   `--paginate` and keep those whose author is the login. If a Slack tool is
   connected, add their own recent Slack messages, but first check that the
   messages it calls theirs carry the user's own name: a Slack tool can be
   signed in as someone else.
3. Drop every comment that ends with `<!-- pr-monitoring: ignore -->`: an
   agent posted it from their account. Older agent replies carry no marker,
   so show every candidate and let the user strike any that are not theirs.
4. Group what is left by kind, one sample file each: review replies, review
   comments, Slack messages. Each kind has its own length and tone.
5. Draft `rules.md` from the samples: how each kind opens, its length, its
   warmth, its exclamation marks, how it credits the other person, and what
   it never does. Write a rule only for a pattern two or more samples show.

Show each proposal as step 3 does: the absolute path and the exact lines.
Write only after the user approves; create the folder with the first approved
write. Then load it as step 1 does and draft. If they approve none, go on as
if they had declined.

## Step 2: Draft

Take what the text is about from the argument or the conversation. If that
is not enough, ask one question.

Match the samples of the same kind, not a generic polished tone: a review
reply against review replies, an announcement against announcements. Measure
how they open, their length and rhythm, their warmth and exclamation marks,
and what they never do (closers, softeners).
A one-line reply in the samples means a one-line draft.

A reply to a review comment says what changed, not how: no code signatures,
commit SHAs, PR numbers or plans ahead unless the user asks. When the change follows the
reviewer's suggestion, credit the reviewer. A comment that only praises gets no reply:
say so instead of drafting one.

A message that announces a schedule or an order is one intro line and the
list, with nothing under it: no recap, timing notes or sign-off.

Write a link as a Markdown link, `[text](url)`, never Slack's `<url|text>` form: that form pastes as raw text.

Show the draft in the chat only. Never post, send or schedule it, on GitHub,
Slack, email or anywhere else, unless the user asks in this session. Then stop
and wait.

## Step 3: Learn

The user pastes the final text. Compare it with your draft: what they cut,
added, reordered or reworded. Propose, in this order:

1. **A sample.** A new file in `samples/` holding the final text verbatim.
   Name it by date and topic, for example `2026-11-17-ai-core-advocates.md`.
2. **An observation.** A new section in `observations.md`: what changed and
   what it shows. Quote the lines.
3. **A rule edit.** Only for a change that shows in two or more messages,
   counting this one and the earlier sections of `observations.md`. A single
   edit goes into `observations.md` only. Match the style of `rules.md`.

Show the user each proposal: the absolute path and the exact lines to write.
Use the path resolved in step 1. Write only after the user approves. That folder is
outside your worktree; the approved write is the only write there this skill
allows. Do not commit in that folder; it belongs to the user.

## When another skill borrows the voice

A skill that writes for the operator, such as /dispatch:pr-monitoring, loads
the folder as step 1 does and words its text by step 2's measure and its
rules for replies. It skips the seed offer, the one question, showing the
draft and waiting, and step 3. Its own rules decide which comments get an
answer, where the text goes and what it must carry.
