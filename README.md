# Baalert

Baalert is a customizable desktop pet that delivers animated reminders without
interrupting your workflow. It is built with Tauri, React, and TypeScript.

## Habits · 0.3.0

Add habits on the **Habits** page, then check them off each day. Each card shows
the last seven days and your streak; click a day to correct it.

Give a habit a time and your pet reminds you every day:

1. The first reminder is an ordinary bubble. Closing it asks whether you did it,
   with **I did it** and **Later**.
2. If the habit still isn't tracked after the delay you chose, the pet reminds
   you again and runs around the screen for up to a minute. Point at it to make it
   stop. This repeats until you track the habit or the day ends.
3. Once tracked, the pet thanks you, tells you how many reminders it took, and
   walks back to where it was.

A reminder can also be linked to a habit with **Habit to track**. It then follows
up the same way, and stays quiet for the rest of the day once the habit is done.

## Pet tools · 0.3.0

Click the pet to open its tools. Dragging still moves the pet. The attached panel
stays above other apps, including macOS fullscreen spaces, and has four tabs. The
dashboard button beside them opens the main window.

- **Clipboard** keeps recent copied text, with search, copy, remove,
  clear, and a pause switch. Complete CSS color values also appear in colors:
  hex, RGB/RGBA, HSL/HSLA, HWB, Lab/LCH, OKLab/OKLCH, and named colors.
- **Colors** lists your saved colors. **Pick** opens a screen eyedropper. Click a
  color row to copy its original code.
- **Images** holds up to 15 images you add or drop onto any part of the tools
  panel. Turn on **Drop images on your pet** to drop them straight onto the pet
  too. Image files and browser image links are supported. Drag a thumbnail into another app as many
  times as you need; the held copy stays in Baalert.
- **Screenshots** keeps the latest five captures or copied images, with
  timestamps.

Use **Capture** in Screenshots to select a region on macOS or open
Windows Snipping Tool. Screenshots copied using the system screenshot tool also
arrive automatically while clipboard capture is enabled. On macOS, hold Control
with the screenshot shortcut to copy the capture. Baalert does not watch or scan
your screenshot folder; screenshots saved only to disk are not imported.

History is stored locally and survives restarts. Text and color histories retain
up to 100 entries. Images are stored as independent copies, so removing an entry
does not delete its original file. Supported images are PNG, JPEG, GIF, WebP,
BMP, and TIFF, up to 40 MB each. Screen picking uses the native macOS sampler or
the Windows webview eyedropper; Linux can collect copied color codes and images.

## Development

- [VS Code](https://code.visualstudio.com/) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)

Install dependencies and start the desktop app:

```sh
pnpm install
pnpm tauri dev
```

## Releases

Every push and pull request runs the frontend build and Rust tests. Version tags
build draft GitHub releases for macOS Apple Silicon, macOS Intel, and Windows.

Before releasing, update the version in `package.json`, `src-tauri/Cargo.toml`,
and `src-tauri/tauri.conf.json`. Then create and push the matching tag:

```sh
git tag v0.3.0
git push origin v0.3.0
```

Review the generated draft release on GitHub and publish it to make it available
to the in-app updater.
