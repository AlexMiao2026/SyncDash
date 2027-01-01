# SyncDash design

Open [Design review](index.html) from disk. The [app](app.html) also works directly, without review controls. Both use synthetic data and never invoke the sync engine, power settings or native IPC.

```text
index.html  -> app.html -> workspace.html
                       -> progress.html
              <- active window measurements
A/B         -> independent app windows or an explicitly selected experiment
```

## Current files

| Files | Responsibility |
| --- | --- |
| [index.html](index.html), [host.js](host.js), [host.css](host.css) | Review toolbar, sample and theme selection, window dimensions and findings. **Open app** starts a new session with the selected window, theme and sample. |
| [compare.js](compare.js) | A/B controls and isolated comparison frames. Only the review host loads this script. |
| [app.html](app.html), [app.js](app.js), [app.css](app.css) | Keep both windows mounted and show one at a time. Choose **Progress** in the workspace footer and **‹ SyncDash** to return. Search, filters and pause state survive navigation within the session. |
| [workspace.html](workspace.html), [workspace.js](workspace.js), [workspace.css](workspace.css) | Jobs, roots, Compare, Run Scope, log panels and simulated review dialogs. The page imports [desktop styles](../Dev/typescript/styles.css). |
| [workspace-sample.js](workspace-sample.js) | Sample jobs and files shared with the desktop visual and performance fixtures. |
| [progress.html](progress.html), [progress.js](progress.js), [progress.css](progress.css) | Transfer snapshots, charts, pause, stop, errors and simulated completion actions. The page imports [progress styles](../Dev/typescript/styles/progress.css). |
| [tokens.css](tokens.css) | Shared desktop palette, type and navigation link styles. |
| [preview.js](preview.js) | Connect each window to its parent through messages. Apply the theme and selected sample, then report the rendered window size and clipping to the host through the app. |

Keep one current HTML file per window. Both windows open independently. Update the corresponding file in place and use Git for previous revisions. The repository root HTML files are production Vite inputs.

## Check a window

Select a window, sample, theme and size. The default and minimum presets use the [desktop dimensions](../docs/local-development.md#design-and-visual-checks). Enter custom width and height in CSS pixels to check breakpoints. The stage scrolls when the requested viewport exceeds the available space.

**Check layout** lists document overflow and clipped boxes in the active window. Scrollable areas are allowed. An ellipsis may be intentional. Inspect the text and controls in context. These measurements cannot verify native rendering, contrast or keyboard access.

## Compare an experiment

Choose **A/B** in the review toolbar. A and B start as independent previews of the current design. Edit the two widths independently to compare breakpoints. Choose **Link sizes** to match B to A. **Fit** scales the display while **100% · Scroll** preserves the pixel size. The previews start fresh and do not copy live edits or filters from the main session.

To compare a debug design, enter its relative HTML path in **B test**, using `test/YYYY-MM-DD-test-<topic>/<entry>.html`. Choose **Load test** and check that B loaded the intended file. **Use app** restores the current design. **Close** returns to the original session. Follow the [experiment rules](test/README.md). Current pages and build inputs never discover test folders automatically. Record the outcome with the experiment. Apply approved changes to the current page and retire completed drafts.
