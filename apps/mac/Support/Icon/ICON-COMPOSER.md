# Liquid Glass icon (needs Xcode 26)

The shipped icon is `../AppIcon.icns`, rendered by `scripts/make-icon.sh` as an
opaque tile that fills Apple's 824 px icon shape. That is meant to keep macOS 26
from putting it on a grey or white backing, but it stays a flat legacy icon: no
Liquid Glass, no dark, clear or tinted variant.

`AppIcon.icon` is the layered source for a proper macOS 26 icon. It was written
by hand on a Mac with Xcode 16.3, so it has never been opened in Icon Composer
or compiled. It holds:

- `icon.json`: solid background `#1f1d1a` (the keycap face), one group
  "Legend" with a neutral shadow.
- `Assets/1-quotes.svg`, `Assets/2-fn.svg`: the white legend as outlines on a
  1024 canvas, moved 44 px down from the icns art because there is no key edge
  under it.

## On a Mac with Xcode 26

1. Open `AppIcon.icon` in Icon Composer (Xcode > Open Developer Tool > Icon
   Composer). If it does not open, make a new file there with background
   `#1f1d1a`, drag in the two SVGs, and save it over `AppIcon.icon`.
2. Check the macOS preview in Default, Dark and Mono. Adjust the legend's scale
   and position for macOS (Composition in the Style inspector) until it reads
   like the icns. Save.
3. Build with the icon compiled in:

       FNSPEAK_ICON_COMPOSER=1 scripts/build-mac.sh

   This runs `actool` on `AppIcon.icon`, copies `Assets.car` into the bundle
   and adds `CFBundleIconName = AppIcon` to its Info.plist. With an older
   Xcode it prints a warning and ships the icns only.
4. Check `build/FnSpeak.app` on macOS 26 and on macOS 14 or 15. Once
   `CFBundleIconName` is set, every version reads the icon from `Assets.car`,
   so older systems get Xcode's generated fallback, not `AppIcon.icns`. If that
   fallback looks wrong, leave `FNSPEAK_ICON_COMPOSER` off.
5. If it all looks right, commit the saved `AppIcon.icon` and make
   `FNSPEAK_ICON_COMPOSER=1` part of the release build.
