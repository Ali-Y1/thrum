# Brand

To thrum is to strum strings, and a thrum is the steady hum of machinery at work. The logo is a
lowercase **t** whose crossbar is a vibrating string, on the app's teal.

| File | Use |
|---|---|
| `thrum-icon.svg` | the icon, rounded tile; the source for the favicons and the app icons |
| `thrum-icon-maskable.svg` | full-bleed tile, the mark inside the maskable safe zone (Android, PWA) |
| `thrum-wordmark.svg` | icon and the name, for documents and slides |
| `thrum-icon-512.png`, `thrum-wordmark.png` | the same, rendered |

Colours: tile `#2f7a71` → `#1f4b46` (the apps' `--primary` is `#2c6a63`), mark `#fbf7ee` → `#e3d8bd`.

The PNG (`web/public/favicon.png`) is rendered from the SVGs with
headless Chrome at 1024 px and scaled down; ImageMagick's own SVG renderer drops the gradients.
