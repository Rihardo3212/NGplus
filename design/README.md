# NGplus design reference

Mockups of the NGplus screens. Open any `.html` file in a browser. The sidebar links work, so you can click between screens.

> The mockups are kept as history: they show the first design. Since v0.21 the app looks different. The rules and tokens below, `crates/app/ui/theme.slint` and `docs/screenshots` are current.

## How the app is laid out (v0.21)

- **The reset is the navigation.** Back up → Reset Windows → Restore is one track in the sidebar, with done / next / later. Everything for a PC that is already set up is under *Keep it fresh*.
- **Home is a save slot:** what the backup holds, how full its drive is, and one main button for the next step.
- **One main button per page,** in a bar at the bottom that never scrolls away. The text on the left of it says what happens or where things go.
- **Choose → Preview → Run** looks the same on every page. Nothing runs without its preview.
- **The block meter** is the one decoration, and it always measures something: a drive, a job, a step.
- **Color means something:** cobalt = press or in progress, green = done, amber = read this, red = failed or removed.

| File | Screen | PLAN.md |
|---|---|---|
| `01-home.html` | Home: update banner, status cards, 4 main actions | 2. Screens, 5.10 |
| `02-before-reset.html` | Before reset: backup drive + what to back up | 5.1–5.4 |
| `03-ready-to-reset.html` | Ready to reset: ISO / Reset this PC / USB | 5.11 |
| `04-after-reset.html` | After reset: progress of every step + log | 2. Screens |
| `05-debloat-optimize.html` | Debloat & Optimize: presets + preview | 5.5 |
| `06-pc-health.html` | PC Health: what crept in + cleanup | 5.7 |

Numbers, app names and game names are sample data. Text in `[BRACKETS]` is a placeholder for real values the app fills in.

## Design tokens

All of them live in the `Theme` global in `crates/app/ui/theme.slint`. Text has a contrast of at least 4.5:1, control borders at least 3:1.

| Token | Dark | Light | Use |
|---|---|---|---|
| `background` | `#181B1A` | `#E8EAE9` | Window |
| `sidebar` | `#131615` | `#DBDFDD` | Navigation |
| `surface` | `#212524` | `#F9FAF9` | Cards, the bar at the bottom |
| `surface-raised` | `#2D3331` | `#E9ECEB` | Chips, empty meter blocks |
| `surface-hover` | `#282D2B` | `#F0F2F1` | A card or row under the mouse |
| `border` | `#323937` | `#D0D6D3` | Cards and lines |
| `border-control` | `#6E7B77` | `#7A8782` | Buttons, fields, check boxes |
| `text` | `#E4E9E7` | `#171C1A` | Text |
| `text-muted` | `#A3AEAA` | `#53605B` | Secondary text |
| `accent` | `#4A66F0` | `#2D4FE0` | Main button |
| `accent-hover` | `#3F5AE0` | `#2240C2` | Main button under the mouse |
| `accent-pressed` | `#354DC8` | `#1B35A6` | Main button pressed |
| `on-accent` | `#FFFFFF` | `#FFFFFF` | Text on the main button |
| `accent-text` | `#9DAFFF` | `#2947CC` | Links, meters, the focus ring |
| `accent-tint` | `#242B45` | `#E2E8FC` | Selected cards |
| `accent-border` | `#47568F` | `#A3B3F0` | Border of accent areas |
| `success` | `#63CF9B` | `#1A7A4F` | Done |
| `success-tint` | `#1B2E26` | `#DFF1E8` | Done, background |
| `success-border` | `#2F5745` | `#9CCFB6` | Done, border |
| `warning` | `#E9BB62` | `#835400` | Read this, admin shield |
| `warning-tint` | `#312A1B` | `#FAF0D9` | Warning, background |
| `warning-border` | `#5D4F2C` | `#DDBF80` | Warning, border |
| `danger` | `#FF968B` | `#B02F25` | Failed, removes something |
| `danger-tint` | `#362220` | `#FAE6E3` | Problem, background |
| `danger-border` | `#6B3C37` | `#E2A9A2` | Problem, border |
| `scrim` | `#000000A6` | `#171C1A73` | Behind a question |

- **Fonts:** Bahnschrift (headings and numbers), Segoe UI Variable Text (body, 14 px), Cascadia Mono (logs). All come with Windows 11; nothing is bundled.
- **Radius:** 7 px controls, 12 px cards.
- **Spacing:** 16 px between cards, 20 px inside them, 36 px around the page. Pages are at most 1120 px wide, centered.
- **Controls:** 40 px tall, 32 px for compact ones. The sidebar is 232 px wide.
- **Icons:** simple stroke icons in `crates/app/ui/icons.slint`.
- **Logo:** `assets/logo.svg`, a plus made of five blocks (the block meter, and a D-pad) on cobalt; the green block is what comes next. `assets/logo-small.svg` is the version without gaps for 24 px and smaller. The exe icon is made from both: `cargo run -p ngplus --example make_icon`.
- **Slint:** the `fluent` style; `Theme` sets its light or dark mode.
- **Check it:** `cargo run -p ngplus --example screenshots -- <folder> 1200x820 light all` draws every page and state.
