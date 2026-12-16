import { describe, expect, it } from 'vitest'
import type { ServiceStatus } from '@/lib/types'
import { movedDatabasePorts } from './serviceActions'

const row = (id: string, name: string, port: number): ServiceStatus => ({
  id,
  name,
  port,
  status: 'running',
  cpu: 0,
  mem: 0,
  uptime: 0,
  auto: false,
  installed: true,
})

describe('serviceActions — a database server that moved off a taken port', () => {
  it('is reported once, with both ports', () => {
    const before = [row('postgres', 'PostgreSQL', 5432), row('mariadb', 'MariaDB', 3307)]
    const after = [row('postgres', 'PostgreSQL', 5433), row('mariadb', 'MariaDB', 3307)]
    expect(movedDatabasePorts(before, after)).toEqual([{ name: 'PostgreSQL', from: 5432, to: 5433 }])
    expect(movedDatabasePorts(after, after)).toEqual([])
  })

  it('ignores every other service and rows with no port yet', () => {
    const before = [row('apache', 'Apache', 80), row('postgres', 'PostgreSQL', 0)]
    const after = [row('apache', 'Apache', 8081), row('postgres', 'PostgreSQL', 5433)]
    expect(movedDatabasePorts(before, after)).toEqual([])
  })
})
