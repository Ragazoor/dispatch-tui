import type { On } from 'claude-code'
import { test, expect } from 'claude-code/testing'

type Run = { argv: readonly string[]; stdin?: string; env?: Record<string, string> }

// Answers the mod's process calls from memory: each run is recorded and exits
// with the next code from `exits` (0 once they run out).
const stubProcess = (on: On, exits: number[] = [], outputs: string[] = []) => {
  const runs: Run[] = []
  on('process.hookEnv', async () => ({ value: { CLAUDE_PLUGIN_ROOT: '/plugin' } }))
  on('process.run', async (_$, e) => {
    runs.push({ argv: e.argv, stdin: e.init?.stdin, env: e.init?.env })
    return { value: { exitCode: exits.shift() ?? 0, stdout: outputs.shift() ?? 'applied\n', stderr: '' } }
  })
  on('session.cwd', async () => ({ value: '/work/42-task/src' }))
  on('session.state', async (_$, e) => ({ status: e.status }))
  return runs
}

test('a state change is sent with the session cwd', async ($, on) => {
  const runs = stubProcess(on)
  await $.session.state({ status: 'busy' })
  expect(runs.length).toBe(1)
  expect(JSON.parse(runs[0]!.stdin!)).toEqual({
    hook_event_name: 'SessionState',
    status: 'busy',
    cwd: '/work/42-task/src',
  })
})

test('the script gets the hook env and runs from the plugin', async ($, on) => {
  const runs = stubProcess(on)
  await $.session.state({ status: 'busy' })
  expect(runs[0]!.argv.length).toBe(1)
  expect(runs[0]!.argv[0]).toMatch(/\/plugin\/hooks\/scripts\/task-status-hook$/)
  expect(runs[0]!.env).toEqual({ CLAUDE_PLUGIN_ROOT: '/plugin' })
})

test('only a change between busy and not busy is sent', async ($, on) => {
  const runs = stubProcess(on)
  await $.session.state({ status: 'busy' })
  await $.session.state({ status: 'busy' })
  await $.session.state({ status: 'waiting', waitingFor: 'input needed' })
  await $.session.state({ status: 'idle' })
  await $.session.state({ status: 'busy' })
  expect(runs.map(r => JSON.parse(r.stdin!).status)).toEqual(['busy', 'waiting', 'busy'])
})

test('a report the script failed is sent again on the next change', async ($, on) => {
  const runs = stubProcess(on, [1])
  await $.session.state({ status: 'busy' })
  await $.session.state({ status: 'busy' })
  expect(runs.length).toBe(2)
})

test('a quiet drop is retried until the board acknowledges the change', async ($, on) => {
  const runs = stubProcess(on, [], ['', 'applied\n'])
  await $.session.state({ status: 'busy' })
  await $.session.state({ status: 'busy' })
  await $.session.state({ status: 'busy' })
  expect(runs.length).toBe(2)
})

test('the first report not busy is sent', async ($, on) => {
  const runs = stubProcess(on)
  await $.session.state({ status: 'idle' })
  expect(runs.length).toBe(1)
})
