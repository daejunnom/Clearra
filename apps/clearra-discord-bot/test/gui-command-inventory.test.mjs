import assert from "node:assert/strict";
import test from "node:test";

import { encodeCtk3 } from "ctk3";
import { Field, encoder } from "tetris-fumen";
import {
  prepareClearraArguments,
  requireDiscordCapability,
} from "../src/clearra/command.mjs";
import {
  classifyClearraTextCommand,
  parseClearraTextRequest,
} from "../src/clearra/text-command.mjs";
import {
  activeDiscordSearchCapabilities,
  lowerCapabilityRouteRequest,
} from "../src/discord/capability-registry.mjs";
import { buildCommandModalResponse } from "../src/discord/field-modal.mjs";
import { DISCORD_PUBLIC_SEARCH_CONTRACT } from "../src/discord/public-search-contract.mjs";
import {
  findSlashCommand,
  formatSlashCommandHelp,
  globalCommands,
  slashCommandCatalog,
} from "../src/discord/slash-command-catalog.mjs";
import { buildSlashCommandArguments } from "../src/discord/slash-command-input.mjs";

const execution = {
  workers: 2, logicalProcessors: 2, useAllLogicalProcessors: true,
  outputFormat: "json", includeSolutionData: true,
};
const field = "__________";
const document = encodeCtk3({
  width: 10, pages: [{ height: 1, cells: [..."IIII", ...Array(6).fill(null)] }],
});
const operation = encodeCtk3({
  width: 10, pages: [{
    height: 0, cells: [], operation: { piece: "I", rotation: "spawn", x: 1, y: 0 },
  }],
});
const inputs = {
  "build-cover": { base: field, target: "XXXX______", next: "I" },
  "build-v2-cover": { "base-mask": "0", "target-mask": "15", height: 1, queue: "I" },
  "build-v2-supplied": { "solution-format": "ctk3", "solution-document": document, queue: "I" },
  "setup-v2": { remaining: "OTS", "max-setup-pieces": 1, mode: "qb", qb: "IOTSZJL" },
  "setup-score-v1": { "document-format": "ctk3", document, "setup-queue": "I", "solution-queue": "OOOI", clear: 2, hold: "off" },
  "forward-spin-v2": { field, next: "T" },
  "forward-damage-v2": { field, next: "I" },
  "forward-build-100-v1": { field, next: "[IOSZ]!" },
  "forward-ren-v1": { field, next: "I" },
  "spin-structure-v2": { field, pieces: "T" },
  "spin-structure-cover-v1": { field, pieces: "T" },
  "spin-structure-guaranteed-v1": { field, pieces: "T", "final-piece": "T" },
  "operation-document-v1": { document: operation },
  "field-document-v1": { document },
  "fumen-transform-v1": { document: "v115@vhAAgH", transform: "roundtrip" },
  "render-document-v1": { document, "artifact-format": "png" },
};

function inputFor(command) {
  if (command.input === "pc-failed-v2") return { field, next: "I".repeat(20), lines: 8 };
  return command.rootName === "pc" ? { field, next: "IIOOO", lines: 2 } : inputs[command.input];
}

// Exercise each option in a request where its prerequisites hold. Keep
// the ordinary fixed-queue fixtures above for the command-level tests.
function choiceInput(command, name, value) {
  const params = { ...inputFor(command), [name]: value };
  if (name === "representative-per-queue") params.next = "[TI]";
  return params;
}

const commands = slashCommandCatalog.flatMap(root => Object.values(root.subcommands ?? {}));

test("every GUI command has one registered path and one result authority", () => {
  assert.deepEqual(globalCommands.map(command => command.name), [
    "help", "render-file", "channel-settings", "server-settings",
    "pc", "build", "setup", "forward", "spin-structure", "utility", "Get original GIF",
  ]);
  const ids = commands.map(command => command.capabilityId).sort();
  assert.equal(ids.length, 33);
  assert.equal(new Set(ids).size, ids.length);
  assert.deepEqual(activeDiscordSearchCapabilities().map(c => c.id).sort(), ids);
  assert.deepEqual(DISCORD_PUBLIC_SEARCH_CONTRACT.map(c => c.capabilityId).sort(), ids);
  for (const locale of ["ko", "en", "ja"]) {
    assert.doesNotMatch(formatSlashCommandHelp("", locale), /sfinder|allspin|saves|finesse-score|verify|recovery/iu);
  }
});

for (const command of commands) {
  const path = command.rootName + " " + command.subcommand;
  test(path + " shares slash, text, worker and result contracts", () => {
    const input = inputFor(command);
    const options = Object.entries(input).map(([name, value]) => ({ name, value }));
    const raw = buildSlashCommandArguments(command, options);
    const argv = prepareClearraArguments(raw, execution);
    const capability = requireDiscordCapability(argv);
    assert.equal(capability.id, command.capabilityId);
    assert.equal(capability.canonical.classification, "canonical");
    assert.deepEqual(capability.aliases, []);
    assert.throws(() => lowerCapabilityRouteRequest(capability, { ...capability.canonical }), /canonical route/);
    assert.deepEqual(argv.slice(0, command.argvPrefix.length), command.argvPrefix);
    assert.deepEqual(prepareClearraArguments(argv, execution), argv);
    assert.ok(!argv.some(token => ["sfinder", "--score", "--tiling-only", "--paths", "--no-build-dependency-dag"].includes(token)));
    const result = DISCORD_PUBLIC_SEARCH_CONTRACT.find(row => row.capabilityId === capability.id);
    assert.deepEqual(result.engineKinds, capability.engineKinds);
    assert.equal(result.timeoutClass, command.timeoutClass);
    const parameters = options.map(({ name, value }) => `--${name} ${value}`).join(" ");
    for (const prefix of ["$", ">"]) {
      const request = parseClearraTextRequest(prefix + path + " " + parameters, prefix, execution);
      assert.equal(request.command.capabilityId, capability.id);
      assert.deepEqual(request.arguments_, argv);
    }
    for (const locale of ["en", "ko", "ja"]) {
      const help = formatSlashCommandHelp(path, locale);
      assert.match(help, new RegExp("/" + path));
      assert.doesNotMatch(help, /sfinder|\/(?:score|cover|chance|finesse|percent|path)\b/iu);
    }
  });
}

test("retired names cannot open a modal, classify or reach a worker", () => {
  for (const root of ["sfinder", "path", "percent", "chance", "cover", "damage", "verify",
    "score", "score-finder", "score-minimals", "pc-setup", "finesse", "recovery"]) {
    assert.equal(findSlashCommand(root), null);
    assert.equal(buildCommandModalResponse({ type: 2, data: { type: 1, name: root, options: [] } }), null);
    for (const prefix of ["!", "$", ">"]) {
      const content = prefix + root + " PRIVATE";
      assert.equal(classifyClearraTextCommand(content, prefix), null);
      assert.equal(parseClearraTextRequest(content, prefix, execution), null);
    }
  }
  for (const argv of [
    ["sfinder", "path"], ["sfinder", "verify"], ["pc", "chance"], ["pc", "saves"],
    ["pc", "best-save"], ["pc", "allspin-sol"], ["pc", "allspin-pres-chance"],
    ["recovery", "boundary"], ["setup-finder"], ["finesse", "score"],
    ["pc", "pinned-minimals"], ["build", "pinned-minimals"], ["setup", "joint", "--setup-id", "x"],
    ["pc", "path", "--preserve-b2b"], ["pc", "path", "--hold", "I"], ["pc", "--objective", "unique"],
    ["damage", "--guarantee", "build"], ["spin-finder", "--initial-combo", "2"],
    ["build-100", "--patterns", "P7", "--height", "8"],
    ["build-100", "--patterns", "P7", "--representative-per-queue"],
    ["pc", "--score"], ["pc", "--score=true"], ["pc", "--paths"], ["pc", "--tiling-only"],
    ["pc", "--workers", "1", "chance"], ["pc", "--score-profile", "tetrio"],
    ["pc", "failed-queue", "--preserve-b2b"], ["pc", "failed-queue", "--spin-profile=all-spin"],
    ["pc", "failed-queue", "--knowledge", "visible-7"], ["pc", "failed-queue", "--queue-knowledge=visible-7"],
  ]) {
    assert.throws(() => prepareClearraArguments(argv, execution), /registered|command path changed/i);
  }
});

test("build-100 job ingress checks cumulative lines even for direct argv", () => {
  const base = ["build-100", "--patterns", "P7"];
  for (const value of ["0", "any", "2+", "5", "255+"]) {
    assert.equal(requireDiscordCapability([...base, "--lines", value]).id, "forward.build-100");
  }
  for (const value of ["0+", "-1", "2++", "256", "256+"]) {
    assert.throws(() => requireDiscordCapability([...base, "--lines", value]), /lines/);
  }
});

test("all registered on/off controls have identical slash and text semantics", () => {
  let checked = 0;
  for (const command of commands) {
    const path = command.rootName + " " + command.subcommand;
    for (const option of command.registration.options) {
      const values = option.choices?.map(({ value }) => value);
      if (!values?.includes("on") || !values.includes("off")) continue;
      const results = [];
      for (const value of ["on", "off"]) {
        const input = choiceInput(command, option.name, value);
        const options = Object.entries(input).map(([name, value]) => ({ name, value }));
        const raw = buildSlashCommandArguments(command, options);
        const argv = prepareClearraArguments(raw, execution);
        for (const separator of [" ", "="]) {
          const parameters = options.map(({ name, value }) => `--${name}${separator}${value}`).join(" ");
          const text = "$" + path + " " + parameters;
          assert.deepEqual(parseClearraTextRequest(text, "$", execution).arguments_, argv, text);
        }
        results.push(argv);
        checked++;
      }
      assert.notDeepEqual(...results, path + " " + option.name);
    }
  }
  assert.equal(checked, 44);
});

test("every registered choice reaches the same worker argv through text and slash", () => {
  const fumen = encoder.encode([{ field: Field.create("IIII______") }]);
  let checked = 0;
  for (const command of commands) {
    const path = command.rootName + " " + command.subcommand;
    for (const { name, choices } of command.registration.options) {
      for (const { value } of choices ?? []) {
        const params = choiceInput(command, name, value);
        if (name === "spin-profile" && !/^(forward|spin-|pc-score)/u.test(command.input)) {
          params["preserve-b2b"] = "on";
        }
        if (name === "score-profile" && command.input === "build-cover") {
          params["result-mode"] = "field-average-score";
        }
        if (name === "finesse-knowledge") params.finesse = "inputs";
        if (name === "mode" && value === "qb") params.qb = "IO";
        if (name === "mode" && value !== "qb") delete params.qb;
        if (name === "damage-mode" && value === "at-least") params["minimum-damage"] = 1;
        if (name === "spin-category" && value !== "any") params["spin-profile"] = "all-spin";
        if (value === "fumen" && name.endsWith("-format")) {
          params[name === "document-format" ? "document" : name.replace("-format", "-document")] = fumen;
        }
        if (value === "get-page") params.page = 1;
        if (value === "page-shift") params.offset = 1;
        if (value === "text-to-fumen") {
          delete params.document;
          params.comments = "Clearra";
        }
        const options = Object.entries(params).map(([name, value]) => ({ name, value }));
        const argv = prepareClearraArguments(buildSlashCommandArguments(command, options), execution);
        const parameters = options.map(({ name, value }) => `--${name}=${value}`).join(" ");
        const text = "$" + path + " " + parameters;
        assert.deepEqual(parseClearraTextRequest(text, "$", execution).arguments_, argv, text);
        assert.deepEqual(prepareClearraArguments(argv, execution), argv, text);
        checked++;
      }
    }
  }
  assert.equal(checked, commands.flatMap(c => c.registration.options.flatMap(o => o.choices ?? [])).length);
});

test("field-based minimum solutions and masked Build cover share the same request at all heights", () => {
  const build = findSlashCommand("build").subcommands;
  const argv = (command, input) => prepareClearraArguments(
    buildSlashCommandArguments(command, Object.entries(input).map(([name, value]) => ({ name, value }))),
    execution,
  );
  for (let height = 1; height <= 24; height++) {
    const fieldRequest = { ...inputs["build-cover"], height, "result-mode": "minimum-solutions" };
    const maskRequest = { ...inputs["build-v2-cover"], height };
    assert.deepEqual(argv(build.probability, fieldRequest), argv(build.cover, maskRequest), "height " + height);
  }
});
