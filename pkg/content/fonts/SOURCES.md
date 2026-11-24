# Bundled typography assets

Production font files and their redistribution notices belong in `pkg/content/fonts/`. The valid local TTFs are Lora, Nunito, Merriweather, Roboto, Prompt Regular/SemiBold, Source Serif 4, Literata, Geist, Geist Mono, Source Code Pro, and Fira Code — twelve variable or static base TTF files, plus twenty static Medium (500) and Bold (700) faces and four static Regular (400) faces.

## Static Medium and Bold faces

GPUI's Linux text system loads every face at its default weight (`gpui-pre-wgpu` 0.3.12 `cosmic_text_system.rs`), so a variable font never renders medium or bold. Each variable family, plus Literata, therefore also ships `<Family>-Medium.ttf` and `<Family>-Bold.ttf`: Lora, Nunito, Merriweather, Roboto, SourceSerif4, Literata, Geist, GeistMono, SourceCodePro and FiraCode. They were fetched on 2026-11-17 from the Google Fonts CSS API (`fonts.googleapis.com/css2`, `wght@500;700`), which serves static TrueType instances from `fonts.gstatic.com`, and each was checked to start with the TrueType signature. The variable Nunito (200), Source Code Pro (200), Merriweather (300) and Fira Code (300) files default to a light instance, so `Nunito-Regular.ttf`, `SourceCodePro-Regular.ttf`, `Merriweather-Regular.ttf` and `FiraCode-Regular.ttf` were fetched the same way (`wght@400`) to make normal text render at 400. All static faces share the OFL notices already retained beside each family; no content hashes were compared with upstream repositories.

## Existing study-bundle assets

The Lora, Nunito, Merriweather, Roboto, Prompt, and Source Serif 4 binaries were copied from the approved typography-study bundle. Their adjacent OFL notices are retained here. The following links identify the upstream families, not independently verified provenance for the exact local bytes:

- Lora: https://github.com/google/fonts/tree/main/ofl/lora
- Nunito: https://github.com/google/fonts/tree/main/ofl/nunito
- Merriweather: https://github.com/google/fonts/tree/main/ofl/merriweather
- Roboto: https://github.com/google/fonts/tree/main/ofl/roboto
- Prompt: https://github.com/google/fonts/tree/main/ofl/prompt
- Source Serif 4: https://github.com/google/fonts/tree/main/ofl/sourceserif4

No local binary hashes were compared with these upstream files.

## Literata

The local `Literata-Regular.ttf` is 319,964 bytes, matching the official `googlefonts/literata` listing at `fonts/ttf/Literata-Regular.ttf` (upstream Git blob `b0e7f7accdf2304f19d561acd5f969eb62c9d4fb`, repository commit `0c2761b727a1b3a7cffd313c37f0f5163dfc7a63`). The matching size is not a byte-for-byte verification; no local content hash was computed. The original SIL OFL 1.1 notice and copyright line are retained in `Literata-OFL.txt`.

## Source Code Pro

The local `SourceCodePro-Variable.ttf` is the variable-font TTF of Adobe's Source Code Pro family. The upstream copyright (in `SourceCodePro-OFL.txt`) names Adobe Systems Incorporated as copyright holder. The bundled asset corresponds to the Google Fonts listing of the family (https://github.com/google/fonts/tree/main/ofl/sourcecodepro), not a direct Adobe download, and is not the earlier-rejected Adobe Source Code VF metadata artefact. The SIL OFL 1.1 notice is retained in `SourceCodePro-OFL.txt`. Local asset: `pkg/content/fonts/SourceCodePro-Variable.ttf`; license: `pkg/content/fonts/SourceCodePro-OFL.txt`.

## Geist Mono

The local `GeistMono-Variable.ttf` is the variable-font TTF of the Geist Mono family. The upstream copyright (in `GeistMono-OFL.txt`) names The Geist Project Authors with the repository URL https://github.com/vercel/geist-font. The bundled asset corresponds to the Vercel `geist-font` repository, which hosts the main Geist family alongside its Mono counterpart. The SIL OFL 1.1 notice is retained in `GeistMono-OFL.txt`. Local asset: `pkg/content/fonts/GeistMono-Variable.ttf`; license: `pkg/content/fonts/GeistMono-OFL.txt`.

## Fira Code

The local `FiraCode-Variable.ttf` is the variable-font TTF of the Fira Code family. The upstream copyright (in `FiraCode-OFL.txt`) names The Fira Code Project Authors with the repository URL https://github.com/tonsky/FiraCode. The bundled asset corresponds to the Google Fonts listing of the family (https://github.com/google/fonts/tree/main/ofl/firacode). The SIL OFL 1.1 notice is retained in `FiraCode-OFL.txt`. Local asset: `pkg/content/fonts/FiraCode-Variable.ttf`; license: `pkg/content/fonts/FiraCode-OFL.txt`.

## Geist

The earlier file named `Geist-Regular.ttf` was a GitHub 404 HTML page, not a font. It was moved to `.tmp/sessions/2026-10-27-config-ui-build/evidence/07-theme-catalog/assets/Geist-Regular-invalid-404.html`. The asset specialist supplied `Geist-Variable.ttf` (169,056 bytes), matching the official Google Fonts [`Geist[wght].ttf`](https://raw.githubusercontent.com/google/fonts/ddf386ba1b9fbc6b2c818f1ddcd9148f54ced94b/ofl/geist/Geist%5Bwght%5D.ttf) listing (Git blob `f63f0afc6390323715972b6645115485f37cc9f4`, commit `ddf386ba1b9fbc6b2c818f1ddcd9148f54ced94b`). The size match and official listing do not prove byte-for-byte identity; no local content hash was computed. Its SIL OFL 1.1 notice is retained in `Geist-OFL.txt` from [`ofl/geist/OFL.txt`](https://raw.githubusercontent.com/google/fonts/ddf386ba1b9fbc6b2c818f1ddcd9148f54ced94b/ofl/geist/OFL.txt) (4,387 bytes, Git blob `61f6f4b7853081236aec6407f2dd3c7170997f84`). The invalid HTML that had occupied the license path was moved to the evidence directory. A separate valid static TTF is listed in the pinned Vercel repository at [`fonts/Geist/ttf/Geist-Regular.ttf`](https://raw.githubusercontent.com/vercel/geist-font/b5d164a0c066c2c9bfcd5ab65dd8244551f0ac06/fonts/Geist/ttf/Geist-Regular.ttf) (126,048 bytes, Git blob `71cb8160a35149c54c83f5ea92f034f3bae67e61`); it is not the local asset.

The default Literata + Geist pairing is represented in the catalog, and `Geist-Variable.ttf` is included with the other bundled TTFs. Native family-name availability and rendering still require the deferred CodeBuilder capture. The study's Geist WOFF2 is not substituted. Pinned GPUI `TextSystem::add_fonts` accepts native font data; available TTFs are registered before Kit initialization and first text measurement.
