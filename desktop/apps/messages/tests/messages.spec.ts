// Messages' page. The host's answers are canned (src/lib/mock-appbridge.ts
// replies); the real backend is Rust (desktop/apps/messages/backend), tested
// against a local Matrix server by tests/homeserver.sh.
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, mountApp, setReply } from "../../../ui/tests/harness";

const ME = { account: { user: "@rosa:matrix.org", server: "matrix.org" } };
const NOBODY = { account: null };

const FAMILY = "!family:matrix.org";
const SAM = "!sam:matrix.org";
const BOOK = "!book:matrix.org";

const ROOMS = [
  { room: BOOK, name: "Book club", encrypted: true, invited: true, people: 3, last: null, ts: null, assistant: false },
  { room: FAMILY, name: "Family", encrypted: true, invited: false, people: 4, last: "Sunday at 1, at Grandma's?", ts: Date.now(), assistant: false },
  { room: SAM, name: "Sam", encrypted: true, invited: false, people: 2, last: "See you then", ts: Date.now() - 3 * 86_400_000, assistant: true },
];

const chat = (assistant: boolean) => ({
  room: FAMILY,
  name: "Family",
  encrypted: true,
  invited: false,
  people: 4,
  assistant,
  items: [
    { id: "$1", sender: "Anna", mine: false, text: "Sunday at 1, at Grandma's?", ts: Date.now(), encrypted: true },
    { id: "$2", sender: "Rosa", mine: true, text: "I'll bring the cake.", ts: Date.now(), encrypted: true },
    { id: "$3", sender: "Ben", mine: false, text: null, ts: Date.now(), encrypted: true },
  ],
});

async function open(page: Page, state: unknown, extra: Record<string, unknown> = {}) {
  await mountApp(page, "messages", {
    replies: {
      messages_state: state,
      messages_rooms: ROOMS,
      messages_read: chat(false),
      messages_changes: 0,
      messages_send: null,
      messages_join: null,
      messages_set_assistant: null,
      ...extra,
    },
  });
}

const callsNamed = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name);

test("signing in asks only for the server and the user name, and says what isn't supported", async ({ page }) => {
  await open(page, NOBODY, { messages_sign_in: ME });
  await expect(page.getByRole("heading", { name: "Sign in to Matrix" })).toBeVisible();
  await expect(page.getByText("Not supported:")).toBeVisible();
  await expect(page.locator(".note")).toHaveText(
    "Not supported: WhatsApp, Signal and iMessage. They don't let other apps read or send your messages, so Plutos can't connect to them.",
  );
  // The page publishes its own PAP tree, so its secure marks hold.
  await expect.poll(async () => (await callsNamed(page, "pap_open")).length).toBeGreaterThan(0);
  // No password field on the page: the desktop asks for it.
  await expect(page.locator('input[type="password"]')).toHaveCount(0);
  await expect(page.getByLabel("Server")).toHaveValue("matrix.org");
  await page.getByLabel("User name").fill("rosa");
  await page.getByRole("button", { name: "Sign in…" }).click();
  await expect.poll(() => callsNamed(page, "messages_sign_in")).toEqual([
    { call: "messages_sign_in", args: { server: "matrix.org", user: "rosa" } },
  ]);
  await expect(page.getByRole("navigation", { name: "Chats" })).toContainText("@rosa:matrix.org");
});

test("a failed sign-in says why, in the server's words", async ({ page }) => {
  await open(page, NOBODY, { messages_sign_in: { err: "That user name or password isn't right." } });
  await page.getByLabel("User name").fill("rosa");
  await page.getByRole("button", { name: "Sign in…" }).click();
  await expect(page.getByRole("alert")).toHaveText("That user name or password isn't right.");
  await expect(page.getByRole("heading", { name: "Sign in to Matrix" })).toBeVisible();
});

test("chats: invites first, previews hidden from the assistant while a chat is off", async ({ page }) => {
  await open(page, ME);
  const rows = page.getByRole("navigation", { name: "Chats" }).getByRole("listitem");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText("Book club");
  await expect(rows.nth(0)).toContainText("Invited you");
  // Family is off: its preview is secure. Sam is on: its preview isn't.
  await expect(rows.nth(1).locator(".row-last")).toHaveAttribute("data-pap-secure", "");
  await expect(rows.nth(2).locator(".row-last")).not.toHaveAttribute("data-pap-secure");
});

test("a chat is off for the assistant by default, and its words and field are secure", async ({ page }) => {
  await open(page, ME);
  await page.getByRole("button", { name: /Family/ }).click();
  const chatPane = page.getByRole("region", { name: "Family" });
  await expect(chatPane).toContainText("Encrypted · 4 people");
  const sw = page.getByRole("switch", { name: /Let the assistant read this chat/ });
  await expect(sw).toHaveAttribute("aria-checked", "false");
  await expect(sw).toContainText("Off: the assistant can't see or type in this chat.");
  await expect(page.getByRole("log", { name: "Messages" })).toHaveAttribute("data-pap-secure", "");
  await expect(page.getByLabel("Message Family")).toHaveAttribute("data-pap-secure", "");
  await expect(page.getByRole("log")).toContainText("This message can't be read on this computer yet.");

  // Turned on: new, readable elements.
  await setReply(page, "messages_read", chat(true));
  await sw.click();
  await expect.poll(() => callsNamed(page, "messages_set_assistant")).toEqual([
    { call: "messages_set_assistant", args: { room: FAMILY, on: true } },
  ]);
  await expect(sw).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("log", { name: "Messages" })).not.toHaveAttribute("data-pap-secure");
  await expect(page.getByLabel("Message Family")).not.toHaveAttribute("data-pap-secure");
});

test("only the Send button sends the person's words", async ({ page }) => {
  await open(page, ME);
  await page.getByRole("button", { name: /Family/ }).click();
  const field = page.getByLabel("Message Family");
  await field.fill("I'll be there at 1");
  expect(await callsNamed(page, "messages_send")).toEqual([]);
  await page.getByRole("button", { name: "Send" }).click();
  await expect.poll(() => callsNamed(page, "messages_send")).toEqual([
    { call: "messages_send", args: { room: FAMILY, text: "I'll be there at 1" } },
  ]);
  await expect(field).toHaveValue("");
  // An empty field sends nothing: Send is marked unavailable, and Enter does nothing.
  await expect(page.getByRole("button", { name: "Send" })).toHaveAttribute("aria-disabled", "true");
  await field.press("Enter");
  await page.waitForTimeout(300);
  expect(await callsNamed(page, "messages_send")).toHaveLength(1);
});

test("an invite is joined by the person", async ({ page }) => {
  await open(page, ME, {
    messages_read: { room: BOOK, name: "Book club", encrypted: true, invited: true, people: 3, assistant: false, items: [] },
  });
  await page.getByRole("button", { name: /Book club/ }).click();
  await page.getByRole("button", { name: "Join" }).click();
  await expect.poll(() => callsNamed(page, "messages_join")).toEqual([{ call: "messages_join", args: { room: BOOK } }]);
});

test("signing out asks first, and says what is removed", async ({ page }) => {
  await open(page, ME, { messages_sign_out: NOBODY });
  await page.getByRole("button", { name: "Sign out…" }).click();
  const dialog = page.getByRole("dialog", { name: "Sign out of @rosa:matrix.org?" });
  await expect(dialog).toContainText("session, encryption keys and saved messages are removed");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await callsNamed(page, "messages_sign_out")).toEqual([]);
  await page.getByRole("button", { name: "Sign out…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("heading", { name: "Sign in to Matrix" })).toBeVisible();
});

test("new messages: it asks for changes, and reads again when there are some", async ({ page }) => {
  await open(page, ME, { messages_changes: 1 });
  await page.getByRole("button", { name: /Family/ }).click();
  await expect.poll(async () => (await callsNamed(page, "messages_changes")).length).toBeGreaterThanOrEqual(2);
  // After count 1 it asks for what comes after 1, and doesn't spin meanwhile.
  const asked = (await callsNamed(page, "messages_changes")).map((c) => c.args);
  expect(asked[0]).toEqual({ after: 0 });
  expect(asked[1]).toEqual({ after: 1 });
  const n = (await callsNamed(page, "messages_changes")).length;
  await page.waitForTimeout(1500);
  expect((await callsNamed(page, "messages_changes")).length).toBeLessThanOrEqual(n + 2);
});

test("no accessibility problems on the sign-in and chat screens", async ({ page }) => {
  await open(page, NOBODY);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await open(page, ME);
  await page.getByRole("button", { name: /Family/ }).click();
  await expect(page.getByRole("log")).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
});
