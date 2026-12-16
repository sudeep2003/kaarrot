import { describe, expect, it } from 'vitest'
import { eventGate } from './eventGate'

describe('eventGate', () => {
  it('holds updates until the snapshot is in, then applies them in order', () => {
    const applied: string[] = []
    const gate = eventGate()
    gate.run(() => applied.push('first'))
    gate.run(() => applied.push('second'))
    expect(applied).toEqual([])

    gate.open()
    expect(applied).toEqual(['first', 'second'])
  })

  it('passes updates straight through once open, and replays nothing twice', () => {
    const applied: string[] = []
    const gate = eventGate()
    gate.run(() => applied.push('held'))
    gate.open()
    gate.run(() => applied.push('live'))
    gate.open()
    expect(applied).toEqual(['held', 'live'])
  })
})
