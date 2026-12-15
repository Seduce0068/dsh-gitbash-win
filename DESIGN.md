# dsh-gitbash-win — 設計契約 (v0.1)

Windows 上の DSH (DeepSeek Harness `0.2.2-rc.3`) で、エージェントのコマンド実行シェルとして
**Git for Windows の bash** を選べるようにする DSH プラグイン。

- 対象ホスト: DSH `0.2.2-rc.3` (`>=0.2.2-rc.1 <0.3.0`)。Web / TUI / headless いずれのプロファイルでも可
- 対象 OS: Windows 10/11 (Git for Windows 必須)。非 Windows では行が `disabled` になり無効。
- 対象サーフェス: Web / headless / TUI。行は `win32` で有効ならどのプロファイルでも
  `bash` ツールを追加する。status route は `webServer` がある時だけ登録し、設定カードは
  Web client のみ（`test/host.test.mjs` の headless ケースで固定）。
- ライセンス: AGPL-3.0-or-later (`LICENSE`)。DSH パッケージの
  実行時解決に関する注意は README のライセンス節と `THIRD_PARTY_NOTICES.md` に記載。
  ビルドなしの素の ESM JavaScript
  (Node >= 24.9.0 = DSH `0.2.2-rc.x` の要件、実績 Node 24)。

## 0. 前提として判明した DSH の構造 (2026-11-10 調査)

1. エージェントのコマンド実行は `ctx.shell` (抽象 seam)。Windows では base バンドルが
   `dsh-pwsh-sandbox` を `ctx.shell` として mount し、各 agent preset (standard/ptc/cordis/minimal) が
   model-facing tool として `dsh-tool-pwsh` を mount する。POSIX では bash 系。
2. profile の patch 層では、既存行の **name は変更できない** (`name mismatch ... skipping` を実測)。
   `disabled` / `config` の上書き、`insert` はできる。
3. `ctx.shell` は単一サービス。差し替えには base 行の disable + 自前行 insert が必要だが、
   model-facing tool は *agent preset 側* にあり、preset の `plugins` 全リストを patch で
   丸ごと再宣言する必要がある (壊れやすい) 。→ **採らない**。
4. 一方 `ctx.isolate('shell')` で作った子コンテキストに自前の `ShellExecutor` を mount すると、
   **root の `ctx.shell` を汚さずに**私有 executor を持てる (実測: `LocalBashExecutor` を
   isolate 下に mount し `execute()` まで成功)。公式ツール `@deepseek-ai/dsh-tool-bash` は
   `ctx.shell` を読むだけなので、**同じ isolate ラベルに公式 tool-bash を mount すれば、
   公式ツール実装をそのまま私有 executor に接続できる** (コピー不要)。
5. `ctx.tools.register()` は non-agent scope から呼ぶと **global layer** に入り、
   全 agent から見える (per-agent の scoped 登録が同名なら shadow する)。
   → 公式 PowerShell ツール (`pwsh`, preset 側 scoped) と、こちらの `bash` (global) が
   共存でき、モデルは呼び分けられる。

## 1. アーキテクチャ (加算型・公式行は一切 disable しない)

```
profile
 └─ bundle: dsh-gitbash-win
     └─ insert row: id=gitbash-win, name=dsh-gitbash-win   (win32 のみ enabled)
          apply(ctx, config):
            ├─ const scope = ctx.isolate('shell')            // root ctx.shell は触らない
            ├─ scope.plugin(GitBashExecutor, config値)       // 私有 ctx.shell (isolate 内)
            │     └─ extends SandboxBashExecutor             // 公式 sandbox 意味論を継承
            │         ├─ direct (danger-full-access): bash.exe -c <command>
            │         ├─ confined: ctx.sandbox.confine([gitbash,-c,cmd]) → 公式 ACL 経路
            │         └─ confined で runner 不能: SANDBOX_UNAVAILABLE で fail-closed
            ├─ scope.plugin(公式 @deepseek-ai/dsh-tool-bash, {enableRunInBackground:true, promoteOnTimeout:true})
            │     └─ global tool "bash" (jobs/approval/render は公式と同一)
            ├─ ctx.inject(['systemPrompt']): routing 用 prompt section を追加
            └─ ctx.inject(['webServer','connection']): GET /dsh-gitbash-win/status
 └─ client half (package.json dsh.client):
      Settings → Plugins に "Git Bash" カード。configForms.get('gitbash-win') を編集し、
      status route で検出結果 (Git Bash パス候補) を表示。
```

- 公式 `pwsh` tool / `pwsh-sandbox` executor / preset 構成は **無変更**。
- アンインストール = 自パッケージ削除のみで完全復元 (base 行を触らない)。
- Windows 以外: bundle patch の `disabled: !!js process.platform !== 'win32'` で無効。

## 2. ファイル所有権 (write scope) — v0.1 開発時の分担（履歴）

| ファイル | 所有者 | 内容 |
|---|---|---|
| `package.json` | Lead | パッケージ定義・exports・dsh metadata・scripts |
| `lib/host-modules.js` | executor | ホスト側 DSH パッケージの解決 (下記 §5) |
| `lib/schema.js` | executor | Config schema factory (schemastery) |
| `lib/detect.js` | executor | Git Bash 探索・検証 (§4) |
| `lib/executor.js` | executor | `GitBashExecutor` クラス (§3) |
| `lib/index.js` | host | 行プラグイン: executor/tool mount, prompt, route (§6) |
| `cordis.patch.yml` | host | profile への insert 行 (§8) |
| `lib/client.js` | client | 設定カード (§7) |
| `locale/en.json`, `locale/ja.json` | client | カード文言 |
| `test/executor.test.mjs` 他 executor テスト | executor | §9 |
| `test/host.test.mjs`, `test/patch.test.mjs` | host | §9 |
| `test/client.test.mjs` | client | §9 |
| `test/e2e.sh` | lead (統合時) | Linux 実機 E2E (§9) |
| `README.md`, `docs/**` | verifier (後で) | ユーザー向け文書 |
| `LICENSE` | lead | AGPL-3.0-or-later（v0.1 時点は MIT） |

- この表は **v0.1 開発時点の分担記録（履歴）** であり、現在の変更権限を表すものではない。
- **他者のファイルを書き換えない**。インターフェース変更が必要なら Lead にメッセージ。
- 共有ファイル `package.json` は Lead のみ編集。

## 3. `lib/executor.js` — 私有 Git Bash executor

```js
// モジュール先頭で host module を解決 (静的 import は node:builtin 以外禁止)
const { SandboxBashExecutor } = await hostImport('@deepseek-ai/dsh-bash-sandbox')
const z = (await hostImport('@deepseek-ai/schemastery')).default
export const Config = makeConfig(z)          // lib/schema.js
export class GitBashExecutor extends SandboxBashExecutor {
  static Config = Config
  // static inject は親から継承 (['subprocess','sandbox','sandboxPolicy'])
  async execute(spec) { ... }               // 下記
  confine(command, policy, signal) { ... }  // 親の sandbox 経路用
  static decorateExecution(ex, sandbox) { ... } // result()/handle に sandbox facts を付与
}
export default GitBashExecutor
```

### 3.1 Config fields (`lib/schema.js`、すべて null 許容でない plain 値)

| field | 型 | default | 意味 |
|---|---|---|---|
| `cwd` | string | `''` | 実行 cwd 既定 (空 = セッション cwd) |
| `timeoutMs` | number | `120000` | 既定タイムアウト |
| `maxTimeoutMs` | number | `600000` | 上限 |
| `maxOutputBytes` | number | `64000` | 1 stream の保持上限 |
| `maxSpillBytes` | number | `67108864` | spill 上限 |
| `graceMs` | number | `3000` | kill grace |
| `bashPath` | string | `''` | Git Bash の明示パス。空 = 自動検出 |
| `initScript` | string | `''` | `BASH_ENV` に渡す初期化スクリプト (`~` 展開) |
| `sandboxFallback` | `'fail' \| 'unconfined'` | `'fail'` | 制限モードで ACL sandbox が使えない場合の挙動。既定は fail-closed |

- 行 Config と executor Config は同一 schema。executor は `scope.plugin(GitBashExecutor, values)` で
  plain 値を渡し、loader が ref 化する。base 実装は `this.config.<field>.get()` で読む。
- **`sandboxFallback` 以外の全フィールドを `.volatile()` にする** (公式 shell executor と
  同じ): Host の settings document は volatile schema にだけフォームを提供し、それが
  Web 設定カードの表示条件。保存は行を再読込せず ref を in-place 更新する。mounted
  executor は `lib/index.js` が `shell.liveConfigReader = () => plainConfig(config)` を
  設定して実行のたびに最新値を読む (base の spawn 機構には mount 時の plain snapshot を
  渡す)。
- **`sandboxFallback` は非 volatile**: 公式 bash ツールが mount 時に広告する sandbox
  mode を変えるため、in-place 更新では「広告される sandbox mode」と実行経路が乖離する。
  変更は**行の再読込**（HMR 有効な Web プロファイルでは設定変更で行が再構築される）または
  **ホスト再起動**で反映する。カードは変更不可の値として表示するのみで、保存対象外。
- `package.json` の `dsh.compatibility.dshReleases` は**宣言的メタデータ**であり、
  実行時の互換性強制は DSH 本体の `engines.dsh` と §5 のホストバージョン一致チェックが
  担う（このメタデータの変更だけではランタイム動作は変わらない）。

### 3.2 実行経路 (`execute(spec)` を override)

```
bashPath = requireBashPath() // 検出失敗は明確な Error (pwsh/cmd へは絶対に fallback しない)
mode = spec.sandboxPolicy?.mode // unconfined fallback では resolve() が policy を注入しない
argv = [bashPath, '-c', spec.command]

if sandboxFallback === 'unconfined':
    warn once; return decorate(await executeArgv(withInitScript(spec), argv),
        {denied:false, enforcement:'unconfined'}) // 守られていないので mode を広告しない
if mode === undefined || mode === 'danger-full-access':
    return decorate(await executeArgv(withInitScript(spec), argv), {mode: mode ?? 'danger-full-access', denied:false})
// default: 公式と同じ confining 経路。親 SandboxBashExecutor.execute が confine() を呼ぶ
return super.execute(withInitScript(spec))
```

- `gitBashRoute(spec)` を独立関数/メソッドに切り出し、**単体テスト可能**にする。
- `resolve()`: `sandboxFallback === 'unconfined'` のときは `ctx.sandboxPolicy` を spec に
  注入しない。公式ツールは `spec.sandboxPolicy.mode` を見て sandbox facts を描画するため、
  mode が残ると実際には守られていないのに「守られている」と表示される (F002)。
  実行経路は `execute()` が設定から直接判定する。
- `withInitScript(spec)`: `initScript` 設定時 `dshEnv.BASH_ENV = expandHome(initScript)` を merge。
- `get sandboxMode()`: `sandboxFallback === 'fail'` のときだけ `ctx.sandboxPolicy.defaultMode` を返す。
  `'unconfined'` のときは `undefined` を返す = 公式ツールは escalation fields を広告せず、
  sandbox facts も付けない (誤解を招く「守られている」表示をしない)。
- `confine(command, policy, signal)`:
  `return this.ctx.sandbox.confine([this.requireBashPath(), '-c', command], policy, signal)`
  (親 `SandboxBashExecutor` の confine は裸 `bash` を hard-code しているので必ず上書き)
- `super.execute()` の confined 経路が投げる `SandboxUnavailableError` は握りつぶさない
  (fail-closed)。エラー詳細には既知の非互換と「この拒否を報告する」ことだけを伝える。
  `pwsh` への切替・`danger-full-access`・`sandboxFallback` の提案はモデル入力から
  除去する（ROUTING_TEXT の「Never work around a sandbox or policy denial」と整合）。
  運用面の回避策は README / インストール手順など**ユーザー向け文書**に残す。
- env: base の `ENV_OVERRIDES` (NO_COLOR/TERM=dumb/PAGER) は親 `spawnSpec` が適用する。
  独自 env を足す場合は `spec.env`/`spec.dshEnv` に merge する (credential scrub は subprocess 側)。
- **`spawn(cmd, {shell:true})` は使わない**。command は argv 1 要素として渡す。
- cwd は `resolve()` (親) が `config.cwd` で埋める。Windows パスのまま spawn する。

### 3.3 検出失敗時のエラー文 (fail-closed, 具体例)

```
dsh-gitbash-win: Git for Windows の bash.exe が見つからないためコマンドを実行できません。
Git for Windows をインストールするか、Settings → Plugins → Git Bash で bashPath を設定してください。
(代替シェルへの自動 fallback は行いません)
```

## 4. `lib/detect.js` — Git Bash 検出・検証

```js
export function expandHomePath(value, homedir = os.homedir())   // ~, ~/, 引用符 strip
export function candidateBashPaths({ platform, env }) -> string[]  // 重複除去・優先順
export function isWslAlias(path, env) -> boolean                    // System32 / WindowsApps
export async function probeBash(path, { timeoutMs = 4000 } = {}) -> {ok, system, version, error}
export async function resolveGitBash({ configured, platform = process.platform, env = process.env,
    probe = probeBash, cache = true } = {}) -> {
      ok: boolean, path: string|null, source: 'configured'|'known-dir'|'path'|'git-sibling'|'registry',
      candidates: [{ path, ok, source, reason? }],
      report: string   // 1 行サマリ (ログ用) / 複数行詳細も可
    }
```

- 探索順 (win32):
  1. `configured` (空でなければ最優先。ただし WSL alias は拒否)
  2. 既知ディレクトリ: `%ProgramFiles%\Git\bin\bash.exe`,
     `%ProgramFiles(x86)%\Git\bin\bash.exe`, `%ProgramW6432%\Git\bin\bash.exe`,
     `%LOCALAPPDATA%\Programs\Git\bin\bash.exe`
  3. PATH (`;` 区切り) 上の `bash.exe`。`%SystemRoot%\System32` 配下は除外
  4. PATH 上の `git.exe` の兄弟 `..\bin\bash.exe`
  5. レジストリ `HKCU\SOFTWARE\GitForWindows` / `HKLM\SOFTWARE\GitForWindows`
     （および `WOW6432Node`）の `InstallPath`（`reg.exe query` で取得、失敗は無視）。
     出力は日本語 OEM コードページ (CP932) としてデコードし、`REG_EXPAND_SZ` の
     `%VAR%` を環境変数で展開してから候補パスを生成する。
     `Path` 表記の環境変数も `PATH` と同等に扱う。
- 検証: ファイル存在 + WSL alias 除外 + `bash -c "uname -s && bash --version"` の
  stdout 先頭行が `/^(MINGW|MSYS|CYGWIN)/i` に一致 (timeout 4s、`execFile` shell:false)。
  **自動検出は `^MINGW` の Git for Windows のみ採用**する。MSYS2/Cygwin の bash は
  bash 互換だが別ツールチェーンなので自動では選ばず、明示 `bashPath` のときだけ使う
  （明示パスは uname 不一致でも使い、`warning: string|null` を返す）
  (ユーザーの明示指定を勝手に捨てない。ただし WSL alias だけは拒否)。
- 非 win32: `configured` が空なら `ok:false` (「Windows 専用プラグインです」)。明示パスは
  存在確認のみで採用 (Linux でのテスト用)。
- 明示 `bashPath` が**存在しない**場合はその候補を「利用不可」として記録し、自動検出へ
  進む (タイポすると別の Git インストールが選ばれ得る)。存在するが実行できない場合は
  fail-closed で、別の bash を代用しない。
- 同一 (platform, configured, PATH, env) の結果はメモ化 (プロセス内)。status route と executor が
  同じ関数を共有する。
- Git for Windows 以外 (WSL bash, MSYS2/Cygwin bash) を **自動選択しない**。WSL は特に明示拒否。
  MSYS2/Cygwin は明示 `bashPath` のときのみ使用可 (自己責任)。

## 5. `lib/host-modules.js` — ホスト DSH パッケージの解決

out-of-tree プラグインは `@deepseek-ai/dsh-*` を bare import できない (profile の node_modules に
無い)。実測で `createRequire(<dsh>/lib/bin.js)` からすべて解決できた。

```js
export function hostResolve(specifier) -> string  // 絶対パス
export async function hostImport(specifier) -> module  // キャッシュ付き動的 import
```

- 解決候補 (順):
  1. `createRequire(import.meta.url).resolve(specifier)` (開発時: 自前 node_modules/symlink)
  2. `createRequire(process.argv[1]).resolve(specifier)` (dsh CLI から起動された場合)
  3. `createRequire(join(dirname(process.execPath), '../lib/node_modules/@deepseek-ai/dsh/lib/bin.js'))`
     など既知のグローバル install パスを数個試す (Windows: `%APPDATA%\npm\node_modules\...`)
- 失敗時は「DSH 本体が見つからない」と明示して throw (無言 fallback 禁止)。
- **ホストバージョン一致チェック**: `@deepseek-ai/dsh-*` を解決・import するとき、その
  パッケージの実バージョンが実行中の DSH 本体（`@deepseek-ai/dsh`）と一致しなければ、
  ロード時に `DSH_HOST_MODULE_VERSION_MISMATCH` の明確なエラーで失敗する（`engines.dsh` の
  範囲内でも、別ビルドのコピーはクラス同一性が壊れるため既定で拒否）。`cordis` /
  `schemastery` も検査対象とし、期待版は DSH 依存ツリーから読む。実行中 DSH のバージョンを特定できない場合も fail-closed で失敗する。オペレーターが内容を理解して明示的に許可
  する場合のみ `DSH_GITBASH_ALLOW_HOST_VERSION_MISMATCH=1` で上書きできる（信頼済み
  環境変数、通常は設定しない）。
- オブジェクトは `Object.freeze` せず、実測した解決結果を `console.warn` しない (静かに)。
- テスト: `hostResolve('@deepseek-ai/dsh-tool-bash')` が実在ファイルを返す、存在しない名前で
  明確に throw する、バージョン不一致が明確に失敗する（env var で許可できる）、を検証。

## 6. `lib/index.js` — 行プラグイン (host half)

```js
import { GitBashExecutor, Config } from './executor.js'
import { hostImport } from './host-modules.js'
const toolBash = await hostImport('@deepseek-ai/dsh-tool-bash')   // {apply,inject,Config,name}

export const name = 'gitbash-win'
export const inject = []          // 即時 apply。子 plugin 側の inject が待つ
export { Config }
export function apply(ctx, config) {
  const values = plainConfig(config)  // plain 値へ (lib/index.js の例外も参照)
  const scope = ctx.isolate('shell')
  scope.plugin(GitBashExecutor, values)
  attachLiveConfig(scope, config)     // volatile 設定の live view
  scope.plugin(toolBash, { enableRunInBackground: true, promoteOnTimeout: true })
  ctx.inject(['systemPrompt'], (c) => c.effect(() => c.systemPrompt.section({
      name: 'gitbash-win:routing', order: routingSectionOrder(c.systemPrompt),
      text: ROUTING_TEXT }), 'gitbash-win: routing section'))
  ctx.inject(['webServer', 'connection'], (c) => { /* §6.1 route */ })
  ctx.effect(() => () => { /* fibers auto-dispose; 明示 dispose 不要ならこの effect は省略 */ })
}
```

- `apply` は同期。top-level await で tool-bash module を取得しておく。
- child plugin の mount は `scope.plugin(...)`。root `ctx.shell` には触らない。
- 多重 mount 防止: cordis の二重 load は plugin-manager が防ぐ。同一 fiber 内の再入はガードで防止する（実装参照）。
- boot 時ログ (任意): platform 非対応/未検出なら `ctx.logger.warn(...)` を 1 回だけ。
  ただし検出 spawn は boot では行わず、初回実行/status 取得時に行う (起動を遅らせない)。

### 6.1 status route (`GET /dsh-gitbash-win/status`)

- `ctx.webServer.register({ kind:'exact', path:'/dsh-gitbash-win/status', handler })` を
  `c.effect(() => ...)` で登録し、dispose で解除。
- 認可フェンス: 公式 `dsh-host-open-in-app` と同じ `connection.requestRejection(req)` を使い、
  拒否時はその status で終了 (未認証に情報を出さない)。
- レスポンス (JSON, `cache-control: no-store`):

```json
{
  "plugin": "dsh-gitbash-win",
  "platform": "win32",
  "supported": true,
  "bashPath": {
    "configured": "C:/Program Files/Git/bin/bash.exe",
    "resolved": "C:/Program Files/Git/bin/bash.exe",
    "ok": true,
    "source": "known-dir",
    "candidates": [{ "path": "...", "ok": true, "reason": null }]
  },
  "sandbox": { "available": true, "defaultMode": "workspace-write", "fallback": "fail" },
  "tool": { "name": "bash", "global": true }
}
```

- `sandbox.available` = `ctx.get('sandbox') !== undefined`、`defaultMode` = `ctx.get('sandboxPolicy')?.defaultMode ?? null`。
- 例外は 500 JSON で `{error: message}`。パスは JSON なので `\` エスケープは JSON.stringify 任せ。

## 7. `lib/client.js` — 設定カード (browser half)

- package.json: `"dsh": { "client": { "inject": [
  "@deepseek-ai/dsh-client-locale",
  "@deepseek-ai/dsh-client-ui-slots",
  "@deepseek-ai/dsh-client-ui-settings" ], "platform": "web" } }`
- 素の classic script 形式 (`window.__ModuleLoader__.load({ id:'dsh-gitbash-win', factory(require){...} })`)。
  末尾で `exports.apply` / `exports.inject = ['slots','configForms','locale']` を公開。
- `ctx.configForms.whileServed(['gitbash-win'], (served) => ctx.slots.inject('plugins.item', () =>
  ctx.slots.register({ name:'plugins.item', id:'gitbash-win', order:50,
    label:() => t('title'), locale: NS,
    inject: () => ({ hooks: { configForm: form }, configForm: form, form, api }) }, Card)))`
- `form = ctx.configForms.get('gitbash-win')`。カードは `props.useConfigForm(selector)` で
  reactive な snapshot を受け取り、`props.configForm`（または `props.form`）で `mutate` する。
- カード表示 (`props.view === 'summary'` では説明文のみ):
  - **検出状態**: mount 時に `fetch('dsh-gitbash-win/status' or '/dsh-gitbash-win/status')`
    → resolved path / source / candidates / sandbox.defaultMode を表示。失敗時は理由表示。
    「再検出」ボタンで再取得。
  - **bashPath** (text): 空 = 自動検出。placeholder に解決済みパスを表示。
  - **initScript** (text): `BASH_ENV` 初期化スクリプト。
  - DOM id は `useId()` 由来のインスタンススコープ（`:rN:-<field>`）で、同一ページに
    複数カードがあっても衝突しない。安定セレクタは
    `[data-plugin="dsh-gitbash-win"] [data-field="..."]` / `[data-action="..."]` を使う。
    `#gitbash-win-*` への依存は BREAKING。移行期は `data-legacy-id="gitbash-win-<name>"`
    を付与し、`#gitbash-win-<name>` → `[data-legacy-id="gitbash-win-<name>"]` →
    `[data-field="<name>"]` / `[data-action="<name>"]` の順で段階移行する。
  - WSL / Store の bash エイリアスは保存前に検証し、フィールド直下の `role="alert"` と
    既存の `hasErrors` ゲートで Save を無効化する。ホスト側の fail-closed 判定は維持。
  - **timeoutMs / maxOutputBytes** (number): 行 Config の値を編集。
  - Save / Reset: `form.getSnapshot()` の `value` と draft を比較し、変更フィールドのみ
    `form.set(field, value)` / 未変更は `form.unset(field)` (ユーザー上書き解除) を
    `form.mutate([...])` で 1 回にまとめる (`expectedRevision = snapshot.revision`)。
    `writable === false` のときは編集不可表示。`status !== 'ready'` のときは loading 表示。
  - **sandboxFallback はカードで編集できない** (安全設定)。現在値は status route 経由で
    変更不可の値として表示し、変更は cordis.patch.yml のみ・反映は**行の再読込**または
  **ホスト再起動** (docs で明記)。
- UI は React (`require('react')` の `createElement`/hooks) で自前の簡潔なフォーム。
  `SettingsForm` 等の primitives への依存はしない (バージョン差に強い)。
  inline style は最小限 (font/余白)。クラス名は公式カードと衝突しない `gitbash-win-*`。
- 文言は `ctx.locale.register(NS, { en, ja })` + `ctx.locale.bind(NS)`。ja を主、en も用意。
- 文字列は locale/*.json に置き、client.js からは `require` せず JS オブジェクトとして
  locale ファイルを **import しない** (classic script なので埋め込み)。→ locale/*.json は
  docs/将来用の正本とし、client.js 内の辞書と同期させること (テストでキー一致確認)。

## 8. `cordis.patch.yml`

```yaml
# dsh-gitbash-win bundle patch: add the Git Bash row on Windows only.
# The official PowerShell executor and every official tool stay untouched.
- insert:
    - id: gitbash-win
      name: dsh-gitbash-win
      disabled: !!js process.platform !== 'win32'
      config:
        bashPath: ''
        initScript: ''
        sandboxFallback: fail
        timeoutMs: 120000
        maxOutputBytes: 64000
        # All nine schema fields are listed explicitly (schema.js: CONFIG_FIELD_DEFAULTS).
        cwd: ''
        maxTimeoutMs: 600000
        maxSpillBytes: 67108864
        graceMs: 3000
```

- 行 id = configForms key = `gitbash-win`。
- 既存行の disable / name 変更はしない。`insert` のみ。

## 9. テスト方針 (この環境 = Linux で検証可能な範囲)

共通: `node --test test/*.test.mjs`。Node 24 / 実行は workspace-write sandbox 内。

### 9.1 executor (`test/executor.test.mjs`, `test/detect.test.mjs`, `test/live-config.test.mjs`,
`test/config-parity.test.mjs`)
- detect: 候補生成順、WSL alias 除外、`uname` probe の MINGW/MSYS 判定、configured 優先、
  非 win32 + 空 configured の明確なエラー。fs/probe は注入してスタブ。
- executor: **cordis を実 mount した実機テスト** (この環境で実行可能):
  ```
  new Context(); root.plugin(subprocess-local); isolated = root.isolate('shell');
  isolated.plugin(GitBashExecutor, { bashPath:'/bin/bash', ... });
  await isolated.get('shell').execute(resolve({command:'echo hi'})) → stdout 'hi\n', exit 0
  ```
  - danger-full-access 相当 (sandboxPolicy undefined) で実 spawn
  - `sandboxFallback:'unconfined'` のとき spec に sandboxPolicy が残らず、
    fact は `{denied:false, enforcement:'unconfined'}` のみ (mode を広告しない)
  - `sandboxFallback:'fail'` で Git Bash 経路が sandbox.confine を呼ぶこと (スタブで確認)
  - initScript が `BASH_ENV` として dshEnv に merge されること
  - bashPath 未解決時のエラーが明確 (fallback しない)
- live-config: `liveConfigReader` が設置され、volatile ref の in-place 更新を次のコマンドが
  観測することを検証。`sandboxFallback` は schema 上 non-volatile（保存では行が再読込
  されない限り反映されない）であることを executor テストの schema assertion で固定。
- 設定パリティ: `executor.resolve()` / `spawnSpec()` の既定値と投影が公式
  `LocalBashExecutor` と一致すること、schema/default の placeholder が一致することを検証。
- Windows 実機はないため、win32 固有値は `platform:'win32'`/env 注入の純関数テストで担保。

### 9.2 host (`test/host.test.mjs`, `test/patch.test.mjs`)
- patch: YAML パース、row id/name/disabled 式/config field 名が schema と一致。
- host: 公式 tool-bash の実 mount。`dsh-tools`/`dsh-system-prompt`/`dsh-shell-env`/
  `dsh-working-directory`/`dsh-subprocess-local` を root Context に mount し、
  root を sandbox として `lib/index.js` の apply を呼ぶ。`bash` tool が
  `ctx.tools.schemas()` に現れること、`ctx.shell` (root) が未登録のままであること。
  route は `webServer.register` をスタブした sandbox で登録内容を検証。
  ※ 実 DSH サービス mount が重すぎる場合は、apply が使う API を fake ctx で検証する
  単体テストに切り替え、E2E (§9.4) で実結合を担保する。
- Linux 上では platform 分岐が無効にならないため、apply テストは config を直接渡す。

### 9.3 client (`test/client.test.mjs`)
- `globalThis.window.__ModuleLoader__` を stub し client.js を `module`/`require` シムで評価。
- `exports.inject` / `exports.apply` の存在、apply が fake ctx (slots/configForms/locale/effect)
  で slot 登録を行うこと、locale 辞書 (en/ja) が locale/*.json とキー一致すること。
- fetch はグローバル stub (status route の JSON を返す)。

### 9.4 E2E (Lead が統合時に作成): `test/e2e.sh`
- temp `DSH_HOME` に web profile を初期化し、`package.json` に
  `"dsh-gitbash-win": "file:<abs path>"` + bundles 追記、`node_modules/dsh-gitbash-win` symlink。
- profile `cordis.patch.yml` で Linux テスト用に
  `- id: gitbash-win` `disabled: false` `config: { bashPath: '/bin/bash', sandboxFallback: unconfined }`。
- `DSH_PERMISSION_MODE=danger-full-access` で `dsh --profile e2e --dump-config` →
  行が有効・schema dump 成功を確認。
- `dsh --profile e2e --port <空きport>` を background 起動 → `GET /dsh-gitbash-win/status` が
  JSON 200 を返し、`bashPath.resolved == '/bin/bash'` を確認。停止。
- executor の実 spawn は 9.1 が担う。

## 10. 安全要件 (must)

1. **fail-closed 既定**: 制限モードで sandbox が使えなければコマンドを実行しない。
   `unconfined` はユーザーの明示設定のみ。warn を 1 回出す。
2. **代替シェルへの無断 fallback 禁止**: Git Bash 不在時に pwsh/cmd/WSL で代行しない。
3. `sandbox_permissions` の escalation は公式ツールの承認経路に委ねる (独自バイパス禁止)。
4. パス検証: WSL alias (`System32\bash.exe`, WindowsApps) を拒否。`spawn(shell:true)` 禁止。
5. credential/秘密をログ・route レスポンスに出さない。`env` 全体を返さない。
6. ルート/管理者権限の取得・サービス変更・レジストリ書き込みはしない
   (レジストリは `reg query` の読み取りのみ)。
7. 既存 base 行の disable/name 変更をしない (アンインストールで完全復元)。
8. 設定カードは自分の行 Config のみ書く。プロファイルの他行やグローバル設定を書き換えない。
9. 非 Windows では行が disabled。テスト時のみ patch で有効化する。

## 11. 既知の制約 / ドキュメントに書くこと

- 公式 Windows ACL sandbox (restricted token) と MSYS/Git Bash の組み合わせは
  **実測で非互換** (2026-11-10, windows-latest / Git 2.56.0.windows.4:
  run により Git Bash が `0xC0000142` STATUS_DLL_INIT_FAILED で終了、または ACL
  backend が使用不可。いずれもコマンド未実行)。executor はこの既知の
  クラッシュコードを `SANDBOX_UNAVAILABLE` に変換する (fail-closed)。
  モデル向けのエラーは拒否の報告のみを促し、`pwsh` / `danger-full-access` /
  `sandboxFallback: unconfined` による回避策は提案しない (§3.2)。
  運用上の選択肢はユーザー向け文書に記載する。
- 前景の confined 呼び出しは `SANDBOX_UNAVAILABLE` として返る。バックグラウンド /
  プロモートされたジョブでは既知の restricted-token 起動クラッシュ (`0xC0000142`) を
  `runnerFailed` として扱い、ジョブに runner 失敗の通知を出す (例外としては表面化しない)。
  いずれもコマンドは実行されない。
- `pwsh` tool は preset 側に残るため、モデルは bash と pwsh を呼び分けられる。
  既定の routing prompt で bash 優先を案内する。PowerShell ツールの非表示化は v0.2 以降。
- sidebar の対話 terminal (`dsh-terminal-bash` 等) は別系統。v0.1 では変更しない。
- `run_code` (PTC) の `tools.bash` も global tool として見える (PTC executor は global tool を
  SDK に載せる)。presets のツール面には影響しない。
- Git for Windows は `core.autocrlf` 等の設定差がある。v0.1 では環境を改変しない。
- WSL / Cygwin / MSYS2 は自動選択しない (明示 bashPath なら動作可、自己責任)。
- 自動検出が採用するのは Git for Windows (uname `MINGW`) のみ。

## 12. 検証 (Windows 実機での確認チェックリスト — docs/install-windows.md と docs/verification.md に載せる)

1. `dsh plugin --profile web add <path|npm>` → プロファイル再起動。
2. Settings → Plugins → "Git Bash" カード: status が `resolved: C:/Program Files/Git/bin/bash.exe`。
3. 新規セッションで `/bin/bash --version`、`echo $BASH_VERSION`、`uname -s` が MINGW64_NT-*。
4. ツール一覧に `bash` と `pwsh` が共存。`bash` で POSIX コマンドが通る。
5. danger-full-access で書込み、workspace-write で sandbox 挙動を確認
   (成功 or `SANDBOX_UNAVAILABLE` の明示エラー)。`code`/`uname` の文字化け有無。
6. アンインストール → 公式 PowerShell 挙動に戻る。

## 13. ログ・エラー文と言語の方針

- **モデル/ユーザー向けの文**（ツール結果のエラー、`SANDBOX_UNAVAILABLE` の案内、
  起動時警告など）はパッケージ名接頭辞 **`dsh-gitbash-win:`** を付ける。
  例: `lib/index.js` の非 Windows 起動警告、`GITBASH_UNAVAILABLE_MESSAGE`、
  `SANDBOX_UNAVAILABLE_HINT`。
- **内部ログ行**（executor の one-shot 警告など）は行 ID 接頭辞 **`gitbash-win:`** を付ける。
  例: `sandboxFallback: unconfined` の警告、設定 `bashPath` の uname 不一致警告。
  なお executor の引数/設定検証エラー（内部向けの防御的メッセージ）も現状
  `gitbash-win:` 接頭辞で throw する。モデルに返る実行時エラーの主要経路
  （検出失敗・`SANDBOX_UNAVAILABLE`）は前者（`dsh-gitbash-win:`）である。
- **言語**: ユーザー向け文書（README / docs）は日本語を主とする。モデル/ユーザー向けの
  エラー・ヒント文も日本語で、`SANDBOX_UNAVAILABLE` / `bashPath` / `MINGW` などの技術
  識別子は英語のまま残す。内部ログ行（executor の one-shot 警告など）は現状英語で
  よい（例: `sandboxFallback: unconfined` の警告）。カードの文言は locale 辞書
  （`locale/*.json` と `lib/client.js` の埋め込み辞書、en/ja）で管理する。
- **systemPrompt の routing セクション**（`ROUTING_TEXT`）は**英語固定**で locale
  辞書の対象外。モデルの表示言語によらず同じ文言を挿入する。これは拒否回避禁止の
  指示が翻訳で曖昧にならないようにするためであり、en/ja 切替はカード側のみ行う。
- 例外を追加するときも接頭辞・言語を守り、モデル向け文に秘密情報やローカル環境固有の
  値を含めない（credential 除去は subprocess seam の責務）。

## 14. v0.2 拡張案（未実装・設計のみ）

以下は v0.1 では**未実装**。実装する場合も「加算型・公式行を disable しない」原則は維持する。

- **WSL / cmd / Nushell の選択**: 各シェル用の executor を v0.1 と同じパターン
  （isolated scope + 公式ツールの再利用、シェルごとの argv builder）で追加し、モデル向け
  グローバルツールは preset 非依存で mount する。`SandboxBashExecutor` 相当の親実装が
  ないシェルは専用 executor を用意する。
- **`pwsh` ツールの非表示化**: preset のツール面を書き換えるのではなく、routing prompt
  と設定で「見せない」運用を追加する（既存行の disable/rename はしない）。
- **失敗時の扱い**: v0.1 と同じ fail-closed。検出不能・sandbox 不能時に別シェルへ黙って
  fallback しない。選択が曖昧な場合はエラーで明示する。
- **sandbox 互換性**: 各シェルと Windows ACL の組み合わせは実測してから既定を決める。
  実測前は制限モードで実行しない（fail-closed）。
