# Skyward Image Browser

A Skyward Recovery plug-in that browses shared storage like a file
browser, but shows only sub-folders and image files (`.png`, `.jpg`,
`.jpeg`, any case). Images appear as thumbnails in a grid; tapping one
opens it full-screen.

Built against the current `feat-plugin` branch of
[snowwolf725/skyward](https://github.com/snowwolf725/skyward) (ABI version
1). This plug-in calls the file, directory and bitmap callbacks appended
after the first release, and reads the finger id and count carried in each
touch event, so it needs a host at least that new — an older host's
callback table is shorter and must not be called through the appended
fields.

## Features

- Starts at `/sdcard`; folders first, then images, alphabetical.
  Header shows the current path and counts, with 上層 (up) and 重新整理
  (refresh) buttons. Drag to scroll; the volume keys page up and down.
- Thumbnails are decoded by the plug-in (PNG via the `png` crate, JPEG
  via `zune-jpeg`) and drawn with the host's `bitmap_draw`. A JPEG's
  embedded EXIF thumbnail is used when it is large enough, so a grid of
  camera photos does not decode every full-size picture, and EXIF
  orientation is applied to thumbnails and the full view alike.
- Full-screen viewer: fit to screen, previous/next with the ‹ ›
  buttons, a horizontal swipe, or the volume keys; zoom with the −/+
  buttons or a double tap, then drag to pan. Pinch with two fingers to
  zoom and pan together — the point between the fingers stays under
  them, and the zoom survives until the pinch ends. A pinch never counts
  as a tap or a swipe. Back returns to the grid; in the grid Back climbs
  one folder, and at `/sdcard` it leaves the plug-in.
- Permissions: `display`, `touch-input`, `storage`. The `storage`
  permission is what lets the host resolve paths from `/` instead of
  the plug-in's own folder. The plug-in only ever reads: it opens files
  with `FILE_READ` and never writes or removes anything.

## Limits worth knowing

- The host redraws on input, not continuously, and stops a plug-in
  whose frame takes about two seconds. So each frame decodes visible
  thumbnails within a 900 ms budget and leaves placeholders
  （載入中…); tapping or scrolling loads the next batch. Decoded
  thumbnails are cached (32 MiB, oldest evicted).
- One folder scan reads at most 5000 entries; a single image file over
  96 MiB, or a picture over 60 megapixels, is refused.
- Symlinks are not shown (the host reports them as neither file nor
  directory, and will not follow one out of the capability root), and
  names that are not valid UTF-8 are skipped because paths cross the
  host boundary as UTF-8.
- Animated PNGs show their first frame. Colour profiles are not
  applied; pictures are shown as decoded sRGB.

## Layout

- `src/abi.rs` — the host boundary, copied from Skyward's
  `crates/skyward-plugin/src/abi.rs`; keep the copies in sync when the
  boundary changes. `TouchEvent` carries `finger` and `count` in the bytes
  the old layout left as padding, so the layout stays 12 bytes.
- `src/host.rs` — a safe wrapper over the callbacks for one render:
  drawing, directory listing, chunked file reads.
- `src/image.rs` — PNG/JPEG decoding, EXIF thumbnail and orientation,
  downscaling to RGBA bitmaps. No drawing or file access.
- `src/browser.rs` — filtering, sorting, paths and grid geometry.
- `src/lib.rs` — plug-in state, rendering, touch and keys. Touch and
  key handlers only record intent (the host wants an answer within
  about 50 ms); scanning and decoding happen in `render`. The host sends
  every finger of one report in a batch, so touches are collected by
  finger id and a two-finger pinch is resolved into zoom and pan.
- `resources/plugin.json` — the manifest.
- `src/bin/pack.rs`, `build.sh` — packaging, as in the plug-in example.

## Build

Needs the Android NDK and `cargo-ndk`, as in the example project:

```sh
./build.sh            # writes target/plugin/skyward-plugin-image-browser-0.1.0.zip
```

Install by extracting the zip into `/sdcard/skyward/plugins/image-browser/`
so `plugin.json` and `runtime.so` sit in that folder, then open
圖片瀏覽器 from Skyward's plug-in page.

## Test

```sh
cargo test
```

19 unit tests cover the ABI layout, filtering/sorting/paths/grid
geometry, PNG/JPEG/EXIF decoding against fixtures in `tests/fixtures/`,
and the single-tap, swipe and two-finger pinch touch paths.
