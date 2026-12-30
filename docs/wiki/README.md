# Editing the wiki

The Website workflow publishes the homepage and wiki together. To preview it locally, install Python 3.11 or later with Markdown 3.10 in a virtual environment. From the repository root, run the following with a fresh output directory.

```sh
python -B tools/wiki/build.py _site
python -m http.server 8000 --bind 127.0.0.1 --directory _site
```

Open [the local wiki](http://127.0.0.1:8000/wiki/). The output is disposable. Each build needs an empty destination.

- **tools/wiki/catalogue.py** defines the page order, URLs, summaries, images and sections. Keep published slugs and anchors stable.
- **README.md** at the repository root supplies feature reference chapters. The builder splits them at level two and three headings. If you change a heading or move a section boundary, run the build before pushing.
- **docs/wiki/** contains the layout and handwritten chapters. An entry such as `@tools` uses `tools.md`. Start each topic with a level two heading. Write links relative to the published chapter. Double braces around the exact first cell of a Controls row include that gesture’s explanation.
- **site/wiki/** contains shared styles and search behaviour, plus the standalone multiplayer guide. Its article is indexed at build time.
- The builder reads action labels and defaults from keymap.rs and MCP descriptions from the Rust tool declarations. When changing the declaration format, check the references, search results and links in the preview.

## Screenshots and motion

Use a disposable map and an isolated profile. Turn off the independent MCP view and camera sharing before capture. Check the full frame for camera markers, file paths, hostnames and room keys. Keep only the relevant controls and map area.

Add a lossless still to `site/wiki/media/`. Pair it with a looping WebP named `name-motion.webp` to enable the play button. Keep the two sizes identical. In `walkthroughs.md`, use a heading like `## tools#block` followed by the exercise and an image line like `![Description](../media/name.webp "What to look for.")`. The build appends the exercise to that section. Standalone chapters can use the same image line. Check both play and stop in the small and enlarged views.
