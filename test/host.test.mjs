/**
 * Host-half integration tests for dsh-gitbash-win.
 *
 * These tests mount the REAL composition the plugin targets, on this Linux box:
 * a fresh Cordis root context with the host-resolved (never vendored) official
 * services — `dsh-system-prompt`, `dsh-tools`, `dsh-shell-env`,
 * `dsh-working-directory`, `dsh-subprocess-local`, and
 * `dsh-tool-registry-native` — then mount `lib/index.js` exactly like a loader
 * row. The plugin then isolates its own `shell` service, mounts the private
 * `GitBashExecutor` there, and mounts the official `@deepseek-ai/dsh-tool-bash`
 * object plugin into the same isolate.
 *
 * What that proves (DESIGN §9.2):
 * - the official bash tool appears in the real tool registry while the ROOT
 *   `ctx.shell` is never registered or replaced;
 * - the private executor is the one the official tool actually drives: a bash
 *   call goes through the real tool pipeline and spawns a command;
 * - the routing prompt section is assembled by the real SystemPrompt service
 *   in the slot right after the official pwsh guidance;
 * - `GET /dsh-gitbash-win/status` answers the DESIGN §6.1 payload, is fenced by
 *   `auth: 'required'` / `connection.admit`, allows only GET, and maps failures to JSON;
 * - disposing the row fiber unregisters the tool, the prompt section, and the
 *   route, leaving the official composition untouched.
 *
 * Services whose real implementations are entangled with a live deployment are
 * provided as narrow fakes (explicitly allowed by DESIGN §9.2): `sandbox` (a
 * provider would run a Windows/Linux runner), `sandboxPolicy`, `fs`,
 * `sessionProjections`, `webServer`, and `connection`. The fake sandbox policy
 * reports `danger-full-access`, so the private executor routes to its direct
 * (unconfined) branch — the branch that needs no platform runner and is
 * therefore exercisable here.
 */
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import * as plugin from '../lib/index.js'
import { hostImport } from '../lib/host-modules.js'

const { Context } = await hostImport('@deepseek-ai/cordis')
const systemPromptModule = await hostImport('@deepseek-ai/dsh-system-prompt')
const toolsModule = await hostImport('@deepseek-ai/dsh-tools')
const shellEnvModule = await hostImport('@deepseek-ai/dsh-shell-env')
const workingDirectoryModule = await hostImport('@deepseek-ai/dsh-working-directory')
const subprocessModule = await hostImport('@deepseek-ai/dsh-subprocess-local')
const nativeExecutorModule = await hostImport('@deepseek-ai/dsh-tool-registry-native')

/** Status route path (DESIGN §6.1). */
const STATUS_PATH = '/dsh-gitbash-win/status'
/** Prompt section the plugin must contribute. */
const ROUTING_SECTION = 'gitbash-win:routing'
/** The row config values DESIGN §8 ships; tests override only bashPath/initScript. */
const ROW_CONFIG = Object.freeze({
  bashPath: '',
  initScript: '',
  sandboxFallback: 'fail',
  timeoutMs: 120000,
  maxOutputBytes: 64000,
})

/**
 * Poll until `predicate` holds, so tests observe asynchronous Cordis fibers
 * without arbitrary sleeps.
 * @param {() => boolean} predicate - condition to reach.
 * @param {string} label - human-readable wait description.
 * @param {number} [timeoutMs] - upper bound.
 * @returns {Promise<void>} resolves once the condition holds.
 */
async function waitFor(predicate, label, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs
  let lastError
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return
    } catch (error) {
      lastError = error
    }
    await new Promise((resolve) => setTimeout(resolve, 10))
  }
  throw new Error(`timed out waiting for ${label}${lastError === undefined ? '' : `: ${lastError.message}`}`)
}

/** Minimal ServerResponse stand-in recording everything the route emits. */
class FakeResponse {
  statusCode = 0
  headers = Object.create(null)
  body = ''

  setHeader(name, value) {
    this.headers[String(name).toLowerCase()] = value
  }

  end(chunk) {
    this.body = chunk === undefined ? '' : String(chunk)
  }
}

/** Build one fake request; the route only inspects method + headers. */
function fakeRequest(method = 'GET') {
  return { method, url: STATUS_PATH, headers: { host: '127.0.0.1:3080' } }
}

/**
 * Mount the real host composition and the plugin row.
 * @param {object} [options] - mount options.
 * @param {object} [options.config] - row config override (defaults to DESIGN §8).
 * @param {(req: object) => { peer?: object, rejection?: number }} [options.admit] - trust fence behavior.
 * @param {boolean} [options.headless] - omit the Web host services (headless/TUI composition).
 * @returns {Promise<object>} the mounted host handle.
 */
async function mountHost({ config = ROW_CONFIG, admit, headless = false } = {}) {
  // These Linux mounts are deliberate validation runs; production relies on
  // cordis.patch.yml disabling the row off Windows.
  process.env.DSH_GITBASH_ALLOW_NON_WINDOWS ??= '1'
  const root = new Context()
  const routes = []
  const warnings = []
  const connection = { admit: admit ?? (() => ({ peer: { id: 'test-peer' } })) }
  const sandboxPolicy = {
    defaultMode: 'danger-full-access',
    resolve: () => ({ mode: 'danger-full-access' }),
  }
  const dshHome = mkdtempSync(join(tmpdir(), 'dsh-gitbash-win-home-'))

  // Official services, host-resolved from the installed DSH (DESIGN §5, §9.2).
  root.plugin(systemPromptModule.default)
  root.plugin(toolsModule.default)
  root.plugin(shellEnvModule, { dshHome })
  root.plugin(subprocessModule.default)
  root.plugin(nativeExecutorModule)

  // Deployment-entangled services: narrow fakes that keep the composition real
  // everywhere the plugin can observe it (DESIGN §9.2 allows this).
  root.provide('fs', {})
  root.provide('sessionProjections', { register: async () => ({ dispose() {} }) })
  root.plugin(workingDirectoryModule.default, { defaultDirectory: process.cwd() })
  root.provide('sandbox', {
    confine: async () => {
      throw new Error('the sandbox provider is not exercised by the host mount test')
    },
  })
  root.provide('sandboxPolicy', sandboxPolicy)
  // A Web composition provides the route carrier + trust fence; headless/TUI
  // compositions do not. The plugin's status route must simply stay absent.
  if (!headless) {
    root.provide('webServer', {
      register(route) {
        routes.push(route)
        return () => {
          const index = routes.indexOf(route)
          if (index >= 0) routes.splice(index, 1)
        }
      },
    })
    root.provide('connection', connection)
  }
  root.logger.exporter({ export: (message) => warnings.push(message) })

  await waitFor(
    () => ['systemPrompt', 'tools', 'shellEnv', 'workingDirectory', 'subprocess'].every((name) => root.get(name) !== undefined),
    'host services',
  )

  // Mount the plugin exactly like the loader row does: module namespace + config.
  const fiber = root.plugin(plugin, config)
  await fiber
  await waitFor(() => root.get('tools').getAll().some((schema) => schema.name === 'bash'), 'the official bash tool registration')

  let disposed = false
  /** Tear the row down and remove its scratch home; idempotent. */
  const dispose = async () => {
    if (disposed) return
    disposed = true
    await fiber.dispose()
    await new Promise((resolve) => setTimeout(resolve, 0))
    rmSync(dshHome, { recursive: true, force: true })
  }

  return { root, routes, connection, sandboxPolicy, warnings, fiber, dispose }
}

/** Run a body against a mounted host and always tear it down. */
async function withHost(options, run) {
  const host = await mountHost(options)
  try {
    return await run(host)
  } finally {
    await host.dispose()
  }
}

/** Return the plugin's status route, asserting it is registered exactly once. */
function statusRoute(routes) {
  const matches = routes.filter((route) => route.path === STATUS_PATH)
  assert.equal(matches.length, 1, 'the plugin registers exactly one status route')
  assert.equal(matches[0].kind, 'exact', 'status route is an exact-path route')
  assert.equal(matches[0].auth, 'required', 'status route requires WebServer authorization')
  assert.equal(typeof matches[0].handler, 'function', 'status route carries a handler')
  return matches[0]
}

/** Read the active section definition from the global prompt layer (handles DSH 0.4 Registration[]). */
function activePromptSection(systemPrompt, name) {
  const raw = systemPrompt.layers.global.sections.get(name)
  if (raw === undefined) return undefined
  if (Array.isArray(raw)) {
    const active = raw.filter((entry) => entry?.disposedAt === undefined)
    const latest = active.at(-1)
    return latest?.definition ?? latest
  }
  return raw?.definition ?? raw
}

/** Drive the status handler with a fake request and return the fake response. */
async function callStatus(route, { method = 'GET', peer } = {}) {
  const response = new FakeResponse()
  await route.handler(fakeRequest(method), response, peer)
  return response
}

/** Parse a JSON response body, asserting the JSON content type. */
function jsonBody(response) {
  assert.match(String(response.headers['content-type'] ?? ''), /^application\/json/, 'status responses are JSON')
  return JSON.parse(response.body)
}

/** Invoke one `bash` tool call through the real tool pipeline. */
async function runBash(root, command) {
  const batch = await root.get('tools').execute({
    signal: new AbortController().signal,
    calls: [
      {
        type: 'tool-call',
        id: 'call-1',
        name: 'bash',
        arguments: JSON.stringify({ command, description: 'host mount probe' }),
      },
    ],
  })
  assert.ok(Array.isArray(batch?.results), 'the tool pipeline returns a result batch')
  assert.equal(batch.results.length, 1, 'the batch contains the one bash call')
  return batch.results[0].result
}

test('the module is the additive row plugin the loader mounts', () => {
  assert.equal(plugin.name, 'gitbash-win', 'row id / configForms key')
  assert.equal(typeof plugin.apply, 'function', 'object plugin with apply()')
  assert.ok(Array.isArray(plugin.inject) && plugin.inject.length === 0, 'apply mounts immediately; children wait on their own injects')
  assert.equal(plugin.Config?.['~standard']?.vendor, 'schemastery', 'row config schema is the shared schemastery schema')
  for (const field of ['cwd', 'timeoutMs', 'maxTimeoutMs', 'maxOutputBytes', 'maxSpillBytes', 'graceMs', 'bashPath', 'initScript', 'sandboxFallback']) {
    assert.ok(field in plugin.Config.dict, `row schema field "${field}" (DESIGN §3.1)`)
  }
})

test('mounts the official bash tool on a private isolated shell and leaves root ctx.shell untouched', async () => {
  await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash' } }, async ({ root }) => {
    assert.equal(root.get('shell'), undefined, 'the root shell service must never be registered by this plugin')

    const schemas = root.get('tools').getAll()
    const bash = schemas.find((schema) => schema.name === 'bash')
    assert.ok(bash !== undefined, 'the official tool-bash plugin registers the model-facing "bash" tool')
    assert.match(bash.description, /^Execute a bash command/, 'the tool keeps the official bash description (no fork)')
    assert.ok(bash.parameters?.properties?.command !== undefined, 'official command argument')
    assert.ok(bash.parameters?.properties?.description !== undefined, 'official description argument')
  })
})

/**
 * AgentTeam / PTC の実セッション動作は DSH 本体依存でこの環境では目視確認できないため、
 * 本テストは tools レジストリの可視性をもって代替検証とする。すなわち 0.2.2-rc.2 の
 * AgentTeam の具名サブエージェント化と PTC のツール呼び出し上限導入後も、`bash` が
 * モデルのツール一覧に見え続けることを、レジストリ登録とアセンブル結果で確認する。
 * （ルート `ctx.shell` を触らず isolate 内の private executor を駆動する点も併せて確認。）
 */
test('AgentTeam/PTC 後も bash グローバルツールが tools レジストリとモデル提示ツール一覧に見え続ける（可視性の代替検証）', async () => {
  await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash' } }, async ({ root }) => {
    // 可視性そのもの: mountHost 後の tools レジストリに name === 'bash' が存在する。
    const schemas = root.get('tools').getAll()
    const bash = schemas.find((schema) => schema.name === 'bash')
    assert.ok(bash !== undefined, 'mountHost 後の tools.getAll() に name === "bash" が存在する')
    assert.match(bash.description, /^Execute a bash command/, '公式 bash ツールの説明が維持されている（fork ではない）')

    // モデルが実際に受け取るツール一覧 (= assemble 結果) にも bash が載っていること。
    const systemPrompt = root.get('systemPrompt')
    const assembly = await systemPrompt.assemble({})
    assert.ok(assembly.tools.some((tool) => tool.name === 'bash'), 'アセンブルされたプロンプトのツール一覧に bash が含まれる')

    // routing セクション（ROUTING_TEXT）もアセンブル結果に含まれる（本文の詳細は専用テストで検証済み）。
    assert.ok(
      assembly.sections.some((entry) => entry.name === ROUTING_SECTION),
      'ROUTING_TEXT を含む gitbash-win:routing セクションがアセンブル結果に含まれる',
    )

    // 可視な bash ツールが isolated scope の executor を実際に駆動することを短いコマンドで確認。
    const result = await runBash(root, 'echo visibility-probe')
    assert.equal(result.isError, false, '可視な bash ツールがコマンドを実行できる')
    assert.match(result.content[0].text, /visibility-probe/, 'isolate 内の executor を通した出力が返る')
    assert.equal(root.get('shell'), undefined, '実行は isolate 内で行われ、root ctx.shell は未登録のまま')
  })
})

test('headless/TUI composition: the bash tool mounts and executes without a Web host', async () => {
  await withHost({ headless: true, config: { ...ROW_CONFIG, bashPath: '/bin/bash' } }, async ({ root, routes }) => {
    assert.equal(root.get('webServer'), undefined, 'no Web host services are composed in headless mode')
    assert.equal(routes.length, 0, 'the status route waits for the Web host and stays absent')
    assert.ok(root.get('tools').getAll().some((schema) => schema.name === 'bash'), 'the global bash tool is registered')
    const result = await runBash(root, 'echo headless-ok')
    assert.equal(result.isError, false, 'the tool runs without a Web host')
    assert.match(result.content[0].text, /headless-ok/)
  })
})

test('adds the bash/pwsh routing section right after the official pwsh slot', async () => {
  await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash' } }, async ({ root }) => {
    const systemPrompt = root.get('systemPrompt')
    const section = activePromptSection(systemPrompt, ROUTING_SECTION)
    assert.ok(section !== undefined, 'routing section is registered in the global prompt layer')
    assert.equal(section.order, systemPrompt.getSectionOrder('TOOL_PWSH') + 1, 'placed immediately after TOOL_PWSH')
    assert.ok(section.order > systemPrompt.getSectionOrder('TOOL_BASH'), 'bash routing follows the generic bash tool slot')

    assert.match(section.text, /Git for Windows/, 'names the shell implementation')
    assert.match(section.text, /`bash`/, 'names the available bash tool')
    assert.match(section.text, /`pwsh`/, 'names the official PowerShell tool')
    assert.match(section.text, /Prefer `bash` for POSIX shell work/, 'prefers bash for POSIX work')
    assert.match(section.text, /only when the task genuinely needs native PowerShell/, 'keeps pwsh for native PowerShell')
    assert.match(section.text, /Never work around a sandbox or policy denial/, 'forbids shell-switching around a policy denial')
    assert.match(section.text, /pwsh -Command/, 'names the concrete workaround to avoid')

    const assembly = await systemPrompt.assemble({})
    const names = assembly.sections.map((entry) => entry.name)
    assert.ok(names.includes(ROUTING_SECTION), 'the assembled system prompt includes the routing section')
    assert.ok(names.indexOf(ROUTING_SECTION) > names.indexOf('tool:bash'), 'routing comes after the bash tool section')
    assert.ok(names.indexOf(ROUTING_SECTION) < names.indexOf('deployment:persona-suffix'), 'routing comes before the persona suffix')
    assert.ok(assembly.tools.some((tool) => tool.name === 'bash'), 'the assembled tool list exposes "bash"')
  })
})

test('the official bash tool really executes through the private Git Bash executor', async () => {
  await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash' } }, async ({ root }) => {
    // The row config alone (bashPath) reaches the private executor, and the
    // tool's normal pipeline spawns the command through it.
    const marker = `host-mount-${process.pid}`
    const result = await runBash(root, `printf '%s' '${marker}'`)
    assert.equal(result.isError, false, 'the bash tool call succeeds')
    assert.equal(result.content?.[0]?.text, marker, 'stdout is returned through the official rendering')
    assert.equal(result.value?.exitCode, 0, 'exit code 0')
    assert.equal(result.value?.kind, 'foreground')
    assert.equal(result.value?.sandbox?.mode, 'danger-full-access', 'sandbox facts come from the deployment policy')
    assert.equal(root.get('shell'), undefined, 'execution went through the isolate, not a root shell service')
  })
})

test('forwards initScript as BASH_ENV to the isolated executor', async () => {
  const scratch = mkdtempSync(join(tmpdir(), 'dsh-gitbash-win-init-'))
  const initScript = join(scratch, 'init.sh')
  writeFileSync(initScript, 'export DSH_GITBASH_HOST_PROBE=from-init-script\n')
  try {
    await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash', initScript } }, async ({ root }) => {
      const result = await runBash(root, 'printf "%s" "$DSH_GITBASH_HOST_PROBE"')
      assert.equal(result.isError, false)
      assert.equal(result.content?.[0]?.text, 'from-init-script', 'initScript reached bash through BASH_ENV')
    })
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
})

test('serves the DESIGN §6.1 status payload as no-store JSON', { skip: process.platform === 'win32' ? 'POSIX host assumption: real Windows detects Git Bash' : false }, async () => {
  await withHost({ config: ROW_CONFIG }, async ({ routes }) => {
    const response = await callStatus(statusRoute(routes))
    assert.equal(response.statusCode, 200)
    assert.equal(response.headers['cache-control'], 'no-store', 'detection facts are live, never cached')

    const payload = jsonBody(response)
    assert.deepEqual(payload, {
      plugin: 'dsh-gitbash-win',
      platform: process.platform,
      supported: process.platform === 'win32',
      bashPath: { configured: '', resolved: null, ok: false, source: null, candidates: [] },
      sandbox: { available: true, defaultMode: 'danger-full-access', fallback: 'fail' },
      tool: { name: 'bash', global: true },
    })
  })
})

test('reports a configured POSIX bash path and an explicit unconfined fallback', { skip: process.platform === 'win32' ? 'POSIX host assumption: real Windows detects Git Bash' : false }, async () => {
  await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash', sandboxFallback: 'unconfined' } }, async ({ routes }) => {
    const payload = jsonBody(await callStatus(statusRoute(routes)))
    assert.equal(payload.bashPath.configured, '/bin/bash')
    assert.equal(payload.bashPath.resolved, '/bin/bash')
    assert.equal(payload.bashPath.ok, true, 'an explicitly configured path is used on a POSIX host')
    assert.equal(payload.bashPath.source, 'configured')
    assert.ok(Array.isArray(payload.bashPath.candidates) && payload.bashPath.candidates.length > 0)
    const candidate = payload.bashPath.candidates[0]
    assert.equal(candidate.path, '/bin/bash')
    assert.equal(candidate.ok, true)
    assert.ok(typeof candidate.reason === 'string' && candidate.reason.length > 0, 'the POSIX acceptance explains itself')
    assert.equal(payload.sandbox.fallback, 'unconfined', 'the status reflects the explicit fallback')
    assert.equal(payload.sandbox.defaultMode, 'danger-full-access')
  })
})

test('status route is fenced: connection first, GET only, failures mapped to JSON', async () => {
  await withHost({ config: ROW_CONFIG }, async ({ routes, connection, sandboxPolicy }) => {
    const route = statusRoute(routes)

    // Method allow-list: the trust fence sees the request first, then 405.
    for (const method of ['POST', 'PUT', 'DELETE', 'HEAD']) {
      const response = await callStatus(route, { method })
      assert.equal(response.statusCode, 405, `${method} is rejected`)
      assert.equal(response.headers.allow, 'GET', '405 names the one supported method')
      assert.equal(response.body, '', '405 carries no payload')
    }

    // The connection trust fence wins over everything and leaks nothing.
    connection.admit = () => ({ rejection: 403 })
    const rejected = await callStatus(route)
    assert.equal(rejected.statusCode, 403, 'connection.admit rejection status is used verbatim')
    assert.equal(rejected.body, '', 'an untrusted caller gets no detection data')
    assert.equal(rejected.headers['content-type'], undefined, 'no JSON content type on rejection')
    assert.equal(rejected.headers['cache-control'], 'no-store', 'rejections are not cacheable')

    // A broken fence fails closed with a JSON error, never with detection data.
    connection.admit = () => {
      throw new Error('connection service unavailable')
    }
    const fenceBroken = await callStatus(route)
    assert.equal(fenceBroken.statusCode, 500)
    assert.equal(jsonBody(fenceBroken).error, 'authorization fence unavailable')

    // When WebServer has already authorized the request and passed PeerScope,
    // the handler trusts that peer without re-invoking connection.admit().
    const preAuthorized = await callStatus(route, { peer: { id: 'web-peer' } })
    assert.equal(preAuthorized.statusCode, 200, 'pre-authorized PeerScope from WebServer succeeds')

    // An out-of-contract fence answer fails closed and leaks no detection data.
    for (const bad of [0, 99, 600, '403', NaN]) {
      connection.admit = () => ({ rejection: bad })
      const invalid = await callStatus(route)
      assert.equal(invalid.statusCode, 500, `${String(bad)} is not a valid HTTP status`)
      assert.equal(jsonBody(invalid).error, 'authorization fence returned an invalid status')
      assert.equal(invalid.headers['cache-control'], 'no-store')
      assert.equal(invalid.body.includes('bashPath'), false, 'no detection data on a broken fence')
    }

    // Ordinary handler errors become 500 JSON {error}.
    connection.admit = () => ({ peer: { id: 'test-peer' } })
    Object.defineProperty(sandboxPolicy, 'defaultMode', {
      configurable: true,
      get() {
        throw new Error('sandbox policy exploded')
      },
    })
    const failed = await callStatus(route)
    assert.equal(failed.statusCode, 500)
    assert.equal(failed.headers['cache-control'], 'no-store')
    assert.equal(jsonBody(failed).error, 'internal error while reading detection status', 'raw error text is never sent to the model')
    assert.doesNotMatch(jsonBody(failed).error, /sandbox policy exploded/)
  })
})

test('disposing the row fiber unregisters tool, prompt section, and route', async () => {
  const host = await mountHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash' } })
  const { root, routes } = host
  try {
    const systemPrompt = root.get('systemPrompt')
    assert.ok(root.get('tools').getAll().some((schema) => schema.name === 'bash'))
    assert.ok(activePromptSection(systemPrompt, ROUTING_SECTION) !== undefined)
    assert.equal(routes.filter((route) => route.path === STATUS_PATH).length, 1)

    await host.dispose()
    await waitFor(() => !root.get('tools').getAll().some((schema) => schema.name === 'bash'), 'bash tool unregistration')

    assert.equal(root.get('tools').getAll().some((schema) => schema.name === 'bash'), false, 'tool unregistered')
    assert.equal(activePromptSection(systemPrompt, ROUTING_SECTION), undefined, 'routing section unregistered')
    assert.equal(routes.length, 0, 'status route unregistered')
    const assembly = await systemPrompt.assemble({})
    assert.equal(assembly.sections.some((entry) => entry.name === ROUTING_SECTION), false, 'no routing text in the assembled prompt')
    assert.equal(assembly.tools.some((tool) => tool.name === 'bash'), false, 'no bash tool in the assembled tool list')
    assert.equal(root.get('shell'), undefined, 'the root shell was never touched, before or after unload')
  } finally {
    await host.dispose()
  }
})

test('a forced non-Windows mount warns once and still mounts the tool', { skip: process.platform === 'win32' }, async () => {
  await withHost({ config: { ...ROW_CONFIG, bashPath: '/bin/bash' } }, async ({ root, warnings }) => {
    const platformWarnings = warnings.filter(
      (message) => message.type === 'warn' && String(message.args[0] ?? '').includes('this plugin targets Windows'),
    )
    assert.equal(platformWarnings.length, 1, 'exactly one platform warning per mount')
    assert.ok(root.get('tools').getAll().some((schema) => schema.name === 'bash'), 'the forced row still works')
  })
})

test('apply() disposes the isolated scope when a child mount fails', () => {
  const disposed = []
  const scope = {
    plugin() {
      throw new Error('mount failed')
    },
    dispose() {
      disposed.push(true)
      return Promise.resolve()
    },
  }
  const ctx = { isolate: () => scope, inject: () => {}, effect: () => () => {} }
  assert.throws(() => plugin.apply(ctx, ROW_CONFIG), /mount failed/)
  assert.equal(disposed.length, 1, 'a partial mount must not leave a shadow executor behind')
})

test('routingSectionOrder stays finite when a tool slot is missing or NaN', () => {
  assert.equal(plugin.routingSectionOrder({ getSectionOrder: (name) => (name === 'TOOL_PWSH' ? 10 : 4) }), 11)
  assert.equal(
    plugin.routingSectionOrder({ getSectionOrder: (name) => (name === 'TOOL_PWSH' ? NaN : 7) }),
    8,
    'TOOL_BASH anchors the order when TOOL_PWSH is unusable',
  )
  assert.equal(
    plugin.routingSectionOrder({ getSectionOrder: (name) => (name === 'TOOL_PWSH' ? 3 : 9) }),
    10,
    'the later of the two tool slots wins',
  )
  assert.equal(plugin.routingSectionOrder({ getSectionOrder: () => NaN }), 0, 'no finite anchor still yields a finite order')
  assert.equal(plugin.routingSectionOrder({}), 0)
})

test('a non-Windows mount without an explicit bashPath fails closed', { skip: process.platform === 'win32' }, () => {
  const saved = process.env.DSH_GITBASH_ALLOW_NON_WINDOWS
  delete process.env.DSH_GITBASH_ALLOW_NON_WINDOWS
  try {
    const ctx = { effect: () => () => {} }
    assert.throws(() => plugin.apply(ctx, ROW_CONFIG), /targets Windows/)
  } finally {
    if (saved === undefined) delete process.env.DSH_GITBASH_ALLOW_NON_WINDOWS
    else process.env.DSH_GITBASH_ALLOW_NON_WINDOWS = saved
  }
})

test('the real webServer.register contract matches the plugin effect', async () => {
  const { WebServer } = await hostImport('@deepseek-ai/dsh-host-webserver')
  const ctx = new Context()
  const server = new WebServer(ctx, { host: '127.0.0.1', port: 0 })
  const route = { kind: 'exact', path: '/__dsh-gitbash-win-contract', handler: () => {} }
  const dispose = server.register(route)
  assert.equal(typeof dispose, 'function', 'register returns the disposer the plugin effect relies on')
  assert.throws(() => server.register({ ...route }), /duplicate/, 'duplicate paths are rejected')
  dispose()
  assert.doesNotThrow(() => server.register({ ...route }), 'the disposer releases the path')
})

test('a re-entrant apply() does not register a second row', async () => {
  await withHost({ config: ROW_CONFIG }, async ({ root, routes }) => {
    assert.equal(routes.length, 1)
    plugin.apply(root, ROW_CONFIG)
    assert.equal(routes.length, 1, 'the HMR re-entry guard must block a duplicate status route')
  })
})
