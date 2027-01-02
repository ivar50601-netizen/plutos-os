// Mail's page. The host's answers are canned (src/lib/mock-appbridge.ts
// replies); the real backend is Rust (desktop/apps/mail/backend), tested
// against the practice mail server.
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, mountApp, setReply } from "../../../ui/tests/harness";

const ACCOUNT = {
  id: "asha@example.org",
  name: "Asha Rao",
  address: "asha@example.org",
  imap_host: "imap.example.org",
  smtp_host: "smtp.example.org",
};

const FOLDERS = {
  folders: [
    { id: "INBOX", name: "Inbox", role: "inbox" },
    { id: "Sent", name: "Sent", role: "sent" },
    { id: "Drafts", name: "Drafts", role: "drafts" },
    { id: "Trash", name: "Trash", role: "trash" },
    { id: "Caf&AOk-", name: "Café", role: "other" },
  ],
};

const now = Math.floor(Date.now() / 1000);

const LIST = {
  total: 3,
  messages: [
    { uid: 102, from: "Rosa Marin", from_address: "rosa@example.org", subject: "Saturday at the bakery", date: now, seen: false },
    { uid: 101, from: "Northwind Bank", from_address: "news@northwind.example.com", subject: "Your December statement", date: now, seen: false },
    { uid: 100, from: "Library", from_address: "desk@library.example.org", subject: "Two books are due on Monday", date: now - 86400 * 400, seen: true },
  ],
};

const PLAIN = {
  uid: 102,
  subject: "Saturday at the bakery",
  from: "Rosa Marin",
  from_address: "rosa@example.org",
  to: ["Asha Rao <asha@example.org>"],
  cc: [],
  date: now,
  message_id: "saturday@example.org",
  text: "Hi Asha,\n\nSaturday works for me. Shall we meet at ten?\n\nRosa",
  html: null,
  links: [],
  remote_pictures: 0,
  attachments: [{ name: "order-list.pdf", size: 86016 }],
};

// The formatted part as the backend sends it: a tree, never markup. A tag
// the page doesn't know (here, what a slip in the backend's cleaning could
// let through) is drawn as its words only.
const p = (...children: unknown[]) => ({ tag: "p", link: null, children });
const HTML = {
  ...PLAIN,
  uid: 101,
  subject: "Your December statement",
  from: "Northwind Bank",
  from_address: "news@northwind.example.com",
  to: ["asha@example.org"],
  message_id: null,
  text: "Your statement is ready.",
  html: [
    p("Your statement is ready"),
    { tag: "img", link: null, children: [] },
    { tag: "script", link: null, children: ["document.title = 'ran'"] },
    p({ tag: "a", link: 0, children: ["See your statement"] }, " and ", { tag: "a", link: null, children: ["no address"] }),
  ],
  links: ["https://northwind-statements.example.net/s?id=4410"],
  remote_pictures: 2,
  attachments: [],
};

const REPLIES = {
  mail_accounts: { accounts: [ACCOUNT] },
  mail_folders: FOLDERS,
  mail_list: LIST,
  mail_read: PLAIN,
  mail_send: { kept_copy: true },
  mail_open_link: null,
  mail_account_remove: null,
  mail_account_password: { account: ACCOUNT },
  mail_account_add: { account: ACCOUNT },
};

async function open(page: Page, replies: Record<string, unknown> = {}) {
  await mountApp(page, "mail", { replies: { ...REPLIES, ...replies } });
}

const callsOf = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name);

test("with no account it asks for one, and never for the password in the page", async ({ page }) => {
  await open(page, { mail_accounts: { accounts: [] }, mail_account_add: { account: null } });
  await expect(page.getByRole("heading", { name: "Add a mail account" })).toBeVisible();
  await expect(page.locator('input[type="password"]')).toHaveCount(0);
  await page.getByLabel("Your name").fill("Asha Rao");
  await page.getByLabel("Email address").fill("asha@example.org");
  await page.getByLabel("Incoming mail (IMAP) server").fill("imap.example.org");
  await page.getByLabel("Outgoing mail (SMTP) server").fill("smtp.example.org");
  // The user name follows the address until it is typed in.
  await expect(page.getByLabel("User name")).toHaveValue("asha@example.org");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect.poll(() => callsOf(page, "mail_account_add")).toEqual([
    {
      call: "mail_account_add",
      args: {
        account: {
          name: "Asha Rao",
          address: "asha@example.org",
          imap_host: "imap.example.org",
          imap_port: 993,
          smtp_host: "smtp.example.org",
          smtp_port: 465,
          user: "asha@example.org",
        },
      },
    },
  ]);
  // Cancel in the host's box: nothing was saved, and it says so.
  await expect(page.getByRole("status")).toHaveText("Nothing was saved.");

  await setReply(page, "mail_account_add", { err: "imap.example.org didn't accept the user name or app password." });
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("alert")).toHaveText("imap.example.org didn't accept the user name or app password.");
});

test("the inbox: folders, the newest mails, new ones in bold", async ({ page }) => {
  await open(page);
  const folders = page.getByRole("navigation", { name: "Folders" });
  await expect(folders.getByRole("button")).toHaveText(["Write", "Inbox2", "Sent", "Drafts", "Trash", "Café", "Accounts"]);
  await expect(folders.getByRole("button", { name: /^Inbox/ })).toHaveAttribute("aria-current", "true");
  await expect(page.getByText("2 new")).toBeVisible();
  const rows = page.locator(".mail-row");
  await expect(rows).toHaveCount(3);
  await expect(page.locator(".mail-row.unseen")).toHaveCount(2);
  await expect(rows.nth(0)).toHaveAccessibleName(/^New\. Rosa Marin: Saturday at the bakery, \d\d:\d\d$/);
  await expect(rows.nth(2).locator(".mail-top .small")).toHaveText(/^\d{1,2} [A-Z][a-z]{2} \d{4}$/);
  expect(await callsOf(page, "mail_list")).toEqual([{ call: "mail_list", args: { account: ACCOUNT.id, folder: "INBOX" } }]);

  await page.getByRole("button", { name: "Café" }).click();
  await expect.poll(async () => (await callsOf(page, "mail_list")).at(-1)).toEqual({
    call: "mail_list",
    args: { account: ACCOUNT.id, folder: "Caf&AOk-" },
  });
});

test("a plain mail is read as text, and marked read in the list", async ({ page }) => {
  await open(page);
  await page.locator(".mail-row").first().click();
  const reader = page.getByRole("article");
  await expect(reader.getByRole("heading", { name: "Saturday at the bakery" })).toBeVisible();
  await expect(reader).toContainText("Rosa Marin <rosa@example.org> · to you");
  await expect(reader.locator(".body.text")).toHaveText(PLAIN.text);
  await expect(reader.getByRole("radiogroup")).toHaveCount(0);
  await expect(reader).toContainText("1 attachment: order-list.pdf, 84 KB");
  await expect(page.locator(".mail-row.unseen")).toHaveCount(1);
  expect(await callsOf(page, "mail_read")).toEqual([{ call: "mail_read", args: { account: ACCOUNT.id, folder: "INBOX", uid: 102 } }]);
});

test("a formatted mail loads no picture, runs nothing, and shows a link's address before it opens", async ({ page }) => {
  const outside: string[] = [];
  page.on("request", (r) => {
    if (!r.url().startsWith("http://127.0.0.1")) outside.push(r.url());
  });
  await open(page, { mail_read: HTML });
  await page.locator(".mail-row").nth(1).click();
  const reader = page.getByRole("article");
  await expect(reader.getByRole("status")).toHaveText(
    "2 pictures from the internet are hidden, because they can tell the sender you opened this.",
  );
  // In an element of its own: the PAP tree reads a Status's words from it.
  await expect(reader.locator('[role="status"] > span:not([aria-hidden])')).toHaveText(
    "2 pictures from the internet are hidden, because they can tell the sender you opened this.",
  );
  // Both parts: plain text first (SPEC-0034), the formatted one a press away.
  await expect(reader.getByRole("radio", { name: "Plain text" })).toHaveAttribute("aria-checked", "true");
  await expect(reader.locator(".body.text")).toHaveText("Your statement is ready.");
  await reader.getByRole("radio", { name: "Formatted" }).click();
  await expect(reader.locator(".body.html")).toContainText("Your statement is ready");
  await expect(reader.locator(".body.html script, .body.html img")).toHaveCount(0);
  await expect(reader.getByRole("link")).toHaveCount(1);
  await page.waitForTimeout(300);
  expect(outside).toEqual([]);
  expect(await page.title()).not.toBe("ran");

  await reader.getByRole("link", { name: "See your statement" }).click();
  const ask = page.getByRole("dialog", { name: "Open this link in the browser?" });
  await expect(ask).toContainText('The link says “See your statement” and goes to:');
  await expect(ask).toContainText("https://northwind-statements.example.net/s?id=4410");
  expect(await callsOf(page, "mail_open_link")).toEqual([]);
  await ask.getByRole("button", { name: "Cancel" }).click();
  await expect(ask).toHaveCount(0);
  expect(await callsOf(page, "mail_open_link")).toEqual([]);

  await reader.getByRole("link", { name: "See your statement" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Open" }).click();
  await expect.poll(() => callsOf(page, "mail_open_link")).toEqual([{ call: "mail_open_link", args: { link: 0 } }]);
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await reader.getByRole("radio", { name: "Plain text" }).click();
  await expect(reader.locator(".body.text")).toHaveText("Your statement is ready.");
});

test("writing: nothing is sent until Send is pressed and the person says yes", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Write" }).click();
  const write = page.getByRole("region", { name: "New mail" });
  await expect(write).toContainText("Asha Rao <asha@example.org>");
  await write.getByLabel("To").fill("rosa@example.org, dev@example.org");
  await write.getByLabel("Subject").fill("Saturday");
  await write.getByLabel("Message").fill("Ten is good.\n\nAsha");
  await write.getByRole("button", { name: "Send…" }).click();
  const ask = page.getByRole("dialog", { name: "Send this mail?" });
  await expect(ask).toContainText("To rosa@example.org, dev@example.org");
  await expect(ask).toContainText("From asha@example.org, through smtp.example.org");
  await expect(ask.getByRole("button", { name: "Send" })).toBeFocused();
  await ask.getByRole("button", { name: "Keep writing" }).click();
  expect(await callsOf(page, "mail_send")).toEqual([]);

  await write.getByRole("button", { name: "Send…" }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await callsOf(page, "mail_send")).toEqual([]);

  await write.getByRole("button", { name: "Send…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect.poll(() => callsOf(page, "mail_send")).toEqual([
    {
      call: "mail_send",
      args: {
        account: ACCOUNT.id,
        draft: { to: ["rosa@example.org", "dev@example.org"], cc: [], subject: "Saturday", body: "Ten is good.\n\nAsha", in_reply_to: null },
      },
    },
  ]);
  await expect(page.getByRole("status")).toHaveText("Sent. A copy is in Sent.");
});

test("a send the server refuses says why, and the mail stays written", async ({ page }) => {
  await open(page, { mail_send: { err: "smtp.example.org didn't take this mail. Check the addresses, then try again." } });
  await page.getByRole("button", { name: "Write" }).click();
  const write = page.getByRole("region", { name: "New mail" });
  await write.getByLabel("To").fill("rosa@example.org");
  await write.getByRole("button", { name: "Send…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect(page.getByRole("alert")).toHaveText("smtp.example.org didn't take this mail. Check the addresses, then try again.");
  await expect(write.getByLabel("To")).toHaveValue("rosa@example.org");
});

test("Reply starts a mail to the sender, about the same thing", async ({ page }) => {
  await open(page);
  await page.locator(".mail-row").first().click();
  await page.getByRole("button", { name: "Reply" }).click();
  const write = page.getByRole("region", { name: "New mail" });
  await expect(write.getByLabel("To")).toHaveValue("rosa@example.org");
  await expect(write.getByLabel("Subject")).toHaveValue("Re: Saturday at the bakery");
  await write.getByRole("button", { name: "Send…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect.poll(async () => (await callsOf(page, "mail_send"))[0]?.args).toMatchObject({
    draft: { in_reply_to: "saturday@example.org", subject: "Re: Saturday at the bakery" },
  });
});

test("a password the provider turned off is typed again in the host's box", async ({ page }) => {
  await open(page, { mail_list: { err: "imap.example.org didn't accept the user name or app password." } });
  await expect(page.getByRole("alert")).toContainText("imap.example.org didn't accept the user name or app password.");
  await setReply(page, "mail_list", LIST);
  await page.getByRole("button", { name: "Type the app password again…" }).click();
  await expect.poll(() => callsOf(page, "mail_account_password")).toEqual([
    { call: "mail_account_password", args: { account: ACCOUNT.id } },
  ]);
  await expect(page.locator(".mail-row")).toHaveCount(3);
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("removing an account asks first and says what goes", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Accounts" }).click();
  await page.getByRole("button", { name: "Remove asha@example.org…" }).click();
  const ask = page.getByRole("group", { name: "Remove asha@example.org?" });
  await expect(ask).toContainText("deletes its app password from the keyring. The mail stays on the server.");
  await ask.getByRole("button", { name: "Keep it" }).click();
  expect(await callsOf(page, "mail_account_remove")).toEqual([]);
  await page.getByRole("button", { name: "Remove asha@example.org…" }).click();
  await setReply(page, "mail_accounts", { accounts: [] });
  await page.getByRole("group").getByRole("button", { name: "Remove", exact: true }).click();
  await expect.poll(() => callsOf(page, "mail_account_remove")).toEqual([
    { call: "mail_account_remove", args: { account: ACCOUNT.id } },
  ]);
  await expect(page.getByRole("heading", { name: "Add a mail account" })).toBeVisible();
});

test("no serious accessibility problems", async ({ page }) => {
  await open(page, { mail_read: HTML });
  await page.locator(".mail-row").nth(1).click();
  await page.getByRole("article").waitFor();
  const r = await new AxeBuilder({ page }).analyze();
  const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id);
  expect(bad).toEqual([]);
});
