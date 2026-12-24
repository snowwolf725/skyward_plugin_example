# Skyward KernelSU Modules

A Skyward Recovery plug-in that manages KernelSU modules under
`/data/adb/modules` from recovery.

- Lists every module folder, reading name, version, author, and
  description from its `module.prop`.
- The switch toggles the empty `disable` marker file (on = enabled,
  off = disabled); the remove button toggles the empty `remove`
  marker file and becomes 取消移除 while it exists.
- Changes take effect at the next boot, as KernelSU applies them;
  a removal can be cancelled before rebooting.
- Drag to scroll, or use the volume keys.

Built against the Skyward `feat-plugin` ABI (`0898702`); needs the
`storage` permission so the host resolves paths from `/`, and `/data`
must be decrypted/mounted for the module list to appear.

Build: `./build.sh` (needs cargo-ndk and an Android NDK), producing an
install zip with `plugin.json` and `runtime.so`. Install by extracting
to `/sdcard/skyward/plugins/ksu-modules/`.
