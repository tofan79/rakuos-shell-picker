# Hyprland Configuration — Quick Guide

Reload after editing: `SUPER + SHIFT + R`

> **Important for existing users.** This folder is *copied* into your home on
> the first login for each desktop environment. From then on Hyprland reads the
> copy in your own home, so edit the files there. Changes to files you already
> have are **not** overwritten; brand-new files added to the skel (for example
> `~/.config/noctalia/rakuos-plugins.toml`) **are** copied on a later login.

---

## Changing monitors?

**`config/variables.lua`**

```lua
MONITOR1 = "eDP-1"
MONITOR2 = "DP-1"
```

List the outputs available on your machine:

```bash
hyprctl monitors
```

Use the value from the `NAME` column. Leave it empty (`""`) if there is no second
monitor.

These variables are read by:

- `config/monitors.lua` — the output that gets configured
- `config/workspaces.lua` — workspaces 1-5 go to `MONITOR1`, 6-9 to `MONITOR2`
- `PRIMARY_MONITOR` — where launcher, Discord and `.exe` windows are opened

---

## Changing or adding default apps?

**`config/variables.lua`**

```lua
TERMINAL      = "ghostty"
FILE_MANAGER  = "nautilus"
BROWSER       = "firefox"
EDITOR        = "zed"
CALCULATOR    = "gnome-calculator"
MUSIC_PLAYER  = "mpv"
VIDEO_PLAYER  = "mpv"
IMAGE_VIEWER  = "nomacs"
```

`binds.lua` reads these variables, so this is the only file you need to touch —
no need to edit the binds themselves. Session-aware launching goes through the
`launchPrefix` (`uwsm app -- `) defined in `binds.lua`.

---

## Where are the keyboard binds?

**`config/binds.lua`** — every `SUPER + ...` binding is here. `M` stands for
`SUPER`.

Example:

```lua
hl.bind(M .. " + Return", hl.dsp.exec_cmd(launchPrefix .. TERMINAL), { description = "Terminal" })
```

Shortcuts worth knowing:

| Shortcut | Action |
|---|---|
| `SUPER + Return` | Terminal |
| `SUPER + E` / `B` / `N` | File manager / Browser / Editor |
| `SUPER + Space` | App launcher |
| `SUPER + 1..9` | Switch workspace |
| `SUPER + SHIFT + 1..9` | Send window to workspace |
| `SUPER + 0` | `gaming` workspace |
| `SUPER + ALT + W` / `A` | Layout / animation picker (Noctalia plugin) |
| `SUPER + S` | Scratchpad |
| `SUPER + F` / `SHIFT + F` | Fullscreen / maximize |
| `SUPER + SHIFT + S` | Send window to scratchpad |
| `Print` / `SHIFT + Print` | Screenshot region / monitor (Noctalia) |
| `SUPER + ALT` + click-drag / right-drag | Move / resize window (mouse:272 / mouse:273) |
| `SUPER + SHIFT + R` | Reload config |
| `SUPER + SHIFT + O` / `ALT + O` / `CTRL + O` | GloView: overview / desktop mode / all workspaces |

The scripts called by these binds live in `scripts/`:

| Script | Action |
|---|---|
| `focus-dir.sh` / `swap-dir.sh` | Directional focus/swap, adapting to the active layout |
| `gamemode.sh` | Toggle decorative effects (max FPS / restore) |

Screenshot and lock/suspend now use Noctalia directly: `noctalia msg screenshot-region`,
`screenshot-fullscreen`, and `session lock-and-suspend`. OCR, QR scan, and Google Lens
were removed from the default setup.

---

## Gaps, borders, blur, opacity

**`config/decorations.lua`**

```lua
gaps_in  = 5     -- spacing between windows
gaps_out = 10    -- spacing from window to screen edge
border_size = 2 -- border thickness
rounding = 12    -- corner rounding
active_opacity   = 0.9
inactive_opacity = 0.7
```

The `blur` group (`size`, `passes`) and `shadow` are in the same file. **`scale`
is not here** — that lives in `monitors.lua`.

---

## Layouts and animations

- **Layout** — `config/misc.lua`. The active layout is set on the last line
  (`scrolling` by default). `mindset/hypr-layouts` rewrites that line when you
  pick another layout from its panel, so the choice survives reboot.
- **Layout presets** — `layouts/fair.lua` (automatic grid), `layouts/deck.lua`.
  Reachable via `SUPER + ALT + W` (the Noctalia panel).
- **Animations** — `config/animations.lua`. Switch preset by changing one line:

  ```lua
  ANIMATION_PRESET = "optimized" -- air, minimal, rage, smooth, ...
  ```

  The full list is in `config/animations_presets/`. `mindset/hypr-animations`
  rewrites that same line when you pick a preset, so the choice survives reboot.

---

## Bundled plugins (Noctalia)

RakuOS enables these by default through
`~/.config/noctalia/rakuos-plugins.toml` (copied from `/etc/skel` on first
login). No manual setup is required. The same file registers the source:

<https://github.com/tofan79/mindset-noctalia-plugins.git>

| Plugin | API | What it does |
|---|---|---|
| `mindset/hypr-layouts` | 13 | Per-workspace tiling layout picker. Auto-detects your custom `layouts/*.lua` on top of the built-ins |
| `mindset/hypr-animations` | 13 | Animation preset picker, reads `config/animations_presets/` |
| `mindset/better-displays` | 13 | Per-monitor resolution, scale and position from the bar |

`better-displays` writes its changes to `config/monitors.lua` (plus its own JSON
state). It replaces a single-line rule whose output is a literal name such as
`"eDP-1"`. The skel keeps the generic `MONITOR1` form, so on the first change
the plugin appends its own explicit rule; that later rule is the one that takes
effect for that output.

A fourth source, `rakuos`, points to the RakuOS plugin catalog. It is scanned,
but none of its plugins (`desktop-icons`, `global-menu`, `dock`,
`window-decoration`) are enabled by default. Pick them in **Settings → Plugins**.

If you disabled one of them in Settings and want it back:

```bash
noctalia msg plugins enable mindset/hypr-layouts
noctalia msg plugins enable mindset/hypr-animations
noctalia msg plugins enable mindset/better-displays
```

Verify with `noctalia msg plugins list | grep mindset`.

Edits inside a `.luau` plugin file hot-reload. Changes to the manifest
(`plugin.toml`) need a full config reload.

Both pickers are wired in `config/binds.lua`: `SUPER + ALT + W` opens
`mindset/hypr-layouts:panel`, and `SUPER + ALT + A` opens
`mindset/hypr-animations:panel`.

### GloView (Mission Control-style overview)

GloView is installed from the `rakuos` repository (`gloview-git`, 0.3.0) and is
loaded at startup in `hyprland.lua`:

```lua
hl.plugin.load("/usr/lib64/gloview.so")
```

The binds live at the end of `config/binds.lua`, inside a guard so they stay
harmless if the package is ever removed:

| Shortcut | Action |
|---|---|
| `SUPER + SHIFT + O` | Toggle overview |
| `SUPER + ALT + O` | Desktop mode |
| `SUPER + CTRL + O` | All workspaces |

```lua
if hl.plugin.gloview then
    hl.bind(M .. " + SHIFT + O", hl.plugin.gloview.toggle, { description = "Toggle overview" })
    hl.bind(M .. " + ALT + O", hl.plugin.gloview.desktop, { description = "Desktop mode" })
    hl.bind(M .. " + CTRL + O", hl.plugin.gloview.allworkspaces, { description = "All workspaces" })
end
```

Inside the Hyprland config, only those two files reference it. To disable
GloView, comment the `hl.plugin.load` line; the guarded binds then register
nothing and raise no error.


---

## Everything else (if you need it)

| File | Contents |
|---|---|
| `config/inputs.lua` | Mouse sensitivity, touchscreen gestures, natural scroll |
| `config/monitors.lua` | Single-line monitor rule; kept in sync by `mindset/better-displays` |
| `config/windowrules.lua` | Per-app rules: float, size, opacity, auto-routing to the `gaming` workspace |
| `config/autostart.lua` | Runs `noctalia` and `xhost` on Hyprland start. Other autostart apps come from XDG autostart because UWSM manages the session |
| `config/lid.lua` | Close the laptop lid → lock and suspend |
| `config/environment.lua` | Active `XCURSOR_*` / `HYPRCURSOR_*` values; NVIDIA variables are commented out. For UWSM-wide env, edit `~/.config/uwsm/env` |
| `noctalia.lua` | **Generated** — theme colors. Overwritten whenever the theme changes in Noctalia |

---

## When something breaks

Check first:

```bash
hyprctl configerrors
```

Then reload. `SUPER + SHIFT + R` is safe to use even in a broken state, since
`~/.config/hypr` can be restored from git.
