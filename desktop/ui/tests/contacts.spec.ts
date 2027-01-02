// Contacts. The host's answers are canned; the real host is app-host/src/apps/contacts.rs.
import { expect, type Page, test } from "@playwright/test";
import type { ContactForm } from "../src/gen/apps/ContactForm";
import type { ContactsPreview } from "../src/gen/apps/ContactsPreview";
import type { ContactsView } from "../src/gen/apps/ContactsView";
import { appCalls, emitApp, mountApp, setReply, stopClock } from "./harness";

const ANA: ContactForm = {
  id: "ana",
  first: "Ana",
  last: "Pires",
  shown: "",
  company: "Rua Bakery",
  title: "Baker",
  phones: [
    { at: 0, kind: "mobile", label: "", value: "555 0101" },
    { at: 1, kind: "own", label: "Shop", value: "555 0102" },
  ],
  emails: [{ at: 0, kind: "work", label: "", value: "ana@example.com" }],
  links: [],
  addresses: [{ at: 0, kind: "home", label: "", street: "1 Rua Nova", city: "Porto", region: "", postcode: "4000", country: "Portugal" }],
  birthday: { day: 2, month: 4, year: "1990" },
  note: "Likes rye",
};
const PEOPLE = [
  { id: "ana", name: "Ana Pires", line: "555 0101" },
  { id: "bo", name: "<b>Bo</b> Lindqvist", line: "bo@example.com" },
  { id: "cy", name: "Cy Adeyemi", line: "" },
];

const view = (people = PEOPLE, more: Partial<ContactsView> = {}): ContactsView => ({ people, total: people.length, same: 0, draft: null, ...more });
const NOBODY = view([]);
/** What the host found in a file. */
const file = (more: Partial<ContactsPreview> = {}): ContactsPreview => ({
  id: "file-1",
  from: "team.vcf",
  message: "1 person is here already.",
  adds: 3,
  people: [
    { name: "Bo Lindqvist", line: "555 0199", known: true },
    { name: "<i>Dee</i>", line: "555 0104 · dee@example.com", known: false },
    { name: "Eli", line: "", known: false },
  ],
  more: 0,
  one: null,
  ...more,
});
const said = (message: string, undo = true, show: string | null = null) => ({ message, undo, show });

async function open(page: Page, replies: Record<string, unknown> = {}) {
  await mountApp(page, "contacts", {
    replies: { contacts_list: view(), contacts_get: { id: "ana", name: "Ana Pires", person: ANA }, ...replies },
  });
  await page.setViewportSize({ width: 960, height: 640 });
  await page.getByRole("heading", { level: 1 }).waitFor();
}

/** What the page sent with each `call`, in order. */
const sent = async (page: Page, call: string) =>
  (await appCalls(page)).filter((c) => c.call === call).map((c) => ("args" in c ? (c.args as Record<string, unknown>) : null));
const lastSent = async (page: Page, call: string) => (await sent(page, call)).at(-1);

const button = (page: Page, name: string | RegExp) => page.getByRole("button", { name, exact: typeof name === "string" });
const field = (page: Page, name: string) => page.getByRole("textbox", { name, exact: true });
const person = (page: Page) => page.getByRole("heading", { level: 2, name: "Ana Pires" });
const toast = (page: Page) => page.locator(".toast");

/** From here on time stands still, and the answers to these calls come a second late. */
async function late(page: Page, ...calls: string[]) {
  await stopClock(page);
  await page.evaluate((calls) => calls.forEach((call) => (window.__mockApp!.delays[call] = 1000)), calls);
}

async function edit(page: Page) {
  await button(page, /^Ana Pires/).click();
  await button(page, "Edit").click();
  await expect(field(page, "First name")).toBeFocused();
}

test("everyone, and what is known about the one chosen", async ({ page }) => {
  await open(page);
  await expect(page.locator(".row-title")).toHaveText(PEOPLE.map((p) => p.name));
  await expect(page.getByText("Choose a person, or search for one.")).toBeVisible();
  await button(page, /^Ana Pires/).click();
  await expect(person(page)).toBeVisible();
  await expect(button(page, /^Ana Pires/)).toHaveAttribute("aria-current", "true");
  await expect(page.getByText("Baker, Rua Bakery")).toBeVisible();
  await expect(page.locator("dt")).toHaveText(["Mobile", "Shop", "Work email", "Home address", "Birthday", "Note"]);
  const known = ["555 0101", "555 0102", "ana@example.com", "1 Rua Nova\nPorto 4000\nPortugal", "2 April 1990", "Likes rye"];
  expect(await page.locator("dd > span").allTextContents()).toEqual(known);
  expect(await lastSent(page, "app_save_state")).toEqual({ state: '{"id":"ana"}' });
});

test("who was open last time is open again, and in view in a long list", async ({ page }) => {
  const many = Array.from({ length: 60 }, (_, i) => ({ id: `p${i}`, name: `Person ${i}`, line: "" }));
  await open(page, { app_ready: { state: '{"id":"ana"}', launch: null }, contacts_list: view([...many, PEOPLE[0]!]) });
  await expect(person(page)).toBeVisible();
  await expect(button(page, /^Ana Pires/)).toBeInViewport({ ratio: 1 });
});

test("a number is copied as it is", async ({ page }) => {
  await open(page);
  await button(page, /^Ana Pires/).click();
  await page.evaluate(() => {
    document.execCommand = () => {
      document.title = (document.activeElement as HTMLTextAreaElement).value;
      return true;
    };
  });
  await button(page, "Copy 555 0102").click();
  await expect(page).toHaveTitle("555 0102");
  await expect(button(page, "Copied 555 0102")).toBeFocused();
});

test("searching: the arrow keys go into what is found, and Enter opens the first", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Control+f");
  await page.keyboard.type("an");
  await expect.poll(() => lastSent(page, "contacts_list")).toEqual({ query: "an" });
  await expect(page.getByText("3 people found.")).toHaveCount(1);
  await page.keyboard.press("ArrowDown");
  await expect(button(page, /^Ana Pires/)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(button(page, /Bo/)).toBeFocused();
  await page.keyboard.press("End");
  await expect(button(page, "Cy Adeyemi")).toBeFocused();
  await expect(page.locator(".list [tabindex='0']")).toHaveCount(1);
  await page.keyboard.press("Control+f");
  await page.keyboard.press("Enter");
  await expect(person(page)).toBeFocused();
  expect(await sent(page, "contacts_get")).toEqual([{ id: "ana" }]);

  await setReply(page, "contacts_list", view([], { total: 3 }));
  await page.getByRole("searchbox", { name: "Search people" }).fill("zz");
  await expect(page.getByText("Nobody matches.")).toBeVisible();
});

test("somebody new: kept while typed, saved as typed, taken back with Undo", async ({ page }) => {
  await open(page, { contacts_list: NOBODY });
  await expect(page.getByRole("heading", { name: "No people yet" })).toBeVisible();
  await expect(button(page, "Import…")).toBeVisible();
  await button(page, "Add a person").click();
  await expect(field(page, "First name")).toBeFocused();
  await page.keyboard.type("Ana");
  await expect.poll(async () => (await lastSent(page, "contacts_draft"))?.person).toMatchObject({ id: null, first: "Ana" });
  await field(page, "Phone number 1").fill("555 0101");
  await page.getByRole("combobox", { name: "Kind of phone number 1" }).selectOption("Work");
  await button(page, "Add address").click();
  await expect(field(page, "Street")).toBeFocused();
  await page.keyboard.type("1 Rua Nova");
  await page.getByRole("combobox", { name: "Day" }).selectOption("2");
  await page.getByRole("combobox", { name: "Month" }).selectOption("April");

  await setReply(page, "contacts_save", said("Ana Pires was added.", true, "ana"));
  await setReply(page, "contacts_list", view());
  await page.keyboard.press("Control+s");
  await expect(person(page)).toBeFocused();
  const saved = (await lastSent(page, "contacts_save"))?.person as ContactForm;
  expect(saved.phones).toEqual([{ at: null, kind: "work", label: "", value: "555 0101" }]);
  expect(saved.addresses[0]).toMatchObject({ at: null, kind: "home", street: "1 Rua Nova" });
  expect(saved.birthday).toEqual({ day: 2, month: 4, year: "" });
  await expect(toast(page)).toContainText("Ana Pires was added.");

  await setReply(page, "contacts_undo", said("Undone.", false));
  await setReply(page, "contacts_list", NOBODY);
  await setReply(page, "contacts_get", { err: "That person isn't there any more." });
  await button(page, "Undo").click();
  await expect(toast(page)).toHaveText("Undone.");
  await expect(button(page, "Add a person")).toBeFocused();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a change keeps what each line was, and sends a note only when it is another one", async ({ page }) => {
  await open(page, { contacts_save: said("Ana Pires was saved.", true, "ana") });
  await edit(page);
  await field(page, "Last name").fill("Pires Costa");
  await button(page, "Remove phone number 1").click();
  await expect(button(page, "Add phone number")).toBeFocused();
  await button(page, "Save").click();
  await expect(person(page)).toBeFocused();
  expect(await lastSent(page, "contacts_save")).toEqual({ person: { ...ANA, last: "Pires Costa", phones: [ANA.phones[1]], note: null } });

  await button(page, "Edit").click();
  await field(page, "Note").fill("Likes barley");
  await button(page, "Save").click();
  await expect(person(page)).toBeFocused();
  expect((await lastSent(page, "contacts_save"))?.person).toMatchObject({ note: "Likes barley" });
});

test("a save that fails says why and loses nothing", async ({ page }) => {
  await open(page, { contacts_save: { err: "That wasn't saved. Try again." } });
  await edit(page);
  await field(page, "Company").fill("Rua Nova Bakery");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toHaveText("That wasn't saved. Try again.");
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
  await field(page, "Company").fill("Rua Velha Bakery");
  await expect.poll(async () => (await lastSent(page, "contacts_draft"))?.person).toMatchObject({ company: "Rua Velha Bakery" });
});

test("a form that is being saved can't be changed or dropped, and no draft follows the save", async ({ page }) => {
  await open(page, { contacts_save: said("Ana Pires was saved.", true, "ana") });
  await edit(page);
  await late(page, "contacts_save", "contacts_get");
  await field(page, "Company").fill("Rua Nova Bakery");
  await page.keyboard.press("Control+s");
  await page.keyboard.type(" and more");
  await page.keyboard.press("Escape");
  await button(page, "Add phone number").click();
  await page.clock.runFor(500);
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
  await expect(field(page, "Phone number 3")).toHaveCount(0);
  await expect(toast(page)).toHaveText("Saving…");
  await page.clock.runFor(700);
  await expect.poll(async () => (await sent(page, "contacts_get")).length).toBe(2);
  await page.keyboard.type(" and more");
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
  await page.clock.runFor(1000);
  await expect(person(page)).toBeFocused();
  await page.clock.runFor(1000);
  const calls = (await appCalls(page)).map((c) => c.call);
  expect(calls.slice(calls.indexOf("contacts_save"))).not.toContain("contacts_draft");
  await expect(toast(page)).toContainText("Ana Pires was saved.");
});

test("what is typed isn't left behind by accident, and Cancel has an Undo", async ({ page }) => {
  await open(page);
  await edit(page);
  await field(page, "Company").fill("Rua Nova Bakery");
  await button(page, /Bo/).click();
  await expect(page.getByRole("alert")).toHaveText("Save or cancel this person first.");
  await expect(button(page, "Save")).toBeFocused();
  expect(await sent(page, "contacts_get")).toHaveLength(1);

  await page.keyboard.press("Escape");
  await expect(button(page, "Edit")).toBeFocused();
  expect(await lastSent(page, "contacts_draft")).toEqual({ person: null });
  await expect(toast(page)).toContainText("Your changes were dropped.");
  await button(page, "Undo").click();
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
  await expect.poll(async () => (await lastSent(page, "contacts_draft"))?.person).toMatchObject({ company: "Rua Nova Bakery", note: null });
});

test("Undo brings a dropped form back over the same person's untouched one", async ({ page }) => {
  await open(page);
  await edit(page);
  await field(page, "Company").fill("Rua Nova Bakery");
  await button(page, "Cancel").click();
  await button(page, "Edit").click();
  await expect(field(page, "Company")).toHaveValue("Rua Bakery");
  await button(page, "Undo").click();
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
});

test("Ctrl+Z brings a dropped form back after its message went, until something else is changed", async ({ page }) => {
  await open(page, { contacts_delete: said("Ana Pires was deleted."), contacts_undo: said("Undone.", false, "ana") });
  await edit(page);
  await page.clock.install();
  await field(page, "Company").fill("Rua Nova Bakery");
  await page.keyboard.press("Escape");
  await page.clock.runFor(11_000);
  await expect(toast(page)).toHaveCount(0);
  await page.keyboard.press("Control+z");
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
  expect(await sent(page, "contacts_undo")).toEqual([]);

  await page.keyboard.press("Escape");
  await button(page, "Delete").click();
  await expect(button(page, "Undo")).toBeFocused();
  await page.keyboard.press("Control+z");
  await expect(person(page)).toBeFocused();
  expect(await sent(page, "contacts_undo")).toHaveLength(1);
});

test("Escape in the search box clears the search and leaves the form alone", async ({ page }) => {
  await open(page);
  await edit(page);
  await field(page, "Company").fill("Rua Nova Bakery");
  await page.keyboard.press("Control+f");
  await page.keyboard.type("bo");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("searchbox")).toHaveValue("");
  await expect.poll(() => lastSent(page, "contacts_list")).toEqual({ query: "" });
  await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
});

test("what wasn't saved last time is still there", async ({ page }) => {
  await open(page, { contacts_list: view(PEOPLE, { draft: { ...ANA, first: "Anna" } }) });
  await expect(page.getByRole("heading", { name: "Change Ana Pires" })).toBeVisible();
  await expect(field(page, "First name")).toHaveValue("Anna");
  await expect(page.getByText("This isn't saved yet.")).toBeVisible();
  await button(page, "Cancel").click();
  await expect(person(page)).toBeVisible();
  expect(await lastSent(page, "contacts_draft")).toEqual({ person: null });
});

test("Delete has an Undo, which waits for whoever is on it", async ({ page }) => {
  await open(page, { contacts_delete: said("Ana Pires was deleted."), contacts_undo: said("Undone.", false, "ana") });
  await button(page, /^Ana Pires/).click();
  await page.clock.install();
  await setReply(page, "contacts_list", view(PEOPLE.slice(1)));
  await button(page, "Delete").click();
  await expect(toast(page)).toContainText("Ana Pires was deleted.");
  await expect(button(page, "Undo")).toBeFocused();
  await expect(button(page, /^Ana Pires/)).toHaveCount(0);
  await page.clock.runFor(25_000);
  await expect(button(page, "Undo")).toBeFocused();
  await page.keyboard.press("Control+f");
  await page.clock.runFor(10_000);
  await expect(toast(page)).toHaveCount(0);

  await setReply(page, "contacts_list", view());
  await button(page, "New person").focus();
  await page.keyboard.press("Control+z");
  await expect(person(page)).toBeFocused();
  expect(await sent(page, "contacts_undo")).toHaveLength(1);
});

test("one change is taken back at a time, and none while people come in", async ({ page }) => {
  await open(page, { contacts_delete: said("Ana Pires was deleted."), contacts_undo: said("Undone.", false, "ana"), contacts_import: file(), contacts_add: said("3 people were added.") });
  await button(page, /^Ana Pires/).click();
  await button(page, "Delete").click();
  await expect(button(page, "Undo")).toBeFocused();
  await late(page, "contacts_undo", "contacts_add");
  await button(page, "Undo").click();
  await button(page, "Undo").click();
  await page.keyboard.press("Control+z");
  await page.clock.runFor(1000);
  await expect(toast(page)).toHaveText("Undone.");
  expect(await sent(page, "contacts_undo")).toHaveLength(1);

  await button(page, "Import…").click();
  await button(page, "Add").click();
  await page.keyboard.press("Control+z");
  await page.clock.runFor(1000);
  await expect(toast(page)).toContainText("3 people were added.");
  expect(await sent(page, "contacts_undo")).toHaveLength(1);
  await page.keyboard.press("Control+z");
  await expect.poll(async () => (await sent(page, "contacts_undo")).length).toBe(2);
});

for (const [what, call] of [
  ["Undo", "contacts_undo"],
  ["Delete", "contacts_delete"],
  ["Find duplicates", "contacts_duplicates"],
  ["Cy Adeyemi", "contacts_get"],
] as const) {
  test(`a late answer to ${what} leaves a form that was opened meanwhile`, async ({ page }) => {
    await open(page, { contacts_delete: said("Ana Pires was deleted."), contacts_undo: said("Undone.", false), contacts_duplicates: [] });
    await button(page, /^Ana Pires/).click();
    if (what === "Undo") await button(page, "Delete").click();
    await late(page, call);
    await button(page, what).click();
    await button(page, "New person").click();
    await expect(field(page, "First name")).toBeFocused();
    if (what !== "Cy Adeyemi") await page.keyboard.type("Dana");
    await page.clock.runFor(3000);
    await expect.poll(async () => (await sent(page, call)).length).toBeGreaterThan(0);
    if (what === "Undo" || what === "Delete") await expect(toast(page)).toContainText(what === "Undo" ? "Undone." : "was deleted.");
    await expect(page.getByRole("heading", { level: 2, name: "New person" })).toBeVisible();
    await expect(field(page, "First name")).toBeFocused();
    await expect(field(page, "First name")).toHaveValue(what === "Cy Adeyemi" ? "" : "Dana");
  });
}

const asks = (page: Page, name = "Add 3 people?") => page.getByRole("heading", { level: 2, name, exact: true });

test("a file shows who is in it, and nobody is added before Add", async ({ page }) => {
  await open(page, { contacts_import: file(), contacts_add: said("3 people were added. 1 person was here already.") });
  await button(page, "Import…").click();
  // The keyboard is at the question, so that Enter doesn't add by accident.
  await expect(asks(page)).toBeFocused();
  await expect(page.locator(".pane .hint")).toHaveText("From team.vcf. Nothing is added until you press Add. 1 person is here already.");
  await expect(page.locator(".found .row-title")).toHaveText(["Bo Lindqvist", "<i>Dee</i>", "Eli"]);
  await expect(page.locator(".known")).toHaveText(["You already have somebody called Bo Lindqvist, with other details. Add makes a second one."]);
  expect(await sent(page, "contacts_add")).toHaveLength(0);
  await button(page, "Add").click();
  await expect(toast(page)).toContainText("3 people were added. 1 person was here already.");
  await expect(button(page, "Undo")).toBeFocused();
  await expect(asks(page)).toHaveCount(0);
  expect(await sent(page, "contacts_add")).toEqual([{ id: "file-1" }]);
});

for (const how of ["Cancel", "Escape"]) {
  test(`${how} adds nobody`, async ({ page }) => {
    await open(page, { contacts_import: file() });
    await button(page, "Import…").click();
    await expect(asks(page)).toBeFocused();
    if (how === "Cancel") await button(page, "Cancel").click();
    else await page.keyboard.press("Escape");
    await expect(asks(page)).toHaveCount(0);
    await expect(button(page, "New person")).toBeFocused();
    expect(await sent(page, "contacts_add")).toHaveLength(0);
  });
}

test("one person in a file is shown whole, and opened after Add", async ({ page }) => {
  const one = { id: "ana", name: "Ana Pires", person: ANA };
  const alone = file({ from: "ana.vcf", message: "", adds: 1, people: [{ name: "Ana Pires", line: "555 0101", known: false }], one });
  await open(page, { contacts_list: NOBODY, contacts_import: alone, contacts_add: said("1 person was added.", true, "ana") });
  await button(page, "Import…").click();
  await expect(asks(page, "Add Ana Pires?")).toBeFocused();
  await expect(page.locator(".pane .hint")).toHaveText("From ana.vcf. Nothing is added until you press Add.");
  await expect(page.locator("dt")).toHaveText(["Mobile", "Shop", "Work email", "Home address", "Birthday", "Note"]);
  await expect(button(page, /^Copy/)).toHaveCount(0);
  await setReply(page, "contacts_list", view());
  await button(page, "Add").click();
  await expect(person(page)).toBeFocused();
});

test("a long file says how many more there are", async ({ page }) => {
  await open(page, { contacts_import: file({ adds: 240, more: 237 }) });
  await button(page, "Import…").click();
  await expect(asks(page, "Add 240 people?")).toBeVisible();
  await expect(page.locator(".found li").last()).toHaveText("And 237 more");
});

test("a file with nobody new, or nobody at all, has no Add", async ({ page }) => {
  const none = "There are no people in that file. Choose a .vcf file: phones and mail programs can make one.";
  await open(page, { contacts_list: NOBODY, contacts_import: { err: none } });
  await button(page, "Import…").click();
  await expect(page.getByRole("alert")).toHaveText(none);
  await setReply(page, "contacts_import", file({ adds: 0, people: [], message: "Nobody new in team.vcf. 3 people are here already." }));
  await button(page, "Import…").click();
  await expect(toast(page)).toContainText("Nobody new in team.vcf. 3 people are here already.");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(button(page, "Add")).toHaveCount(0);
  await toast(page).getByRole("button", { name: "Close" }).click();
  await expect(toast(page)).toHaveCount(0);
});

test("an Add that fails says so and can be tried again", async ({ page }) => {
  await open(page, { contacts_import: file(), contacts_add: { err: "Nobody was added. There isn't enough room on the disk." } });
  await button(page, "Import…").click();
  await button(page, "Add").click();
  await expect(page.getByRole("alert")).toHaveText("Nobody was added. There isn't enough room on the disk.");
  await setReply(page, "contacts_add", said("3 people were added."));
  await button(page, "Add").click();
  await expect(toast(page)).toContainText("3 people were added.");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

for (const how of ["Save", "Cancel"]) {
  test(`a file opened while somebody is written waits for ${how}`, async ({ page }) => {
    await open(page, { contacts_save: said("Ana Pires was saved.", true, "ana") });
    await expect.poll(async () => (await sent(page, "contacts_opened")).length).toBe(1);
    await edit(page);
    await field(page, "Company").fill("Rua Nova Bakery");
    await setReply(page, "contacts_opened", file());
    await emitApp(page, { event: "opened" });
    await expect(toast(page)).toContainText("team.vcf is shown once you save or cancel this person.");
    await expect(field(page, "Company")).toBeFocused();
    await expect(field(page, "Company")).toHaveValue("Rua Nova Bakery");
    await expect(asks(page)).toHaveCount(0);
    await button(page, how).click();
    await expect(asks(page)).toBeFocused();
    expect(await sent(page, "contacts_add")).toHaveLength(0);
  });
}

test("a file opened while people are added stays when they are", async ({ page }) => {
  await open(page, { contacts_import: file(), contacts_add: said("1 person was added.", true, "ana") });
  await expect.poll(async () => (await sent(page, "contacts_opened")).length).toBe(1);
  await button(page, "Import…").click();
  await expect(asks(page)).toBeFocused();
  await late(page, "contacts_add");
  await button(page, "Add").click();
  await setReply(page, "contacts_opened", file({ id: "file-2", from: "more.vcf", adds: 5 }));
  await emitApp(page, { event: "opened" });
  await expect(asks(page, "Add 5 people?")).toBeVisible();
  await page.clock.runFor(1000);
  await expect(toast(page)).toContainText("1 person was added.");
  await expect.poll(async () => (await sent(page, "contacts_list")).length).toBeGreaterThan(1);
  await page.clock.runFor(1000);
  await expect(asks(page, "Add 5 people?")).toBeVisible();
  await expect(person(page)).toHaveCount(0);
});

test("a file opened while a person is still being read stays", async ({ page }) => {
  await open(page);
  await expect.poll(async () => (await sent(page, "contacts_opened")).length).toBe(1);
  await late(page, "contacts_get");
  await button(page, /^Ana Pires/).click();
  await setReply(page, "contacts_opened", file());
  await emitApp(page, { event: "opened" });
  await expect(asks(page)).toBeVisible();
  await page.clock.runFor(2000);
  await expect(asks(page)).toBeVisible();
  await expect(person(page)).toHaveCount(0);
});

test("a file that waits is shown however the form is left, and says no more that it waits", async ({ page }) => {
  await open(page);
  await expect.poll(async () => (await sent(page, "contacts_opened")).length).toBe(1);
  await edit(page);
  await field(page, "Company").fill("Rua Nova Bakery");
  await setReply(page, "contacts_opened", file());
  await emitApp(page, { event: "opened" });
  await expect(toast(page)).toContainText("team.vcf is shown once");
  // Typed back by hand: there is nothing to save, and the list may be used.
  await field(page, "Company").fill("Rua Bakery");
  await button(page, /^Cy Adeyemi/).click();
  await expect(asks(page)).toBeFocused();
  await expect(toast(page)).toHaveCount(0);
});

test("Cancel goes back to who was shown", async ({ page }) => {
  await open(page, { contacts_import: file() });
  await button(page, /^Ana Pires/).click();
  await expect(person(page)).toBeVisible();
  await button(page, "Import…").click();
  await button(page, "Cancel").click();
  await expect(person(page)).toBeVisible();
  await expect(button(page, "Edit")).toBeFocused();
});

test("one person or everyone goes to a file", async ({ page }) => {
  await open(page, { contacts_export: said("3 people were exported to Contacts.vcf.", false) });
  await button(page, "Export all…").click();
  await expect(toast(page)).toHaveText("3 people were exported to Contacts.vcf.");
  await button(page, /^Ana Pires/).click();
  await button(page, "Export…").click();
  await expect.poll(() => sent(page, "contacts_export")).toEqual([{ id: null }, { id: "ana" }]);
});

test("duplicates: why, who, and one person out of the ones chosen", async ({ page }) => {
  const people = [...PEOPLE.slice(0, 2), { id: "a2", name: "A. Pires", line: "555 0101" }];
  await open(page, {
    contacts_list: view(PEOPLE, { same: 1 }),
    contacts_duplicates: [{ because: "The same phone number", people }],
    contacts_merge: said("Merged into Ana Pires.", true, "ana"),
  });
  await button(page, "Find duplicates (1)").click();
  await expect(page.getByRole("heading", { name: "Duplicates" })).toBeFocused();
  const group = page.getByRole("group", { name: "The same phone number" });
  await group.getByRole("checkbox", { name: /Bo/ }).uncheck();
  await setReply(page, "contacts_duplicates", []);
  await group.getByRole("button", { name: "Merge these 2 people" }).click();
  await expect(page.getByText("No duplicates. Everyone is here once.")).toBeVisible();
  expect(await sent(page, "contacts_merge")).toEqual([{ ids: ["ana", "a2"] }]);
  await expect(toast(page)).toContainText("Merged into Ana Pires.");
  await expect(button(page, "Undo")).toBeFocused();
});

test("a double press merges one group", async ({ page }) => {
  const group = (because: string, ids: string[]) => ({ because, people: ids.map((id) => ({ id, name: id, line: "" })) });
  const [one, two] = [group("The same name", ["a", "b"]), group("The same phone number", ["c", "d"])];
  await open(page, { contacts_duplicates: [one, two], contacts_merge: said("Merged into a.", true, "a") });
  await button(page, "Find duplicates").click();
  await late(page, "contacts_merge");
  await setReply(page, "contacts_duplicates", [two]);
  const merge = page.getByRole("button", { name: "Merge these 2 people" });
  await merge.first().click();
  await merge.first().click();
  await page.clock.runFor(1000);
  await expect(merge).toHaveCount(1);
  expect(await sent(page, "contacts_merge")).toEqual([{ ids: ["a", "b"] }]);

  // The second half of a double-click, on the group that moved up.
  await merge.dispatchEvent("click", { detail: 2 });
  expect(await sent(page, "contacts_merge")).toHaveLength(1);
  await merge.click();
  expect(await sent(page, "contacts_merge")).toHaveLength(2);
});

test("when the people can't be read it says so, and tries again", async ({ page }) => {
  await open(page, { contacts_list: { err: "Your contacts couldn't be read. Try again." } });
  await expect(page.getByRole("alert")).toHaveText("Your contacts couldn't be read. Try again.");
  await setReply(page, "contacts_list", view());
  await button(page, "Try again").click();
  await expect(button(page, /^Ana Pires/)).toBeVisible();
});

test("with text twice as large everything still fits across", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 480, height: 320 });
  const wide = () =>
    page.evaluate(() => [...document.querySelectorAll("main, .rail, .pane, .scroll")].filter((e) => e.scrollWidth > e.clientWidth).map((e) => e.className));
  expect(await wide()).toEqual([]);
  await edit(page);
  expect(await wide()).toEqual([]);
  await expect(button(page, "Save")).toBeInViewport({ ratio: 1 });
  await button(page, "Cancel").click();
  await expect(person(page)).toBeInViewport();
  expect(await wide()).toEqual([]);
});
