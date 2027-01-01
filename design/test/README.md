# Design experiments

Create one `YYYY-MM-DD-test-<topic>/` directory per experiment. Use the actual date and a short purpose in the name. Keep its HTML, scripts, styles, fixtures and other test-only assets together there.

Include a README in that folder with the date, hypothesis, baseline page and revision, relative HTML entry path, differences and current status or result. Use synthetic data. Select the entry explicitly in **B** in [Design review](../index.html).

Keep experiments out of normal navigation, page registries, snapshots, packaging and production builds. Move approved changes into the single current page. Retire obsolete experiments instead of keeping an archive of drafts.
