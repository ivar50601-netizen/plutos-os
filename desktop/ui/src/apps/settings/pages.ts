// The pages of Settings, in the order the sidebar shows them (grouped: see
// GROUPS). A page with
// `ready: false` is not shown; each page's task turns its own flag on. The ids
// are the same closed list as the host's SETTINGS_PAGES.
export type PageId =
  | "wifi"
  | "bluetooth"
  | "displays"
  | "sound"
  | "power"
  | "printers"
  | "appearance"
  | "notifications"
  | "ai"
  | "connectors"
  | "accounts"
  | "language"
  | "accessibility"
  | "input"
  | "apps"
  | "storage"
  | "updates"
  | "security"
  | "time"
  | "about"
  | "developers";

export type GroupId = "assistant" | "connections" | "computer" | "you" | "system";

export interface PageInfo {
  id: PageId;
  group: GroupId;
  label: string;
  /** Words the search also matches besides the label ("internet" finds Wi-Fi). */
  keywords: string;
  ready: boolean;
}

/** The sidebar's groups, in order. */
export const GROUPS: { id: GroupId; label: string }[] = [
  { id: "assistant", label: "Assistant" },
  { id: "connections", label: "Connections" },
  { id: "computer", label: "This computer" },
  { id: "you", label: "You" },
  { id: "system", label: "System" },
];

/** The lock screen's clock style row on Appearance. Off until the lock screen
 *  reads `lock-clock-style` (cross-plan request 1, ruling 18). */
export const LOCK_OPTIONS = false;

export const PAGES: PageInfo[] = [
  { id: "ai", group: "assistant", label: "AI & privacy", keywords: "assistant, artificial intelligence, chatbot, cloud, on device, model, gemini, chatgpt, grok, phone, remote, permissions", ready: true },
  { id: "connectors", group: "assistant", label: "Connectors", keywords: "services, calendar, drive, notes, mcp, server, connect, apps, integrations, tools", ready: true },
  { id: "accounts", group: "assistant", label: "Accounts & family", keywords: "users, people, password, sign in, login, profile, picture, child, parent, administrator", ready: true },
  { id: "wifi", group: "connections", label: "Wi-Fi & network", keywords: "internet, network, hotspot, wireless, ethernet, wired, vpn, proxy, connection, online", ready: true },
  { id: "bluetooth", group: "connections", label: "Bluetooth", keywords: "pair, wireless, headphones, devices, speaker, earbuds", ready: true },
  { id: "printers", group: "connections", label: "Printers & scanners", keywords: "print, printing, scan, scanning, paper, ink, document", ready: true },
  { id: "displays", group: "computer", label: "Displays", keywords: "screen, monitor, brightness, resolution, scale, mirror, external, night light, refresh rate", ready: true },
  { id: "sound", group: "computer", label: "Sound", keywords: "volume, audio, speakers, microphone, mic, output, input, alert, mute", ready: true },
  { id: "power", group: "computer", label: "Power & battery", keywords: "battery, charging, sleep, suspend, shut down, lid, energy, performance, saver", ready: true },
  { id: "input", group: "computer", label: "Keyboard, mouse & touchpad", keywords: "keys, shortcuts, typing, pointer, cursor, scroll, trackpad, click, repeat, natural scrolling", ready: true },
  { id: "storage", group: "computer", label: "Storage & Bin", keywords: "disk, drive, space, trash, bin, files, cleanup, usb, free up", ready: true },
  { id: "appearance", group: "you", label: "Appearance", keywords: "theme, dark mode, light mode, accent, colour, color, wallpaper, background, text size, font, lock screen, desktop", ready: true },
  { id: "notifications", group: "you", label: "Notifications & Focus", keywords: "alerts, banners, do not disturb, quiet, focus, mute, badges", ready: true },
  { id: "accessibility", group: "you", label: "Accessibility", keywords: "high contrast, large text, zoom, screen reader, motion, sticky keys, vision, hearing, typing", ready: true },
  { id: "language", group: "you", label: "Language & region", keywords: "locale, keyboard layout, input method, translate, formats, numbers, currency, country, rupees", ready: true },
  { id: "time", group: "you", label: "Date & time", keywords: "clock, timezone, time zone, 24 hour, calendar, ntp, automatic", ready: true },
  { id: "apps", group: "system", label: "Apps", keywords: "default apps, startup, autostart, permissions, camera, microphone, location, programs", ready: true },
  { id: "updates", group: "system", label: "Updates & recovery", keywords: "upgrade, software, restore, roll back, rollback, version, backup, reset", ready: true },
  { id: "security", group: "system", label: "Security", keywords: "lock, password, firewall, encryption, privacy, passkey, fingerprint, auto lock", ready: true },
  { id: "developers", group: "system", label: "For developers", keywords: "code, ssh, remote login, terminal, tools, programming, command line", ready: true },
  { id: "about", group: "system", label: "About", keywords: "version, device name, memory, ram, processor, cpu, system information, specs, serial", ready: true },
];
