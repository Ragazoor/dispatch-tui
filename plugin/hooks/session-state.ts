import type { Register } from 'claude-code'

// Forwards each session state to task-status-hook, which resolves the task
// and reports it (HookSessionState in docs/specs/agent-health.allium).
export const register: Register = on => {
  on('session.state', async ($, e, next) => {
    const payload = JSON.stringify({ hook_event_name: 'SessionState', status: e.status })
    try {
      await $.process.run([`${$.plugin.root}/hooks/scripts/task-status-hook`], {
        stdin: payload,
        env: await $.process.hookEnv(),
        timeoutMs: 10_000,
      })
    } catch {
      // A report the board missed costs at most busy_threshold of a wrong
      // "active"; the session must not wait on it.
    }
    return next(e)
  })
}
