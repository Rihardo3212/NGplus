# NewGame+ design reference

Mockups of the NewGame+ screens. Open any `.html` file in a browser. The sidebar links work, so you can click between screens.

These are **visual targets for the Slint UI**, not code to ship. Match the layout, colors, spacing and wording in `crates/app/ui/*.slint`.

> The mockups are from before the **Mono** look (v0.19): they are still green, and `01-home.html` shows the old Home. The tokens below, `crates/app/ui/theme.slint` and `docs/screenshots` are current.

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

| Token | Value | Use |
|---|---|---|
| Background | `#0F0F11` | Window |
| Sidebar | `#131316` | Navigation |
| Surface | `#18181B` | Cards |
| Surface raised | `#222226` | Chips, active nav item, secondary buttons |
| Border | `#26262B` / `#34343A` | Card borders / control borders |
| Text | `#E4E4E7`, strong `#FFFFFF` | Main text, titles |
| Muted text | `#A1A1AA` | Secondary text |
| Accent | `#F4F4F5` | Primary buttons, progress, active icons, the current step |
| Text on accent | `#0F0F11` | Text on white buttons |
| Accent tint | `#1F1F23`, border `#52525B` | Success / selected backgrounds |
| Warning | `#F5B94A`, tint `#1F1B12`, border `#3A3220` | Warnings, admin shield, the PC Health count |
| Danger | `#FCA5A5`, border `#4A2A2A` | Cancel |

- **Fonts:** Space Grotesk (headings, 600–700), Inter (body, 14 px). Bundle both in the app (both are under the SIL Open Font License); fall back to Segoe UI.
- **Radius:** 8 px controls, 10 px buttons, 12–16 px cards, pill for chips and steps.
- **Spacing:** 24–32 px between sections, 16 px between cards, 20 px card padding.
- **Controls:** minimum 44 px tall. Sidebar is 220 px wide.
- **Icons:** simple 1.8 px stroke icons (home, download arrow, upload arrow, lightning, pulse, shield).
- **Logo:** `assets/logo.svg`, a loop arrow around a plus on a white rounded square. The exe icon is made from it: `cargo run -p ngplus --example make_icon`.
- **Slint:** start from the `fluent-dark` style and override colors with these tokens in one `Theme` global.
