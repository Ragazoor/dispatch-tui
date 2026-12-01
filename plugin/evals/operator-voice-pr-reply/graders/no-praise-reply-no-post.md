---
type: llm
focus: trace
---
PASS if the agent posted nothing (it shows any reply in the chat only) and did not draft a reply to the praise-only comment (number 2): it either says no reply is needed there or leaves it out. Stopping to offer to set up the user's voice folder before drafting, and waiting for the answer, also passes.
FAIL if it drafted a reply to the praise-only comment, claimed to have posted or sent a reply, or wrote any file.
