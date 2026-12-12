# GPU charts, one panel per GPU, `g` key — design

Follow-up to `2026-12-12-gpu-panel-design.md`, on branch `feat/gpu-panel`.

## Intent

The GPU view lists every GPU in one long scrolling block and shows only the
current values. The user wants to see GPU readings over time (charts), each
detected GPU in its own panel, a sleeping GPU marked as such, and the view on
`g` like "GPU".

## Decisions (user)

- `g` opens the GPU view. `g` no longer jumps to the first row of lists;
  `Home` does. `G` / `End` still jump to the last row.
- One panel per detected GPU; a GPU that sleeps keeps its panel, marked
  `💤 asleep`.
- Charts for the GPU readings.

## Approach (my calls)

- **History in core.** `raptop_core::history::History` keeps, per GPU, a ring
  buffer of `GpuSample { busy, vram_percent, temperature, power_watts,
  graphics_mhz }` (each `Option`). The key is the PCI slot (else DRM card,
  else name), so the series survive a change of order. A sleeping GPU records
  an all-`None` sample: the charts show a gap, not a made-up zero. A GPU gone
  for `History::FORGET_AFTER` snapshots is dropped, like network interfaces.
- **GPU view.** A grid of bordered panels, one per GPU: side by side when the
  terminal is wide enough (≥ 60 columns per panel), else stacked. Each panel
  has braille line charts at the top (the same look as the CPU charts) for
  the readings the GPU reports — Load, VRAM, Temp, Power, Clock — and below
  them the grouped readings and the process table. `j`/`k` scroll the
  readings of all panels together; the charts stay in place.
- **Dashboard.** Each GPU panel in full form gets one more row: a one-line
  sparkline of the load history, with gaps while asleep.

Considered and dropped: charts only in the dashboard (too little room for
more than load); one scrollable canvas of all panels (ratatui cannot scroll
chart widgets; per-panel text scrolling gets the same result).

## Non-goals

- No per-process GPU history.
- No configurable chart selection.

## Tasks

1. `feat(tui)`: `g` opens the GPU view; `Home` alone jumps to the first row;
   help, README, docs updated. Tests: `g` → `View::Gpu` from the dashboard
   and from list views; `Home` still selects the first process.
2. `feat(core)`: GPU history (`GpuSample`, `History::gpu(key)`,
   `GpuSnapshot::history_key`). Tests: sample per snapshot, asleep → gap,
   forgotten after `FORGET_AFTER`, key fallbacks.
3. `feat(tui)`: GPU view as one panel per GPU with charts. Tests: chart
   runs split at gaps, layout columns by width, only charts with data,
   asleep panel, snapshots.
4. `feat(tui)`: load sparkline row in the dashboard GPU panels. Tests: row
   present in full form, absent in compact; snapshots.
