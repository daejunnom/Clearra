import assert from "node:assert/strict";
import test from "node:test";

import { decodeCtk3, encodeCtk3 } from "ctk3";
import { encoder as fumenEncoder, Field } from "tetris-fumen";

import { ClearraDirectExecutor } from "../src/clearra/direct-executor.mjs";
import { Clearrabot } from "../src/bot.mjs";
import {
  classifyClearraTextCommand,
  parseClearraTextMessage,
  parseClearraTextRequest,
} from "../src/clearra/text-command.mjs";
import { buildSearchPreviewDocument } from "../src/viewer/search-preview.mjs";

const remoteExecution = Object.freeze({
  workers: 8,
  logicalProcessors: 8,
  outputFormat: "json",
  includeSolutionData: true,
});

test("retired compatibility spellings have no executable identity", () => {
  const cases = [
    ["bestsave", "best-save", false],
    ["bestsetup", "best-setup", false],
    ["congruentcover", "congruent-cover", false],
    ["coverpercent", "cover-percent", false],
    ["dpcfinder", "dpc-finder", false],
    ["pcsetup", "pc-setup", false],
    ["scoreminimals", "score-minimals", false],
    ["setupcover", "setup-cover", false],
    ["specialcover", "special-cover", false],
    ["spincover", "spin-cover", false],
  ];

  for (const [compatibilityName, slashName, sfinderAllowed] of cases) {
    assert.equal(
      classifyClearraTextCommand(`$sfinder ${compatibilityName} PRIVATE`, "$"),
      sfinderAllowed ? slashName : null,
    );
    assert.equal(
      classifyClearraTextCommand(`>clearra sfinder ${compatibilityName} PRIVATE`, ">"),
      null,
    );
  }
});

test("catalog text requests retain the raw field for the parallel preview", () => {
  const request = parseClearraTextRequest(
    "$pc path --field XXXXXX____ --next I --lines 1",
    "$",
    remoteExecution,
  );
  assert.equal(request.command.name, "path");
  assert.deepEqual(request.rawOptions, [
    { name: "field", value: "XXXXXX____" },
    { name: "next", value: "I" },
    { name: "lines", value: "1" },
  ]);
  assert.equal(request.argumentSets.length, 1);
  assert.equal(request.arguments_, request.argumentSets[0]);
  assert.equal(request.automaticPcTargets, false);
  assert.equal(request.arguments_[4], "--board-mask");
  assert.equal(request.helpTarget, null);
  assert.ok(Object.isFrozen(request));
  assert.ok(Object.isFrozen(request.argumentSets));
  assert.ok(Object.isFrozen(request.argumentSets[0]));
  assert.ok(Object.isFrozen(request.rawOptions));
  assert.ok(Object.isFrozen(request.rawOptions[0]));
});

test("spin-structure text shorthand accepts positional and named field contracts", () => {
  const positional = parseClearraTextRequest(
    ">spin-structure search __________ tIo 1+ all-mini srs-plus",
    ">",
    remoteExecution,
  );
  assert.equal(positional.command.name, "spin-structure");
  assert.deepEqual(positional.rawOptions, [
    { name: "field", value: "__________" },
    { name: "pieces", value: "tIo" },
    { name: "lines", value: "1+" },
    { name: "spin-profile", value: "all-mini" },
    { name: "kicktable", value: "srs-plus" },
  ]);
  assert.deepEqual(positional.argumentSets[0].slice(0, 14), [
    "spin-structure",
    "search",
    "--board-mask-v1",
    "0".repeat(60),
    "--pieces",
    "TIO",
    "--height",
    "8",
    "--lines",
    "1+",
    "--spin-profile",
    "all-mini",
    "--rule",
    "srs-plus",
  ]);
  assert.deepEqual(positional.argumentSets[0].slice(14), [
    "--auto-workers",
    "8",
    "--format",
    "json",
    "--include-solution-data",
  ]);

  const named = parseClearraTextRequest(
    "$spin-structure search --field __________ --pieces zst --spin-profile all-spin-plus",
    "$",
    remoteExecution,
  );
  assert.deepEqual(named.rawOptions, [
    { name: "field", value: "__________" },
    { name: "pieces", value: "zst" },
    { name: "spin-profile", value: "all-spin-plus" },
  ]);
  assert.deepEqual(named.argumentSets[0].slice(0, 12), [
    "spin-structure",
    "search",
    "--board-mask-v1",
    "0".repeat(60),
    "--pieces",
    "ZST",
    "--height",
    "8",
    "--lines",
    "1+",
    "--spin-profile",
    "all-spin-plus",
  ]);
});

test("retired cat-finder names are not accepted by either text prefix", () => {
  for (const prefix of ["$", ">"] ) {
    for (const command of [
      "cat-finder",
      "cat_finder",
      "catfinder",
      "sfinder cat-finder",
      "sfinder cat_finder",
      "sfinder catfinder",
      "clearra sfinder cat-finder",
      "clearra sfinder cat_finder",
      "clearra sfinder catfinder",
    ]) {
      const content = `${prefix}${command} __________ SIJSTLZO 5 true`;
      assert.equal(parseClearraTextRequest(content, prefix, remoteExecution), null);
      assert.equal(classifyClearraTextCommand(content, prefix), null);
    }
  }
});

test("damage text command keeps the native 24-row forward-search prefix", () => {
  const field = Array(24).fill("__________").join("\n");
  const request = parseClearraTextRequest(
    `$forward damage \`\`\`field\n${field}\n\`\`\` SI`,
    "$",
    remoteExecution,
  );
  assert.equal(request.command.name, "damage");
  assert.deepEqual(request.argumentSets[0].slice(0, 7), [
    "damage",
    "--board-mask-v1",
    "0".repeat(60),
    "--height",
    "8",
    "--queue",
    "SI",
  ]);
});

test("build-100 shows its shared field count instead of damage", async () => {
  const bot = new Clearrabot({}, {}, { executor: {}, gifRenderer: { stop() {} } });
  for (const [kind, resultKind, goal, label] of [
    ["damage", "build-100", "build", "구축"],
  ]) {
    const stdout = JSON.stringify({
      kind,
      summary: {
        guarantee: { kind: goal, depth: "all", mirror: "either", total_patterns: 5040, covered_fields: 0 },
        maximum_damage: 0,
      },
    });
    const result = await bot.buildResultMessage(
      { exitCode: 0, stdout }, false, { resultKind, locale: "ko" },
    );
    assert.ok(result.payload.content.includes(label + " 100%"));
    assert.match(result.payload.content, /5040.*공통 필드 0개/u);
    assert.match(result.payload.content, /마지막 배치 직후.*좌우 반전 포함/u);
    assert.doesNotMatch(result.payload.content, /최대 대미지/u);
    const stale = JSON.parse(stdout);
    stale.summary.guarantee.depth = "within";
    const denied = await bot.buildResultMessage(
      { exitCode: 0, stdout: JSON.stringify(stale) }, false, { resultKind, locale: "en" },
    );
    assert.match(denied.payload.content, /inconsistent result/u);
  }
});

test("REN text command preserves fixed queue geometry", () => {
  const request = parseClearraTextRequest(
    "$forward ren --field ______XXXX --next TI --height 4 --hold off --kicktable srs-plus",
    "$",
    remoteExecution,
  );
  assert.equal(request.command.capabilityId, "forward.ren");
  assert.deepEqual(request.argumentSets[0].slice(0, 11), [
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
    "--auto-workers",
  ]);
  assert.equal(request.argumentSets[0].includes("--spin-profile"), false);
  assert.equal(request.argumentSets[0].includes("--initial-combo"), false);
  assert.equal(request.argumentSets[0].includes("--minimum-damage"), false);
});

test("greater-than cover text commands reuse the two-field slash contract", () => {
  const arguments_ = parseClearraTextMessage(
    ">build probability --base __________ --target XXXX______ --next I --kicktable srs-plus",
    ">",
    { ...remoteExecution, workers: 4, logicalProcessors: 4 },
  );
  assert.deepEqual(arguments_.slice(0, 13), [
    "build-probability",
    "--base-mask",
    "0".repeat(60),
    "--target-mask",
    `${"0".repeat(59)}f`,
    "--height",
    "8",
    "--queue",
    "I",
    "--hold",
    "empty",
    "--rule",
    "srs-plus",
  ]);
  assert.deepEqual(arguments_.slice(13), [
    "--auto-workers",
    "4",
    "--format",
    "json",
    "--include-solution-data",
  ]);
});

test("dollar and greater-than path commands accept positional CTK3 and option Fumen inputs", () => {
  const cells = ["I", "O", null, null, null, null, null, null, null, null];
  const ctk3 = encodeCtk3({
    width: 10,
    pages: [{ height: 1, cells }],
  });
  const fumen = fumenEncoder.encode([{
    field: Field.create("IO________"),
  }]);
  const cases = [
    ["$", `$pc path ${ctk3} I 1`, ctk3],
    [">", `>pc path --field ${fumen} --next I --lines 1`, fumen],
  ];

  for (const [prefix, content, source] of cases) {
    const request = parseClearraTextRequest(content, prefix, remoteExecution);
    assert.deepEqual(request.rawOptions, [
      { name: "field", value: source },
      { name: "next", value: "I" },
      { name: "lines", value: "1" },
    ]);
    assert.deepEqual(request.argumentSets[0].slice(0, 8), [
      "pc", "path", "--lines", "1",
      "--board-mask", "0x3", "--height", "1",
    ]);

    const preview = buildSearchPreviewDocument(request.command, request.rawOptions);
    assert.equal(preview.format, "ctk3");
    assert.deepEqual(decodeCtk3(preview.source).pages[0].cells, cells);
  }
});

test("dollar and greater-than commands preserve quoted and fenced multiline grids", () => {
  const cases = [
    [
      "$",
      `$pc path --field "__________\n______####" --next I --lines 2`,
    ],
    [
      ">",
      `>pc path --field \`\`\`text\n__________\n______####\n\`\`\` --next I --lines 2`,
    ],
  ];

  for (const [prefix, content] of cases) {
    const request = parseClearraTextRequest(content, prefix, remoteExecution);
    assert.equal(request.rawOptions[0].name, "field");
    assert.equal(request.rawOptions[0].value, "__________\n______####");
    assert.deepEqual(request.argumentSets[0].slice(0, 8), [
      "pc", "path", "--lines", "2",
      "--board-mask", "0x3c0", "--height", "2",
    ]);
  }

  assert.throws(
    () => parseClearraTextRequest(
      "$pc path --field ```\n..........\n--next I",
      "$",
      remoteExecution,
    ),
    /unterminated code block/,
  );
});

test("greater-than cover accepts two positional multiline field code blocks", () => {
  const request = parseClearraTextRequest(
    `>build probability \`\`\`text\n__________\n__________\n\`\`\` \`\`\`field\n__________\n####______\n\`\`\` I`,
    ">",
    remoteExecution,
  );
  assert.deepEqual(request.rawOptions, [
    { name: "base", value: "__________\n__________" },
    { name: "target", value: "__________\n####______" },
    { name: "next", value: "I" },
  ]);
  assert.deepEqual(request.argumentSets[0].slice(0, 11), [
    "build-probability",
    "--base-mask",
    "0".repeat(60),
    "--target-mask",
    `${"0".repeat(59)}f`,
    "--height",
    "8",
    "--queue",
    "I",
    "--hold",
    "empty",
  ]);
});

test("dollar and greater-than cover commands preserve both positional and option CTK3/Fumen fields in previews", () => {
  const baseCells = [
    "I", "O", null, null, null, null, null, null, null, null,
  ];
  const targetCells = [
    null, null, null, null, "T", "T", "T", "T", null, null,
  ];
  const ctk3Base = encodeCtk3({
    width: 10,
    pages: [{ height: 1, cells: baseCells }],
  });
  const ctk3Target = encodeCtk3({
    width: 10,
    pages: [{ height: 1, cells: targetCells }],
  });
  const fumenBase = fumenEncoder.encode([{
    field: Field.create("IO________"),
  }]);
  const fumenTarget = fumenEncoder.encode([{
    field: Field.create("____TTTT__"),
  }]);
  const cases = [
    ["$", `$build probability ${ctk3Base} ${fumenTarget} I`, ctk3Base, fumenTarget],
    [
      ">",
      `>build probability --base ${fumenBase} --target ${ctk3Target} --next I`,
      fumenBase,
      ctk3Target,
    ],
  ];

  for (const [prefix, content, base, target] of cases) {
    const request = parseClearraTextRequest(content, prefix, remoteExecution);
    assert.deepEqual(request.rawOptions, [
      { name: "base", value: base },
      { name: "target", value: target },
      { name: "next", value: "I" },
    ]);
    assert.deepEqual(request.argumentSets[0].slice(0, 11), [
      "build-probability",
      "--base-mask",
      `${"0".repeat(59)}3`,
      "--target-mask",
      `${"0".repeat(58)}f0`,
      "--height",
      "8",
      "--queue",
      "I",
      "--hold",
      "empty",
    ]);

    const preview = buildSearchPreviewDocument(request.command, request.rawOptions);
    assert.equal(preview.document.pages.length, 2);
    assert.deepEqual(preview.document.pages[0].cells, baseCells);
    assert.deepEqual(preview.document.pages[1].cells, [
      "I", "O", null, null, "T", "T", "T", "T", null, null,
    ]);
  }
});

test("text cover preparation prioritizes the two-field preview over an inline document candidate", async () => {
  const base = encodeCtk3({
    width: 10,
    pages: [{
      height: 1,
      cells: ["I", "O", null, null, null, null, null, null, null, null],
    }],
  });
  const target = fumenEncoder.encode([{
    field: Field.create("____TTTT__"),
  }]);
  const bot = new Clearrabot(
    {},
    {
      oracleRenderEnabled: true,
      oracleTextEnabled: true,
      oracleCommandPrefixes: ["$", ">"],
      oracleMaxInputChars: 2_000,
      oracleMaxPages: 128,
      oracleMaxCtk3FileBytes: 1024 * 1024,
      searchWorkersPerSession: 1,
      processLogicalProcessors: 1,
    },
    {
      executor: { async execute() { throw new Error("must not execute"); } },
      gifRenderer: { stop() {} },
    },
  );

  try {
    const prepared = await bot.prepareOracleMessage({
      id: "mixed-cover",
      channel_id: "channel",
      content: `$build probability ${base} ${target} I`,
      author: { id: "user", bot: false },
      attachments: [],
    });
    assert.equal(prepared.previewDocument.document.pages.length, 2);
    assert.deepEqual(prepared.previewDocument.document.pages[0].cells, [
      "I", "O", null, null, null, null, null, null, null, null,
    ]);
    assert.deepEqual(prepared.previewDocument.document.pages[1].cells, [
      "I", "O", null, null, "T", "T", "T", "T", null, null,
    ]);
  } finally {
    bot.stop();
  }
});

test("explicit clearra and noncatalog sfinder raw routes are disabled", () => {
  for (const content of [
    "$clearra path --field __________ --next I",
    "$clearra pc --lines 2",
    "$sfinder pc --lines 2",
    "$sfinder damage __________ I",
    "$sfinder finesse search XXXX______ I __________",
    "$sfinder pc-setup IOT",
    "$sfinder cover PRIVATE",
    "$sfinder unknown --field __________",
  ]) {
    assert.equal(parseClearraTextMessage(content, "$", remoteExecution), null);
    assert.equal(classifyClearraTextCommand(content, "$"), null);
  }
  assert.throws(
    () => parseClearraTextMessage("$pc --lines 2", "$", remoteExecution),
    /requires one of: solutions, path, minimals, score, score-minimals, tiling, failed-queue, score-finder/,
  );
});

test("text help requests expose a non-executable request matching slash help", () => {
  const cases = [
    ["$help", "$", null],
    ["$help pc path", "$", "pc path"],
    ["$help --arguments path", "$", "path"],
    ["$help --arguments=score-minimals", "$", "score-minimals"],
    [">help arguments:cover", ">", "cover"],
  ];

  for (const [content, prefix, helpTarget] of cases) {
    const request = parseClearraTextRequest(content, prefix, remoteExecution);
    assert.equal(request.command.kind, "help");
    assert.equal(request.helpTarget, helpTarget);
    assert.equal(request.arguments_, null);
    assert.deepEqual(request.argumentSets, []);
    assert.deepEqual(request.rawOptions, []);
    assert.ok(Object.isFrozen(request));
    assert.ok(Object.isFrozen(request.argumentSets));
    assert.ok(Object.isFrozen(request.rawOptions));
    assert.equal(
      parseClearraTextMessage(content, prefix, remoteExecution),
      null,
    );
  }
});

test("text help rejects ambiguous or empty arguments", () => {
  assert.throws(
    () => parseClearraTextRequest("$help pc path cover", "$", remoteExecution),
    /at most one command name/,
  );
  assert.throws(
    () => parseClearraTextRequest("$help --arguments=", "$", remoteExecution),
    /cannot be empty/,
  );
});

test("text input rejects unregistered aliases, switches and command paths", () => {
  for (const flag of ["-t", "-p", "-h", "--fumen", "--tetfu", "--patterns", "--queue",
    "--pattern", "--rule", "--knowledge", "--aggregate", "--no-hold", "--clear"]) {
    assert.throws(() => parseClearraTextRequest(`$pc solutions ${flag} I`, "$"), /does not expose/);
  }
  assert.throws(() => parseClearraTextRequest("$build evaluate cover", "$"), /requires one of/);
  assert.throws(() => parseClearraTextRequest("$forward build_100 I", "$"), /requires one of/);
});

test("real build-100 result reaches the Discord runner and common-field attachment", {
  skip: !process.env.CLEARRA_PARITY_EXECUTABLE, timeout: 25_000,
}, async () => {
  const executor = new ClearraDirectExecutor({
    executable: process.env.CLEARRA_PARITY_EXECUTABLE, processLogicalProcessors: 1,
    searchWorkersPerSession: 1, useAllLogicalProcessors: false, searchTimeoutMs: 10_000,
    interactionDeadlineMs: 15_000, maxOutputBytes: 4 * 1024 * 1024,
    maxArtifactBytes: 4 * 1024 * 1024, terminationGraceMs: 1_000,
  });
  const bot = new Clearrabot({}, {}, { executor, gifRenderer: { stop() {} } });
  const filtered = parseClearraTextRequest(
    "$forward build-100 grid:XXXXXX____ [IO]!O --hold on --preserve-b2b on --lines 1+", "$",
  );
  const withLines = await executor.execute(filtered.arguments_);
  assert.equal(withLines.exitCode, 0, withLines.stderr);
  const rows = JSON.parse(withLines.stdout).contract.artifacts.forward.outcomes;
  assert.ok(rows.length > 0);
  for (const row of rows) {
    assert.equal(row.path.length, 3);
    assert.equal(BigInt(row.final_board).toString(2).replaceAll("0", "").length, 8);
  }
  const request = parseClearraTextRequest("$forward build-100 grid:__________ [IO]! --hold on", "$");
  const result = await executor.execute(request.arguments_);
  assert.equal(result.exitCode, 0, result.stderr);
  const native = JSON.parse(result.stdout);
  assert.equal(native.runtime_identity.source_commit, process.env.CLEARRA_PARITY_SOURCE_COMMIT);
  assert.equal(native.kind, "damage");
  assert.equal(native.summary.guarantee.kind, "build");
  assert.equal(native.summary.guarantee.depth, "all");
  assert.equal(native.summary.guarantee.total_patterns, 2);
  assert.ok(native.summary.guarantee.covered_fields > 0);
  const message = await bot.buildResultMessage(result, false, {
    resultKind: request.command.resultAuthorityId, locale: "ko",
  });
  assert.match(message.payload.content, /구축 100%/u);
  assert.match(message.payload.content, /2개 큐/u);
  assert.equal(message.files.length, 1);
  const doc = decodeCtk3(new TextDecoder().decode(message.files[0].bytes));
  assert.equal(doc.pages.length, native.summary.guarantee.covered_fields);
});
