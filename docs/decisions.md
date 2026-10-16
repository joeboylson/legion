# Decision records

Legion keeps the choices operators make while running a mission, as fields,
and later whether each one held. They're for training small local models on
what was decided, in what situation, and how it turned out.

## What's kept

So far one kind: **handoff**. When an operator hands a mission on (the
handoff tool, `→ next: note`) or says it's done, legiond sends a
`decision.made` event (cause: the action that carried the handoff) and keeps
a row in the deployment store's `decisions` table:

| Column | What |
| --- | --- |
| `id` | the `decision.made` event's ID |
| `at_ms`, `deployment`, `mission` | when and where |
| `kind` | `handoff` |
| `decided_by_position`, `decided_by_operator` | who chose (`builder-2`, `builder`) |
| `decided_by_harness`, `decided_by_model` | `claude` or `opencode`, and its model |
| `options` | the pipeline's choices for that operator: `[{condition, next}]` |
| `choice` | who it went to: an operator, several (`checker, reviewer`), `commander` or `done` |
| `situation` | `{pipeline, mission_title, round, seconds_on_step}` |
| `text` | the note that went with it, scrubbed of secrets |
| `decision` | the whole decision as JSON |
| `outcome`, `reason`, `evidence`, `judged_at_ms` | how it turned out, once judged |

`round` is how many times this operator had handed the mission on before.
`seconds_on_step` is the time since the mission last came to them or their
session started on it, whichever was later, so time spent waiting for a
session doesn't count; with neither, since the mission was added.

## How it's judged

A `decision.judged` event (cause: the decision's ID) fills in the outcome.
A later judgment replaces an earlier one.

| Reason | Outcome | When |
| --- | --- | --- |
| `passed_on` | `held` | the one it went to hands it on to someone else, or says done |
| `sent_back` | `overturned` | the one it went to sends it straight back to whoever decided |
| `mission_finished` | `held` | the mission lands on its base branch while the decision is still open |

`evidence` is the `entry.added` event that showed it. A decision that's never
judged (the mission is abandoned) stays open.

## Reading them

The rows are in the deployment's store: `<outside>/deployments/<id>/legion.db`
with SQLite, or the `decisions` table (by `store`) with Postgres. Every
column but `decision` is there to filter and export by; for training, one
JSONL line per row of `decision` plus `outcome` and `reason` is enough.
