import { describe, expect, it } from 'vitest'

import type { Envelope } from '@/generated/Envelope'

import { actionEnvelope, isEvent, isResult, replyOf, type ResultEnvelope } from './envelopes'

const LEGION = { kind: 'legion', machine: 'm', deployment: null, position: null, via: null } as const
const NO_SUBJECT = { folder: null, deployment: null, mission: null, part: null, position: null }

const result = (outcome: ResultEnvelope['outcome']): ResultEnvelope => ({ v: 1, id: 'r', at: 0, actor: LEGION, subject: NO_SUBJECT, cause: null, type: 'result', name: 'mission.add', reply_to: 'a', outcome })

describe('envelopes', () => {
  it('send an action from the admin with its IDs in the subject', () => {
    const envelope = actionEnvelope({ name: 'mission.add', data: { title: 't', body: 'b' } }, { deployment: 'd_4f2' }, 'web', '01ARYZ6S410000000000000000', 5)
    expect(envelope).toEqual({
      v: 1,
      id: '01ARYZ6S410000000000000000',
      at: 5,
      actor: { kind: 'admin', machine: null, deployment: null, position: null, via: 'web' },
      subject: { ...NO_SUBJECT, deployment: 'd_4f2' },
      cause: null,
      type: 'action',
      name: 'mission.add',
      data: { title: 't', body: 'b' },
    })
  })

  it('mint a fresh ID for each action', () => {
    const ping = { name: 'legion.ping', data: {} } as const
    expect(actionEnvelope(ping, {}, 'app').id).not.toBe(actionEnvelope(ping, {}, 'app').id)
  })

  it('read a result as its reply, or throw its error', () => {
    expect(replyOf(result({ ok: { type: 'done' } }))).toEqual({ type: 'done' })
    expect(() => replyOf(result({ error: 'no deployment' }))).toThrow('no deployment')
  })

  it('tell events and results apart', () => {
    const event: Envelope = { v: 1, id: 'e', at: 0, actor: LEGION, subject: NO_SUBJECT, cause: null, type: 'event', name: 'setup.changed', data: {} }
    expect([isEvent(event), isResult(event)]).toEqual([true, false])
    expect([isEvent(result({ ok: { type: 'done' } })), isResult(result({ ok: { type: 'done' } }))]).toEqual([false, true])
  })
})
