# Desktop GUI

Clearra has one desktop product surface:

```text
apps/clearra-desktop
  -> Tauri commands
  -> clearra-gui-host
  -> clearra-app
  -> AppResponse
```

The desktop frontend is the SvelteKit application in
`apps/clearra-desktop`. Its Tauri crate in `apps/clearra-desktop/src-tauri`
exposes `run_request`, `validate_request`, `start_job`, `cancel_job`, and
`get_job_events` for search and job control. These commands delegate to
`DesktopTauriCommandBridge` and do not import `clearra-app`, `clearra-core-ffi`,
or C ABI symbols directly. Separate commands manage result pages and
accelerator assets.

## Product Boundary

The UI builds a typed form envelope and invokes a Tauri command. The Rust host
converts the form to `AppRequest`, validates it, calls `AppContext::run`, and
serializes the resulting host `AppResponse`. It never builds CLI text, launches
`clearra.exe`, or parses CLI output.

The desktop entry exposes seven product modes: PC search, setup finder, build
probability, damage, spin finder, the CTK drawer, and Player. The five primary
search modes share the typed request/job boundary; CTK remains a local document
and rendering tool. Player keeps local simulation state and can submit bounded
PC or setup requests through the existing typed finder boundary without a route
change. Setup solution-path expansion uses the same typed setup request with
explicit setup and condition identifiers.

The product build does not contain a native C GUI shell, shell-preview desktop
binary, or fixture response generator. It executes CPU searches through
`clearra-app` and reports backend unavailability explicitly. Starting a search
requires no GPU initialization.

## Jobs

Long-running desktop work is owned by `clearra-gui-host/src/job`. A job emits
started, progress, diagnostic, completed, failed, or cancelled events. A
completed event carries the real host `AppResponse` and the structured search
report used by the browser result components; progress and cancellation events
never expose raw pointers. `get_job_events` returns every queued event in order.
A terminal event joins the worker and releases the queue slot before another job
may start. Cancellation uses a shared token that reaches the CPU search loops
without terminating the process.

Search result state is cleared when an idle or terminal workspace is left, and
tool navigation is disabled while a job or setup path-detail request is active.
This prevents a report from being replayed with another workspace's local board,
height, or aggregation snapshot.

## Render State

Render controls consume the connected exact capability and validated default
PNG-atlas skin. An enabled render request is rejected only when its selected
skin manifest or provenance is invalid. Runtime raw SVG remains forbidden.

## CTK Drawer Navigation

The drawer keeps the current page plus as many as 100 pages on either side in
its preview strip, retaining document endpoints when the middle window is
truncated. Left and Right move exactly one page unless focus is in an editable
control, text composition is active, a modifier is pressed, or another page is
still loading. Preview pages are cached by index so adjacent navigation does not
decode the whole window again.

Clicking a preview preserves that preview's viewport position across the page
change, the reactive preview-window update, and the next paint. The strip uses
stable page keys and disables browser scroll anchoring; this prevents the main
workspace from jumping vertically when a distant frame is selected.

## Player

Player owns a retained fixed-step simulation rather than rebuilding a Svelte
cell tree each frame. Canvas2D rendering uses the shared CTK palette, while
settings, status, and finder results update at lower frequency. Input state is
scoped to the focused Player surface and is released on blur, visibility loss,
route destruction, and page hide.

The settings drawer exposes validated movement, gravity, force-placement,
kick/spin, scoring, key-binding, queue, hold, clutch-clear, and garbage options.
Its finder drawer reuses the current field, hold, and NEXT state: PC search can
use known queue order or order-unknown bag residue for heights up to six rows,
and setup search appears only when the locked field is empty.

## Verification

Run:

```powershell
powershell -NoProfile -File scripts/clearra.ps1 -Task DesktopHost -ExecutionSurface Trusted
```

This checks the GUI host library, launches the existing GUI host contract test,
compiles the Tauri crate, builds the SvelteKit frontend, and runs the U6
architecture gate. This is the one desktop product surface gate.
