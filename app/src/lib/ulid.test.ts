import { describe, expect, it } from 'vitest'

import { newUlid, nextUlid } from './ulid'

const ULID_SHAPE = /^[0-9A-HJKMNP-TV-Z]{26}$/
const ZEROS = Array.from({ length: 16 }, () => 0)
const LARGEST = Array.from({ length: 16 }, () => 31)

describe('ulids', () => {
  it('are 26 characters of base 32 with the time first', () => {
    // The ULID spec's own example time.
    const { ulid } = nextUlid(undefined, 1469918176385, ZEROS)
    expect(ulid).toMatch(ULID_SHAPE)
    expect(ulid.slice(0, 10)).toBe('01ARYZ6S41')
    expect(ulid.slice(10)).toBe('0000000000000000')
  })

  it('count up within one millisecond', () => {
    const first = nextUlid(undefined, 5, ZEROS)
    const second = nextUlid(first.maker, 5, LARGEST)
    expect(second.ulid.slice(10)).toBe('0000000000000001')
    expect(second.ulid > first.ulid).toBe(true)
  })

  it('move to the next millisecond when the count is full', () => {
    const full = nextUlid(undefined, 5, LARGEST)
    const next = nextUlid(full.maker, 5, ZEROS)
    expect(next.maker.lastTimeMs).toBe(6)
    expect(next.ulid > full.ulid).toBe(true)
  })

  it('made one after another sort in the order they were made', () => {
    const made = Array.from({ length: 200 }, () => newUlid())
    expect([...made].sort()).toEqual(made)
    expect(new Set(made).size).toBe(made.length)
  })
})
