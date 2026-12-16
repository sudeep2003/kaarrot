import { describe, expect, it } from 'vitest'
import { defaultSelection, installedIds, shouldOfferWizard } from './firstRun'

const installed = [
  { id: 'php-8.4', version: '8.4.24', name: 'php-8.4 8.4.24', meta: 'C:/k/php-8.4' },
  { id: 'apache', version: '2.4.69', name: 'apache 2.4.69', meta: 'C:/k/apache' },
]
const catalogue = [
  { name: 'apache', version: '2.4.69' },
  { name: 'php-8.4', version: '8.4.24' },
  { name: 'php-8.3', version: '8.3.28' },
  { name: 'node-22', version: '22.0.0' },
]

describe('first-run wizard — what is already installed (bug 8)', () => {
  it('keys the installed set by the registry name, not the display label', () => {
    expect([...installedIds(installed)].sort()).toEqual(['apache', 'php-8.4'])
  })

  it('pre-selects only what is missing', () => {
    const picked = defaultSelection(catalogue, installedIds(installed))
    expect(picked).toEqual({ apache: false, 'php-8.4': false, 'php-8.3': false, 'node-22': true })
  })

  it('selects one version of each thing, the newest, on a machine with nothing installed', () => {
    const picked = defaultSelection(
      [...catalogue, { name: 'php-8.10', version: '8.10.0' }, { name: 'node-24', version: '24.0.0' }],
      installedIds([]),
    )
    expect(picked).toEqual({
      apache: true,
      'php-8.4': false,
      'php-8.3': false,
      'php-8.10': true,
      'node-22': false,
      'node-24': true,
    })
  })
})

describe('the tunnel clients are opt-in', () => {
  it('offers them switched off even when they are missing', () => {
    const sel = defaultSelection(
      [
        { name: 'php-8.4', version: '8.4.26' },
        { name: 'cloudflared', version: '2026.10.1' },
        { name: 'ngrok', version: '3.39.11' },
      ],
      new Set(),
    )
    expect(sel).toEqual({ 'php-8.4': true, cloudflared: false, ngrok: false })
  })
})

describe('the database servers beside MySQL are opt-in', () => {
  it('offers MariaDB and PostgreSQL switched off, MySQL on', () => {
    const sel = defaultSelection(
      [
        { name: 'mysql', version: '8.4.11' },
        { name: 'mariadb', version: '11.8.9' },
        { name: 'postgres', version: '18.6' },
      ],
      new Set(),
    )
    expect(sel).toEqual({ mysql: true, mariadb: false, postgres: false })
  })
})

describe('the setup wizard opens by itself on a fresh install', () => {
  const fresh = { hydrated: true, binaries: [], binariesLoading: false, binariesError: null }

  it('opens once the daemon has answered that nothing is installed', () => {
    expect(shouldOfferWizard(fresh, false)).toBe(true)
  })

  it('waits for the answer: not before the list is asked for, nor while it loads', () => {
    expect(shouldOfferWizard({ ...fresh, hydrated: false }, false)).toBe(false)
    expect(shouldOfferWizard({ ...fresh, binariesLoading: true }, false)).toBe(false)
  })

  it('reads nothing into a list that failed to load', () => {
    expect(shouldOfferWizard({ ...fresh, binariesError: 'daemon not running' }, false)).toBe(false)
  })

  it('stays shut once anything is installed', () => {
    expect(shouldOfferWizard({ ...fresh, binaries: installed }, false)).toBe(false)
  })

  it('opens only the first time: Skip setup is an answer', () => {
    expect(shouldOfferWizard(fresh, true)).toBe(false)
  })
})
