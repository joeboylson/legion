# legion

The new Legion: a background program, `legiond`, runs a team of Claude Code
sessions for each folder you add. You drive it from the `legion` command or
the Legion app. No tmux. The design and its reasons are in
[tauri-rewrite.md](tauri-rewrite.md); what to try next is in
[../IMPROVEMENTS.md](../IMPROVEMENTS.md).

## Words

- **Commander:** the lead session of a deployment. It routes work and is the
  only one that starts or stops sessions.
- **Operator:** any other session, named for its job (`planner`, `builder`).
  Copies of one operator are `builder`, `builder-2`, `builder-3`.
- **Pipeline:** who a mission goes to next, as a table in a YAML file.
- **Deployment:** one running commander and its operators, in one folder,
  on one pipeline.
- **Mission:** one task, written in a file that never changes. Only you
  create missions.
- **Strategist:** an optional session beside the commander whose one job is
  speed. It looks at the deployment on a timer and suggests speed-ups to the
  commander. It never commands.
- **Part:** a piece of a mission's current step, split off by the commander
  so copies of an operator can work on it at the same time.
- **Escalation:** anything waiting on you: a question, a permission, a
  blocked mission, a decision an operator flagged, a suggestion.

## Run it

```sh
legion service install --claude ~/.local/bin/claude   # runs legiond now and at every login
cd ~/code/myapp
legion folder add                                   # sets up .legion/ here
legion deployment start --pipeline feature --name first   # starts a commander
legion mission add --title "Add a login page" --text "…"
```

The app (`app/`) shows every folder, deployment, mission and operator, and
the log. Open an operator for its live terminal. It runs two ways, from the
same screens:

- **In a browser:** legiond serves the built app (`app/dist`) at
  http://127.0.0.1:4610. The tab stays open through restarts: when legiond
  restarts, it reconnects by itself; after rebuilding the app
  (`npm run build`, or `npm run watch` to rebuild on every change), reload
  the tab. Only this machine can reach it, and legiond refuses requests from
  any page it didn't serve. Set `webPort` in the machine settings to move it,
  or `0` to turn it off (read when legiond starts).
- **In its own window:** `npm run app` (Tauri) for development.

`legion service install` sets legiond up as a launchd service (macOS): it
starts at login, comes back if it crashes, and writes its output to
`~/.local/share/legion/legiond.log`. Installing again replaces the service,
which restarts legiond; `legion service remove` stops it for good. To run
it by hand instead: `legiond --claude ~/.local/bin/claude`. The service is
allowed 8192 open files, and legiond closes any socket connection that has
been silent for 5 minutes.

### The `legion` command

`legion <noun> <verb>` sends the action `<noun>.<verb>`
([actions.md](actions.md)), so a hook or the log names it the same way.
Whatever a command needs and wasn't given as a flag, it asks for in a
terminal; `legion` alone lists the commands.

- `legion folder add`, `read`, `remove`; `legion settings set` (`--check`, `--mode`).
- `legion operator add`, `set` (copies, model, mode), `define` (what it does;
  opens its file in your editor without `--text` or `--file`), `remove`, `list`.
- `legion pipeline add`, `edit` (`--file`, or your editor), `remove`, `list`.
- `legion deployment start`, `list`, `rename`, `repipe`, `close`, `reopen`, `delete`.
- `legion mission add`, `list`, `read`, `pause`, `resume`, `done`, `finish`.
- `legion entry post`: a message (`--to`) or an answer (`--question`).
- `legion session stop`, `screen` (`--watch` keeps it on view), `key`.
- `legion channel status`, `open`, `close`, `subscribe`, `unsubscribe`, `permissions`, `log`.
- `legion status` and `legion log` read; `legion service` installs legiond
  and sends nothing.

## Callouts

One-line heads-ups for everyone, like a kitchen calling "behind": a gotcha, a
slow or flaky command, a file not to touch. Anyone calls one out with the
`callout` tool (or `legion callout <text>`), at most 200 characters, one
line. Legion adds it to `.legion/callouts.md` with the date and who said it,
commits that file (unless git ignores `.legion/`, in which case it only writes it), and tells everyone running as a heads-up that wants no
reply (a shared tool is announced the same way). Every session's instructions
list the newest 20. `callouts` (the tool, or `legion callouts`) reads them
all.

The toolbox and callouts go through Legion's own tools, so every session can
always read the toolbox and read and write callouts, whatever its
`operator.json` or permission mode allows.

## A folder's setup: `.legion/`

Kept in git, so everyone working on the folder shares it.

- `legion.json`: `name`; `check`, a command run on a mission's work when its
  branch is replayed onto a moved base branch (such as `npm test`);
  `permissionMode` for every session; `clearAt` (see below); `strategist`
  (below); `models`, named models (see "Operators on other models" below).
- `operators/<name>/definition.md`: the operator's job, in plain words.
- `operators/<name>/operator.json` (all optional): `model` (a Claude
  model, or the name of one of the folder's `models`),
  `permissionMode`, `limit` (copies at once, default 1), `allowedTools`,
  `disallowedTools`, `clearAt`. `allowedTools`, `disallowedTools`,
  `permissionMode` and `clearAt` also work on OpenCode (below).
- `harnesses/<name>.json`: how to start a program other than Claude Code
  (below).
- `pipelines/<name>.yaml`: `operators`, `first`, and `decisions`. Each
  operator lists conditions and who's `next`: an operator, `done`,
  `commander`, or a list of operators who work at the same time (the
  commander waits for all of them).
- `tools/`: the team's toolbox (below).
- `callouts.md`: the team's callouts (below). Legion writes it.

## Operators on other models

An operator can run on a model other than Claude, in another program (a
harness), such as OpenCode on a local model:

```json
"models": {
  "spark-fast": { "harness": "opencode", "address": "http://spark:8002/v1", "model": "qwen3.6-35b-a3b" }
}
```

in `legion.json`, and `"model": "spark-fast"` in the operator's
`operator.json`. A `model` that isn't one of these names (`opus`, `sonnet` …)
runs on Claude Code as before. The harness `claude-code` is Claude Code too.

Any other harness needs `.legion/harnesses/<harness>.json`, or the operator
won't start ("no harness opencode in .legion/harnesses/"). Legion ships one for
OpenCode in `templates/harnesses/opencode.json`; copy it in by hand.
`legion folder add` doesn't. A copy made before Legion read OpenCode's state
makes its own password and has no `{password}`: copy the file in again, or the
session shows "can't see this session's state".

A harness file says how to start the program:

- `name`: the file's name, without `.json`.
- `command`, `args`: what to run, in the mission's folder. An item in `args`
  can be a list, such as `["--mode", "{permissionMode}"]`: it's left out
  whole when one of its blanks has no value.
- `env`: settings to add to its environment.
- `configFile` (optional): JSON that Legion writes for each session next to
  its instructions; `{configFile}` is its path.
- `tools`: how it reaches Legion's tools. `mcp` is Legion's tool server: the
  template passes it on with `{toolsConfig}` (the server's JSON),
  `{toolsConfigFile}` (that JSON in a file) or in its `configFile`.
  `commands` is the `legion` command, which every session has on its `PATH`.
- `toolName` (optional, `mcp` only): how the program names Legion's tools to
  the model, such as `legion_{tool}`. The session's instructions use these
  names.

Legion fills these blanks in `command`, `args`, `env` and `configFile`:
`{firstPrompt}`, `{systemPromptFile}` (the session's instructions),
`{model}`, `{modelProvider}` (the model's name, such as `spark-fast`),
`{address}`, `{toolsConfig}`, `{toolsConfigFile}`, `{configFile}`,
`{permissionMode}`, `{legionCommand}`, `{deployment}`, `{position}`,
`{socket}`, `{workingFolder}`, `{port}` (a free local port), `{password}`
(a random password Legion makes for the session's server) and `{session}`
(a tag Legion makes for the session; the OpenCode template gives its
conversation that title, so Legion can tell it from other sessions in the
same folder).

What a harness command writes to stderr goes to the log if it ends with an
error, not to its screen, so print error lines there.

A session Legion stops (mission finished, fresh restart, stop, deployment
closed, part removed) logs "stopped (why)" with no exit status. One that ends
on its own still logs its exit status and stderr.

Every session gets `LEGION_DEPLOYMENT`, `LEGION_POSITION` and
`LEGION_SOCKET` in its environment, so `legion handoff` and the rest work in
it.

The OpenCode template starts OpenCode's server on `{port}`, waits until
Legion's tools are connected (up to 60 seconds; if they don't, or OpenCode
is missing or its server stops, the session ends and the log says why), then starts OpenCode on it with the first prompt.

The template also gives the model provider 30 minutes (`headerTimeout` and
`chunkTimeout`, in milliseconds) to start answering and to go quiet mid-answer.
OpenCode's own default is 5 minutes for each, which cut off slow local
models. It also sets `BUN_CONFIG_HTTP_IDLE_TIMEOUT` to 1800 seconds, because
OpenCode's runtime cut any request silent for 6 minutes whatever those two
say. A request that sends nothing for 30 minutes still fails and OpenCode
retries it; see [docs/research/opencode.md](research/opencode.md).

A template with both `{port}` and `{password}` is a session with a server: every few seconds Legion asks the
server whether the session is busy or idle, and shows that in the app and
`legion status`, as for Claude. If the server stops answering, it shows
"can't reach its server". A busy one counts against the machine's limit of
busy sessions.

Messages reach an OpenCode session the same way and at the same moments as a
Claude session's: each second Legion posts what's waiting for it to its
server, oldest first, as queued prompts, and the session takes them after its
turn. A message is marked delivered only once the server has taken it. If the
server is gone or refuses, the message stays undelivered, Legion logs why once,
and it tries again the next second.

### Tool rules on OpenCode

`allowedTools`, `disallowedTools` and `permissionMode` in `operator.json` mean
the same on OpenCode as on Claude Code. When legiond writes the session's
config file, it turns them into rules and puts them at the end of
`agents.legion.permissions`, after the template's own. OpenCode lets the last
rule that matches decide, so an operator's deny wins.

| Claude rule | OpenCode rule |
| --- | --- |
| `Edit`, `Write`, `MultiEdit`, `NotebookEdit` | action `edit` (OpenCode checks edit, write and patch as this one action) |
| `Bash` | action `shell`, any command |
| `Bash(git log:*)` | action `shell`, resource `git log *` (`git log` and anything after it) |
| `Bash(cat)` | action `shell`, resource `cat` exactly |
| `Read`, `Glob`, `Grep`, `LS`, `WebFetch`, `WebSearch`, `Task` | `read`, `glob`, `grep`, `list`, `webfetch`, `websearch`, `subagent` |
| `mcp__legion`, `mcp__legion__*`, `legion_*` | actions `legion_*` |
| `mcp__legion__handoff`, `legion_handoff` | action `legion_handoff` |
| `permissionMode: "plan"` | action `edit` denied |

- Listing commands in `allowedTools` means only those commands: Legion denies
  every other command first. It also denies any command with a `>` in it,
  since OpenCode checks `cat a > b` as one command that starts with `cat`.
  Listing plain `Bash` leaves every command open.
- An allow-list trusts each allowed command's own flags. Legion closes the
  ones it knows write a file or run a program: `git ... --output` (and its
  short starts, like `--out`) and `git ls-remote` with a flag starting
  `--u` or `--e` (`--upload-pack`, `--exec`). `git status`, `git rev-parse`,
  `cat` and `ls` have none. Any other command you list is trusted as it is, so
  list commands whose flags you've read.
- A pipeline is checked one command at a time, and each must be allowed.
- Other `permissionMode` values add nothing: the template already allows
  everything it doesn't deny.
- A rule Legion can't map, such as a path pattern (`Edit(src/**)`) or a tool
  OpenCode doesn't have, stops the session from starting. The error names
  `operators/<name>/operator.json`, the field and the rule, and comes back to
  whoever started the session (the commander's `start`); it isn't written to
  the deployment log. So does a harness with no
  `agents.legion.permissions` list in its config file.

A read-only operator, for a question like "look but never write":

```json
{
  "model": "spark-fast",
  "allowedTools": [
    "Bash(git log:*)", "Bash(git status:*)", "Bash(git rev-parse:*)",
    "Bash(git ls-remote:*)", "Bash(cat:*)", "Bash(ls:*)", "mcp__legion"
  ],
  "disallowedTools": ["Edit", "Write", "MultiEdit", "NotebookEdit"]
}
```

On Claude Code the same file means what it always did.

What a session on another harness can't do yet:

- Say whether it's busy or idle, unless it runs a server Legion can ask, as
  OpenCode does. Without one it shows "can't see this session's state", and
  doesn't count against the machine's limit of busy sessions once started.
- Run the commander or the strategist. They stay on Claude Code.
- Use `tools: "commands"`: `legion handoff`, `legion note`, `legion done` and
  the other tool commands don't exist yet.

## The strategist

Off unless `legion.json` turns it on:

```json
"strategist": { "enabled": true, "everyMinutes": 10 }
```

Legion starts it with the commander and wakes it every `everyMinutes`
(default 10) on its own; no one has to ask. It isn't woken while nothing is
going on: no one else busy, and no mission waiting, started or handed off. Each time, it reads the
missions, the log and the screens, looking for work that could run at the
same time, checks done twice, idle operators while missions wait, polling
and long turns. For each speed-up worth making, it sends the commander one
suggestion with its pros and cons, ending "the commander has the final
say". The commander takes or turns down each one and notes why, so it isn't
suggested again.

After each mission is finished, Legion asks it for a postmortem: what slowed
the mission down, what sped it up, what to do differently next run. The
newest postmortems, the commander's and the strategist's, from this run and
earlier ones in the folder, go into the next commander's and strategist's
instructions.

legiond holds it to that: it can read the deployment, look at screens,
write postmortems and callouts, and send messages only to the commander. It can't start, stop, split,
finish, hand off or edit files. Turning it off in `legion.json` stops it
within 15 seconds; if it ends by itself, Legion starts it again (at most
once per 10 minutes).

## How a mission moves

1. You add a mission. The commander starts the pipeline's first operator on
   it, in the mission's own git worktree on a `mission/<number>-<name>`
   branch.
2. Each operator does its step, commits, catches its branch up with the
   base branch, and hands off, naming who's next. The handoff goes to the
   commander, which starts that operator or messages it if it's already
   running. Operators stay idle after handing off, in case the work comes
   back.
3. The last operator reports the mission done. The commander finishes it:
   Legion moves the base branch up, replaying the commits if the base has
   moved on. If they clash, the mission goes back to its builder to fix just
   the clash, then finishes with no new round of checks. When it's
   finished, Legion ends the mission's sessions.

A big step can be **split into parts** (`split`, commander only). Each part
gets its own checkout branched from the mission's; a copy of the operator
works each part and reports it with `part_done`. Legion merges each part as
it's done and tells the commander once every part is in.

## Legion's tools inside each session

- **Everyone, the strategist too:** `missions`, `mission_read`, `sessions`,
  `log`, `toolbox` (list the shared tools, or read one), `callouts`,
  `callout`.
- **The commander and operators:** `send`, `note`, `ask` (the human),
  `flag_decision`, `share_tool`, `suggest` (a mission, to the human).

`ask` stops the work until you answer. `flag_decision` doesn't: the operator
says what it chose and why, and carries on. The decision shows with your
escalations; answer it to change course (the answer goes back to the
operator), or dismiss it.
- **Operators:** `handoff`, `part_done`, `done`, `blocked`. A handoff to
  `done` counts as `done`, with its note as the summary.
- **Commander:** `start` (optionally on a part), `split`, `stop`, `screen`,
  `finish`, `mark_done` (done and finish in one, logged with who and why;
  the admin's is `legion mission done` or the app's "Mark a mission done"),
  `pause`, `resume`, `answer`, `postmortem`.
- **Strategist:** `screen`, `suggest_speedup`, `postmortem`.

legiond checks every call against the caller's role, whatever it sees.

## The team's toolbox

An operator that does something a second time by hand (a browser test, a
check, a setup step) makes it a tool and calls `share_tool`. Legion copies
it into the folder's `.legion/tools/`, commits just that file (unless git ignores `.legion/`, in which case it only writes it), and tells
everyone running. Every operator's instructions list the toolbox with each
tool's first comment line.

## What Legion does on its own

- **Hands over a full conversation.** Past `clearAt` (default 30%, 60% on OpenCode, or
  `false` for never), a session is asked for a "Handoff:" note, then started
  again fresh, reading it. Claude Code's own summary is set 10 points later
  as a backstop. An OpenCode session hands over the same way: Legion reads
  how full it is from its server (its newest step's tokens over the model's
  context size), and OpenCode compacts it by itself as the backstop. An
  OpenCode turn can run a whole task, so Legion checks on every poll, not
  only when a turn ends: past `clearAt` mid-turn, it tells the session to
  commit what builds and hand over. If the turn is still running 2 minutes
  later, or the conversation is 10 points past `clearAt`, Legion stops the
  turn, and the fresh conversation starts as usual.
- **Checks on long turns.** After 5 minutes of work, and every 5 after, the
  commander is asked to read that operator's screen.
- **Points out stalled work** to an idle commander: a handoff no one picked
  up after 30 seconds, or a waiting mission whose first operator has room.
- **Makes room.** When every copy of an operator is taken and one is idle,
  starting it again ends the idle one. It won't start a second copy on a
  mission or part one already holds; it says to message that one instead.
- **Limits and timeouts.** A tool call errors after 60 seconds with no
  answer (`finish` after 10 minutes); a dropped connection to legiond is
  tried once more, without running the call twice. At most `maxBusySessions` busy sessions on the
  machine (default 6); an unanswered permission request is refused after
  `permissionTimeoutMinutes` (default 30). Both are in
  `~/.local/share/legion/settings.json`, read each time they're needed, so a
  change needs no restart. (`webPort`, the app's browser address, and
  `store`, where deployments are kept, are read only at start.)
- **Where deployments are kept.** In SQLite files on this machine unless the
  machine settings say `"store": {"adapter": "postgres", "connectionFile":
  "<file holding the connection string>"}`, with an optional `"schema"`
  (default `legion`). Postgres starts empty: nothing moves over from SQLite.
  Its connection is always encrypted, but the server's certificate isn't
  checked, as with libpq's `sslmode=require`.
- **Tells the commander when the team changes.** A commander is told its
  pipeline and copy limits when it starts. If the pipeline or an operator's
  `operator.json` changes while it runs, Legion sends it the new ones.
- **Restarts.** A commander that ends by itself is started again, at most
  once per 10 minutes. After legiond restarts, each open deployment's
  commander comes back, then every operator that was on a mission, under the
  same name (`builder-3` stays `builder-3`). Those the machine has no room
  for yet start as room opens up. Operators that were only waiting, with no
  mission, aren't brought back; the commander starts them when there's work.
- **Usage limits.** A session at its limit carries on once it resets.
- **Reports sessions stuck before they start** (likely a "trust this
  folder?" question), and passes on what an operator wrote on screen when
  it ended a turn without reporting.

## Where things live

- `~/.local/share/legion/legiond.sock`: how the command and the app reach
  legiond.
- `~/.local/share/legion/folders/<name>-<hash>/`: each folder's mission files
  and worktrees, and in `deployments/<id>/legion.db` each deployment's own
  missions and log (only ever added to). A folder from before deployments had
  their own stores is split on legiond's first start, and its shared
  `legion.db` kept beside them as `legion.db.split-<time>`. With the
  Postgres store, deployments, missions and logs are in its schema
  instead, each deployment's store named `<name>-<hash>/<id>`.
- `~/.local/share/legion/prompts/`: each session's instructions, as Claude
  reads them.
- `~/.local/share/legion/legiond.log`: legiond's output, when it runs as
  a service.
- `~/Library/LaunchAgents/com.legion.legiond.plist`: the service.

## Building

```sh
cargo test --workspace            # Rust
(cd app && npm test && npm run doctor)
claude plugin test addon          # the add-on inside each session
cargo build --release -p legion -p legiond   # then copy both to ~/.local/bin
legion service install --claude ~/.local/bin/claude   # restarts legiond on the new build
```

A restart cuts every session off. Operators on missions come back, but they
lose what was in their conversation, so restart when little is running.
