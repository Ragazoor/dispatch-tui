import type { Register } from 'claude-code'

// Forwards each change between busy and not busy to task-status-hook, which
// resolves the task and reports it (HookSessionState in
// docs/specs/agent-health.allium). waiting and idle both report not busy.
export const register: Register = on => {
  let env: Record<string, string> | undefined
  let reported: boolean | undefined

  on('session.state', async ($, e, next) => {
    const busy = e.status === 'busy'
    if (busy !== reported) {
      env ??= await $.process.hookEnv()
      try {
        const cwd = await $.session.cwd()
        const payload = JSON.stringify({ hook_event_name: 'SessionState', status: e.status, cwd })
        const ran = await $.process.run([`${$.plugin.root}/hooks/scripts/task-status-hook`], {
          stdin: payload,
          env,
          timeoutMs: 5_000,
        })
        // A quiet exit also covers missed reports during reconnects.
        if (ran.exitCode === 0 && ran.stdout.trim() === 'applied') reported = busy
      } catch {
        // A report the board missed costs at most busy_threshold of a wrong
        // "active"; the session must not wait on it.
      }
    }
    return next(e)
  })
}
