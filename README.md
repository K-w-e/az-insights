# az-insights

Terminal UI (Rust + [Ratatui](https://ratatui.rs)) for browsing **Azure Application Insights** logs
with your local Azure CLI login.

- **Left:** every Application Insights resource reachable from the subscriptions of your
  `az login` session, grouped by subscription, with live filtering.
- **Right:** tabs per telemetry table (All, Requests, Traces, Exceptions, Dependencies, Events,
  Page views, Availability, Metrics) plus a free **KQL** editor, a timeline of the selected
  range, a scrollable results grid and a detail view with all fields (JSON pretty-printed).

## Screenshots

![All telemetry](docs/screenshot-logs.png)

![Requests](docs/screenshot-requests.png)

![Row details](docs/screenshot-details.png)

## Requirements

- Rust 1.85+ (edition 2024)
- [Azure CLI](https://learn.microsoft.com/cli/azure/) logged in (`az login`)
- Read access to the Application Insights resources (e.g. *Reader* / *Monitoring Reader*)

## Build & run

```sh
cargo build --release
./target/release/az-insights
```

## How it works

| Step | Mechanism |
| --- | --- |
| Identity | `az account show`, `az account list` (enabled subscriptions, all logged-in tenants) |
| Tokens | `az account get-access-token --resource … --tenant …`, cached until close to expiry |
| Discovery | ARM `GET /subscriptions/{id}/providers/Microsoft.Insights/components` (api-version 2020-02-02) |
| Queries | `POST https://api.applicationinsights.io/v1/apps/{appId}/query` with the selected `timespan` |

No credentials are stored; nothing is written to disk.

## Key bindings

Press `?` in the app for the full list.

| Keys | Action |
| --- | --- |
| `Tab` | switch focus resources ↔ logs |
| `/` | filter resources (left) / full-text search in logs (right) |
| `Enter` / double-click | open resource / row details |
| `← →` `[ ]` `1…9 0` | change table tab (`0` = KQL) |
| `< >` `+ -` `w` | select column, widen / narrow it, reset widths (or drag the header edge) |
| `o` | all telemetry sharing the selected row's `operation_Id` (`Esc` leaves it) |
| `x` | clear filters |
| `r` / `F5`, `a` | refresh, toggle auto-refresh (15 s) |
| `y` / `Y` | copy row as JSON / copy current query |
| `e` | open the generated query in the KQL editor |
| `z`, `M` | hide/show the sidebar, toggle mouse capture |
| `q` | quit |

### Time range (UTC)

| Keys | Action |
| --- | --- |
| `t` / `T` | next / previous preset (15m … 30d) |
| `d` | custom range: `45m`, `2026-11-26 14:00 .. 15:30`, `14:00 +30m`, `yesterday 09:00 .. 18:00`, `-3h .. -1h` |
| `(` / `)` | move the window earlier / later by half its length |
| drag on the timeline | zoom on the selected interval |
| `=` on a timestamp cell | ±5 minutes around that row |

### Filters

| Keys | Action |
| --- | --- |
| `s`, `f`, `n` | minimum severity, errors only, row limit |
| `=` / `!` | keep / exclude the value of the selected cell (or detail field) |
| `v` | top 50 values of the selected column with counts → pick one to filter |
| `F` | manage value filters: add (`column op value`), remove, negate |
| click a filter chip | remove it |

Value filters support `== != contains !contains > >= < <=` and keys of dynamic columns
(`customDimensions.HTTP_METHOD == GET`). They apply to every built-in tab; columns missing in a
table never cause query errors (`column_ifexists`).

### Mouse

Click resources, tabs, filter-bar items and rows; double-click a row for details; wheel scrolls
rows (Shift+wheel: columns); drag column header edges to resize; drag on the timeline to zoom.
Press `M` to release the mouse for native text selection.

## Notes

- Timestamps are shown in UTC.
- Clipboard uses `pbcopy` / `wl-copy` / `xclip` / `xsel`, falling back to the OSC 52 escape sequence.

## Development

```sh
cargo test
cargo clippy --all-targets
```
