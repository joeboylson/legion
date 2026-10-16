# Actions, results and events

Every name an envelope can carry ([hooks.md](hooks.md) says why). Names are
`noun.verb`; events are in the past tense. The types are in
`crates/legion-proto/src/envelope.rs`, and a test checks this list against
them, both ways.

An envelope's `subject` holds the IDs it's about (`folder`, `deployment`,
`mission`, `part`, `position`); `data` holds the rest. `mission` is a
mission's ID, or enough of its end to name one, as a string.

## Actions

A result answers each one: `type: "result"`, the action's `name`,
`reply_to` set to the action's `id`, and `outcome` either `{ "ok": <reply> }`
(today's `Reply`) or `{ "error": "…" }`.

| Name | Was | Subject | Data |
|---|---|---|---|
| `legion.ping` | `Ping` | | |
| `events.watch` | `Watch` | | |
| `folder.add` | `FolderAdd` | folder (its path) | |
| `folder.list` | `FolderList` | | |
| `folder.read` | `FolderRead` | folder | |
| `folder.remove` | `FolderRemove` | folder | |
| `settings.set` | `SettingsSet` | folder | check, permission_mode |
| `operator.add` | `OperatorAdd` | folder | name, definition, limit |
| `operator.remove` | `OperatorRemove` | folder | name |
| `operator.set` | `OperatorSet` | folder | name, limit, model, permission_mode |
| `operator.define` | `OperatorDefine` | folder | name, definition |
| `pipeline.add` | `PipelineAdd` | folder | name, operators, in_order |
| `pipeline.edit` | `PipelineWrite` | folder | name, text |
| `pipeline.remove` | `PipelineRemove` | folder | name |
| `deployment.start` | `DeploymentStart` | folder | pipeline, name |
| `deployment.list` | `DeploymentList` | folder, if any | |
| `deployment.rename` | `DeploymentRename` | deployment | name |
| `deployment.repipe` | `DeploymentRepipe` | deployment | pipeline |
| `deployment.close` | `DeploymentClose` | deployment | |
| `deployment.reopen` | `DeploymentReopen` | deployment | |
| `deployment.delete` | `DeploymentDelete` | deployment | |
| `mission.add` | `MissionAdd` | deployment | title, body |
| `mission.list` | `MissionList` | deployment | |
| `mission.read` | `MissionRead` | deployment, mission | |
| `mission.finish` | `MissionFinish` | deployment, mission | |
| `mission.done` | `MissionMarkDone` | deployment, mission | why |
| `mission.split` | `MissionSplit` | deployment, mission | parts |
| `part.finish` | `PartFinish` | deployment, mission, part | note |
| `session.start` | `SessionStart` | deployment, mission and part if any, position to take if free | operator, prompt (Legion only) |
| `session.stop` | `SessionStop` | deployment, position | |
| `session.list` | `SessionList` | deployment, if any | |
| `session.screen` | `Screen` | deployment, position | |
| `session.key` | `Key` | deployment, position | key |
| `session.input` | `Input` | deployment, position | text |
| `session.report` | new: the add-on's report | deployment, position, mission | activity, detail, addon_version, model, context_percent, final_answer |
| `entry.post` | `Post` | deployment, mission if any | kind, to, text, answers |
| `log.read` | `Log` | deployment | filter |
| `tool.share` | `ToolShare` | deployment | file, summary |
| `toolbox.read` | `ToolboxRead` | deployment | tool |
| `callout.add` | `Callout` | deployment | text |
| `callout.list` | `CalloutList` | deployment | |
| `channel.open` | `ChannelOpen` | | port, key |
| `channel.close` | `ChannelClose` | | |
| `channel.subscribe` | `ChannelSubscribe` | | address, key |
| `channel.unsubscribe` | `ChannelUnsubscribe` | | address |
| `channel.status` | `ChannelStatus` | | |
| `channel.deployments` | `ChannelDeployments` | deployment | |
| `channel.describe` | `ChannelDescribe` | deployment | text |
| `channel.send` | `ChannelSend` | deployment | to, text |
| `channel.log` | `ChannelLog` | | limit |
| `channel.switch` | `ChannelSwitch` | deployment | send, receive |
| `hooks.trust` | new | folder | |
| `hooks.status` | new | folder | |

`hooks.trust` and `hooks.status` are named for the work that follows;
legiond refuses them until then.

`session.report` is what a session says about itself: Legion takes it from
the session, `via: "addon"` for a Claude session's add-on and
`via: "opencode"` for the state it reads from an OpenCode server. Only a
report that changes what the session is doing (its state or detail) is an
action; a repeat isn't. Entries a report leads to (a permission question, a
handover request) name it as their `cause`. An OpenCode session's step
lines are `entry.post` actions from the session, `via: "opencode"`. Neither
can be sent with the session's own tools.

## Events

| Name | Was | Subject | Data |
|---|---|---|---|
| `entry.added` | `Event::Entry` | deployment, mission | entry |
| `entry.delivered` | new | deployment, position, mission | entry |
| `session.changed` | `Event::Session` | deployment, position, mission, part | session |
| `channels.changed` | `Event::Channels` | | channels |
| `channel.logged` | `Event::ChannelLogged` | | entry |
| `setup.changed` | `Event::SetupChanged` | folder | |
| `decision.made` | new | deployment, mission | decision |
| `decision.judged` | new | deployment, mission | judgment |

`entry.delivered` is sent when an entry is handed to the session at
`subject.position`: when its add-on's inbox answers, or when its OpenCode
server takes the message. Its `cause` is the entry's `entry.added`, while
legiond still remembers it (not across a restart).

## Who and how

`actor.kind` is `admin`, `session`, `legion` or `remote`. `actor.via` is how
it reached legiond: `cli`, `app`, `mcp`, `addon`, `web`, `opencode`,
`channel:<adapter>`, `hook:<name>`, or `control:<adapter>` for a control
adapter giving a deployment work (`control:folder` for missions dropped in a
folder). Legion's own events and results have no `via`.

What Legion does on its own (check-ins, stalled-work notices, restarts,
handover requests, channel arrivals …) is an action too, from
`actor.kind: "legion"` with no `via`: an entry it writes is an `entry.post`,
and a session it starts again is a `session.start` with the first prompt it
gives.

Watchers are sent every action that changes something once it has gone
through, whoever took it, so the events it led to have a cause they can
see. They hear of it after those events. An action that was refused or
failed, and a read, isn't sent; the one who asked gets its result.

Every `entry.added` names the action it came from as its `cause`: an
`entry.post`, or the action that wrote it along the way (`mission.add` for
"mission added", `deployment.start` for "deployment started"). An action
Legion takes because of another one names that one as its `cause`, such as
the "finished" entry after a `mission.finish`.

legiond decides some of it whatever the envelope says: anything through the
web address is the admin `via: "web"`; on the socket a client may say `cli`,
`app` or `mcp`, and speaks as the admin or as a session; `actor.machine` is
always this machine.

## The action record

Every action that changes something is written to the action record once
it has run, with its result straight after it; every event as it's sent.
Reads (`*.list`, `*.read`, `session.screen`, `log.read` …) and their
results are left out. `session.key` and `session.input` are written like
any other action.

- **Where:** in the store of the deployment the envelope's `subject` names,
  so deleting a deployment deletes its record. What's about no deployment
  (`folder.add`, `settings.set`, `channel.*`, `channels.changed`, an
  action on a deployment already deleted) goes in the machine's own store:
  `machine.db` in Legion's data folder with SQLite, or the store named
  `machine/<this machine>` with Postgres.
- **Scrubbed:** envelopes are kept whole, but anything in them that looks
  like a secret (API keys and tokens, AWS keys, `Bearer …`, private key
  blocks, passwords in `password=…` or a connection string, JWTs) is
  replaced with `[scrubbed: <kind>]` first.
- **In order:** each envelope gets a place, a number that counts up in the
  order it was written and is never used again, so the record can be read
  forward from a saved place. Its fields (`name`, `type`, the actor and
  subject, `cause`, `reply_to`) are columns too, for querying and export.
- **Kept** 14 days, and never past the place a reader (a hook or an
  adapter, later) has saved, but at most about 500 MB per store: past
  that the oldest days go anyway and that reader has fallen behind. The
  day being written is always kept. legiond checks once a day.
- A record that can't be written is said in legiond's output; the action
  still stands.

## The `legion` command's words

`legion <noun> <verb>` sends `<noun>.<verb>`, with `via: "cli"`; Legion's
tools send theirs with `via: "mcp"` and keep their own names (`handoff`,
`send` …): they're tools, not actions. A few commands don't send their own
name:

- `legion folder add` sends `folder.add`, then `settings.set` when a
  setting is given or picked.
- `legion operator list` and `legion pipeline list` read `folder.read`.
- `legion channel permissions` sends `channel.switch`.
- `legion operator define` and `legion pipeline edit` open the file in your
  editor when no text is given; Legion sees the change itself, as it does
  any edit to `.legion/`.
- `legion mission pause` and `resume` post entries (`entry.post`, kinds
  `paused` and `resumed`), as the commander's tools do.
- `legion status` reads several things at once, and `legion log` reads
  `log.read`. A `--watch` view reads again every 2 seconds; `legion log
  --watch` follows `events.watch` instead.

Entry kinds in the log (`mission_added`, `handoff` …) stay as they are:
they're kinds of log entry, not actions.
