/**
 * Keep the declared DSH compatibility list and the CI version matrix in sync.
 *
 * `package.json`'s `dsh.compatibility.dshReleases` is the single source of
 * truth for both Linux and Windows smoke CI matrices via `scripts/dsh-matrix.mjs`.
 */
import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { CONFIG_FIELD_NAMES } from '../lib/schema.js'
import {
  checkCompatibilityDrift,
  compareSemver,
  hasBoundedToken,
  readDeclaredReleases,
  satisfiesRange,
} from '../scripts/dsh-matrix.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const { manifest, compatible: declared } = readDeclaredReleases(root)

function makeDriftFixture({ releases, readme }) {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-matrix-'))
  mkdirSync(join(dir, '.github', 'workflows'), { recursive: true })
  mkdirSync(join(dir, 'scripts'), { recursive: true })
  const fixtureManifest = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'))
  fixtureManifest.dsh.compatibility.dshReleases = releases
  writeFileSync(join(dir, 'package.json'), `${JSON.stringify(fixtureManifest, null, 2)}\n`)
  for (const workflow of ['linux-tests.yml', 'windows-smoke.yml']) {
    cpSync(
      join(root, '.github', 'workflows', workflow),
      join(dir, '.github', 'workflows', workflow),
    )
  }
  cpSync(join(root, 'scripts', 'dsh-matrix.mjs'), join(dir, 'scripts', 'dsh-matrix.mjs'))
  writeFileSync(join(dir, 'README.md'), readme ?? readFileSync(join(root, 'README.md'), 'utf8'))
  return dir
}

test('declared compatible releases include the verified DSH 0.4 release', () => {
  assert.deepEqual(
    [...declared].sort(),
    ['0.4.0-rc.2'],
    '0.4.0-rc.2 must be declared and exercised',
  )
})

test('the bundle patch declares every canonical config field', () => {
  const patch = readFileSync(join(root, 'cordis.patch.yml'), 'utf8')
  assert.equal(CONFIG_FIELD_NAMES.length, 9, 'the schema has nine fields')
  for (const field of CONFIG_FIELD_NAMES) {
    assert.match(patch, new RegExp(`^\\s+${field}:`, 'm'), `cordis.patch.yml must declare ${field}`)
  }
})

test('the three compatibility range declarations stay identical', () => {
  const expected = manifest.engines.dsh
  assert.equal(manifest.dsh.compatibility.dsh, expected, 'compatibility.dsh must match engines.dsh')
  assert.equal(manifest.peerDependencies['@deepseek-ai/dsh'], expected, 'peerDependencies must match engines.dsh')
  assert.match(expected, /^>=0\.4\.0-rc\.2 <0\.5\.0$/, 'unexpected range — update the checklist and this assertion together')
})

test('every declared compatible release satisfies the declared range', () => {
  const range = manifest.engines.dsh
  for (const version of declared) {
    assert.equal(
      satisfiesRange(version, range),
      true,
      `declared release ${version} must satisfy ${range}`,
    )
  }
  assert.equal(satisfiesRange('0.4.0', range), true)
  assert.equal(satisfiesRange('0.4.0-rc.1', range), false)
  assert.equal(satisfiesRange('0.3.9', range), false)
  assert.equal(satisfiesRange('0.5.0', range), false)
  assert.equal(satisfiesRange('0.4.0-rc.3', range), true)
  assert.equal(satisfiesRange('0.4.1-rc.1', range), false)
  assert.equal(satisfiesRange('0.5.0-rc.1', range), false)
  assert.equal(satisfiesRange('0.4.1-rc.1', '>=0.4.1-rc.1 <0.5.0'), true)
  assert.ok(compareSemver('0.4.0-rc.2', '0.4.0') < 0)
})

test('README matching requires bounded tokens, not partial version prefixes', () => {
  assert.equal(hasBoundedToken('DSH `0.4.0-rc.2`', '0.4.0'), false)
  assert.equal(hasBoundedToken('DSH `0.4.0`', '0.4.0'), true)
  assert.equal(hasBoundedToken('range `>=0.4.0-rc.2 <0.5.0`', '>=0.4.0-rc.2 <0.5.0'), true)
})

test('dshReleases metadata validation rejects unknown verdicts and bad semver', () => {
  for (const [releases, pattern] of [
    [{ '0.2.2-rc.1': 'compatable' }, /unknown verdict "compatable"/],
    [{ '01.2.3': 'compatible' }, /not valid semver/],
  ]) {
    const fixture = makeDriftFixture({ releases })
    try {
      assert.throws(() => readDeclaredReleases(fixture), pattern)
      assert.throws(() => checkCompatibilityDrift(fixture), pattern)
      const result = spawnSync(
        process.execPath,
        [join(fixture, 'scripts', 'dsh-matrix.mjs'), '--json'],
        { encoding: 'utf8' },
      )
      assert.equal(result.status, 1)
      assert.match(result.stderr, pattern)
      assert.equal(result.stdout, '')
    } finally {
      rmSync(fixture, { recursive: true, force: true })
    }
  }
})

test('README drift rejects a missing exact latest release even when an rc suffix exists', () => {
  const fixture = makeDriftFixture({ releases: { '0.4.0': 'compatible' } })
  try {
    const result = checkCompatibilityDrift(fixture)
    assert.ok(
      result.errors.some((err) =>
        err.includes('does not mention latest verified DSH release "0.4.0"'),
      ),
      `expected latest-release README error, got: ${result.errors.join('; ')}`,
    )
  } finally {
    rmSync(fixture, { recursive: true, force: true })
  }
})

test('CI matrices, README, and compatibility metadata have no drift', () => {
  const result = checkCompatibilityDrift(root)
  assert.deepEqual(result.errors, [], `unexpected compatibility drift: ${result.errors.join('; ')}`)
  assert.deepEqual(result.compatible, declared)
})
