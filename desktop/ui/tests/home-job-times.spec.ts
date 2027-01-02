// Home: the time a job drafted from what is typed runs at. An hour said
// with afternoon, evening or night is read by it (#355).
import { expect, test } from "@playwright/test";
import { draftFrom } from "../src/surfaces/home/model";

test("an hour with afternoon, evening or night is read as pm, and other times as they were", () => {
  const at = (said: string) => {
    const s = draftFrom(said)?.schedule;
    return s && s.kind !== "manual" ? s.at : null;
  };
  expect(at("Every evening at 8, check my bills")).toBe("20:00");
  expect(at("Every evening at 9, tell me what changed")).toBe("21:00");
  expect(at("Every night at 11 check my backups")).toBe("23:00");
  expect(at("Every afternoon at 3:30, tidy my desktop")).toBe("15:30");
  expect(at("Every Sunday evening at 7, check my bills")).toBe("19:00");
  expect(at("Every day at 6 in the evening, list my files")).toBe("18:00");
  expect(at("Every day at 10 at night, list my files")).toBe("22:00");
  expect(at("Every day at 8, check my evening emails")).toBe("08:00");
  // Late at night is the small hours, not the afternoon.
  expect(at("Every night at 2, back up my photos")).toBe("02:00");
  expect(at("Every night at 12, back up my photos")).toBe("00:00");
  // An evening ends at midnight, so evening at 12 is midnight too.
  expect(at("Every evening at 12, back up my photos")).toBe("00:00");
  expect(at("Every afternoon at 12, water the plants")).toBe("12:00");
  // What already worked stays the same.
  expect(at("Every day at 8 am, check my bills")).toBe("08:00");
  expect(at("Every evening at 8 am, check my bills")).toBe("08:00");
  expect(at("Every evening at 20:00, check my bills")).toBe("20:00");
  expect(at("Every morning at 8, check my bills")).toBe("08:00");
  expect(at("Every evening, check my bills")).toBe("18:00");
});

test("a part of the day counts only right after the clock time", () => {
  const at = (said: string) => {
    const s = draftFrom(said)?.schedule;
    return s && s.kind !== "manual" ? s.at : null;
  };
  expect(at("Every day, tell me what happened at night")).toBe("08:00");
  expect(at("Every day at 8, sum up what I wrote in the evening")).toBe("08:00");
  expect(at("Every day at 8 tell me about the evening news")).toBe("08:00");
  expect(at("Every day at 6:30 in the evening, list my files")).toBe("18:30");
});

test("the part of the day is read from the job's own clock time", () => {
  const at = (said: string) => {
    const s = draftFrom(said)?.schedule;
    return s && s.kind !== "manual" ? s.at : null;
  };
  expect(at("Every day at 7, remind me what I planned at 6 in the evening")).toBe("07:00");
  expect(at("Every day at 6 o'clock in the evening, list my files")).toBe("18:00");
  expect(at("Every day at 6, in the evening, list my files")).toBe("18:00");
  expect(at("Every day at 9 o'clock, list my files")).toBe("09:00");
});
