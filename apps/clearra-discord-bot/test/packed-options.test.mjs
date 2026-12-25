import assert from "node:assert/strict";
import test from "node:test";

import { findSlashCommand } from "../src/discord/slash-command-catalog.mjs";
import { buildSlashCommandArguments } from "../src/discord/slash-command-input.mjs";

const EMPTY = "__________";

test("spin-structure named options accept every representative single and legal pair", () => {
  const settings = [
    ["fill-bottom", "1"],
    ["fill-top", "4"],
    ["max-placements", "2"],
    ["minimality", "minimum-piece-count"],
  ];
  assert.deepEqual(assertSinglesAndPairs(spinStructureArguments, settings), {
    semanticCases: 10,
    parserExecutions: 20,
  });
  assert.deepEqual(spinStructureArguments(settings).slice(-8), [
    "--fill-bottom", "1",
    "--fill-top", "4",
    "--max-placements", "2",
    "--minimality", "minimum-piece-count",
  ]);
});

function spinStructureArguments(settings) {
  return buildSlashCommandArguments(findSlashCommand("spin-structure").subcommands.search, [
    { name: "pieces", value: "IOTS" },
    { name: "field", value: EMPTY },
    ...settings.map(([name, value]) => ({
      name,
      value: ["fill-bottom", "fill-top", "max-placements"].includes(name)
        ? Number(value)
        : value,
    })),
  ]);
}

function assertSinglesAndPairs(build, settings) {
  const cases = settings.map((setting) => [setting]);
  for (let left = 0; left < settings.length; left += 1) {
    for (let right = left + 1; right < settings.length; right += 1) {
      cases.push([settings[left], settings[right]]);
    }
  }
  return assertCaseMatrix(build, cases);
}

function assertCaseMatrix(build, cases) {
  let parserExecutions = 0;
  for (const settings of cases) {
    parserExecutions += assertOrderIndependent(build, settings);
  }
  return { semanticCases: cases.length, parserExecutions };
}

function assertOrderIndependent(build, settings) {
  const forward = build(settings);
  const reverse = build([...settings].reverse());
  assert.deepEqual(reverse, forward, settings.map(([key]) => key).join(" + "));
  return 2;
}
