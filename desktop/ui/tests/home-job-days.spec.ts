// Home: a job drafted from the lines in #417. An evening or night hour is pm
// (as in #355), the job's name is what it does, not when, and days a job
// can't run on yet (weekdays only, or more than one day of the week) are
// said plainly instead of drafted as another job.
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { draftFrom, draftNotYet } from "../src/surfaces/home/model";
import { calls, mount } from "./harness";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

test("an evening or night hour is pm, and the name is the job, not its time", () => {
  expect(draftFrom("Every evening at 9, tell me what changed")).toMatchObject({
    name: "Tell me what changed",
    schedule: { kind: "daily", at: "21:00" },
  });
  expect(draftFrom("Every night at 11 check my backups")).toMatchObject({
    name: "Check my backups",
    schedule: { kind: "daily", at: "23:00" },
  });
});

test("a name leaves out when the job runs, wherever that is said", () => {
  const name = (said: string) => draftFrom(said)?.name;
  expect(name("Every Sunday evening, check my bills")).toBe("Check my bills");
  expect(name("Check my bills every Sunday")).toBe("Check my bills");
  expect(name("Please check my backups every night at 11")).toBe("Check my backups");
  expect(name("Every day at 6 in the evening, list my files")).toBe("List my files");
  expect(name("Every day at 6:30 pm, list my files")).toBe("List my files");
  expect(name("At 9 every evening, tell me what changed")).toBe("Tell me what changed");
  expect(name("Every evening at 9 o'clock, tell me what changed")).toBe("Tell me what changed");
  expect(name("Can you tell me every morning what changed?")).toBe("Tell me what changed");
  expect(name("Could you tidy my downloads every Sunday evening?")).toBe("Tidy my downloads");
  // Still at most five words, and a job with no time keeps its own.
  expect(name("Every morning, sum up my new documents and tell me")).toBe("Sum up my new documents");
  expect(name("Keep my Downloads tidy")).toBe("Keep my Downloads tidy");
});

test("weekdays and more than one day are said plainly, not drafted as another job", () => {
  for (const said of ["Every weekday at 9, list my meetings", "every weekday, check my mail"]) {
    expect(draftFrom(said), said).toBeNull();
    expect(draftNotYet(said), said).toBe(
      "Plutos can't run a job on weekdays only yet. A job can run every day, or on one day of the week.",
    );
  }
  for (const said of [
    "Every Monday and Friday at 8",
    "Every Monday, Wednesday and Friday, check my bills",
    "Every Tuesday or Thursday at 7, tidy my desktop",
    // The second day said later, after "every" or after the first day's time.
    "Every Tuesday and every Friday at 8, sort mail",
    "Every Monday at 9 and Friday at 5, send report",
    // Or as days said in the plural, a second "every" after a semicolon, or
    // every day as well.
    "Every Monday, check mail, and Fridays too",
    "Every Monday at 9, check mail, and Fridays",
    "Every Monday at 9, check mail, and on Fridays",
    "Every Monday, check mail; every Friday, pay bills",
    "Every Friday and every day, check mail",
  ]) {
    expect(draftFrom(said), said).toBeNull();
    expect(draftNotYet(said), said).toBe(
      "Plutos can't run a job on more than one day of the week yet. A job can run every day, or on one day of the week.",
    );
  }
  // One day, every day and a question are as they were, and a short word
  // later in the job is not a second day.
  expect(draftFrom("Every Monday, sort the photos of the beach and sun")).toMatchObject({ schedule: { kind: "weekly", day: "mon" } });
  expect(draftFrom("Every Friday, tell me what changed since Monday")).toMatchObject({ schedule: { kind: "weekly", day: "fri" } });
  expect(draftFrom("Every Monday at 9 check my mail")).toMatchObject({ schedule: { kind: "weekly", day: "mon", at: "09:00" } });
  expect(draftFrom("Every Monday, check my mail and tell me")).toMatchObject({ schedule: { kind: "weekly", day: "mon", at: "18:00" } });
  // Other days named in the task are what it is about, not when it runs.
  for (const [said, day] of [
    ["Every Sunday, tell me about Monday and Tuesday meetings", "sun"],
    ["Every Sunday evening, list what's due on Monday or Tuesday", "sun"],
    ["Every Monday, check my bills and Friday's report", "mon"],
    ["Every Friday, plan the weekend: Saturday and Sunday", "fri"],
    ["Every Friday, sum up the week, Saturday included", "fri"],
  ]) {
    expect(draftNotYet(said), said).toBeNull();
    expect(draftFrom(said), said).toMatchObject({ schedule: { kind: "weekly", day } });
  }
  for (const said of ["Every Monday at 9 check my mail", "Every day at 8, check my bills", "How many people commute every weekday?", "Find my electricity bill"]) {
    expect(draftNotYet(said), said).toBeNull();
  }
  expect(draftFrom("How many people commute every weekday?")).toBeNull();
});

test("on the page, a weekday job is said plainly: no draft card, nothing asked", async ({ page }) => {
  await mount(page, "home", [ASSISTANT, { event: "home_jobs", data: { jobs: [] } }]);
  const composer = page.getByPlaceholder(/Ask Plutos/);
  await composer.fill("Every weekday at 9, list my meetings");
  await page.keyboard.press("Enter");
  await expect(page.getByText("Plutos can't run a job on weekdays only yet. A job can run every day, or on one day of the week.")).toBeVisible();
  await expect(page.getByLabel(/New job/)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Start job" })).toHaveCount(0);
  expect((await calls(page)).some((c) => c.call === "home_ask" || c.call === "home_job_create")).toBe(false);
  // One day of the week is still a draft.
  await composer.fill("Every Monday at 9 check my mail");
  await page.keyboard.press("Enter");
  await expect(page.getByLabel("New job: Check my mail")).toContainText("Mondays at 09:00");
});
