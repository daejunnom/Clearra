import assert from "node:assert/strict";

import test from "node:test";

import {
  CLI_COMMAND_LOWERING_AUTHORITY,
  discordGenericCompatibilityRouteProjection,
  findProductCapability,
  productCapabilityRegistry,
} from "../src/discord/capability-registry.mjs";
import {
  findSlashCommand,
  findTextCommand,
} from "../src/discord/slash-command-catalog.mjs";

import { buildSlashCommandArguments } from "../src/discord/slash-command-input.mjs";
import { DISCORD_PUBLIC_SEARCH_CONTRACT } from "../src/discord/public-search-contract.mjs";
import { SUPPORTED_DISCORD_LOCALES } from "../src/discord/locale-rollout.mjs";
import {
  classifyClearraTextCommand,
  parseClearraTextRequest,
} from "../src/clearra/text-command.mjs";

test("public registry i18n policy matches every released Discord locale", () => {
  const releasedPolicy = SUPPORTED_DISCORD_LOCALES.join("-");
  const publicCapabilities = productCapabilityRegistry.filter(
    ({ helpPolicy }) => helpPolicy === "public",
  );
  assert.ok(publicCapabilities.length > 0);
  for (const capability of publicCapabilities) {
    assert.equal(capability.i18nPolicy, releasedPolicy, capability.id);
  }
  for (const route of discordGenericCompatibilityRouteProjection()) {
    assert.equal(route.i18nPolicy, releasedPolicy, route.id);
  }
});

test("forward REN registry authority is active, bounded, and isolated from score families", () => {
  const ren = findProductCapability("forward.ren");
  assert.deepEqual(
    {
      status: ren.status,
      problemContractId: ren.problemContractId,
      inputSchemaId: ren.inputSchemaId,
      modalSchemaId: ren.modalSchemaId,
      resultContractId: ren.resultContractId,
      algorithmFamily: ren.algorithmFamily,
      timeoutClass: ren.timeoutClass,
      resultAllowlist: ren.resultAllowlist,
      effectClasses: ren.effectClasses,
    },
    {
      status: "active",
      problemContractId: "ordered-forward-ren-search",
      inputSchemaId: "forward-ren-exact-queue",
      modalSchemaId: "forward-ren-exact-queue",
      resultContractId: "forward-ren",
      algorithmFamily: "forward_state_expansion",
      timeoutClass: "forward_long",
      resultAllowlist: ["ren"],
      effectClasses: ["search_space", "reachability_semantics", "result_materialization"],
    },
  );
  assert.equal(ren.aliases.length, 0);
});

test("forward REN canonical slash and text ingress share one typed lowering route", () => {
  const ren = findProductCapability("forward.ren");
  const catalog = findSlashCommand("forward").subcommands.ren;
  assert.deepEqual(
    {
      slash: ren.canonical.slash,
      text: ren.canonical.text,
      input: catalog.input,
      inputSchemaId: catalog.inputSchemaId,
      modalSchemaId: catalog.modalSchemaId,
      argvPrefix: catalog.argvPrefix,
      options: catalog.registration.options.map(({ name }) => name),
    },
    {
      slash: true,
      text: true,
      input: "forward-ren-v1",
      inputSchemaId: "forward-ren-exact-queue",
      modalSchemaId: "forward-ren-exact-queue",
      argvPrefix: ["ren"],
      options: ["next", "field", "height", "hold", "kicktable"],
    },
  );
  assert.equal(catalog.loweringAuthority, CLI_COMMAND_LOWERING_AUTHORITY);
  assert.equal(catalog.resultAuthorityId, "ren");

  const slashArguments = buildSlashCommandArguments(catalog, [
    { name: "field", value: "______XXXX" },
    { name: "next", value: "TI" },
    { name: "height", value: 4 },
    { name: "hold", value: "off" },
    { name: "kicktable", value: "srs-plus" },
  ]);
  assert.deepEqual(slashArguments, [
    "ren",
    "--board-mask-v1",
    `${"0".repeat(57)}3c0`,
    "--height",
    "4",
    "--queue",
    "TI",
    "--no-hold",
    "--rule",
    "srs-plus",
  ]);
  assert.equal(slashArguments.includes("--spin-profile"), false);
  assert.equal(slashArguments.includes("--initial-combo"), false);
  assert.equal(slashArguments.includes("--minimum-damage"), false);
  assert.doesNotThrow(
    () => buildSlashCommandArguments(catalog, [
      { name: "field", value: "__________" },
      { name: "next", value: "I".repeat(23) },
    ]),
  );
});

test("canonical PC routes use native typed observation, B2B, probability, tiling, and failed-queue contracts", () => {
  const pc = findSlashCommand("pc");
  const tilingCapability = findProductCapability("pc.tiling");
  const tiling = pc.subcommands.tiling;
  const failedQueueCapability = findProductCapability("pc.failed-queue");
  const failedQueue = pc.subcommands["failed-queue"];
  const base = [
    { name: "field", value: "__________\n__________" },
    { name: "next", value: "IOTSZ" },
    { name: "lines", value: 2 },
  ];
  assert.deepEqual(
    {
      problemContractId: failedQueue.problemContractId,
      inputSchemaId: failedQueue.inputSchemaId,
      modalSchemaId: failedQueue.modalSchemaId,
      resultContractId: failedQueue.resultContractId,
      resultAllowlist: failedQueue.resultAllowlist,
      argvPrefix: failedQueue.argvPrefix,
    },
    {
      problemContractId: "pc-clear-to-empty.v2",
      inputSchemaId: "pc-pattern.v2",
      modalSchemaId: "pc-pattern.v2",
      resultContractId: "pc-failed-queue.v2",
      resultAllowlist: ["pc-failed-queue.v2"],
      argvPrefix: ["pc", "failed-queue"],
    },
  );
  assert.deepEqual(failedQueueCapability.engine.argvPrefix, ["pc", "failed-queue"]);
  assert.deepEqual(failedQueueCapability.aliases, []);
  assert.equal(findSlashCommand("failed-queue"), null);
  assert.equal(findTextCommand("failed-queue"), null);
  const publicContract = DISCORD_PUBLIC_SEARCH_CONTRACT.find(
    ({ id }) => id === "failed-queue",
  );
  assert.deepEqual(
    {
      capabilityId: publicContract.capabilityId,
      problemContractId: publicContract.problemContractId,
      resultContractId: publicContract.resultContractId,
      engineKinds: publicContract.engineKinds,
    },
    {
      capabilityId: "pc.failed-queue",
      problemContractId: "pc-clear-to-empty.v2",
      resultContractId: "pc-failed-queue.v2",
      engineKinds: ["pc-failed-queue.v2"],
    },
  );
  assert.deepEqual(
    buildSlashCommandArguments(pc.subcommands.path, [
      ...base,
      { name: "hold", value: "T" },
      { name: "kicktable", value: "no-kick" },
      { name: "spin-profile", value: "all-spin-plus" },
      { name: "preserve-b2b", value: "on" },
    ]),
    [
      "pc", "path", "--lines", "2", "--board-mask", "0x0", "--height", "2",
      "--pieces", "5", "--queue", "IOTSZ", "--hold", "T",
      "--spin-profile", "all-spin-plus", "--preserve-b2b",
      "--rule", "no-kick",
    ],
  );
  for (const name of [
    "queue-knowledge",
    "solution-probabilities",
  ]) {
    assert.throws(
      () => buildSlashCommandArguments(pc.subcommands.path, [
        ...base,
        { name, value: "on" },
      ]),
      new RegExp(`unsupported option '${name}'`, "i"),
    );
  }
  assert.throws(
    () => buildSlashCommandArguments(pc.subcommands.minimals, [
      ...base,
      { name: "queue-knowledge", value: "visible-7" },
    ]),
    /visible-7 is unavailable with minimum-cover/,
  );
  assert.deepEqual(
    {
      problemContractId: tiling.problemContractId,
      inputSchemaId: tiling.inputSchemaId,
      modalSchemaId: tiling.modalSchemaId,
      resultContractId: tiling.resultContractId,
      resultAuthorityId: tiling.resultAuthorityId,
      resultAllowlist: tiling.resultAllowlist,
      argvPrefix: tiling.argvPrefix,
      aliases: tilingCapability.aliases,
    },
    {
      problemContractId: "pc-clear-to-empty.v2",
      inputSchemaId: "pc-pattern.v2",
      modalSchemaId: "pc-pattern.v2",
      resultContractId: "pc-tiling-family.v1",
      resultAuthorityId: "tiling",
      resultAllowlist: ["pc-tiling-family.v1"],
      argvPrefix: ["pc", "tiling"],
      aliases: [],
    },
  );
  const tilingArguments = buildSlashCommandArguments(tiling, base);
  assert.deepEqual(
    tilingArguments,
    [
      "pc", "tiling", "--lines", "2", "--board-mask", "0x0", "--height", "2",
      "--pieces", "5", "--queue", "IOTSZ", "--hold", "empty",
    ],
  );
  assert.equal(tilingArguments.includes("--tiling-only"), false);
  assert.equal(tilingArguments.includes("--objective"), false);
  assert.equal(tilingArguments.includes("--rule"), false);
  assert.deepEqual(
    buildSlashCommandArguments(failedQueue, [
      ...base,
      { name: "failed-count", value: 17 },
    ]),
    [
      "pc", "failed-queue", "--lines", "2", "--board-mask", "0x0", "--height", "2",
      "--pieces", "5", "--queue", "IOTSZ", "--hold", "empty",
      "--failed-count", "17", "--rule", "srs-plus",
    ],
  );
  for (const prefix of ["$", ">"]) {
    const request = parseClearraTextRequest(
      `${prefix}pc failed-queue --field grid:__________/__________ --next IOTSZ --lines 2 --failed-count 17`,
      prefix,
    );
    assert.equal(request.command.capabilityId, "pc.failed-queue");
    assert.equal(request.command.publicResultKind, "failed-queue");
    assert.deepEqual(request.arguments_.slice(0, 2), ["pc", "failed-queue"]);
    assert.equal(
      classifyClearraTextCommand(
        `${prefix}pc failed-queue --field grid:__________/__________ --next IOTSZ --lines 2`,
        prefix,
      ),
      "pc.failed-queue",
    );
  }
  assert.equal(
    parseClearraTextRequest(
      "$failed-queue --field grid:__________/__________ --next IOTSZ --lines 2",
      "$",
    ),
    null,
  );
});

test("pc.minimals lowers only through the typed v2 minimum-cover authority", () => {
  const capability = findProductCapability("pc.minimals");
  const minimals = findSlashCommand("pc").subcommands.minimals;
  assert.deepEqual(
    {
      problemContractId: capability.problemContractId,
      inputSchemaId: capability.inputSchemaId,
      modalSchemaId: capability.modalSchemaId,
      resultContractId: capability.resultContractId,
      resultAllowlist: capability.resultAllowlist,
      effectClasses: capability.effectClasses,
      input: capability.engine.input,
      argvPrefix: capability.engine.argvPrefix,
    },
    {
      problemContractId: "pc-clear-to-empty.v2",
      inputSchemaId: "pc-pattern.v2",
      modalSchemaId: "pc-pattern.v2",
      resultContractId: "pc-minimum-cover.v2",
      resultAllowlist: ["pc-minimum-cover.v2"],
      effectClasses: [
        "search_space",
        "probability_semantics",
        "objective_selection",
        "result_materialization",
      ],
      input: "pc-v2",
      argvPrefix: ["pc", "minimals"],
    },
  );
  assert.deepEqual(
    buildSlashCommandArguments(minimals, [
      { name: "field", value: "__________\n__________" },
      { name: "next", value: "IOTSZ" },
      { name: "lines", value: 2 },
    ]),
    [
      "pc", "minimals", "--lines", "2", "--board-mask", "0x0",
      "--height", "2", "--pieces", "5", "--queue", "IOTSZ",
      "--hold", "empty", "--rule", "srs-plus",
    ],
  );
  const publicContract = DISCORD_PUBLIC_SEARCH_CONTRACT.find(
    ({ capabilityId }) => capabilityId === "pc.minimals",
  );
  assert.equal(publicContract.problemContractId, "pc-clear-to-empty.v2");
  assert.equal(publicContract.resultContractId, "pc-minimum-cover.v2");
  assert.deepEqual(publicContract.engineKinds, ["pc-minimum-cover.v2"]);
});
