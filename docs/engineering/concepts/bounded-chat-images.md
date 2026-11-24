---
title: Bounded Chat Images
description: Format checks, encoded-source limits, and decoded-output budgets for safely displaying provider-supplied raster images in chat.
type: concept
updated: 2026-11-21
references:
  - pkg/zeus/src/chat/fullscreen.rs
  - pkg/zeus/src/chat/transcript.rs
  - pkg/zeus/src/chat/page.rs
  - pkg/zeus/src/chat/view_model.rs
  - pkg/hades/src/labels/chat.rs
  - Cargo.toml
---

Chat images from provider payloads are decoded through a bounded raster pipeline that enforces format preflight and decoded-output caps before admitting frame pixel output. The pipeline validates an encoded-source cap, an aggregate decoded-output budget per image, a format allowlist, and format-specific preflight checks for animated containers.

## Bounds

- **Encoded source**: 1 MiB (1,048,576 bytes) maximum data URI length.
- **Aggregate decoded output**: 100 MiB (104,857,600 bytes) maximum retained RGBA frame output per image. This is a per-image decode budget, not a whole-process cap.
- **Format allowlist**: PNG, JPEG, GIF, WebP only. No SVG, no HTTP/HTTPS URIs, no file:// URIs, no network fetch. Only `data:<mime>;base64,<payload>` where `<mime>` is in the allowlist.

The encoded-source cap is enforced at `image_data_url()` and `is_safe_image_source()` in `view_model.rs`. The decoded-output budget is enforced at `try_safe_data_image_source()` in `fullscreen.rs` via `MAX_DECODED_IMAGE_BYTES`.

## Format-Specific Preflight

### Static PNG/JPEG

`ensure_rgba_dimensions_fit()` in `fullscreen.rs` checks `width * height * 4` before the decoder allocates its output buffer. The decoder's `set_limits()` is set to the per-image budget.

### Animated GIF

`preflight_gif_output()` in `fullscreen.rs` reads all GIF frame headers before the image decoder allocates any raster output. It sums `width * height * 4` per frame (using the canvas dimensions, not the source frame dimensions) and rejects the payload if the aggregate exceeds the budget. Only after preflight passes does `decode_render_image()` call `GifDecoder::into_frames()` and collect frames through `collect_bounded_frames()`, which enforces the aggregate budget again during collection.

### Animated WebP

`preflight_webp_output()` in `fullscreen.rs` checks `width * height * 4 * frame_count` before decoding. `validate_webp_alpha_frame_dimensions()` parses the RIFF container, iterates ANMF chunks, and for each animated frame with ALPH+VP8 validates that the VP8 chunk's encoded dimensions match the ANMF declared dimensions. This is a typed reject that prevents `image-webp` 0.2.4 from hitting a bounds panic when filling the frame output buffer with mismatched dimensions. Budget preflight (`preflight_webp_output`) is a separate check.

## Typed Errors

All decode failures map to `ImageDecodeError` variants in `fullscreen.rs`: `OutputLimit` (budget exceeded), `Decode(ImageError)` (raster decoder rejection), `DataUrl(DataUrlError)` (invalid data URI metadata), `Base64(InvalidBase64)` (invalid base64 payload), `Gif(GifDecodingError)` (GIF frame stream rejection), `WebP(WebPDecodingError)` (WebP frame stream rejection), `WebPFrameDimensions` (ANMF/VP8 dimension mismatch), `InvalidData` (no valid frames). User-facing messages come from `application::labels::chat`.

## GPUI Asset Integration

`SafeImageAsset` in `fullscreen.rs` implements GPUI's `Asset` trait with `type Source = SharedUri` (the data URI string) and `type Output = Result<SafeImageSource, Arc<ImageDecodeError>>`. The `load()` method returns a `Send + 'static` future that avoids capturing `&mut App`. GPUI's asset loading system schedules the future on a background task and caches the result (pending + done) keyed by the original `SharedUri`.

`safe_image_asset()` creates an `Img` with `ImageSource::Custom` that calls `window.use_asset::<SafeImageAsset>(&uri, cx)` to subscribe to the cached decode result. When the decode completes, the closure maps `Result<SafeImageSource, Arc<ImageDecodeError>>` to `Result<Arc<RenderImage>, ImageCacheError>`. `SafeImageSource::render()` returns an `Img` with `ImageSource::Render(Arc::clone(&self.image))`, reusing the decoded pixels without re-decoding.

## Inline / Table / Fullscreen Reuse

All three image presentation paths share the same `SafeImageAsset` and reuse the decoded `Arc<RenderImage>` via GPUI's deduplicated cache:

- **Inline Markdown images**: `SafeImagePlugin` in `fullscreen.rs` (imported by `transcript.rs`) calls `window.use_asset::<SafeImageAsset>(&uri, cx)` and then `source.render()`.
- **Fullscreen image expansion**: `FullscreenView` with `FullscreenContent::Image(SharedUri)` calls `safe_image_asset(uri.clone())` which goes through `use_asset` again.
- **Table images in fullscreen**: `FullscreenTableImagePlugin` calls `use_asset` then `source.render()`.

The `SharedUri` (data URI string) is the cache key, so the same image data URI across inline, fullscreen, and table contexts decodes once and reuses the `Arc<RenderImage>`.

## Thumbnail Sizing

`thumbnail_size()` in `fullscreen.rs` fits each decoded image inside 360×220 px, preserving aspect ratio, capped by the measured transcript width, and never upscaled (`min(360 / width, 220 / height, available_width / width, 1.0)`). Inline and table thumbnails both use it; the corner button opens the full viewport.

## Known Limitation (user-accepted)

An inline image inside a nested list or blockquote can overflow its container. The Kit inline render context does not expose a per-nesting width, so the thumbnail cannot be bounded there. The user accepted this; no Kit fork is planned.

## Render Path Constraints

Decoding happens in `load_safe_image()` which is called by `Asset::load()` and runs on GPUI's asset loading background task. Render paths only call `use_asset()` which subscribes to the cached result and never triggers decode synchronously. No path passes raw provider bytes directly to GPUI's image decoders; all payloads go through the bounded pipeline first.

## Cache Lifetime

GPUI's `App::fetch_asset` (called internally by `window.use_asset`) stores pending and completed decode results in `loading_assets`, keyed by `(AssetTypeId, SharedUri)` hash. This cache persists until `App::remove_asset` is called or the App process tears down. View subscription via `use_asset` only registers a notification callback; view drop does not evict the cached entry. Yach does not call `remove_asset` for `SafeImageAsset`, so decoded `Arc<RenderImage>` entries remain in the process-global cache for the application lifetime. No automatic cleanup or view-refcount-based eviction occurs.

## Testing and Verification

Tests in `fullscreen.rs` and `transcript.rs` verify decode logic, error paths, budget enforcement, and asset reuse. They do not verify native visual rendering correctness. Visual regression testing is a separate concern; these tests confirm the bounded pipeline rejects malformed payloads and reuses decoded pixels, not that GPUI renders them correctly on screen.

## Related

- [UI rules](../../../pkg/zeus/src/application/AGENTS.md)
- [Root rules](../../../AGENTS.md)
