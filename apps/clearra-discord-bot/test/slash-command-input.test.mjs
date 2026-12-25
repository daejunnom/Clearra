import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { encodeCtk3 } from "ctk3";
import { encoder as fumenEncoder, Field } from "tetris-fumen";

import {
  findSlashCommand,
  formatSlashCommandHelp,
} from "../src/discord/slash-command-catalog.mjs";
import {
  automaticPcLines,
  buildSlashCommandArgumentPlan,
  buildSlashCommandArgumentSets,
  buildSlashCommandArguments,
  normalizeSearchField,
  queuePatternPieceCount,
} from "../src/discord/slash-command-input.mjs";

const pcTargetFrameRows = readFileSync(
  new URL("../../../tests/fixtures/contracts/pc_target_frame_parity.v1.tsv", import.meta.url),
  "utf8",
)
  .split(/\r?\n/u)
  .filter((line) => line && !line.startsWith("#"))
  .map((line) => {
    const columns = line.split("\t");
    assert.equal(columns.length, 7, `target-frame fixture column count: ${line}`);
    return Object.freeze({
      id: columns[0],
      lines: Number(columns[1]),
      rawMask: BigInt(`0x${columns[2]}`),
      normalizedMask: columns[3] === "-" ? null : BigInt(`0x${columns[3]}`),
      requiredPieces: columns[5] === "-" ? null : Number(columns[5]),
      outcome: columns[6],
    });
  });

function compactGridFromMask(mask) {
  const highestBit = mask === 0n ? 0 : mask.toString(2).length - 1;
  const height = Math.max(1, Math.floor(highestBit / 10) + 1);
  const rows = [];
  for (let y = height - 1; y >= 0; y -= 1) {
    let row = "";
    for (let x = 0; x < 10; x += 1) {
      row += (mask & (1n << BigInt(y * 10 + x))) === 0n ? "_" : "#";
    }
    rows.push(row);
  }
  return `grid:${rows.join("/")}`;
}

test("Discord 7..24L Tiling, Minimum, Chance, Failed Queue and Replay retain all field words and normalize the explicit or automatic target once", () => {
  for (const product of ["tiling", "minimals", "failed-queue", "path"]) {
  const command = findSlashCommand("pc").subcommands[product];
  const rows = readFileSync(new URL("../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv", import.meta.url), "utf8")
    .split(/\r?\n/u).filter(line => line && !line.startsWith("#"));
  for (const row of rows) {
    const [id, height, hex, pieces, queue] = row.split("\t");
    const field = compactGridFromMask(BigInt(`0x${hex}`));
    const options = [{ name: "field", value: field }, { name: "next", value: queue },
      { name: "lines", value: Number(height) }, { name: "hold", value: "disabled" }];
    const args = buildSlashCommandArguments(command, options);
    assert.deepEqual(args.slice(0, 2), ["pc", product]);
    assert.equal(args[args.indexOf("--height") + 1], height, id);
    assert.equal(args[args.indexOf("--pieces") + 1], pieces, id);
    assert.equal(BigInt(args[args.indexOf("--board-mask") + 1]), BigInt(`0x${hex}`), id);
    const automatic = buildSlashCommandArgumentPlan(command, options.filter(option => option.name !== "lines"));
    assert.equal(automatic.automaticPcTargets, true);
    assert.deepEqual(automatic.argumentSets, [args], `${id}: only the whole target fits this supply`);
  }
  assert.deepEqual(automaticPcLines({ occupied: 0n, pieceCount: 60, maxLines: 24 }),
    Array.from({ length: 12 }, (_, index) => 2 + index * 2));
  assert.throws(() => buildSlashCommandArguments(command, [
    { name: "field", value: "grid:__________" }, { name: "next", value: "I" }, { name: "lines", value: 25 },
  ]), /1 through 24/u);
  for (const locale of ["en", "ko", "ja"]) {
    assert.match(formatSlashCommandHelp(`pc ${product}`, locale), /1(?:–|〜|\.\.)24/u);
  }
  }
});

test("7..24L Minimum, Replay and Failed Queue preserve B2B and spin profile without erasing field words", () => {
  const rows = readFileSync(new URL("../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv", import.meta.url), "utf8")
    .split(/\r?\n/u).filter(line => line && !line.startsWith("#"));
  for (const product of ["minimals", "path", "failed-queue"]) {
    const command = findSlashCommand("pc").subcommands[product];
    for (const row of rows) {
      const [id, height, hex, , queue] = row.split("\t");
      const args = buildSlashCommandArguments(command, [
        { name: "field", value: compactGridFromMask(BigInt(`0x${hex}`)) }, { name: "next", value: queue },
        { name: "lines", value: Number(height) }, { name: "hold", value: "disabled" },
        { name: "preserve-b2b", value: "on" }, { name: "spin-profile", value: "all-spin" },
      ]);
      assert.equal(args.includes("--preserve-b2b"), true, id);
      assert.equal(args[args.indexOf("--spin-profile") + 1], "all-spin", id);
      assert.equal(args[args.indexOf("--lines") + 1], height, id);
      assert.equal(BigInt(args[args.indexOf("--board-mask") + 1]), BigInt(`0x${hex}`), id);
    }
    for (const locale of ["en", "ko", "ja"]) {
      const help = formatSlashCommandHelp(`pc ${product}`, locale);
      assert.doesNotMatch(help, /B2B preservation must be off|B2B preservation is not connected|B2B 보존을 off|B2B 보존은 아직|B2B維持はoff|B2B維持にはまだ/u);
    }
  }
});

test("typed score products retain the same 7..24L inputs without widening legacy replay", () => {
  const rows = readFileSync(new URL("../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv", import.meta.url), "utf8")
    .split(/\r?\n/u).filter(line => line && !line.startsWith("#"));
  for (const product of ["score", "score-minimals", "score-finder"]) {
    const command = findSlashCommand("pc").subcommands[product];
    for (const row of rows) {
      const [id, height, hex, pieces, queue] = row.split("\t");
      const options = [{ name: "field", value: compactGridFromMask(BigInt(`0x${hex}`)) },
        { name: "next", value: queue }, { name: "lines", value: Number(height) },
        { name: "hold", value: "disabled" }];
      const args = buildSlashCommandArguments(command, options);
      assert.deepEqual(args.slice(0, 2), ["pc", product]);
      assert.equal(args[args.indexOf("--height") + 1], height, id);
      assert.equal(args[args.indexOf("--pieces") + 1], pieces, id);
      assert.equal(BigInt(args[args.indexOf("--board-mask") + 1]), BigInt(`0x${hex}`), id);
      assert.deepEqual(buildSlashCommandArgumentPlan(command, options.filter(option => option.name !== "lines")).argumentSets, [args]);
    }
    for (const locale of ["en", "ko", "ja"]) {
      assert.match(formatSlashCommandHelp(`pc ${product}`, locale), /1(?:–|〜|\.\.)24/u);
    }
  }
});

test("Failed Queue rejects unsupported observation at registration", () => {
  const command = findSlashCommand("pc").subcommands["failed-queue"];
  const options = [
    { name: "field", value: "grid:__________" }, { name: "next", value: "I".repeat(20) },
    { name: "lines", value: 8 },
  ];
  assert.throws(() => buildSlashCommandArguments(command,
    [...options, { name: "queue-knowledge", value: "visible-7" }]), /unsupported option/u);
});

test("Discord PC input shares the 1..6L target-frame and initial-clear corpus", () => {
  const command = findSlashCommand("pc").subcommands.path;
  const expectedError = Object.freeze({
    "target-lines-invalid": /lines must be an integer from 1 through 24/u,
    "area-impossible": /target does not contain a whole number of tetrominoes/u,
    "outside-target": /field has occupied cells above the requested PC target/u,
  });

  for (const row of pcTargetFrameRows) {
    const options = [
      { name: "field", value: compactGridFromMask(row.rawMask) },
      { name: "next", value: "I".repeat(row.requiredPieces ?? 1) },
      { name: "lines", value: row.lines },
      { name: "hold", value: "disabled" },
    ];
    if (row.outcome !== "valid") {
      assert.throws(
        () => buildSlashCommandArguments(command, options),
        expectedError[row.outcome],
        row.id,
      );
      continue;
    }

    const arguments_ = buildSlashCommandArguments(command, options);
    assert.equal(arguments_[arguments_.indexOf("--lines") + 1], String(row.lines), row.id);
    assert.equal(arguments_[arguments_.indexOf("--height") + 1], String(row.lines), row.id);
    assert.equal(
      arguments_[arguments_.indexOf("--pieces") + 1],
      String(row.requiredPieces),
      row.id,
    );
    assert.equal(
      arguments_[arguments_.indexOf("--board-mask") + 1],
      `0x${row.normalizedMask.toString(16)}`,
      `${row.id}: Discord forwards the normalized initial field`,
    );
  }
});

test("advanced objective selection is absent from slash input contracts", () => {
  const pc = findSlashCommand("pc");
  for (const command of Object.values(pc.subcommands)) {
    assert.equal(
      command.registration.options.some(({ name }) => name === "objective"),
      false,
      command.subcommand,
    );
  }
  assert.throws(
    () => buildSlashCommandArguments(pc.subcommands.path, [
      { name: "field", value: "XXXXXX____" },
      { name: "next", value: "I" },
      { name: "lines", value: 1 },
      { name: "objective", value: "unique" },
    ]),
    /unsupported option 'objective'/,
  );
});

test("Build v2 cover source-pieces lowers once after hold", () => {
  const command = findSlashCommand("build").subcommands.cover;
  const common = [
    { name: "base-mask", value: "0x0" },
    { name: "target-mask", value: "0xf" },
    { name: "height", value: 1 },
    { name: "queue", value: "I" },
    { name: "hold", value: "T" },
  ];

  for (const value of [1, 4_294_967_295]) {
    const arguments_ = buildSlashCommandArguments(command, [
      ...common,
      { name: "source-pieces", value },
    ]);
    const sourceIndex = arguments_.indexOf("--source-pieces");
    assert.notEqual(sourceIndex, -1);
    assert.equal(arguments_[sourceIndex + 1], String(value));
    const holdIndex = arguments_.indexOf("--hold");
    assert.notEqual(holdIndex, -1);
    assert.equal(arguments_[holdIndex + 1], "T");
    assert.equal(
      arguments_.filter((argument) => argument === "--source-pieces").length,
      1,
    );
  }

  assert.equal(
    buildSlashCommandArguments(command, common).includes("--source-pieces"),
    false,
  );

  for (const value of [0, 4_294_967_296]) {
    assert.throws(
      () => buildSlashCommandArguments(command, [
        ...common,
        { name: "source-pieces", value },
      ]),
      /source-pieces must be an integer from 1 through 4294967295/,
    );
  }
  assert.throws(
    () => buildSlashCommandArguments(command, [
      ...common,
      { name: "source-pieces", value: 1 },
      { name: "source-pieces", value: 17 },
    ]),
    /source-pieces.*more than once/,
  );

});

test("Build v2 cover exposes only its closed mask-source option set", () => {
  const command = findSlashCommand("build").subcommands.cover;
  const optionNames = command.registration.options.map(({ name }) => name);
  assert.deepEqual(optionNames, [
    "base-mask",
    "target-mask",
    "height",
    "queue",
    "patterns",
    "hold",
    "queue-knowledge",
    "objective",
    "kicktable",
    "source-pieces",
  ]);
  const common = [
    { name: "base-mask", value: "0x0" },
    { name: "target-mask", value: "0xf" },
    { name: "height", value: 1 },
    { name: "queue", value: "I" },
  ];
  for (const name of [
    "aggregation",
    "spin-profile",
    "preserve-b2b",
    "solution-probabilities",
    "finesse",
    "finesse-knowledge",
    "mirror",
  ]) {
    assert.throws(
      () => buildSlashCommandArguments(command, [
        ...common,
        { name, value: "on" },
      ]),
      new RegExp(`unsupported option '${name}'`, "i"),
    );
  }
  assert.throws(
    () => buildSlashCommandArguments(command, [
      ...common,
      { name: "solution-probability", value: "on" },
    ]),
    /unsupported option 'solution-probability'/,
  );
});

test("Build probability exposes and lowers all seven CLI-owned result aggregations", () => {
  const command = findSlashCommand("build").subcommands.probability;
  assert.equal(command.capabilityId, "build.probability");
  assert.deepEqual(command.argvPrefix, ["build-probability"]);
  assert.deepEqual(
    command.registration.options.map(({ name }) => name),
    [
      "next",
      "base",
      "target",
      "kicktable",
      "height",
      "hold",
      "source-pieces",
      "aggregation",
      "result-mode",
      "spin-profile",
      "preserve-b2b",
      "solution-probabilities",
      "finesse",
      "finesse-knowledge",
      "mirror",
      "score-profile",
      "initial-b2b",
      "failed-count",
    ],
  );
  const common = [
    { name: "next", value: "I" },
    { name: "base", value: "__________" },
    { name: "target", value: "####______" },
  ];
  const modes = [
    "all-solutions",
    "complete-replay-paths",
    "minimum-solutions",
    "field-average-score",
    "fixed-queue-maximum-score",
    "highest-score-minimum-set",
    "failed-queues",
  ];
  for (const mode of modes) {
    const arguments_ = buildSlashCommandArguments(command, [
      ...common,
      { name: "result-mode", value: mode },
    ]);
    if (mode === "minimum-solutions") {
      assert.deepEqual(arguments_.slice(0, 2), ["build", "cover"]);
      assert.equal(arguments_.includes("--result-mode"), false);
      assert.deepEqual(
        arguments_.slice(arguments_.indexOf("--objective"), arguments_.indexOf("--objective") + 2),
        ["--objective", "min-cover"],
      );
      assert.deepEqual(
        arguments_.slice(arguments_.indexOf("--backend"), arguments_.indexOf("--backend") + 2),
        ["--backend", "cpu"],
      );
      assert.equal(arguments_.includes("--no-backend-fallback"), true);
    } else {
      assert.equal(arguments_[0], "build-probability");
      assert.equal(
        arguments_.includes("--result-mode"),
        mode !== "all-solutions",
      );
    }
    const scoreMode = [
      "field-average-score",
      "fixed-queue-maximum-score",
      "highest-score-minimum-set",
    ].includes(mode);
    assert.equal(arguments_.includes("--score-profile"), scoreMode);
    assert.equal(arguments_.includes("--initial-b2b"), scoreMode);
    assert.equal(arguments_.includes("--failed-count"), mode === "failed-queues");
  }
});

test("Build probability result-mode compatibility and mode-only inputs fail closed", () => {
  const command = findSlashCommand("build").subcommands.probability;
  const common = [
    { name: "next", value: "[I]!" },
    { name: "base", value: "__________" },
    { name: "target", value: "####______" },
  ];
  assert.throws(
    () => buildSlashCommandArguments(command, [
      ...common,
      { name: "result-mode", value: "fixed-queue-maximum-score" },
    ]),
    /exact queue/i,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      ...common,
      { name: "result-mode", value: "field-average-score" },
      { name: "aggregation", value: "spin" },
    ]),
    /Non-all Build result modes require aggregation=buildability/u,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      ...common,
      { name: "result-mode", value: "all-solutions" },
      { name: "score-profile", value: "tetrio" },
    ]),
    /require a score result-mode/u,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      ...common,
      { name: "result-mode", value: "all-solutions" },
      { name: "failed-count", value: 3 },
    ]),
    /requires result-mode=failed-queues/u,
  );
});

test("Build replay and score modes bound occupied rows without rejecting empty display rows", () => {
  const command = findSlashCommand("build").subcommands.probability;
  const compactModes = [
    "complete-replay-paths",
    "field-average-score",
    "fixed-queue-maximum-score",
    "highest-score-minimum-set",
  ];
  const lowFields = [
    { name: "next", value: "I" },
    { name: "base", value: "__________" },
    { name: "target", value: "####______" },
    { name: "height", value: 8 },
  ];
  const occupiedSeventhRow = [
    { name: "next", value: "I" },
    {
      name: "base",
      value: ["####______", ...Array(6).fill("__________")].join("\n"),
    },
    { name: "target", value: "####______" },
  ];

  for (const mode of compactModes) {
    const arguments_ = buildSlashCommandArguments(command, [
      ...lowFields,
      { name: "result-mode", value: mode },
    ]);
    assert.deepEqual(
      arguments_.slice(arguments_.indexOf("--height"), arguments_.indexOf("--height") + 2),
      ["--height", "8"],
      `${mode} must preserve explicitly requested empty display rows`,
    );
    assert.throws(
      () => buildSlashCommandArguments(command, [
        ...occupiedSeventhRow,
        { name: "result-mode", value: mode },
      ]),
      /bottom six rows; empty display rows are allowed/u,
      mode,
    );
  }
});

test("PC text grids are top-down, colorless, case-insensitive, and limited to 6x10", () => {
  assert.deepEqual(normalizeSearchField("..........\n....xT...."), {
    format: "occupied-field",
    sourceFormat: "grid",
    occupied: 48n,
    mask: "0000000000000030",
    height: 1,
  });
  assert.equal(normalizeSearchField("giotszjl##").mask, "00000000000003ff");
  assert.equal(normalizeSearchField("##________").mask, "0000000000000003");
  assert.equal(
    normalizeSearchField(Array(6).fill("..........").join("\n")).occupied,
    0n,
  );
  assert.throws(() => normalizeSearchField("........."), /exactly 10 columns/);
  assert.throws(() => normalizeSearchField("..........."), /exactly 10 columns/);
  assert.throws(
    () => normalizeSearchField(Array(7).fill("..........").join("\n")),
    /one through six rows|at most six rows|1.*6 rows/i,
  );
  assert.throws(
    () => normalizeSearchField("____?_____"),
    (error) => {
      assert.match(error.message, /contains '\?'.*use #.*filled.*_.*empty/);
      assert.doesNotMatch(error.message, /[+~■□]|\b[CGI]\b|\b[01]\b/);
      return true;
    },
  );
});

test("compact grid:row/row syntax avoids Discord rich-text line parsing", () => {
  assert.deepEqual(
    normalizeSearchField("grid:__________ / ####______".replaceAll(" ", "")),
    normalizeSearchField("__________\n####______"),
  );
  assert.equal(
    normalizeSearchField("grid:_#________/##_______#").mask,
    normalizeSearchField("_#________\n##_______#").mask,
  );
});

test("spin-structure preserves inventory multiplicity and lowers every profile explicitly", () => {
  const command = searchCommand("spin-structure");
  const field = textGrid(24);
  const profiles = [
    "t-spins",
    "t-spins-plus",
    "all-mini",
    "all-mini-plus",
    "all-spin",
    "all-spin-plus",
  ];

  for (const profile of profiles) {
    assert.deepEqual(
      buildSlashCommandArguments(command, [
        { name: "pieces", value: "tTio" },
        { name: "field", value: field },
        { name: "lines", value: "2+" },
        { name: "spin-profile", value: profile },
        { name: "kicktable", value: "srs-x" },
      ]),
      [
        "spin-structure",
        "search",
        "--board-mask-v1",
        "0".repeat(60),
        "--pieces",
        "TTIO",
        "--height",
        "8",
        "--lines",
        "2+",
        "--spin-profile",
        profile,
        "--rule",
        "srs-x",
      ],
    );
  }

  assert.deepEqual(
    buildSlashCommandArguments(command, [
      { name: "pieces", value: "TIO" },
      { name: "field", value: textGrid(8) },
    ]).slice(-8),
    ["--pieces", "TIO", "--height", "8", "--lines", "1+", "--spin-profile", "t-spins"],
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "pieces", value: "TIO" },
      { name: "field", value: textGrid(25) },
    ]),
    /one through twenty-four rows|at most 24 rows|1.*24 rows/i,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "pieces", value: "TIO" },
      { name: "field", value: textGrid(8) },
      { name: "spin-profile", value: "combined" },
    ]),
    /profile must be/i,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "pieces", value: "TIO" },
      { name: "field", value: textGrid(8) },
      { name: "lines", value: "5+" },
    ]),
    /lines must be/i,
  );
});

test("automatic PC targets use field blocks and the exact required piece window", () => {
  assert.equal(queuePatternPieceCount("iotszjliotszjl"), 14);
  assert.equal(queuePatternPieceCount("iotszjliotszjli"), 15);
  assert.equal(queuePatternPieceCount("*p7,*p3"), 10);
  assert.equal(queuePatternPieceCount("ip7p3"), 11);
  assert.equal(queuePatternPieceCount("[^tsz]!p4"), 8);
  assert.equal(queuePatternPieceCount("[iosz]t"), 2);
  assert.equal(queuePatternPieceCount("*p 4"), 4);
  assert.throws(() => queuePatternPieceCount("* p4"), /followed immediately/);
  assert.throws(() => queuePatternPieceCount("[iosz] p2"), /unexpected bag token/);
  assert.throws(() => queuePatternPieceCount("ß"), /unsupported token/);
  assert.throws(() => queuePatternPieceCount("*p8"), /may not exceed seven/);
  assert.deepEqual(
    automaticPcLines({ occupied: 0n, pieceCount: 14 }),
    [2, 4],
  );
  assert.deepEqual(
    automaticPcLines({ occupied: 0n, pieceCount: 15 }),
    [2, 4, 6],
  );
  assert.deepEqual(
    automaticPcLines({ occupied: 0xfn << 40n, pieceCount: 14 }),
    [6],
  );
  assert.deepEqual(
    automaticPcLines({ occupied: 0xfn, pieceCount: 9 }),
    [2, 4],
  );
  assert.deepEqual(
    automaticPcLines({ occupied: 0x3n, pieceCount: 12 }),
    [1, 3, 5],
  );
  assert.deepEqual(
    automaticPcLines({ occupied: 0x3n << 20n, pieceCount: 7 }),
    [3],
  );
  assert.deepEqual(
    automaticPcLines({ occupied: 0x3ffffn, pieceCount: 3 }),
    [2],
    "completed input rows compact inside the preserved two-line target frame",
  );
  assert.deepEqual(
    automaticPcLines({ occupied: (0xffn << 20n) | 0x3ffn, pieceCount: 3 }),
    [2],
    "cells above the raw target become valid after an initial completed row clears",
  );
  assert.throws(
    () => automaticPcLines({ occupied: 0n, pieceCount: 4 }),
    /no valid automatic/,
  );
  assert.throws(
    () => automaticPcLines({ occupied: (1n << 20n) - 1n, pieceCount: 1 }),
    /no valid automatic/,
  );
});

test("typed PC automatic targets count an occupied Hold without changing the finite next source", () => {
  const products = ["tiling", "path", "minimals", "failed-queue", "score", "score-minimals", "score-finder"];
  const fullHeightTargets = [2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24];
  for (const product of products) {
    const command = findSlashCommand("pc").subcommands[product];
    for (const queueLength of [14, 15, 60]) {
      const queue = "O".repeat(queueLength);
      for (const hold of ["disabled", "empty", "O"]) {
        const options = [
          { name: "field", value: "grid:__________" },
          { name: "next", value: queue },
          { name: "hold", value: hold },
        ];
        const plan = buildSlashCommandArgumentPlan(command, options);
        const expected = queueLength === 60
          ? fullHeightTargets
          : queueLength === 14 && hold !== "O" ? [2, 4] : [2, 4, 6];
        assert.equal(plan.automaticPcTargets, true);
        assert.deepEqual(
          plan.argumentSets.map(args => Number(args[args.indexOf("--lines") + 1])),
          expected,
          `${product}: queue ${queueLength}, hold ${hold}`,
        );
        for (const args of plan.argumentSets) {
          assert.equal(args[args.indexOf("--queue") + 1], queue, "Hold must not prepend or consume next");
          assert.equal(args.includes("--no-hold"), hold === "disabled");
          if (hold !== "disabled") assert.equal(args[args.indexOf("--hold") + 1], hold);
          const explicit = buildSlashCommandArgumentPlan(command, [
            ...options,
            { name: "lines", value: Number(args[args.indexOf("--lines") + 1]) },
          ]);
          assert.equal(explicit.automaticPcTargets, false);
          assert.deepEqual(explicit.argumentSets, [args]);
        }
      }
    }
  }
});

test("occupied Hold completes a five-lock automatic target but does not invent missing supply", () => {
  for (const product of ["tiling", "path", "minimals", "failed-queue", "score", "score-minimals", "score-finder"]) {
    const command = findSlashCommand("pc").subcommands[product];
    const options = [
      { name: "field", value: "grid:__________" },
      { name: "next", value: "OOOO" },
      { name: "hold", value: "o" },
    ];
    const automatic = buildSlashCommandArgumentPlan(command, options);
    assert.equal(automatic.automaticPcTargets, true);
    assert.equal(automatic.argumentSets.length, 1);
    const args = automatic.argumentSets[0];
    assert.equal(args[args.indexOf("--lines") + 1], "2");
    assert.equal(args[args.indexOf("--pieces") + 1], "5");
    assert.equal(args[args.indexOf("--queue") + 1], "OOOO");
    assert.equal(args[args.indexOf("--hold") + 1], "O");
    assert.deepEqual(buildSlashCommandArgumentPlan(command, [
      ...options, { name: "lines", value: 2 },
    ]).argumentSets, [args]);
    for (const hold of ["disabled", "empty"]) {
      assert.throws(() => buildSlashCommandArgumentPlan(command, [
        ...options.filter(option => option.name !== "hold"), { name: "hold", value: hold },
      ]), /no valid automatic/u);
    }
    assert.throws(() => buildSlashCommandArgumentPlan(command, [
      ...options.filter(option => option.name !== "next"), { name: "next", value: "OOO" },
    ]), /no valid automatic/u);
    // Explicit targets continue through the shared compiler's supply checks;
    // planning must not change their requested target or manufacture a piece.
    const explicitInsufficient = buildSlashCommandArgumentPlan(command, [
      ...options.filter(option => option.name !== "next"),
      { name: "next", value: "OOO" }, { name: "lines", value: 2 },
    ]);
    assert.equal(explicitInsufficient.automaticPcTargets, false);
    assert.equal(explicitInsufficient.argumentSets[0][explicitInsufficient.argumentSets[0].indexOf("--pieces") + 1], "5");
    assert.equal(explicitInsufficient.argumentSets[0][explicitInsufficient.argumentSets[0].indexOf("--queue") + 1], "OOO");
  }
});

test("native PC slash inputs compact completed rows without shrinking explicit lines", () => {
  const pc = findSlashCommand("pc");
  const field = "grid:########__/##########";
  const pathArguments = buildSlashCommandArguments(pc.subcommands.path, [
    { name: "field", value: field },
    { name: "next", value: "IOT" },
    { name: "lines", value: 2 },
    { name: "hold", value: "disabled" },
  ]);

  assert.equal(pathArguments[pathArguments.indexOf("--lines") + 1], "2");
  assert.equal(pathArguments[pathArguments.indexOf("--height") + 1], "2");
  assert.equal(pathArguments[pathArguments.indexOf("--pieces") + 1], "3");
  assert.equal(pathArguments[pathArguments.indexOf("--board-mask") + 1], "0xff");

  const shiftedPathArguments = buildSlashCommandArguments(pc.subcommands.path, [
    { name: "field", value: "grid:########__/__________/##########" },
    { name: "next", value: "IOT" },
    { name: "lines", value: 2 },
    { name: "hold", value: "disabled" },
  ]);
  assert.equal(shiftedPathArguments[shiftedPathArguments.indexOf("--lines") + 1], "2");
  assert.equal(shiftedPathArguments[shiftedPathArguments.indexOf("--height") + 1], "2");
  assert.equal(shiftedPathArguments[shiftedPathArguments.indexOf("--pieces") + 1], "3");
  assert.equal(shiftedPathArguments[shiftedPathArguments.indexOf("--board-mask") + 1], "0x3fc00");

  const scoreFinderArguments = buildSlashCommandArguments(pc.subcommands["score-finder"], [
    { name: "field", value: field },
    { name: "next", value: "IOT" },
    { name: "lines", value: 2 },
    { name: "hold", value: "disabled" },
  ]);
  assert.equal(scoreFinderArguments[scoreFinderArguments.indexOf("--lines") + 1], "2");
  assert.equal(scoreFinderArguments[scoreFinderArguments.indexOf("--height") + 1], "2");
  assert.equal(scoreFinderArguments[scoreFinderArguments.indexOf("--pieces") + 1], "3");
  assert.equal(scoreFinderArguments[scoreFinderArguments.indexOf("--board-mask") + 1], "0xff");

});

test("PC slash lines can be explicit or expand to serial automatic targets", () => {
  // Display padding is not field height: only the highest occupied cell
  // constrains the target. This is also the Modal's default four-row value.
  const field = "..........\n..........\n..........\n..........";
  const auto = buildSlashCommandArgumentSets(findSlashCommand("pc").subcommands["path"], [
    { name: "next", value: "iotszjliotszjli" },
    { name: "field", value: field },
  ]);
  assert.deepEqual(auto.map((arguments_) => arguments_.slice(2, 4)), [
    ["--lines", "2"],
    ["--lines", "4"],
    ["--lines", "6"],
  ]);

  const oneAutomatic = buildSlashCommandArgumentPlan(findSlashCommand("pc").subcommands["path"], [
    { name: "next", value: "I" },
    { name: "field", value: "######____" },
  ]);
  assert.equal(oneAutomatic.automaticPcTargets, true);
  assert.equal(oneAutomatic.argumentSets.length, 1);
  assert.deepEqual(oneAutomatic.argumentSets[0].slice(2, 4), ["--lines", "1"]);

  for (const lineCount of [1, 3, 5]) {
    const explicit = buildSlashCommandArgumentPlan(findSlashCommand("pc").subcommands["path"], [
      { name: "next", value: "iotszjliotszjl" },
      { name: "field", value: "........##" },
      { name: "lines", value: lineCount },
    ]);
    assert.equal(explicit.automaticPcTargets, false);
    assert.equal(explicit.argumentSets.length, 1);
    assert.deepEqual(
      explicit.argumentSets[0].slice(2, 4),
      ["--lines", String(lineCount)],
    );
  }

  const highCells = Array(50).fill(null);
  highCells.splice(40, 4, "G", "G", "G", "G");
  const highField = buildSlashCommandArgumentSets(findSlashCommand("pc").subcommands["path"], [
    { name: "next", value: "iotszjliotszjl" },
    {
      name: "field",
      value: encodeCtk3({
        width: 10,
        pages: [{ height: 5, cells: highCells }],
      }),
    },
  ]);
  assert.deepEqual(highField.map((arguments_) => arguments_.slice(2, 4)), [
    ["--lines", "6"],
  ]);
});

test("raw Fumen and an encoded Fumen URL use the same colorless field decoder", () => {
  const source = fumenEncoder.encode([{ field: Field.create("TTT_______") }]);
  const url = `https://example.test/view?fumen=${encodeURIComponent(source)}`;

  assert.deepEqual(normalizeSearchField(source), {
    format: "occupied-field",
    sourceFormat: "fumen",
    occupied: 7n,
    mask: "0000000000000007",
    height: 1,
  });
  assert.deepEqual(normalizeSearchField(url), normalizeSearchField(source));
});

test("compressed multi-page CTK3 is rejected from metadata before full decoding", () => {
  const source = encodeCtk3({
    width: 10,
    pages: Array.from({ length: 4096 }, () => ({ height: 0, cells: [] })),
  });
  assert.equal(source.length < 100, true);
  assert.throws(() => normalizeSearchField(source), /exactly one page/);
});

test("CTK3 colors share one occupied-field projection", () => {
  const mixed = encodeCtk3({
    width: 10,
    pages: [
      {
        height: 1,
        cells: ["G", "I", "O", "T", "S", "Z", "J", "L", null, null],
      },
    ],
  });
  const grey = encodeCtk3({
    width: 10,
    pages: [
      {
        height: 1,
        cells: [...Array(8).fill("G"), null, null],
      },
    ],
  });
  assert.equal(normalizeSearchField(mixed).mask, "00000000000000ff");
  assert.deepEqual(normalizeSearchField(mixed), normalizeSearchField(grey));
});

test("Fumen grey and piece colors share the same occupied-field projection", () => {
  const mixed = fumenEncoder.encode([{ field: Field.create("XIOT______") }]);
  const grey = fumenEncoder.encode([{ field: Field.create("XXXX______") }]);
  assert.equal(normalizeSearchField(mixed).mask, "000000000000000f");
  assert.equal(normalizeSearchField(grey).mask, "000000000000000f");
});

test("CTK3 static-field projection rejects operations, garbage, and Board64 overflow", () => {
  const operation = encodeCtk3({
    width: 10,
    pages: [
      {
        height: 0,
        cells: [],
        operation: { piece: "T", rotation: "spawn", x: 4, y: 0 },
      },
    ],
  });
  assert.throws(() => normalizeSearchField(operation), /contains an operation/);

  const garbage = encodeCtk3({
    width: 10,
    pages: [
      {
        height: 0,
        cells: [],
        garbage: ["G", ...Array(9).fill(null)],
      },
    ],
  });
  assert.throws(() => normalizeSearchField(garbage), /non-empty garbage row/);

  const cells = Array(70).fill(null);
  cells[64] = "G";
  const overflow = encodeCtk3({
    width: 10,
    pages: [{ height: 7, cells }],
  });
  assert.throws(() => normalizeSearchField(overflow), /64-bit field range|6-row limit/);
});

test("legacy CTK3 query URLs keep payload punctuation intact", () => {
  const source = "ctk3@.:)aB*t&hPEXlYu:YoUl/4cH8Ga[PB0z";
  const url = `https://example.test/view?ctk=${encodeURIComponent(source)}`;
  assert.equal(normalizeSearchField(url).format, "occupied-field");
});

test("fixed queues and remaining inventories fail closed", () => {
  const source = fumenEncoder.encode([{ field: Field.create() }]);
  assert.throws(
    () =>
      buildSlashCommandArguments(findSlashCommand("pc").subcommands["score-finder"], [
        { name: "field", value: source },
        { name: "next", value: "*!" },
      ]),
    /exact queue/,
  );
  assert.deepEqual(
    buildSlashCommandArguments(findSlashCommand("setup").subcommands["joint"], [
      { name: "remaining", value: "tio" },
    ]),
    ["setup", "joint", "--remaining", "TIO", "--priority", "all"],
  );
});

test("canonical setup QB options preserve exact and pattern supply semantics", () => {
  const command = findSlashCommand("setup").subcommands.joint;
  for (const qb of ["OS", "[OS]!"]) {
    const arguments_ = buildSlashCommandArguments(command, [
      { name: "remaining", value: "TI" },
      { name: "mode", value: "qb" },
      { name: "qb", value: qb },
      { name: "queue-knowledge", value: "visible-7" },
    ]);
    const qbIndex = arguments_.indexOf("--qb");
    assert.notEqual(qbIndex, -1);
    assert.equal(arguments_[qbIndex + 1], qb);
    assert.ok(arguments_.includes("visible-7"));
  }

  assert.doesNotThrow(() => buildSlashCommandArguments(command, [
    { name: "remaining", value: "I" },
    { name: "mode", value: "qb" },
    { name: "qb", value: "IOTSZJLIOT" },
  ]));
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "remaining", value: "TI" },
      { name: "mode", value: "qb" },
      { name: "qb", value: "IOTSZJLIOT" },
    ]),
    (error) => error?.code === "options.setup_qb_bag_capacity",
  );
});

const SETUP_LOGICAL_TEN_PATTERN = [..."IOTSZJLIOT"]
  .map((piece) => `[^${"IOTSZJL".replace(piece, "")}]`)
  .join("");

function setupInputCommands() {
  return [
    ...["joint", "build", "pc"].map((name) => findSlashCommand("setup").subcommands[name]),
  ];
}

function setupQbOptions(command, qb) {
  return command.input === "setup-v2"
    ? [{ name: "mode", value: "qb" }, { name: "qb", value: qb }]
    : [{ name: "options", value: `mode=qb qb=${qb}` }];
}

test("setup input named QB preserves the 90-character ten-piece pattern", () => {
  assert.equal(SETUP_LOGICAL_TEN_PATTERN.length, 90);
  for (const command of setupInputCommands().filter((entry) => entry.input === "setup-v2")) {
    for (const knowledge of ["full-queue", "visible-7"]) {
      const args = buildSlashCommandArguments(command, [
        { name: "remaining", value: "I" },
        ...setupQbOptions(command, SETUP_LOGICAL_TEN_PATTERN),
        { name: "queue-knowledge", value: knowledge },
      ]);
      assert.equal(args[args.indexOf("--qb") + 1], SETUP_LOGICAL_TEN_PATTERN);
      assert.equal(args[args.indexOf("--queue-knowledge") + 1], knowledge === "full-queue" ? "oracle" : knowledge);
      assert.throws(() => buildSlashCommandArguments(command, [
        { name: "remaining", value: "TI" },
        ...setupQbOptions(command, SETUP_LOGICAL_TEN_PATTERN),
      ]), (error) => error?.code === "options.setup_qb_bag_capacity");
    }
  }
});

test("setup input inventories normalize whitespace and commas before semantic validation", () => {
  for (const command of setupInputCommands()) {
    for (const separator of [", ", ", \t\n".repeat(24)]) {
      const remaining = `i${separator}`;
      const nextCycle = [..."iotsz"].join(separator);
      const args = buildSlashCommandArguments(command, [
        { name: "remaining", value: remaining },
        { name: "next-cycle-remaining", value: nextCycle },
        ...setupQbOptions(command, SETUP_LOGICAL_TEN_PATTERN),
      ]);
      assert.equal(args[args.indexOf("--remaining") + 1], "I");
      assert.equal(args[args.indexOf("--next-cycle-remaining") + 1], "IOTSZ");
      assert.equal(args[args.indexOf("--qb") + 1], SETUP_LOGICAL_TEN_PATTERN);
    }
  }
});

test("setup input normalization retains invalid-piece duplicate cycle and QB rejection", () => {
  for (const command of setupInputCommands()) {
    for (const [remaining, message] of [
      ["i, x", /IOTSZJL/u],
      ["i, i, i", /at most one piece kind twice/u],
      ["i, i, o, o", /at most one piece kind twice/u],
      ["i, o, t, s, z, j, l, i", /1 through 7/u],
      [", \t", /IOTSZJL/u],
    ]) {
      assert.throws(() => buildSlashCommandArguments(command, [
        { name: "remaining", value: remaining },
      ]), message);
    }
    for (const [nextCycle, message] of [
      ["i, o, t, s", /exactly 5 pieces/u],
      ["i, o, t, s, x", /IOTSZJL/u],
      ["i, i, o, o, t", /at most one piece kind twice/u],
    ]) {
      assert.throws(() => buildSlashCommandArguments(command, [
        { name: "remaining", value: "i, " },
        { name: "next-cycle-remaining", value: nextCycle },
      ]), message);
    }
    assert.throws(() => buildSlashCommandArguments(command, [
      { name: "remaining", value: "t, i" },
      ...setupQbOptions(command, SETUP_LOGICAL_TEN_PATTERN),
    ]), (error) => error?.code === "options.setup_qb_bag_capacity");
    for (const qb of ["II", "[^]", "IO;I"]) {
      assert.throws(() => buildSlashCommandArguments(command, [
        { name: "remaining", value: "i, " },
        ...setupQbOptions(command, qb),
      ]), /repeat a piece|invalid piece group|same piece count/u);
    }
    assert.throws(() => buildSlashCommandArguments(command, [
      { name: "remaining", value: "i, " },
      ...(command.input === "setup-v2"
        ? [{ name: "post-cycle-borrow", value: "on" }]
        : [{ name: "options", value: "post-cycle-borrow=on" }]),
    ]), (error) => error?.code === "options.setup_borrow_cycle");
  }
});

test("setup input accepts the 6000-character transport boundary and rejects 6001", () => {
  for (const command of setupInputCommands()) {
    const sourceBudget = 6000 - (command.input === "setup-v2" ? 0 : "mode=qb qb=".length);
    const qb = SETUP_LOGICAL_TEN_PATTERN + ",".repeat(sourceBudget - SETUP_LOGICAL_TEN_PATTERN.length);
    const args = buildSlashCommandArguments(command, [
      { name: "remaining", value: `I${",".repeat(5999)}` },
      { name: "next-cycle-remaining", value: `IOTSZ${",".repeat(5995)}` },
      ...setupQbOptions(command, qb),
    ]);
    assert.equal(args[args.indexOf("--remaining") + 1], "I");
    assert.equal(args[args.indexOf("--next-cycle-remaining") + 1], "IOTSZ");
    assert.equal(args[args.indexOf("--qb") + 1], SETUP_LOGICAL_TEN_PATTERN);
    assert.throws(() => buildSlashCommandArguments(command, [
      { name: "remaining", value: "I" },
      ...setupQbOptions(command, `${qb},`),
    ]), /6000-character limit/u);
    for (const [name, value] of [
      ["remaining", `I${",".repeat(6000)}`],
      ["next-cycle-remaining", `IOTSZ${",".repeat(5996)}`],
    ]) {
      assert.throws(() => buildSlashCommandArguments(command, [
        ...(name === "remaining" ? [] : [{ name: "remaining", value: "I" }]),
        { name, value },
      ]), /6000-character limit/u);
    }
  }
});

test("setup input registration matches its transport limit and rejects packed options", () => {
  for (const command of setupInputCommands()) {
    for (const name of ["remaining", "next-cycle-remaining", command.input === "setup-v2" ? "qb" : "options"]) {
      const option = command.registration.options.find((entry) => entry.name === name);
      assert.equal(option?.max_length, 6000, `${command.name} ${name}`);
    }
  }
  const damage = findSlashCommand("forward").subcommands["damage"];
  assert.ok(!damage.registration.options.some((entry) => entry.name === "options"));
  assert.throws(() => buildSlashCommandArguments(damage, [
    { name: "field", value: "__________" },
    { name: "next", value: "IOTS" },
    { name: "options", value: `initial-combo=${"0".repeat(244)}` },
  ]), /unsupported option/u);
});

test("setup ranking inventories and enums fail closed before execution", () => {
  const build = (options) =>
    buildSlashCommandArguments(findSlashCommand("setup").subcommands["joint"], options);
  for (const remaining of ["IOTSZJLI", "IIIO", "IIOO"]) {
    assert.throws(
      () => build([{ name: "remaining", value: remaining }]),
      /1 through 7|at most one piece kind twice/,
    );
  }
  assert.throws(
    () => build([
      { name: "remaining", value: "IOTS" },
      { name: "next-cycle-remaining", value: "ZJ" },
    ]),
    /exactly 1 piece/,
  );
  assert.throws(
    () => build([
      { name: "remaining", value: "IOT" },
      { name: "next-cycle-remaining", value: "IIOOTSZ" },
    ]),
    /at most one piece kind twice/,
  );
  assert.throws(
    () => build([
      { name: "remaining", value: "IOTS" },
      { name: "next-cycle-remaining", value: "Q" },
    ]),
    /IOTSZJL/,
  );
  for (const [name, value, message] of [
    ["priority", "fast", /unsupported option/],
    ["max-setup-pieces", 11, /integer from 1 through 10/],
    ["queue-knowledge", "both", /queue-knowledge must be/],
    ["setup-length", "medium", /setup-length must be/],
  ]) {
    assert.throws(
      () => build([
        { name: "remaining", value: "IOTS" },
        { name, value },
      ]),
      message,
    );
  }
});

test("unsupported CTK3 width and Fumen v110 fail before execution", () => {
  const source = encodeCtk3({
    width: 12,
    pages: [{ height: 0, cells: [] }],
  });
  assert.throws(() => normalizeSearchField(source), /exactly 10 columns/);
  assert.throws(
    () => normalizeSearchField("v110@vhAAgH"),
    /v110 Fumen is not supported/,
  );
});

test("sequence dependencies lowers one concrete document with exact defaults and no queue or hold", () => {
  const command = findSlashCommand("utility").subcommands["sequence-dependencies"];
  const source = encodeCtk3({
    width: 10,
    pages: [{
      height: 0,
      cells: [],
      operation: { piece: "O", rotation: "spawn", x: 1, y: 0 },
      flags: { lock: true },
    }],
  });

  assert.deepEqual(command.argvPrefix, ["utility", "sequence-dependencies"]);
  assert.deepEqual(command.resultAllowlist, ["sequence-dependencies"]);
  assert.deepEqual(
    command.registration.options.map(({ name }) => name),
    ["document", "attachment", "rule-profile", "kick-profile", "timeout-seconds"],
  );
  assert.deepEqual(buildSlashCommandArguments(command, [
    { name: "document", value: source },
  ]), [
    "utility", "sequence-dependencies",
    "--document", source,
    "--rule-profile", "srs-plus",
    "--kick-profile", "srs-plus",
    "--timeout-seconds", "900",
  ]);
  assert.deepEqual(buildSlashCommandArguments(command, [
    { name: "document", value: source },
    { name: "rule-profile", value: "srs-x" },
    { name: "kick-profile", value: "no-kick" },
    { name: "timeout-seconds", value: 17 },
  ]).slice(-6), [
    "--rule-profile", "srs-x",
    "--kick-profile", "no-kick",
    "--timeout-seconds", "17",
  ]);

  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "document", value: source },
      { name: "queue", value: "O" },
    ]),
    /unsupported option 'queue'/,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "attachment", value: "unresolved" },
    ]),
    /resolved to its bounded CTK3 document/,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "document", value: source },
      { name: "timeout-seconds", value: 901 },
    ]),
    /between 1 and 900|1.*900/,
  );
  const staticDocument = encodeCtk3({
    width: 10,
    pages: [{ height: 0, cells: [], flags: { lock: true } }],
  });
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "document", value: staticDocument },
    ]),
    /missing its concrete operation/,
  );
});

test("sequence lowers one authoritative operation trace with exact defaults and no queue or hold", () => {
  const command = findSlashCommand("utility").subcommands.sequence;
  const source = encodeCtk3({
    width: 10,
    pages: [{
      height: 0,
      cells: [],
      operation: { piece: "O", rotation: "spawn", x: 1, y: 0 },
      flags: { lock: true },
    }],
  });

  assert.deepEqual(command.argvPrefix, ["utility", "sequence"]);
  assert.deepEqual(command.resultAllowlist, ["sequence"]);
  assert.deepEqual(
    command.registration.options.map(({ name }) => name),
    ["document", "attachment", "rule-profile", "kick-profile", "timeout-seconds"],
  );
  assert.deepEqual(buildSlashCommandArguments(command, [
    { name: "document", value: source },
  ]), [
    "utility", "sequence",
    "--document", source,
    "--rule-profile", "srs-plus",
    "--kick-profile", "srs-plus",
    "--timeout-seconds", "900",
  ]);
  assert.deepEqual(buildSlashCommandArguments(command, [
    { name: "document", value: source },
    { name: "rule-profile", value: "srs-x" },
    { name: "kick-profile", value: "no-kick" },
    { name: "timeout-seconds", value: 17 },
  ]).slice(-6), [
    "--rule-profile", "srs-x",
    "--kick-profile", "no-kick",
    "--timeout-seconds", "17",
  ]);

  for (const option of ["queue", "hold"]) {
    assert.throws(
      () => buildSlashCommandArguments(command, [
        { name: "document", value: source },
        { name: option, value: option === "queue" ? "O" : "on" },
      ]),
      new RegExp(`unsupported option '${option}'`),
    );
  }
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "attachment", value: "unresolved" },
    ]),
    /resolved to its bounded CTK3 document/,
  );
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "document", value: source },
      { name: "timeout-seconds", value: 901 },
    ]),
    /between 1 and 900|1.*900/,
  );
  const staticDocument = encodeCtk3({
    width: 10,
    pages: [{ height: 0, cells: [], flags: { lock: true } }],
  });
  assert.throws(
    () => buildSlashCommandArguments(command, [
      { name: "document", value: staticDocument },
    ]),
    /missing its concrete operation/,
  );
});

test("to-gray and mirror lower one typed field document without search inference", () => {
  const source = encodeCtk3({
    width: 4,
    pages: [{
      height: 1,
      cells: ["J", null, "S", "G"],
      comment: "identity",
      garbage: ["L", null, "Z", "G"],
      operation: { piece: "T", rotation: "right", x: 1, y: 0 },
    }],
  });
  const utility = findSlashCommand("utility");
  for (const name of ["to-gray", "mirror"]) {
    const command = utility.subcommands[name];
    assert.deepEqual(command.argvPrefix, ["utility", name]);
    assert.deepEqual(command.resultAllowlist, ["field-document.v1"]);
    assert.deepEqual(
      command.registration.options.map(({ name: option }) => option),
      ["document", "attachment"],
    );
    assert.deepEqual(buildSlashCommandArguments(command, [
      { name: "document", value: source },
    ]), ["utility", name, "--document", source]);
    for (const option of ["queue", "hold", "workers"]) {
      assert.throws(
        () => buildSlashCommandArguments(command, [
          { name: "document", value: source },
          { name: option, value: option === "queue" ? "O" : 1 },
        ]),
        new RegExp(`unsupported option '${option}'`),
      );
    }
  }
});

function searchCommand(name) {
  if (name === "setup") return findSlashCommand("build").subcommands.setup;
  if (name === "spin-structure") {
    return findSlashCommand("spin-structure").subcommands.search;
  }
  return findSlashCommand(name);
}

function textGrid(rows, bottomRow = "..........") {
  assert.ok(Number.isSafeInteger(rows) && rows >= 1);
  assert.equal(bottomRow.length, 10);
  return [...Array(rows - 1).fill(".........."), bottomRow].join("\n");
}
