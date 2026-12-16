import { describe, expect, it } from 'vitest'
import { fmtBytes, fmtLogTime } from './utils'

describe('fmtBytes', () => {
  it('reads like a person would say it', () => {
    expect(fmtBytes(12)).toBe('12 B')
    expect(fmtBytes(1536)).toBe('1.5 KB')
    expect(fmtBytes(250 * 1024)).toBe('250 KB')
    expect(fmtBytes(3.2 * 1024 * 1024)).toBe('3.2 MB')
  })
})

describe('fmtLogTime', () => {
  it('passes through anything that is not a timestamp', () => {
    expect(fmtLogTime('not a time')).toBe('not a time')
  })
})
