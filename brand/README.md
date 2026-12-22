# Plutos brand (the look is called "Clean")

## The logo

A lowercase **p** with a flat shoulder, whose hole is Pluto's heart, upright. One colour, nothing beside it. It works as a letter, an app icon, and the system menu button; in the full logo it is the first letter of the word.

| File | Use |
|---|---|
| `plutos-lockup-on-dark.svg` / `png/plutos-lockup-on-dark.png` | The whole word on dark backgrounds |
| `plutos-lockup-on-light.svg` / `png/plutos-lockup-on-light.png` | The whole word on light backgrounds |
| `plutos-mark.svg`, `png/plutos-mark-512.png` | The p alone, blue, transparent |
| `plutos-mark-on-dark.svg`, `png/plutos-mark-on-dark-512.png` | The p alone, near-white, transparent |
| `plutos-mark-ink.svg`, `plutos-mark-white.svg` | One-colour versions for print, stamps, embossing and menu bars |
| `plutos-app-icon.svg`, `png/plutos-app-icon-*.png` | App icon, 1024 down to 16 px |

`render-png.sh` draws every PNG again from the SVGs, with the boot menu's and the installer's copies (`os/grub/pikko`, `os/calamares/branding/pikko`) and the README's (`brand/images`). The SVGs of the whole word name the Unbounded font; use the PNGs where it can't load. The same drawing is the Preact component `desktop/ui/src/lib/components/Logo.tsx`; keep them together. Plymouth plays the build from PNG frames that `os/plymouth/render-frames.mjs` renders at package build time (not committed).

At 32 px and under the heart is drawn larger (1.8 instead of 1.5), or it closes up.

### Motion

`desktop/ui/src/lib/logo.css` plays the 1.5 s build once in the sign-in screen, first run and About: one stroke goes up the stem and round the bowl, the heart beats once, and "lutos" rises in, a letter every 60 ms. While the assistant works, the p writes itself again every 2.2 s. Reduced motion shows the finished logo, still. The Plymouth boot screen plays the same build once, then holds; it has no reduce-motion switch.

## Colours

The values and their jobs are in `desktop/ui/src/lib/tokens.css`. `tools/old-colours.mjs` (in CI) keeps the brown ones from coming back.

| Name | Hex | Use |
|---|---|---|
| Page | `#FFFFFF` | Light surfaces |
| Ink | `#12151C` | Text on light; text on the light blue button |
| Quiet | `#666D7C` | Secondary text on light |
| Brand | `#1F4FC4` | The logo on light, main buttons, links |
| Brand on dark | `#8FB0FF` | Main buttons, selection and focus on dark |
| Ground | `#0E1116` | Start-up, lock and sign-in screens, dark apps |
| Dark surface | `#181C24` | Cards and panels on the ground |
| On dark | `#F2F4F8` | The logo and text on dark |
| Quiet on dark | `#9AA3B2` | Secondary text on dark |
| Working | `#178A6C`, on dark `#7BDCC0` | The assistant at work, "this device" |
| Needs you | `#E5484D`, on dark `#FF8E88` | Waiting for your OK, the cloud, warnings |

Colour never carries the meaning alone: there is always a word beside it.

## Type

- **The logo:** Unbounded 500 (OFL, `desktop/fonts/unbounded`), tracking −0.035em, always lowercase. Nothing else uses it.
- **Headings, clocks, interface and body:** Inter (Inter Display from 20 px up).
- **Code:** IBM Plex Mono.

## Rules

- Keep clear space around the logo equal to the width of the p's stem.
- Minimum size: the p 16 px; the whole word 96 px wide.
- Don't stretch, rotate, outline, add shadows, or recolour the logo outside the colours above.
- On a picture, use the white or the ink version, whichever reads better.
- Write the name as **Plutos** in sentences, and **plutos** only in the logo.
