import { describe, expect, it } from 'vitest'
import { licenceAllowed, licenceOf, packageRoot, render } from './notices.ts'

describe('third-party notices', () => {
  it('finds the package of a bundled file, also scoped, nested or with a query', () => {
    expect(packageRoot('/c/node_modules/react/index.js')).toBe('/c/node_modules/react')
    expect(packageRoot('/c/node_modules/@radix-ui/react-slot/dist/index.mjs')).toBe(
      '/c/node_modules/@radix-ui/react-slot',
    )
    expect(packageRoot('/c/node_modules/a/node_modules/tslib/tslib.es6.mjs')).toBe(
      '/c/node_modules/a/node_modules/tslib',
    )
    expect(packageRoot('/c/node_modules/@fontsource-variable/geist/index.css?inline')).toBe(
      '/c/node_modules/@fontsource-variable/geist',
    )
    expect(packageRoot('C:\\c\\node_modules\\clsx\\dist\\clsx.mjs')).toBe('C:/c/node_modules/clsx')
  })

  it('leaves out our own code and virtual modules', () => {
    expect(packageRoot('/c/src/main.tsx')).toBeNull()
    expect(packageRoot('\0vite/preload-helper.js')).toBeNull()
    expect(packageRoot('/c/node_modules/@scope')).toBeNull()
  })

  it('allows an expression when one choice of OR or every part of AND is allowed', () => {
    expect(licenceAllowed('MIT')).toBe(true)
    expect(licenceAllowed('(MIT OR CC0-1.0)')).toBe(true)
    expect(licenceAllowed('MIT AND ISC AND BSD-3-Clause')).toBe(true)
    expect(licenceAllowed('MIT AND MPL-2.0')).toBe(false)
    expect(licenceAllowed('MPL-2.0')).toBe(false)
    expect(licenceAllowed('CC-BY-4.0')).toBe(false)
  })

  it('refuses what it cannot read, rather than guess', () => {
    expect(licenceAllowed('(MIT OR Apache-2.0) AND (ISC OR MPL-2.0)')).toBe(false)
    expect(licenceAllowed('')).toBe(false)
    expect(licenceAllowed('SEE LICENSE IN LICENSE.txt')).toBe(false)
  })

  it('reads the licence of a package.json, also in the old forms', () => {
    expect(licenceOf({ license: 'ISC' })).toBe('ISC')
    expect(licenceOf({ license: { type: 'MIT' } })).toBe('MIT')
    expect(licenceOf({ licenses: [{ type: 'MIT' }, { type: 'Apache-2.0' }] })).toBe('MIT OR Apache-2.0')
    expect(licenceOf({})).toBeNull()
  })

  it('writes each package with its version, licence and texts', () => {
    const text = render([
      { name: 'clsx', version: '2.1.1', licence: 'MIT', repository: 'lukeed/clsx', texts: ['MIT License'] },
    ])
    expect(text).toContain('clsx 2.1.1\nLicenza: MIT\nSorgente: lukeed/clsx\n\nMIT License')
  })
})
