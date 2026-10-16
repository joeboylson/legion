// The Tauri window's way to legiond: through the app's back end
// (src-tauri/src/main.rs), which holds the connection and passes the app's
// envelopes through as they are.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

import type { Reply } from '@/generated/Reply'

import type { EventEnvelope } from './envelopes'
import type { LegionConnection } from './legion-connection'

// Owned by the app's back end.
const EVENT_CHANNEL = 'legion-event'
const CONNECTION_CHANNEL = 'legion-connection'

export const windowConnection: LegionConnection = {
  via: 'app',
  ask: envelope => invoke<Reply>('legion_request', { envelope }),
  onEvent: handle => listen<EventEnvelope>(EVENT_CHANNEL, message => handle(message.payload)),
  onConnectionChange: handle => listen<boolean>(CONNECTION_CHANNEL, message => handle(message.payload)),
}
