// ULIDs for the envelopes the app sends, as legion-proto makes them: 26
// characters, the time first, so a later one sorts after an earlier one.

// Crockford's base 32, which ULIDs are written in.
const ULID_ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ'
const ALPHABET_SIZE = ULID_ALPHABET.length
const TIME_DIGITS = 10
const RANDOM_DIGITS = 16

// Base-32 digits, most significant first.
type Digits = readonly number[]

export type UlidMaker = { lastTimeMs: number; lastRandom: Digits }

const timeDigits = (timeMs: number): Digits =>
  Array.from({ length: TIME_DIGITS }, (_, index) => Math.floor(timeMs / ALPHABET_SIZE ** (TIME_DIGITS - 1 - index)) % ALPHABET_SIZE)

// One more than `digits`, carrying from the end; undefined when every digit is already the largest.
const incremented = (digits: Digits): Digits | undefined => {
  const lastBelowMax = digits.findLastIndex(digit => digit < ALPHABET_SIZE - 1)
  if (lastBelowMax === -1) return undefined
  return digits.map((digit, index) => (index < lastBelowMax ? digit : index === lastBelowMax ? digit + 1 : 0))
}

const written = (digits: Digits): string => digits.map(digit => ULID_ALPHABET[digit]).join('')

export const randomDigits = (): Digits => Array.from(crypto.getRandomValues(new Uint8Array(RANDOM_DIGITS)), byte => byte % ALPHABET_SIZE)

// The next ULID after what `maker` last made: in the same millisecond its
// random part counts up by one, so two made together still sort in order.
export const nextUlid = (maker: UlidMaker | undefined, nowMs: number, freshRandom: Digits): { ulid: string; maker: UlidMaker } => {
  const made = (timeMs: number, random: Digits) => ({ ulid: written(timeDigits(timeMs)) + written(random), maker: { lastTimeMs: timeMs, lastRandom: random } })
  // A clock that went back counts as the same millisecond, so order holds.
  const isSameMillisecond = maker !== undefined && nowMs <= maker.lastTimeMs
  if (!isSameMillisecond) return made(nowMs, freshRandom)
  const counted = incremented(maker.lastRandom)
  if (counted === undefined) return made(maker.lastTimeMs + 1, freshRandom)
  return made(maker.lastTimeMs, counted)
}

// The app's one maker, so each ID it sends sorts after the last.
let appMaker: UlidMaker | undefined

export const newUlid = (): string => {
  const { ulid, maker } = nextUlid(appMaker, Date.now(), randomDigits())
  appMaker = maker
  return ulid
}
