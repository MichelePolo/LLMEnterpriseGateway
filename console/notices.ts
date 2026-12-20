// The third-party notices of the console (ADR-0051): the npm packages whose code or files
// end up in the build, with the texts of their licences. Only what the browser loads
// counts, not every package of package-lock.json: build tools such as Tailwind stay out.
// The build fails on a licence outside ALLOWED, as deny.toml does for the crates, and on
// a package without a licence file, whose notice we could not give.
import fs from 'node:fs'
import path from 'node:path'
import type { Plugin } from 'vite'

export const NOTICES_FILE = 'third-party-notices.txt'

// The licences of deny.toml, plus OFL-1.1 for the Geist font, which ships as font files.
// Widening the list is a change here, with its reason.
export const ALLOWED = new Set([
  '0BSD',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'MIT',
  'OFL-1.1',
])

const LICENCE_FILE = /^(licen[cs]e|copying|notice|copyright)([-._].*)?$/i

/** The folder of the npm package `file` comes from, or null for our own code. */
export function packageRoot(file: string): string | null {
  const clean = file.split('?')[0].replaceAll('\\', '/')
  const marker = '/node_modules/'
  const at = clean.lastIndexOf(marker)
  if (clean.startsWith('\0') || at < 0) return null
  const parts = clean.slice(at + marker.length).split('/')
  const depth = parts[0].startsWith('@') ? 2 : 1
  if (parts.length <= depth) return null
  return clean.slice(0, at + marker.length) + parts.slice(0, depth).join('/')
}

/** Whether an SPDX expression is allowed: with OR one choice is enough, with AND every
 * part must be. Nested parentheses are not read, and count as not allowed. */
export function licenceAllowed(expression: string): boolean {
  const e = expression.trim().replace(/^\(([^()]*)\)$/, '$1')
  if (/[()]/.test(e)) return false
  if (/\sOR\s/.test(e)) return e.split(/\s+OR\s+/).some(licenceAllowed)
  if (/\sAND\s/.test(e)) return e.split(/\s+AND\s+/).every(licenceAllowed)
  return ALLOWED.has(e)
}

interface Manifest {
  name?: string
  version?: string
  license?: string | { type?: string }
  licenses?: { type?: string }[]
  repository?: string | { url?: string }
}

/** The SPDX expression of a package.json, also from the old `licenses` list. */
export function licenceOf(manifest: Manifest): string | null {
  const { license, licenses } = manifest
  if (typeof license === 'string') return license
  if (license?.type) return license.type
  const types = (licenses ?? []).map((l) => l.type).filter(Boolean)
  return types.length > 0 ? types.join(' OR ') : null
}

interface Notice {
  name: string
  version: string
  licence: string
  repository: string
  texts: string[]
}

function notice(root: string): Notice | string {
  const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')) as Manifest
  const name = manifest.name ?? path.basename(root)
  const licence = licenceOf(manifest)
  if (!licence || !licenceAllowed(licence)) {
    return `${name}: licence ${licence ?? 'missing'} is not among those allowed in console/notices.ts`
  }
  const files = fs.readdirSync(root).filter((f) => LICENCE_FILE.test(f)).sort()
  if (files.length === 0) return `${name}: no licence file in ${root}`
  const repository =
    typeof manifest.repository === 'string' ? manifest.repository : (manifest.repository?.url ?? '')
  const texts = files.map((f) => fs.readFileSync(path.join(root, f), 'utf8').trim())
  return { name, version: manifest.version ?? '', licence, repository, texts }
}

export function render(notices: Notice[]): string {
  const rule = '='.repeat(80)
  const parts = notices.map((n) =>
    [
      rule,
      `${n.name} ${n.version}`,
      `Licenza: ${n.licence}`,
      ...(n.repository ? [`Sorgente: ${n.repository}`] : []),
      '',
      n.texts.join('\n\n'),
    ].join('\n'),
  )
  return [
    'Componenti di terze parti nella console di LLM Enterprise Gateway',
    '',
    'La console contiene il codice e i file di questi pacchetti npm, ognuno con la sua licenza.',
    '',
    ...parts,
    '',
  ].join('\n')
}

/** Writes NOTICES_FILE next to the bundle, from the modules and assets it holds. */
export function thirdPartyNotices(): Plugin {
  let root = process.cwd()
  return {
    name: 'lgw-third-party-notices',
    apply: 'build',
    configResolved(config) {
      root = config.root
    },
    generateBundle(_options, bundle) {
      const roots = new Set<string>()
      for (const item of Object.values(bundle)) {
        const files = item.type === 'chunk' ? item.moduleIds : (item.originalFileNames ?? [])
        for (const file of files) {
          const found = packageRoot(path.resolve(root, file))
          if (found) roots.add(found)
        }
      }
      const notices: Notice[] = []
      const problems: string[] = []
      for (const dir of roots) {
        const result = notice(dir)
        if (typeof result === 'string') problems.push(result)
        else notices.push(result)
      }
      if (problems.length > 0) this.error(`third-party notices:\n${problems.join('\n')}`)
      notices.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))
      this.emitFile({ type: 'asset', fileName: NOTICES_FILE, source: render(notices) })
    },
  }
}
