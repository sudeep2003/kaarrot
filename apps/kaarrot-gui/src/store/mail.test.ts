import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./mail')).useMail
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms))

afterEach(() => clearMocks())

const row = (id: string, subject: string) => ({
  ID: id,
  From: { Name: 'Shop', Address: 'shop@example.test' },
  To: [{ Name: '', Address: 'me@example.test' }],
  Subject: subject,
  Created: '2026-10-20T10:00:00+00:00',
  Snippet: '',
})

describe('mail store — the inbox follows capture (bug 6)', () => {
  it('shows a new message without Refresh being clicked', async () => {
    let inbox = [row('000001', 'Welcome')]
    mockIPC((cmd) => (cmd === 'mailpit_messages' ? { messages: inbox, total: inbox.length } : null), {
      shouldMockEvents: true,
    })
    const useMail = await freshStore()
    await useMail.getState().hydrate()
    expect(useMail.getState().messages.map((m) => m.subject)).toEqual(['Welcome'])

    inbox = [row('000002', 'Order #1234'), row('000001', 'Welcome')]
    await emit('mail:received', {
      id: '000002',
      subject: 'Order #1234',
      from: 'Shop <shop@example.test>',
      to: ['me@example.test'],
      date_epoch: 0,
    })
    await tick(50)

    expect(useMail.getState().messages.map((m) => m.subject)).toEqual(['Order #1234', 'Welcome'])
    expect(useMail.getState().messages).toHaveLength(2)
  })

  it('keeps the message that is open while new mail arrives', async () => {
    let inbox = [row('000001', 'Welcome')]
    mockIPC(
      (cmd) => {
        if (cmd === 'mailpit_messages') return { messages: inbox, total: inbox.length }
        if (cmd === 'mailpit_message') return { HTML: '<p>hi</p>', Text: 'hi', Attachments: [] }
        if (cmd === 'mailpit_message_raw') return 'Subject: Welcome\r\n\r\nhi\r\n'
        return null
      },
      { shouldMockEvents: true },
    )
    const useMail = await freshStore()
    await useMail.getState().hydrate()
    await useMail.getState().select('000001')
    expect(useMail.getState().messages[0]?.raw).toBeDefined()

    inbox = [row('000002', 'Order #1234'), row('000001', 'Welcome')]
    await emit('mail:received', { id: '000002', subject: 'Order #1234', from: '', to: [] })
    await tick(50)

    expect(useMail.getState().selectedId).toBe('000001')
    const welcome = useMail.getState().messages.find((m) => m.id === '000001')
    expect(welcome?.raw).toBeDefined()
  })
})
