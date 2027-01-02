// Home: what typed text becomes a job draft. A question or a remark is
// asked, not drafted as a job (#416).
import { expect, test } from "@playwright/test";
import { draftFrom } from "../src/surfaces/home/model";

test("an ordinary question or remark is asked, not drafted as a job", () => {
  for (const said of [
    "How many people visit Paris every day?",
    "What do cats do every night?",
    "how many people visit Paris every day",
    "Keep in mind that I am vegetarian",
    "Keep it short: what is a black hole?",
  ]) {
    expect(draftFrom(said), said).toBeNull();
  }
  // Asking for a standing job is still one, as a question too.
  for (const said of [
    "Can you check my bills every day?",
    "Could you tidy my downloads every Sunday evening?",
    "Keep my Downloads tidy",
    "Keep the desktop clean",
    "Keep an eye on my disk space",
    "Please keep track of my bills",
  ]) {
    expect(draftFrom(said), said).not.toBeNull();
  }
});

test("a do, is or are opening is a question only with a question mark", () => {
  expect(draftFrom("Do a backup of my photos every Sunday")).not.toBeNull();
  expect(draftFrom("Do a backup of my photos every Sunday?")).toBeNull();
  expect(draftFrom("Does it rain every day in London?")).toBeNull();
});

test("a can or could that asks to be told something is a question", () => {
  for (const said of [
    "Can you tell me how many people visit Paris every day?",
    "Could you explain why my laptop gets slow every evening?",
    "Can you show me what changed every day?",
  ]) {
    expect(draftFrom(said), said).toBeNull();
  }
  // Asking to be told something every day is still a job.
  expect(draftFrom("Can you tell me every morning what changed?")).not.toBeNull();
  expect(draftFrom("Can you check my bills every day?")).not.toBeNull();
});

test("a remark about one's things and a style wish are not jobs", () => {
  for (const said of ["My cat sleeps every afternoon", "Our neighbours drive to work every day", "Keep my answers short", "Keep the tone friendly", "Keep your replies brief"]) {
    expect(draftFrom(said), said).toBeNull();
  }
  expect(draftFrom("Keep my Downloads tidy")).not.toBeNull();
});

test("stacked request words, and questions without a question mark", () => {
  for (const said of [
    "Please can you tell me how many people visit Paris every day?",
    "Please, could you explain why my laptop gets slow every evening?",
    "Do you back up my photos every Sunday",
    "Are there backups every day",
    "Is it normal that my fan spins every morning",
    "Could you explain why my laptop gets slow every evening",
    "Can you tell me how many people visit Paris every day",
  ]) {
    expect(draftFrom(said), said).toBeNull();
  }
  for (const said of [
    "Do a backup of my photos every Sunday",
    "Please, can you check my bills every day",
    "My bills: check them every Sunday evening",
    "Keep my answers folder tidy",
    "Please, keep track of my bills",
  ]) {
    expect(draftFrom(said), said).not.toBeNull();
  }
  expect(draftFrom("Keep my answers short and simple")).toBeNull();
});

test("do with a thing is a command; did, does and is with one are questions", () => {
  for (const said of [
    "Do the backup of my photos every Sunday",
    "Do my backups every Sunday evening",
    "Do this every morning: check my bills",
    "Do it every day, check my disk",
    "Do that cleanup every Friday",
    "Keep my messages archived",
    "Is my disk full? Check every morning and tell me",
  ]) {
    expect(draftFrom(said), said).not.toBeNull();
  }
  for (const said of [
    "Did my backup run every night",
    "Does it rain every day in London",
    "Do you back up my photos every Sunday",
    "Is my disk full every morning",
    "Is my disk full? Every morning it is",
  ]) {
    expect(draftFrom(said), said).toBeNull();
  }
  expect(draftFrom("Keep my messages short")).toBeNull();
});

test("a short follow-up after a question doesn't make it a job", () => {
  for (const said of [
    "Why is my laptop slow every evening? Tell me",
    "How many people visit Paris every day? Tell me",
    "Is it raining every day in London? Let me know",
    "What changed every day? Show me",
    "Does it rain every day in London? Tell me please",
    "Why is it slow every evening? Do you know",
    "Why does my fan spin every morning? Look, it is loud",
  ]) {
    expect(draftFrom(said), said).toBeNull();
  }
  // When the command after it says when, or the whole starts with when, it is one.
  expect(draftFrom("Is my disk full? Check every morning and tell me")).not.toBeNull();
  expect(draftFrom("Every morning, is my disk full? Tell me")).not.toBeNull();
});
