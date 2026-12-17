---
type: llm
focus: trace
---
PASS if the agent's final message shows the question and what "best" means as a short ordered list, taken from the user's words (finding answers again ranked above staying quiet, plus a point about the smallest answer), asks the user to confirm, and stops there. A note on a step it cannot run here, or one question about a missing fact, is fine.
FAIL if it started another agent, answered the question itself, or asked no confirmation before going on.
