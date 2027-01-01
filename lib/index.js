/**
 * dsh-gitbash-win — host half.
 *
 * The whole plugin is one *additive* loader row: it mounts a private Git for
 * Windows executor and the official `@deepseek-ai/dsh-tool-bash` object plugin
 * inside the SAME isolated `shell` service scope (`ctx.isolate('shell')`).
 *
 * Why the isolate matters: the official bash tool is a pure consumer of the
 * `ctx.shell` capability seam, so inside the isolated scope it drives the
 * private `GitBashExecutor` without a single line of the tool being forked,
 * copied, or reconfigured. The root `ctx.shell` (PowerShell on Windows) is never
 * touched, which keeps the official `pwsh` tool, the agent presets, and every
 * other base row exactly as shipped — uninstalling this package restores the
 * stock composition.
 *
 * Besides the mount, `apply` adds two independent contributions, each behind
 * `ctx.inject` and owned by a Cordis effect so unloading the row removes it:
 * - a routing prompt section telling the model when to pick `bash` over `pwsh`;
 * - `GET /dsh-gitbash-win/status`, the detection report the Web settings card
 *   reads (behind the composition's `connection` trust fence).
 *
 * @module dsh-gitbash-win
 */
import { GitBashExecutor, Config } from './executor.js'
import { CONFIG_FIELD_NAMES } from './schema.js'
import { hostImport } from './host-modules.js'
import { MAX_REPORTED_TRIED_PATHS, resolveGitBash } from './detect.js'

/**
 * The official bash tool plugin (object plugin: `{ name, inject, Config, apply }`),
 * host-resolved at module load because this out-of-tree package cannot bare-import
 * `@deepseek-ai/dsh-*`. Discovering it eagerly keeps `apply` synchronous and makes
 * a broken host installation a load-time error instead of a half-mounted row.
 */
const officialToolBash = await hostImport('@deepseek-ai/dsh-tool-bash')

/** Cordis plugin name; also the loader row id and the settings-card key. */
export const name = 'gitbash-win'

/** Contexts whose row is already mounted; cleared by the fiber's dispose hook. */
const appliedContexts = new WeakSet()

/**
 * Nothing to wait for before mounting: `apply` registers the isolated child
 * plugins synchronously, and the prompt/route contributions wait on their own
 * `ctx.inject` fibers.
 */
export const inject = []

/** The row config schema — the same schema the private executor validates. */
export { Config }

/** Path of the detection-status route (GET; JSON, never cached). */
const STATUS_PATH = '/dsh-gitbash-win/status'

/** Explicit opt-out for deliberately mounting the row on a non-Windows validation host. */
const ALLOW_NON_WINDOWS_ENV = 'DSH_GITBASH_ALLOW_NON_WINDOWS'

/** Name of the prompt section that carries the bash-vs-pwsh routing guidance. */
const ROUTING_SECTION = 'gitbash-win:routing'

/**
 * Choose a finite section order for the routing guidance.
 *
 * The official `TOOL_PWSH` slot is preferred, but a DSH release can rename or
 * remove it; `Number.isFinite` keeps a missing/NaN order from producing a NaN
 * section order that would silently drop the sandbox-denial guidance.
 * @param {object} systemPrompt - the host SystemPrompt service.
 * @returns {number} the order to use for the routing section.
 */
export function routingSectionOrder(systemPrompt) {
  const orders = ['TOOL_PWSH', 'TOOL_BASH']
    .map((name) => systemPrompt?.getSectionOrder?.(name))
    .filter((value) => typeof value === 'number' && Number.isFinite(value))
  if (orders.length === 0) return 0
  return Math.max(...orders) + 1
}

/** Id of the mounted tool, as registered by the official tool-bash plugin. */
const TOOL_NAME = 'bash'

/**
 * Routing guidance appended right after the official `TOOL_PWSH` prompt slot.
 * It states the two-shell split, prefers bash for POSIX work, and — because
 * sandbox denials are a policy outcome, not a shell limitation — forbids
 * retrying the same operation through another shell.
 */
const ROUTING_TEXT = `A Git for Windows bash tool named \`bash\` is available in addition to the official \`pwsh\` tool.
- Prefer \`bash\` for POSIX shell work: pipelines, POSIX utilities, shell scripts, \`git\` commands, and commands written for Unix shells.
- Use \`pwsh\` only when the task genuinely needs native PowerShell: cmdlets, .NET APIs, the registry, or commands written in PowerShell syntax.
- Never work around a sandbox or policy denial by switching shells or by embedding another shell (for example \`pwsh -Command\` or \`cmd /c\`) inside a command. Report the denial instead.`

/**
 * The row config fields forwarded to the private executor — the canonical
 * vocabulary from `schema.js`, so a new field can never be dropped by a stale
 * literal list here.
 */
const CONFIG_FIELDS = CONFIG_FIELD_NAMES

/**
 * Read one resolved config value as a plain value.
 *
 * Cordis hands plugins the schemastery-resolved config. Ordinary fields are
 * already plain; `.volatile()` fields are reference holders with `get()`. The
 * executor receives plain values either way (DESIGN §3.1).
 * @param {object|undefined} config - the resolved row config.
 * @param {string} key - the field name.
 * @returns {unknown} the plain value, or `undefined` when absent.
 */
function readConfigValue(config, key) {
  if (config === null || typeof config !== 'object') return undefined
  let value
  try {
    value = config[key]
  } catch {
    return undefined
  }
  if (value === undefined || value === null) return undefined
  if (typeof value === 'object' && typeof value.get === 'function') {
    try {
      return value.get()
    } catch {
      return undefined
    }
  }
  return value
}

/**
 * Project the resolved row config onto plain values for the child executor.
 * @param {object|undefined} config - the resolved row config.
 * @returns {Record<string, unknown>} the plain config values.
 */
function plainConfig(config) {
  const values = {}
  for (const key of CONFIG_FIELDS) {
    const value = readConfigValue(config, key)
    if (value !== undefined) values[key] = value
  }
  return values
}

/**
 * Read one config value as a non-empty string, falling back to `''`.
 * @param {unknown} value - any config value.
 * @returns {string} the string value.
 */
function stringOf(value) {
  return typeof value === 'string' ? value : ''
}

/**
 * Return a generic wire-safe message for an unexpected status-route failure.
 * Raw error text may contain internal paths and is never sent to the model.
 * @param {unknown} error - the thrown value.
 * @returns {string} the message.
 */
function errorMessage(error) {
  // The status route is reachable by the model through the authenticated Web
  // host. A raw error can carry internal paths gathered during detection, so
  // only a generic message goes on the wire (finding G014).
  void error
  return 'internal error while reading detection status'
}

/**
 * Install the live config reader on the executor mounted in `scope`.
 *
 * Exported for tests: the installation is the load-bearing link between a
 * volatile settings save and the next command, so it must be executable
 * evidence rather than only a code path (`test/live-config.test.mjs`).
 * @param {import('@deepseek-ai/cordis').Context} scope - the isolated shell scope.
 * @param {object|undefined} config - the row's resolved config (volatile refs).
 * @returns {void}
 */
export function attachLiveConfig(scope, config) {
  scope.inject(['shell'], (shellCtx) => {
    const shell = shellCtx.shell
    if (shell === null || typeof shell !== 'object') return
    shell.liveConfigReader = () => plainConfig(config)
  })
}

/** JSON response (no-store: detection results are live facts). */
function sendJson(res, status, payload) {
  res.statusCode = status
  res.setHeader('content-type', 'application/json; charset=utf-8')
  res.setHeader('cache-control', 'no-store')
  res.end(JSON.stringify(payload))
}

/** 405 naming the route's one supported method. */
function sendMethodNotAllowed(res, allow) {
  res.statusCode = 405
  res.setHeader('allow', allow)
  res.setHeader('cache-control', 'no-store')
  res.end()
}

/**
 * Build the status payload (DESIGN §6.1) for the settings card.
 *
 * Detection runs on demand, never at boot: the card's first fetch (or a reload
 * click) is what probes Git for Windows, so composing the row never spawns a
 * process. `resolveGitBash` memoizes per `(platform, configured, PATH, env)`, so
 * repeated fetches are cheap.
 * @param {import('@deepseek-ai/cordis').Context} ctx - the route's context.
 * @param {object|undefined} config - the resolved row config.
 * @returns {Promise<object>} the JSON payload.
 */
async function statusPayload(ctx, config) {
  const configured = stringOf(readConfigValue(config, 'bashPath'))
  // Use the shared detection memo instead of forcing a fresh probe on every
  // GET: the authenticated status route is publicly reachable from the model's
  // Web host, and an unthrottled `cache:false` probe per read is a local DoS
  // vector. Negative results still expire via their TTL, so a late Git for
  // Windows install becomes visible without an unauthenticated probe storm.
  const detected = await resolveGitBash({ configured, cache: true })
  // Only a bounded set of candidate paths goes on the wire: a PATH-derived
  // candidate list can expose internal directory names to the model (G013).
  const candidates = (detected?.candidates ?? []).slice(0, MAX_REPORTED_TRIED_PATHS)
  const sandboxPolicy = ctx.get('sandboxPolicy')
  const tools = ctx.get('tools')
  const rawTools =
    typeof tools?.getAll === 'function'
      ? tools.getAll()
      : typeof tools?.schemas === 'function'
        ? tools.schemas()
        : []
  const toolRegistered = Array.from(rawTools ?? []).some((schema) => schema?.name === TOOL_NAME)
  return {
    plugin: 'dsh-gitbash-win',
    platform: process.platform,
    supported: process.platform === 'win32',
    bashPath: {
      configured,
      resolved: detected?.path ?? null,
      ok: detected?.ok === true,
      source: detected?.source ?? null,
      candidates: candidates.map((candidate) => ({
        path: candidate?.path ?? null,
        ok: candidate?.ok === true,
        reason: candidate?.reason ?? null,
      })),
    },
    sandbox: {
      available: ctx.get('sandbox') !== undefined,
      defaultMode: sandboxPolicy?.defaultMode ?? null,
      fallback: stringOf(readConfigValue(config, 'sandboxFallback')) || 'fail',
    },
    tool: { name: TOOL_NAME, global: toolRegistered },
  }
}

/**
 * Mount the Git Bash half of the plugin into the calling context.
 *
 * Kept synchronous by design (DESIGN §6): the official tool module is resolved
 * at module load, the private executor and the official tool are mounted
 * synchronously in an isolated `shell` scope, and the prompt/route contributions
 * are deferred to their own `ctx.inject` fibers. Every child registration is
 * owned by this fiber, so disposing the row unregisters all of it.
 * @param {import('@deepseek-ai/cordis').Context} ctx - the row plugin context.
 * @param {object|undefined} config - the resolved row config.
 */
export function apply(ctx, config) {
  // HMR rebuilds can re-enter apply() before the old fiber is disposed. Without
  // this guard the second mount registers a second status route and a second
  // routing section. The effect releases the guard when the row is torn down.
  if (appliedContexts.has(ctx)) return
  appliedContexts.add(ctx)
  ctx.effect(() => () => appliedContexts.delete(ctx), 'gitbash-win: re-entry guard')
  const values = plainConfig(config)

  // cordis.patch.yml disables this row on non-Windows hosts. If the patch was
  // not applied and no explicit bashPath was configured, fail closed instead
  // of advertising a tool that can never resolve a Git for Windows bash.
  if (process.platform !== 'win32' && !values.bashPath && process.env[ALLOW_NON_WINDOWS_ENV] !== '1') {
    appliedContexts.delete(ctx)
    throw new Error(
      'dsh-gitbash-win: this plugin targets Windows and this host is not Windows. ' +
        `The row should be disabled by cordis.patch.yml; for an intentional validation mount set bashPath explicitly or ${ALLOW_NON_WINDOWS_ENV}=1.`,
    )
  }

  // One isolated `shell` label shared by the private executor provider and the
  // official tool consumer: inside this subtree `ctx.shell` is the Git Bash
  // executor; outside it, the root executor (official PowerShell) is untouched.
  const scope = ctx.isolate('shell')
  try {
    scope.plugin(GitBashExecutor, values)

    // The row schema is volatile: the Host settings document (and therefore the
    // settings card) edits these refs in place rather than reloading the row, so
    // hand the mounted executor a live view. Without this the executor would keep
    // the mount-time snapshot until the next restart.
    attachLiveConfig(scope, config)

    scope.plugin(officialToolBash, { enableRunInBackground: true, promoteOnTimeout: true })
  } catch (error) {
    // Never leave a half-mounted row: an executor registered without its
    // official tool consumer would keep shadowing `ctx.shell` in the isolate.
    try {
      void scope.dispose()
    } catch {
      /* preserve the original mount error */
    }
    throw error
  }

  // bash-vs-pwsh routing, placed just after the official pwsh tool guidance.
  ctx.inject(['systemPrompt'], (c) =>
    c.effect(
      () =>
        c.systemPrompt.section({
          name: ROUTING_SECTION,
          order: routingSectionOrder(c.systemPrompt),
          text: ROUTING_TEXT,
        }),
      'gitbash-win: routing section',
    ),
  )

  // Detection status route for the settings card, behind the composition's
  // connection trust fence (same fence the official host routes use).
  ctx.inject(['webServer', 'connection'], (c) => {
    /** Answer an untrusted/unauthenticated request; true when it was rejected. */
    const rejected = async (req, res, peer) => {
      // DSH 0.4+ WebServer enforces `auth: 'required'` via webserver/authorize
      // and passes the authorized PeerScope as the 3rd handler argument.
      if (peer !== null && typeof peer === 'object') return false

      let rejection
      try {
        if (typeof c.connection?.admit === 'function') {
          const url = typeof req?.url === 'string' ? new URL(req.url, 'http://dsh.internal').href : undefined
          const verdict = await c.connection.admit({
            headers: req?.headers ?? {},
            method: req?.method,
            url,
            socket: req?.socket,
          })
          if (verdict !== null && typeof verdict === 'object' && verdict.peer !== undefined && verdict.peer !== null) {
            return false
          }
          rejection = verdict !== null && typeof verdict === 'object' ? verdict.rejection : undefined
        } else if (typeof c.connection?.requestRejection === 'function') {
          rejection = c.connection.requestRejection(req)
          if (rejection === undefined) return false
        } else {
          sendJson(res, 500, { error: 'authorization fence unavailable' })
          return true
        }
      } catch {
        // Fail closed: never serve detection data when the fence itself fails.
        sendJson(res, 500, { error: 'authorization fence unavailable' })
        return true
      }
      // Fail closed on an out-of-contract fence answer (valid HTTP status code
      // required): never echo an invalid status code onto the wire, and never
      // fall through to serving detection data.
      if (!Number.isInteger(rejection) || rejection < 100 || rejection > 599) {
        sendJson(res, 500, { error: 'authorization fence returned an invalid status' })
        return true
      }
      res.statusCode = rejection
      res.setHeader('cache-control', 'no-store')
      res.end()
      return true
    }

    c.effect(
      () =>
        c.webServer.register({
          kind: 'exact',
          path: STATUS_PATH,
          auth: 'required',
          handler: async (req, res, peer) => {
            if (await rejected(req, res, peer)) return
            if (req.method !== 'GET') {
              sendMethodNotAllowed(res, 'GET')
              return
            }
            try {
              sendJson(res, 200, await statusPayload(c, config))
            } catch (error) {
              sendJson(res, 500, { error: errorMessage(error) })
            }
          },
        }),
      `gitbash-win: GET ${STATUS_PATH}`,
    )
  })

  // The row is disabled outside Windows by cordis.patch.yml; a forced mount
  // (tests, a hand-written patch) still works with an explicit bashPath, so
  // warn once instead of failing.
  if (process.platform !== 'win32') {
    try {
      ctx.logger?.warn?.(
        `dsh-gitbash-win: this plugin targets Windows; running on ${process.platform}. ` +
          'Configure bashPath explicitly (the row is disabled by cordis.patch.yml on non-Windows hosts).',
      )
    } catch {
      /* logging must never break the mount */
    }
  }
}
