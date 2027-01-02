// The accessibility pass over Settings: every page in pages.ts opens with a
// realistic answer from the host, throws nothing, and axe finds nothing
// serious or critical. src/lib/mock-appbridge.ts stands in for the app host.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { AboutInfoReply } from "../src/gen/apps/AboutInfoReply";
import type { AccountsListReply } from "../src/gen/apps/AccountsListReply";
import type { AppsDefaultsReply } from "../src/gen/apps/AppsDefaultsReply";
import type { AppsPermissionsReply } from "../src/gen/apps/AppsPermissionsReply";
import type { AppsStartupReply } from "../src/gen/apps/AppsStartupReply";
import type { BinInfoReply } from "../src/gen/apps/BinInfoReply";
import type { BtListReply } from "../src/gen/apps/BtListReply";
import type { DevInfoReply } from "../src/gen/apps/DevInfoReply";
import type { DisplaysReply } from "../src/gen/apps/DisplaysReply";
import type { InputShortcutsReply } from "../src/gen/apps/InputShortcutsReply";
import type { LangInfoReply } from "../src/gen/apps/LangInfoReply";
import type { NotifyRulesReply } from "../src/gen/apps/NotifyRulesReply";
import type { PowerReply } from "../src/gen/apps/PowerReply";
import type { PrintListReply } from "../src/gen/apps/PrintListReply";
import type { SecurityInfoReply } from "../src/gen/apps/SecurityInfoReply";
import type { SoundReply } from "../src/gen/apps/SoundReply";
import type { StorageInfoReply } from "../src/gen/apps/StorageInfoReply";
import type { TimeInfoReply } from "../src/gen/apps/TimeInfoReply";
import type { UpdatesReply } from "../src/gen/apps/UpdatesReply";
import type { WifiListReply } from "../src/gen/apps/WifiListReply";
import { PAGES, type PageId } from "../src/apps/settings/pages";
import { mountApp } from "./harness";

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

// Every page in pages.ts, each with what a computer with a little of
// everything answers: a laptop with Wi-Fi, a paired pair of headphones, a
// printer, two screens and an update that can be undone. The mock answers
// every setting alike (prefs_get), as one whole number. High contrast is
// checked on its own (see contrast.spec.ts), so it is left out here.
const SETTINGS_PAGES: Record<PageId, Record<string, unknown>> = {
  ai: {
    ai_overview: {
      status: { device_only: false, cloud_configured: false, local_model: false, safe_mode: null },
      prefs: {
        cloud_model: "model",
        tone: "brief",
        formality: "friendly",
        assistant_name: "Plutos",
        window_sort: false,
        show_me_how: false,
        notes_cloud: "ask",
        cloud_folders: [],
      },
      spend: { month_cents: 0, cap_usd: 10 },
      tiers: [],
    },
    ai_privacy_dashboard: { cloud_log: [], camera_in_use: [], mic_in_use: [] },
    ai_never_show_list: { defaults: [], mine: [], installed: [] },
    ai_pap_rights: { apps: [], sites: [], damaged: null },
    phone_info: { available: false, on: false, running: false, phones: [], pairing: { state: "idle" } },
  },
  accounts: {
    accounts_list: {
      users: [
        { name: "Asha", you: true, admin: true, picture: null },
        { name: "Ravi", you: false, admin: false, picture: null },
      ],
      sign_in: "Asha signs in with a password.",
    } satisfies AccountsListReply,
  },
  wifi: {
    net_wifi_list: {
      has_wifi: true,
      enabled: true,
      switched_off: false,
      networks: [
        { token: "n1", ssid: "Home", strength: 80, secure: true, active: true, saved: true, metered: false },
        { token: "n2", ssid: "Café", strength: 40, secure: false, active: false, saved: false, metered: false },
      ],
      saved: [{ token: "s1", name: "Office", on: false, metered: false }],
      hotspot_on: false,
    } satisfies WifiListReply,
    net_wired_list: [{ token: "w1", name: "Wired", on: true, metered: false }],
    net_vpn_list: [{ token: "v1", name: "Work VPN", on: false, metered: false }],
    net_proxy_get: { auto: { pac_config: "" } },
  },
  bluetooth: {
    bt_list: {
      has_adapter: true,
      powered: true,
      scanning: false,
      devices: [
        { token: "b1", name: "Headphones", kind: "headphones", paired: true, trusted: true, connected: true, battery: 70 },
        { token: "b2", name: "Speaker", kind: "speaker", paired: false, trusted: false, connected: false, battery: null },
      ],
    } satisfies BtListReply,
  },
  printers: {
    print_list: {
      available: true,
      printers: [
        {
          name: "Office laser",
          state: "idle",
          is_default: true,
          actionable: true,
          ink: [{ name: "Black", percent: 12, low: true }],
        },
        { name: "Kitchen inkjet", state: "offline", is_default: false, actionable: true, ink: [] },
      ],
    } satisfies PrintListReply,
    scan_list: { scanners: [{ token: "s1", name: "Desk scanner" }] },
  },
  displays: {
    displays_list: {
      heads: ["eDP-1", "HDMI-A-1"].map((name, i) => ({
        name,
        label: i === 0 ? "Built-in display" : "Dell U2720Q",
        internal: i === 0,
        enabled: true,
        main: i === 0,
        mirroring: false,
        x: i * 1920,
        y: 0,
        width: 1920,
        height: 1080,
        scale_milli: 1000,
        suggested_scale_milli: 1000,
        mode_id: "1920x1080@60000",
        modes: [{ id: "1920x1080@60000", width: 1920, height: 1080, refresh_mhz: 60000, current: true, preferred: true }],
      })),
      main: "eDP-1",
      arrangeable: true,
    } satisfies DisplaysReply,
  },
  sound: {
    sound_list: {
      outputs: [
        { node: 1, name: "Speakers", default: true },
        { node: 2, name: "Headphones", default: false },
      ],
      inputs: [{ node: 3, name: "Built-in microphone", default: true }],
      apps: [{ node: 4, name: "Music", percent: 60 }],
      volume: 50,
      muted: false,
    } satisfies SoundReply,
  },
  power: {
    power_info: {
      battery: { percent: 64, state: "discharging", health_percent: 91 },
      profile: "balanced",
      profiles: ["power-saver", "balanced", "performance"],
      windows_entry: true,
    } satisfies PowerReply,
  },
  input: {
    input_shortcuts: {
      shortcuts: [
        { id: "ask", label: "Ask Plutos", key_display: "Super+Space", is_default: true },
        { id: "shot", label: "Take a screenshot", key_display: "Print", is_default: false },
      ],
    } satisfies InputShortcutsReply,
  },
  storage: {
    storage_info: {
      used: 112e9,
      total: 256e9,
      plain_words: "You are using 112 of 256 GB.",
      low: false,
      low_words: "",
      drives: [{ label: "USB stick", used: 2e9, total: 16e9, removable: true }],
      old_desktop: null,
    } satisfies StorageInfoReply,
    storage_bin_info: { items: 3, size: 3000, size_words: "3 things, 3 KB", auto_delete_days: 30 } satisfies BinInfoReply,
  },
  appearance: { wallpaper_list: { photos: [] } },
  notifications: {
    notify_rules_list: {
      apps: [{ desktop_id: "org.example.Mail.desktop", name: "Mail", rule: { banners: true, sound: false } }],
    } satisfies NotifyRulesReply,
  },
  accessibility: { access_info: { sticky_keys: false } },
  language: {
    lang_info: {
      languages: [
        { code: "en_IN.UTF-8", endonym: "English (India)" },
        { code: "ta_IN.UTF-8", endonym: "தமிழ்" },
      ],
      language: "en_IN.UTF-8",
      regions: [{ code: "en_IN.UTF-8", endonym: "English (India) IN" }],
      region: "en_IN.UTF-8",
      formats_preview: { number: "1,23,456.78", money: "₹1,23,456.78", date: "25/12/2026", time: "3:30 pm" },
      layouts: [
        { kind: "xkb", id: "us" },
        { kind: "xkb", id: "in+tam" },
      ],
      available_layouts: [
        { id: "us", label: "English (US)" },
        { id: "in+tam", label: "Tamil" },
        { id: "fr", label: "French" },
      ],
      ims: [{ id: "pinyin", label: "Chinese (Pinyin)", on: false }],
      fcitx5_installed: true,
    } satisfies LangInfoReply,
  },
  time: {
    time_info: {
      ntp: true,
      can_ntp: true,
      zone: "Asia/Kolkata",
      zones: ["America/New_York", "Asia/Kolkata", "Europe/London"],
    } satisfies TimeInfoReply,
  },
  apps: {
    apps_defaults_list: {
      rows: [
        {
          kind: "browser",
          label: "Web browser",
          current: "firefox.desktop",
          candidates: [{ desktop_id: "firefox.desktop", name: "Firefox" }],
        },
      ],
    } satisfies AppsDefaultsReply,
    apps_startup_list: {
      apps: [{ desktop_id: "org.example.Chat.desktop", name: "Chat", on: true, locked: false }],
      addable: [{ desktop_id: "org.example.Notes.desktop", name: "Notes" }],
    } satisfies AppsStartupReply,
    apps_permissions: {
      apps: [{ app_id: "org.example.Maps", name: "Maps", grants: [{ table: "location", label: "Location" }] }],
    } satisfies AppsPermissionsReply,
  },
  updates: {
    updates_info: {
      available: true,
      words: "",
      mode: "manual",
      window_from_hour: 1,
      window_to_hour: 5,
      safety_kind: "",
      safety_words: "Each update can be undone.",
      pending: [{ id: "p1", name: "Firefox 141", size_words: "80 MB", whats_new: "Faster pages." }],
      history: [{ id: "u1", name: "Firefox 140", when: "Yesterday", can_go_back: true }],
      safe_steps: ["A copy is kept first."],
      major: null,
    } satisfies UpdatesReply,
    updates_channel_info: { available: true, channel: "stable", version: "0.4.0", words: "" },
  },
  security: {
    security_info: {
      rows: [{ name: "Firewall", state: "On", explanation: "Other computers can't reach this one uninvited." }],
    } satisfies SecurityInfoReply,
  },
  developers: { dev_info: { show_me_how: false, ssh: { enabled: false, active: false } } satisfies DevInfoReply },
  about: {
    about_info: {
      title: "Plutos OS 0.4.0",
      cpu: "8 cores",
      memory: "16 GB",
      model: "ThinkPad",
      memory_words: "16 GB of memory",
      disk: "256 GB",
    } satisfies AboutInfoReply,
  },
};

for (const p of PAGES) {
  test(`Settings, ${p.label}: axe finds nothing serious`, async ({ page }) => {
    const broke: string[] = [];
    page.on("pageerror", (e) => broke.push(e.message));
    await mountApp(page, "settings", {
      page: p.id,
      replies: { prefs_get: { int: 1 }, ...SETTINGS_PAGES[p.id] },
    });
    await expect(page.getByRole("heading", { level: 1, name: p.label })).toBeVisible();
    // The page has drawn what the host answered (each draws its sections then).
    await expect(page.getByRole("heading", { level: 2 }).first()).toBeVisible();
    expect(broke).toEqual([]);
    expect(await serious(page)).toEqual([]);
  });
}
