/**
 * Keep the declared DSH compatibility list and the CI version matrix in sync.
 *
 * `package.json`'s `dsh.compatibility.dshReleases` is the single source of
 * truth for both Linux and Windows smoke CI matrices via `scripts/dsh-matrix.mjs`.
 */
import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { CONFIG_FIELD_NAMES } from '../lib/schema.js'
import {
  checkCompatibilityDrift,
  compareSemver,
  readDeclaredReleases,
  satisfiesRange,
} from '../scripts/dsh-matrix.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const { manifest, compatible: declared } = readDeclaredReleases(root)

test('at least the three rc releases are declared compatible', () => {
  assert.deepEqual(
    [...declared].sort(),
    ['0.2.2-rc.1', '0.2.2-rc.2', '0.2.2-rc.3'],
    'rc.1 / rc.2 / rc.3 must all be declared and exercised',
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
  assert.match(expected, /^>=0\.2\.2-rc\.1 <0\.3\.0$/, 'unexpected range — update the checklist and this assertion together')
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
  assert.equal(satisfiesRange('0.2.2', range), true)
  assert.equal(satisfiesRange('0.2.1', range), false)
  assert.equal(satisfiesRange('0.3.0', range), false)
  assert.ok(compareSemver('0.2.2-rc.3', '0.2.2') < 0)
})

test('CI matrices, README, and compatibility metadata have no drift', () => {
  const result = checkCompatibilityDrift(root)
  assert.deepEqual(result.errors, [], `unexpected compatibility drift: ${result.errors.join('; ')}`)
  assert.deepEqual(result.compatible, declared)
})
