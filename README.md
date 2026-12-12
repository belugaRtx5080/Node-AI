# NodeAI

NodeAI is a local AI usage dashboard. It streams exact token, message, tool-call,
and cost metrics from local agent stores and transcript directories into one
portable data directory, then renders the result in a mouse-aware joined-border
terminal UI.

Version: `1.0.1` (universal dynamic pricing with smart fallbacks, the interactive
`[9 Models Hub]` inspector, the clickable `[10 Skill Tree]` hierarchy, and the
`[11 Settings]` export / import / merge / reset manager).

## Run

```sh
cargo run
```

`cargo run` opens the interactive dashboard when stdout is a terminal. When it
is not a terminal it prints an exact snapshot instead.

```sh
cargo run -- --data-dir /path/to/nodeai_data
cargo run -- --snapshot          # one-shot report
cargo run -- --preview           # one plain-text UI frame
cargo run -- --preview --tab 9   # preview a specific tab (1-11)
cargo run -- --preview --tab 10  # preview the Skill Tree
cargo run -- --preview --tab 11  # preview Settings / backup manager
cargo run -- --preview --window 7d
cargo run -- --preview --tab 7 --period months
cargo run -- --help
```

Keys:

| Key           | Action                                    |
|---------------|-------------------------------------------|
| `1-9`, `0`    | Switch tabs (`0` selects Skill Tree)      |
| `1` twice     | Open `[11 Settings]`                      |
| `w`           | Cycle 24h / 7d / 30d / All Time           |
| `g`           | Cycle Trends granularity                  |
| `Enter`       | Expand/collapse the selected skill branch  |
| `e` / `c`     | Expand all / collapse all skill branches  |
| `Up` / `Down` | Move the Skill Tree or Settings selection |
| `b`           | Export a portable legacy backup           |
| `t`           | Cycle the equipped title badge            |
| `s`           | Toggle the secret prestige theme          |
| `r`           | Force a full rescan                       |
| `q`           | Quit                                      |

On `[11 Settings]`: `Enter` activates the selected action, `e` exports a full
backup, `i` opens the import dialog, `x` opens the reset confirmation, `/`
focuses the paste box, and `Esc` closes a dialog.

Mouse: click the top tabs, the time-window pills (`24h`, `7d`, `30d`,
`All Time`), any bar or data point on `[5 Charts]`, any day/month/year bar or
granularity pill on `[7 Trends]`, any model or catalog tier in
`[9 Models Hub]`, any domain or skill row in `[10 Skill Tree]`, and the export,
backup, import, and reset rows or modal buttons in `[11 Settings]`. Clicking an
expandable skill row selects and toggles it. In the Models Hub the mouse wheel
scrolls the model list, and hovering a row previews it; in the Skill Tree the
wheel scrolls the hierarchy; in Settings the wheel moves the action selection.

## Tabs

1. **Overview** - animated blob mascot with blinking eyes, exact headline
   metrics, the cache-share bar, two dense joined-border panels (**Top Tools &
   Harnesses** and **Active Title Milestone**), and a Mon-Sun contribution
   heatmap shaded across five ice-blue levels.
2. **Models** - ranked table with horizontal usage bars, exact tokens, cache
   hit rate, average USD per session, and total spend.
3. **Daily** - daily token bars, USD and tool-call sparklines, the hourly
   profile, peak-day stats, and the exact day table for the active window.
4. **Projects** - per-directory tokens, USD burned, top tools, and messages.
5. **Charts** - four interactive joined-border panels: Token Burn Timeline,
   Cost & Cache Efficiency Curve, Hourly Activity Distribution (00:00-23:00),
   and Harness Share Comparison. Clicking a bar highlights it and prints an
   exact footer with the token count, USD value, and top model for that bucket.
6. **Achievements** - scrollable milestone cards and secret unlocks.
7. **Trends** - period-over-period analytics across **Days**, **Months**, and
   **Years**. The header shows the exact percentage, comma-separated token, and
   USD deltas versus the previous period. Thick amber bars (`#F59E0B` /
   `#FB923C`) sit on alternating `#0B0E14` column bands, over a faint shaded
   moving-average area and a dashed `┄┄┄ Avg:` reference line. Companion panels
   add a cumulative Braille trajectory (tokens + USD with a trendline) and a
   24-hour intraday pulse profile. Clicking a bar highlights it and fills the
   bottom strip with the exact period, tokens, USD, and `% vs Avg.`.
8. **Growth** - cumulative emerald Braille curves for tokens and API spend with
   exact running totals at every inspected point.
9. **Models Hub** - interactive model inspector. The left pane scrolls through
   every detected model followed by every catalog tier that has no usage yet.
   Each row shows a family icon (`◈` DeepSeek, `✦` Claude, `❖` Qwen,
   `▲` Mistral, `⬢` local/GGUF, `◉` OpenAI/other), the clean model name, and
   exact total tokens. Selecting a row fills the right pane with the resolved
   catalog tier, the exact `Input` / `Output` / `Cache read` rates per 1M
   tokens, cache hit percentage, the exact token breakdown (`Input`, `Output`,
   `Cached`, `Reasoning`, `Total`), `USD BURNED`, an equivalent cloud value for
   local and free routes, a mini Braille usage and daily-spend chart for that
   model, and its top harnesses and tools.
10. **Skill Tree** - interactive hierarchy of AI-created skills. The left pane
    groups every discovered skill by **Domain -> Parent Skill -> Sub-Skills**
    with joined `├──` / `└──` / `│` branches and `▼` / `▶` expand markers.
    Nodes are color-coded by the creator model family (`◈` DeepSeek,
    `✦` Claude, `❖` Qwen, `◉` OpenAI, `✧` Gemini, `▲` Mistral, and more) and
    carry a frequency glyph plus the exact invocation count. Click a row or use
    `Up` / `Down` to select it; `Enter` or a click toggles a branch; `e` and `c`
    expand or collapse everything. The right pane shows the creator AI model,
    creation/update timestamps, exact invocations, token cost in tokens and USD,
    source file path, trigger description, and a wrapped preview of the skill's
    instructions. `src/skills/` scans `.opencode/skills/`, `skills/`,
    `~/.hermes/skills/`, `~/.openclaw/skills/`, `~/.claude/skills/`, the data
    directory, and generated definitions referenced by session logs, then merges
    a rich built-in sample hierarchy when only a few files exist yet.
11. **Settings** - safe database export/import manager. `[ Export Full Backup ]`
    writes `nodeai_full_backup_<host>_<date>.json` into `nodeai_data/backup/`
    with every session, exact token metric, tool call, unlocked achievement, and
    the equipped title, and prints the exact saved path. The import list shows
    every backup in the folder and adds a `[ Paste Path or JSON ]` box. Triggering
    `[ Import Selected ]` opens a joined-border modal with
    `[ 1. Merge & Sum Into Current ]` (dedupe by event hash, then add stats and
    recalc charts/achievements) and `[ 2. Replace Current Database ]` (writes a
    safety snapshot first, then swaps the dataset). `[ Reset Local Stats (Zero
    Out) ]` asks for confirmation before zeroing `events.jsonl` and the SQLite
    mirror so a clean UI can be tested.

All charts are drawn on the pitch-black `#050508` canvas with the ice-blue
ramp (`#1E3A8A`, `#3B82F6`, `#60A5FA`, `#93C5FD`) and joined Unicode borders
(`┌─┬─┐`, `├─┼─┤`, `└─┴─┘`). The `[7 Trends]` tab adds the warm amber ramp
(`#F59E0B`, `#FB923C`) with alternating `#0B0E14` background bands.

## Pricing catalog

`src/pricing/` holds one reviewed catalog of per-million-token rates (input,
output, cache read, cache write) for hosted frontier models and open-weight
families, plus local reference tiers. The built-in families cover DeepSeek,
Claude, GPT, Gemini/Gemma, Qwen, Mistral/Ministral/Codestral, GLM, Kimi, Grok,
MiniMax, Llama, Nemotron, Reflection, Subquadratic, HY4/Hunyuan, Muse, Iceman,
and local runtimes. Model identifiers are fuzzy-normalized before matching:
routing prefixes (`deepseek/`, `anthropic/`, `z-ai/`), `:free` markers, `-GGUF`
wrappers, `:latest`, and quantization tags (`Q8_0`, `Q4_K_M`, `fp16`, ...) are
stripped, while parameter sizes such as `qwen3:4b` are kept. The longest
matching key wins, so specific tiers always beat family fallbacks.

Any model that no compiled tier recognizes is **registered automatically** on
first sight. Its family icon comes from the identifier (`minimax` -> `✹`,
`reflection` -> `◍`, `subq` -> `⬣`, ...), and its fallback rate is chosen from
the tier words: `flash` / `lite` / `mini` / `nano` / `haiku` / `4b` are cheap,
`pro` / `opus` / `max` / `ultra` / `70b` are frontier, everything else is the
standard cost tier, and `.gguf` / Ollama routes use local reference rates. The
dashboard therefore works out-of-the-box for future model releases.

Optional external overrides are loaded from
`nodeai_data/pricing_override.json` at startup. A missing file is harmless:

```json
{
  "models": [
    {
      "id": "my-private-model",
      "display": "My Private Model",
      "vendor": "Acme",
      "family": "claude",
      "keys": ["my-private-model", "private-model"],
      "input": 0.5,
      "output": 2.0,
      "cache_read": 0.1,
      "cache_write": 0.5,
      "local": false
    }
  ]
}
```

The `models` section also accepts a map of `"name": { ...rates }`; omitted
rates fall back to the smart tier detection. Overrides win over compiled tiers
and are matched by longest key, exactly like the catalog.

Free routes and local GGUF/Ollama inference report `$0.00` actual spend and the
equivalent cloud API value of the same tokens. `--snapshot` prints a
`MODEL PRICING` table with the resolved tier, route, rates, actual USD, and
equivalent value for every detected model.

## Harness tracking

NodeAI auto-discovers safe optional locations for OpenCode, Open WebUI, Ollama,
Vibe, Qwen, DeepSeek, Hermes, OpenClaw, Claude Code, and Codex. Discovery covers
per-user data and config directories, project-local `./data/webui.db`, the
`OPENWEBUI_DB` override, and Docker volume mounts containing `webui.db`.

Every normalized record carries a harness label in addition to its generic
source. The `SOURCES / HARNESSES` panel shows one diagnostic row per harness:
`ACTIVE` with the exact lifetime token count, `IDLE` when a directory or
database exists but has no tokens yet, and `MISSING` when nothing was found.
SQLite databases are always opened read-only, so Open WebUI and agent runtimes
can keep writing while NodeAI watches.

Harness directories are scanned recursively for `.db`, `.sqlite`, `.sqlite3`,
`.jsonl`, and `.json` files. A unified extractor recognizes `usage`,
`token_usage`, `metrics`, `tool_calls`, `tool_use`, and `function_call`
schemas. Open WebUI chats are parsed from both the `history.messages` map and
the `messages` array, with nested `usage` / `info` counters preferred and a
`content.len() / 4` fallback used when a local model omits usage metadata.

## Backup drop-in sync

On startup NodeAI creates:

- `nodeai_data/backup/` - the drop box and full-backup folder.
- `nodeai_data/backup/imported/` - processed drop-in files.

Press `b` (or use `[11 Settings]`) to write
`nodeai_backup_<hostname>_<timestamp>.jsonl`, a portable, self-contained
snapshot. `[ Export Full Backup ]` writes the richer
`nodeai_full_backup_<hostname>_<date>.json` bundle with sessions, exact metrics,
tool calls, achievements, and the equipped title. Copy either file into another
machine's `nodeai_data/backup/` directory. The background watcher picks up any
stable foreign `.jsonl` drop-in, merges records through their SHA-256 identity
hashes, moves the file to `backup/imported/`, and shows a confirmation banner
in the header. Duplicate records are never counted twice. NodeAI's own full
backups and safety snapshots stay in place so they can be selected, copied, or
imported explicitly from `[11 Settings]`.

The Settings tab reads the folder directly, accepts a pasted absolute path (or
raw JSON), and applies the selected document with **Merge & Sum** or **Replace
Current Database**. Replace writes a `nodeai_safety_snapshot_*` bundle before
touching the live data.

## Data directory

The default is `./nodeai_data/`:

- `events.jsonl` - canonical append-only normalized events.
- `nodeai.db` - SQLite mirror and repair source.
- `nodeai.json` - format metadata.
- `pricing_override.json` - optional external pricing tiers.
- `backup/` - portable exports and the drop-in queue.

Every record carries a machine identifier. Deterministic SHA-256 identity hashes
exclude the machine, so copying or sharing the directory between machines merges
the same events instead of double counting them. Records are upserted by
identity, so streamed token revisions update a row instead of duplicating it.

## Architecture

- `src/core/` - exact `u64` counters, comma/USD formatting, windows, tabs,
  chart selection state, achievements.
- `src/dataset/` - normalized records, machine identity, JSONL + SQLite store,
  harness aggregation, backup export/ingestion, deduplication.
- `src/sources/` - non-blocking 500 ms watcher, harness-specific discovery,
  SQLite and JSONL/JSON collectors with safe stubs for absent locations.
- `src/pricing/` - the reviewable per-million-token catalog, fuzzy
  model-name normalization, family taxonomy, runtime override registry, smart
  unknown-model fallbacks, local compute value, and cache savings. Provider and
  model names live here and in `src/sources/`.
- `src/skills/` - AI-created skill discovery, markdown/frontmatter parsing,
  creator-model inference, invocation counting, built-in sample hierarchy, and
  the flattened tree rows shared by rendering and mouse hit-testing.
- `src/ui/` - truecolor theme, cell canvas with joined Unicode borders, live
  mouse-aware dashboard, interactive charts, plain preview, and snapshot report.

Counters are never abbreviated: `407,529,420` is printed in full and costs use
two decimal places such as `$1,346.50`.

## Tests

```sh
cargo test
cargo clippy --all-targets
```
