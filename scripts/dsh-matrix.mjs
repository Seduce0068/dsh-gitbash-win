#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Single source of truth helper for DSH compatibility declarations and CI smoke
 * matrices. Reads `package.json`'s `dsh.compatibility.dshReleases` to emit the
 * GitHub Actions matrix JSON and verifies that workflows, ranges, and README
 * stay in sync.
 */
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const SEMVER_NUM = '(0|[1-9]\\d*)'
const SEMVER_PRE_ID = '(0|[1-9]\\d*|\\d*[A-Za-z-][0-9A-Za-z-]*)'
const SEMVER_PATTERN = `${SEMVER_NUM}\\.${SEMVER_NUM}\\.${SEMVER_NUM}(?:-(${SEMVER_PRE_ID}(?:\\.${SEMVER_PRE_ID})*))?`
const SEMVER_RE = new RegExp(`^${SEMVER_PATTERN}$`)
const COMPARATOR_RE = new RegExp(`^(>=|<=|>|<|=)?\\s*(${SEMVER_PATTERN})$`)
const ALLOWED_VERDICTS = new Set(['compatible'])

export function parseSemver(version) {
  const match = SEMVER_RE.exec(String(version).trim())
  if (!match) return null
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease: match[4]
      ? match[4].split('.').map((part) => (/^\d+$/.test(part) ? Number(part) : part))
      : [],
  }
}

export function compareSemver(a, b) {
  const pa = typeof a === 'string' ? parseSemver(a) : a
  const pb = typeof b === 'string' ? parseSemver(b) : b
  if (!pa || !pb) {
    throw new Error(`Invalid semver comparison: ${String(a)} vs ${String(b)}`)
  }
  for (const key of ['major', 'minor', 'patch']) {
    if (pa[key] !== pb[key]) return pa[key] - pb[key]
  }
  const aPre = pa.prerelease
  const bPre = pb.prerelease
  if (aPre.length === 0 && bPre.length === 0) return 0
  if (aPre.length === 0) return 1
  if (bPre.length === 0) return -1
  const len = Math.max(aPre.length, bPre.length)
  for (let i = 0; i < len; i += 1) {
    if (i >= aPre.length) return -1
    if (i >= bPre.length) return 1
    const ai = aPre[i]
    const bi = bPre[i]
    if (ai === bi) continue
    const aNum = typeof ai === 'number'
    const bNum = typeof bi === 'number'
    if (aNum && bNum) return ai - bi
    if (aNum) return -1
    if (bNum) return 1
    return ai < bi ? -1 : 1
  }
  return 0
}

export function satisfiesRange(version, range) {
  const parsed = parseSemver(version)
  if (!parsed) return false
  const tokens = String(range).trim().split(/\s+/).filter(Boolean)
  if (tokens.length === 0) return false
  let prereleaseOptIn = false
  for (const token of tokens) {
    const match = COMPARATOR_RE.exec(token)
    if (!match) {
      throw new Error(`Unsupported semver range comparator: ${token}`)
    }
    const op = match[1] || '='
    const target = parseSemver(match[2])
    if (
      parsed.prerelease.length > 0 &&
      target.prerelease.length > 0 &&
      parsed.major === target.major &&
      parsed.minor === target.minor &&
      parsed.patch === target.patch
    ) {
      prereleaseOptIn = true
    }
    const cmp = compareSemver(parsed, target)
    if (op === '>=' && cmp < 0) return false
    if (op === '<=' && cmp > 0) return false
    if (op === '>' && cmp <= 0) return false
    if (op === '<' && cmp >= 0) return false
    if (op === '=' && cmp !== 0) return false
  }
  if (parsed.prerelease.length > 0 && !prereleaseOptIn) return false
  return true
}

export function readDeclaredReleases(root) {
  const manifest = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'))
  const releases = manifest?.dsh?.compatibility?.dshReleases
  if (!releases || typeof releases !== 'object' || Array.isArray(releases)) {
    throw new Error('package.json is missing dsh.compatibility.dshReleases')
  }
  const compatible = []
  for (const [version, verdict] of Object.entries(releases)) {
    if (!parseSemver(version)) {
      throw new Error(`dshReleases entry "${version}" is not valid semver`)
    }
    if (typeof verdict !== 'string' || !ALLOWED_VERDICTS.has(verdict)) {
      throw new Error(
        `dshReleases entry "${version}" has unknown verdict "${String(verdict)}" ` +
          `(allowed: ${[...ALLOWED_VERDICTS].join(', ')})`,
      )
    }
    if (verdict === 'compatible') compatible.push(version)
  }
  if (compatible.length === 0) {
    throw new Error('package.json dsh.compatibility.dshReleases has no compatible entries')
  }
  return { manifest, compatible }
}

export function hasBoundedToken(text, token) {
  const escaped = String(token).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  return new RegExp(`(?<![0-9A-Za-z.-])${escaped}(?![0-9A-Za-z.-])`).test(String(text))
}

export function checkCompatibilityDrift(root) {
  const errors = []
  const { manifest, compatible } = readDeclaredReleases(root)

  const enginesRange = manifest?.engines?.dsh
  const compatRange = manifest?.dsh?.compatibility?.dsh
  const peerRange = manifest?.peerDependencies?.['@deepseek-ai/dsh']

  if (!enginesRange) {
    errors.push('package.json is missing engines.dsh')
  }
  if (compatRange !== enginesRange) {
    errors.push(`dsh.compatibility.dsh (${compatRange}) does not match engines.dsh (${enginesRange})`)
  }
  if (peerRange !== enginesRange) {
    errors.push(`peerDependencies["@deepseek-ai/dsh"] (${peerRange}) does not match engines.dsh (${enginesRange})`)
  }

  for (const version of compatible) {
    if (enginesRange && !satisfiesRange(version, enginesRange)) {
      errors.push(`dshReleases entry "${version}" is outside declared range "${enginesRange}"`)
    }
  }

  const sorted = [...compatible].sort(compareSemver)
  const latest = sorted[sorted.length - 1]

  for (const workflow of ['linux-tests.yml', 'windows-smoke.yml']) {
    const workflowPath = join(root, '.github', 'workflows', workflow)
    const text = readFileSync(workflowPath, 'utf8')
    if (!/fail-fast:\s*false/.test(text)) {
      errors.push(`${workflow} must set fail-fast: false`)
    }
    if (!text.includes('scripts/dsh-matrix.mjs')) {
      errors.push(`${workflow} must derive its matrix via scripts/dsh-matrix.mjs`)
    }
    if (!text.includes('fromJson(needs.prepare.outputs.dsh-versions)')) {
      errors.push(`${workflow} must consume fromJson(needs.prepare.outputs.dsh-versions)`)
    }
    if (/dsh-version:\s*\[/.test(text)) {
      errors.push(`${workflow} must not hardcode a static dsh-version array`)
    }
  }

  const readme = readFileSync(join(root, 'README.md'), 'utf8')
  if (enginesRange && !hasBoundedToken(readme, enginesRange)) {
    errors.push(`README.md does not mention declared DSH range "${enginesRange}"`)
  }
  if (latest && !hasBoundedToken(readme, latest)) {
    errors.push(`README.md does not mention latest verified DSH release "${latest}"`)
  }

  return { errors, compatible, latest, range: enginesRange }
}

function main() {
  const args = process.argv.slice(2)
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
  try {
    if (args.includes('--json')) {
      const { compatible } = readDeclaredReleases(root)
      process.stdout.write(`${JSON.stringify(compatible)}\n`)
      return
    }
    if (args.includes('--check')) {
      const { errors, compatible, latest, range } = checkCompatibilityDrift(root)
      if (errors.length > 0) {
        for (const err of errors) {
          console.error(`drift: ${err}`)
        }
        process.exit(1)
      }
      console.log(`ok: range="${range}", releases=${JSON.stringify(compatible)}, latest="${latest}"`)
      return
    }
  } catch (error) {
    console.error(`drift: ${error instanceof Error ? error.message : String(error)}`)
    process.exit(1)
  }
  console.error('Usage: node scripts/dsh-matrix.mjs <--json|--check>')
  process.exit(2)
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main()
}
