# Design review entry points

```text
design/index.html (viewport, theme, sample selection and inspection)
  -> app.html (navigation, keeps both windows mounted)
       -> workspace.html + workspace-sample.js
       -> progress.html
```

1. Keep each existing window in one standalone file. Move review controls into the host.
2. Use the production styles and offline fixtures. Preserve the root Vite inputs and the shared sample used by visual and performance tests.
3. Add A/B review to the host only. Load an experiment only when explicitly selected from a dated test folder.
4. Check local loading, navigation, retained state, sample scenarios, themes, window sizes and layout reports. Verify the affected owners and staged selection.

## Checks

The [offline browser check](../../Script/visual/design.test.cjs) runs in headless Chrome on macOS with local files at 100% zoom. It opens the app and both standalone windows, follows the links, checks search and pause persistence, and inspects the audit host at these sizes in both themes.

| Window | Default | Minimum |
| --- | --- | --- |
| Workspace | 1280 × 760 | 860 × 560 |
| Progress | 620 × 500 | 440 × 380 |

At 320 × 560, the workspace is below its supported minimum. The audit must report clipping or overflow. The separate desktop webviews, native windows, transfers and power actions are outside this check.
