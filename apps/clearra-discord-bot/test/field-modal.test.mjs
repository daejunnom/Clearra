import assert from "node:assert/strict";
import test from "node:test";

import {
  buildCommandModalResponse,
  findCommandModalCommand,
  readCommandModalLocale,
  readCommandModalOptions,
} from "../src/discord/field-modal.mjs";
import {
  findSlashCommand,
  slashCommandCatalog,
} from "../src/discord/slash-command-catalog.mjs";

const EMPTY_FOUR_ROWS = emptyGrid(4);
const EMPTY_EIGHT_ROWS = emptyGrid(8);

test("every modal-backed search route opens its capability-specific v4 Modal while help stays direct", () => {
  for (const route of searchRoutes()) {
    const response = buildCommandModalResponse(routeInteraction(route));
    assert.equal(response?.type, 9, `/${route.path} must open a Modal`);
    assert.equal(response.data.custom_id, `clearra:search:v4:${route.modalKey}`);
    assert.ok(
      response.data.components.length <= 5,
      `/${route.path} exceeded Discord's five-component Modal limit`,
    );
    assert.equal(
      componentNames(response).includes("objective"),
      false,
      `/${route.path} exposed the advanced text-only objective in a Modal`,
    );
    assert.equal(
      findCommandModalCommand(modalInteraction(response.data.custom_id, []))?.capabilityId,
      route.command.capabilityId,
    );
  }

  for (const command of Object.values(findSlashCommand("build").subcommands)) {
    if (!command.input?.startsWith("build-v2-")) continue;
    assert.equal(
      buildCommandModalResponse(
        slashInteraction("build", [{ type: 1, name: command.subcommand, options: [] }]),
      ),
      null,
      `/build ${command.subcommand} must remain direct-only`,
    );
  }

  assert.equal(buildCommandModalResponse(slashInteraction("help")), null);
});

test("render-file stays direct and removed render Modal routes stay inactive", () => {
  assert.equal(buildCommandModalResponse(slashInteraction("render-file")), null);
  assert.equal(buildCommandModalResponse(slashInteraction("render")), null);
  assert.equal(
    findCommandModalCommand(modalInteraction("clearra:search:v3:render", [])),
    null,
  );
});

test("forward REN accepts queues and patterns in the guided form", () => {
  const response = buildCommandModalResponse(
    slashInteraction("forward", [{ type: 1, name: "ren", options: [] }]),
    "en",
  );
  assert.equal(response?.type, 9);
  assert.equal(response.data.custom_id, "clearra:search:v4:forward~ren");
  assert.deepEqual(componentNames(response), ["field", "next", "height", "hold", "kicktable"]);
  const command = findCommandModalCommand(modalInteraction(response.data.custom_id, []));
  assert.equal(command?.capabilityId, "forward.ren");
  assert.match(label(response, "next").label, /pattern/i);
});

test("build-100 requires an explicit supply and refuses retired modal versions", () => {
  const response = buildCommandModalResponse(
    slashInteraction("forward", [{ type: 1, name: "build-100", options: [
      { type: 3, name: "field", value: "__________" },
    ] }]), "en",
  );
  assert.deepEqual(componentNames(response), ["field", "next", "lines", "preserve-b2b", "hold"]);
  for (const prefix of ["board:v1", "search:v2", "search:v3"]) {
    assert.equal(findCommandModalCommand(modalInteraction(`clearra:${prefix}:pc~path`, [])), null);
  }
});

test("build-100 shares the spin filter and keeps explicit options in five modal slots", () => {
  for (const locale of ["en", "ko", "ja"]) {
    const modal = modalForSubcommand("forward", "build-100", [
      { type: 3, name: "next", value: "P7" },
      { type: 3, name: "lines", value: "2+" },
      { type: 3, name: "preserve-b2b", value: "on" },
    ], locale);
    const spin = modalForSubcommand("forward", "spin", [], locale);
    const values = component(spin, "lines").options.map(({ value }) => value);
    assertStringSelect(component(modal, "lines"), values, "2+");
    assertStringSelect(component(modal, "preserve-b2b"), ["off", "on"], "on");
    const interaction = modalInteraction(modal.data.custom_id, [
      textLabel("field", EMPTY_EIGHT_ROWS), textLabel("next", "P7"),
      selectLabel("lines", ["2+"]), selectLabel("preserve-b2b", ["on"]),
      selectLabel("hold", ["on"]),
    ]);
    const command = findCommandModalCommand(interaction);
    assert.deepEqual(optionsByName(readCommandModalOptions(interaction, command)), {
      field: EMPTY_EIGHT_ROWS, next: "P7", lines: "2+", "preserve-b2b": "on", hold: "on",
    });
    const large = modalForSubcommand("forward", "build-100", [
      { type: 3, name: "lines", value: "5+" },
      { type: 3, name: "spin-profile", value: "all-spin" },
      { type: 3, name: "kicktable", value: "srs" },
    ], locale);
    assert.deepEqual(componentNames(large), ["field", "next", "lines", "spin-profile", "kicktable"]);
    assert.equal(component(large, "lines").value, "5+");
    assert.equal(component(large, "spin-profile").options.find(c => c.default).value, "all-spin");
    assert.equal(component(large, "kicktable").options.find(c => c.default).value, "srs");
  }
});

test("pc score Modal discloses approximation accuracy in both locales", () => {
  const interaction = slashInteraction("pc", [{
    type: 1,
    name: "score",
    options: [],
  }]);
  const english = buildCommandModalResponse(interaction, "en");
  const korean = buildCommandModalResponse(interaction, "ko");
  assert.match(label(english, "score-profile").label, /basic approximation/i);
  assert.match(
    label(english, "score-profile").description,
    /profile-specific exactness is false/i,
  );
  assert.match(label(korean, "score-profile").label, /기초 근삿/u);
  assert.match(label(korean, "score-profile").description, /profile-specific exact.*false/iu);
});

test("full-height PC score forms match the 24-row capability, including Japanese", () => {
  for (const subcommand of ["score", "score-minimals", "score-finder"]) {
    for (const locale of ["en", "ko", "ja"]) {
      const modal = modalForSubcommand("pc", subcommand, [], locale);
      const field = label(modal, "field");
      assert.match(field.label, locale === "ja" ? /1〜24行/u : /1–24/u, `${subcommand} ${locale}`);
      const choices = component(modal, "lines").options.map(({ value }) => value);
      assert.equal(choices.length, 25);
      assert.ok(choices.includes("24"));
    }
  }
});

test("missing inputs and rich-text multi-line boards open the Modal", () => {
  for (const route of searchRoutes()) {
    const complete = completeOptions(route.command.input);
    const response = buildCommandModalResponse(
      routeInteraction(route, complete),
    );
    const hasMultilineBoard = complete.some(({ name, value }) =>
      ["field", "base", "target"].includes(name) && String(value).includes("\n")
    );
    assert.equal(
      response?.type ?? null,
      hasMultilineBoard ? 9 : null,
      `/${route.path} used the wrong direct-input boundary`,
    );

    const missing = complete.slice(1);
    assert.equal(
      buildCommandModalResponse(routeInteraction(route, missing))?.type,
      9,
      `/${route.path} with a missing runtime input must open a Modal`,
    );
  }

  assert.equal(
    buildCommandModalResponse(slashInteraction("spin-structure", [{
      type: 1,
      name: "search",
      options: [
        { name: "pieces", value: "IOTS" },
        { name: "field", value: "grid:__________ / ####______".replaceAll(" ", "") },
      ],
    }])),
    null,
    "compact single-line grids must remain direct slash options",
  );
});

test("Build v2 source-pieces stays named while the typed mask source remains direct-only", () => {
  const build = findSlashCommand("build").subcommands.cover;
  assert.equal(
    build.registration.options.some(({ name }) => name === "source-pieces"),
    true,
  );
  assert.equal(
    buildCommandModalResponse(slashInteraction("build", [{
      type: 1,
      name: "cover",
      options: [{ name: "source-pieces", value: 17 }],
    }])),
    null,
  );
});

test("pc tiling Modal resolves only the canonical typed tiling authority", () => {
  const modal = modalForSubcommand("pc", "tiling");
  const command = findCommandModalCommand(modalInteraction(modal.data.custom_id, []));
  assert.equal(command.capabilityId, "pc.tiling");
  assert.equal(command.input, "pc-tiling-v2");
  assert.deepEqual(command.argvPrefix, ["pc", "tiling"]);
  assert.equal(command.resultContractId, "pc-tiling-family.v1");
  assert.deepEqual(command.resultAllowlist, ["pc-tiling-family.v1"]);
});

test("24L Modals expose Auto only where the GUI supports inferred targets", () => {
  const expected = ["auto", ...Array.from({ length: 24 }, (_, index) => String(index + 1))];
  for (const locale of ["en", "ko", "ja"]) {
    for (const product of ["tiling", "minimals", "failed-queue", "path"]) {
    const modal = modalForSubcommand("pc", product, [], locale);
    const infer = !["tiling", "failed-queue"].includes(product);
    assertStringSelect(component(modal, "lines"), infer ? expected : expected.slice(1), infer ? "auto" : "4");
    assert.equal(component(modal, "lines").options.length, infer ? 25 : 24, "Discord's 25-choice cap");
    assert.match(modal.data.components.find(({ component: input }) => input.custom_id === "field").label, /24/u);
    if (infer) assert.match(component(modal, "lines").options[0].label, /24/u);
    }
  }
});

test("PC fields default to four rows and other board searches default to eight", () => {
  for (const name of Object.keys(findSlashCommand("pc").subcommands)) {
    assert.equal(component(modalForSubcommand("pc", name), "field").value, EMPTY_FOUR_ROWS);
  }
  for (const field of ["base", "target"]) {
    assert.equal(component(modalForSubcommand("build", "probability"), field).value, EMPTY_EIGHT_ROWS);
  }
  assert.equal(component(modalForSubcommand("forward", "damage"), "field").value, EMPTY_EIGHT_ROWS);
  assert.equal(
    component(modalForSubcommand("spin-structure", "search"), "field").value,
    EMPTY_EIGHT_ROWS,
  );
  assert.equal(component(modalForSubcommand("pc", "score-finder"), "field").value, EMPTY_FOUR_ROWS);
});

test("board forms prefer keyboard # and _ cells without advertising G", () => {
  const english = modalForSubcommand("pc", "path", [], "en");
  const korean = modalForSubcommand("pc", "path", [], "ko");
  const englishField = label(english, "field");
  const koreanField = label(korean, "field");
  const englishBuildField = label(modalForSubcommand("forward", "spin", [], "en"), "field");
  const koreanBuildField = label(modalForSubcommand("forward", "spin", [], "ko"), "field");

  assert.equal(englishField.component.value, EMPTY_FOUR_ROWS);
  assert.match(englishField.label, /1–24 rows/);
  assert.match(koreanField.label, /1–24줄/u);
  assert.match(englishBuildField.label, /1–24 rows/);
  assert.match(koreanBuildField.label, /1–24줄/u);
  assert.doesNotMatch(englishField.label, /prefill|default/i);
  assert.doesNotMatch(englishBuildField.label, /prefill|default/i);
  assert.doesNotMatch(koreanField.label, /기본/u);
  assert.doesNotMatch(koreanBuildField.label, /기본/u);
  assert.match(englishField.description, /# for filled and _ for empty/);
  assert.doesNotMatch(englishField.description, /(?:^|\W)G(?:\W|$)/);
  assert.match(koreanField.description, /#은 채움, _는 빈칸/);
  assert.equal(korean.data.title, "pc-탐색 경로 입력");

  const englishScoreLines = label(modalForSubcommand("pc", "score-finder", [], "en"), "lines");
  const koreanScoreLines = label(modalForSubcommand("pc", "score-finder", [], "ko"), "lines");
  assert.match(englishScoreLines.description, /rows 1–24/);
  assert.match(koreanScoreLines.description, /1–24줄/u);
  assert.doesNotMatch(englishScoreLines.description, /default/i);
  assert.doesNotMatch(koreanScoreLines.description, /기본/u);
});

test("spin-structure Modal submits inventory, terminal lines, profile, and rule", () => {
  const modal = modalForSubcommand("spin-structure", "search");
  const interaction = modalInteraction(modal.data.custom_id, [
    textLabel("pieces", "Ttio"),
    textLabel("field", EMPTY_EIGHT_ROWS),
    selectLabel("lines", ["2+"]),
    selectLabel("spin-profile", ["all-mini-plus"]),
    selectLabel("kicktable", ["srs-x"]),
  ]);
  const command = findCommandModalCommand(interaction);
  assert.equal(command?.capabilityId, "spin-structure.search");
  assert.equal(readCommandModalLocale(interaction), null);
  assert.deepEqual(optionsByName(readCommandModalOptions(interaction, command)), {
    pieces: "Ttio",
    field: EMPTY_EIGHT_ROWS,
    lines: "2+",
    "spin-profile": "all-mini-plus",
    kicktable: "srs-x",
  });
});

test("Modal submit rejects duplicate, unknown, malformed, and multi-value inputs", () => {
  const command = findSlashCommand("pc").subcommands["path"];
  const duplicate = modalInteraction("clearra:search:v4:pc~path", [
    textLabel("field", ".........."),
    textLabel("field", ".........."),
    textLabel("next", "I"),
  ]);
  assert.throws(() => readCommandModalOptions(duplicate, command), /more than once/);

  const unknown = modalInteraction("clearra:search:v4:pc~path", [
    textLabel("field", ".........."),
    textLabel("next", "I"),
    textLabel("surprise", "value"),
  ]);
  assert.throws(() => readCommandModalOptions(unknown, command), /unsupported Modal input/);

  const nonIntegerV1 = modalInteraction("clearra:board:v1:pc~path", [
    textLabel("field", ".........."),
    textLabel("next", "I"),
    textLabel("lines", "auto"),
  ]);
  assert.throws(() => readCommandModalOptions(nonIntegerV1, command), /unknown or outdated/);

  const multipleValues = modalInteraction("clearra:search:v4:pc~path", [
    textLabel("field", ".........."),
    textLabel("next", "I"),
    selectLabel("lines", ["auto", "4"]),
  ]);
  assert.throws(
    () => readCommandModalOptions(multipleValues, command),
    /exactly one|single value|one value/,
  );

  const unknownLayout = modalInteraction("clearra:search:v4:pc~path", [
    { type: 999, components: [{ type: 4, custom_id: "next", value: "I" }] },
  ]);
  assert.throws(
    () => readCommandModalOptions(unknownLayout, command),
    /invalid field Modal layout|invalid search Modal layout|invalid command Modal layout/,
  );
});

function modalForSubcommand(root, subcommand, options = [], locale = "en") {
  const response = buildCommandModalResponse(
    slashInteraction(root, [{ type: 1, name: subcommand, options }]),
    locale,
  );
  assert.equal(response?.type, 9, `/${root} ${subcommand} did not open a Modal`);
  return response;
}

function searchRoutes() {
  return slashCommandCatalog.flatMap((command) => {
    if (command.kind !== "search") return [];
    if (!command.subcommands) {
      return command.input === "group" ? [] : [{
        command,
        path: command.name,
        modalKey: command.name,
        root: command.name,
        subcommand: null,
      }];
    }
    return Object.values(command.subcommands).map((variant) => ({
      command: variant,
      path: `${command.name} ${variant.subcommand}`,
      modalKey: `${command.name}~${variant.subcommand}`,
      root: command.name,
      subcommand: variant.subcommand,
    }));
  }).filter(({ command }) =>
    command.modalSchemaId !== null && !command.input?.startsWith("build-v2-")
  );
}

function routeInteraction(route, options = []) {
  return route.subcommand
    ? slashInteraction(route.root, [{ type: 1, name: route.subcommand, options }])
    : slashInteraction(route.root, options);
}

function slashInteraction(name, options = []) {
  return {
    type: 2,
    data: { type: 1, name, options },
  };
}

function completeOptions(input) {
  switch (input) {
    case "pc-v2":
    case "pc-path-v2":
    case "pc-chance-v2":
    case "pc-save-v2":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "I" },
      ];
    case "pc-allspin-exact-v1":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "IOTSZJLOIT" },
        { name: "spin-profile", value: "all-spin-plus" },
      ];
    case "pc-allspin-pattern-v1":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "*!P3" },
        { name: "spin-profile", value: "all-spin-plus" },
      ];
    case "pc-score-v2":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "IOTSZ" },
      ];
    case "pc-tiling-v2":
    case "pc-failed-v2":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "I" },
      ];
    case "pc":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "I" },
      ];
    case "cover":
      return [
        { name: "base", value: EMPTY_EIGHT_ROWS },
        { name: "target", value: `${emptyGrid(7)}\n....####..` },
        { name: "next", value: "I" },
      ];
    case "build-cover":
      return [
        { name: "base", value: EMPTY_EIGHT_ROWS },
        { name: "target", value: `${emptyGrid(7)}\n....####..` },
        { name: "next", value: "I" },
      ];
    case "colored":
      return [
        { name: "field", value: `${emptyGrid(7)}\n....####..` },
        { name: "next", value: "I" },
      ];
    case "spin":
      return [
        { name: "field", value: EMPTY_EIGHT_ROWS },
        { name: "next", value: "T" },
      ];
    case "fixed-next":
      return [
        { name: "field", value: EMPTY_EIGHT_ROWS },
        { name: "next", value: "I" },
      ];
    case "forward-spin-v2":
      return [
        { name: "field", value: EMPTY_EIGHT_ROWS },
        { name: "next", value: "T" },
      ];
    case "forward-damage-v2":
      return [
        { name: "field", value: EMPTY_EIGHT_ROWS },
        { name: "next", value: "I" },
      ];
    case "forward-build-100-v1":
    case "forward-ren-v1":
      return [
        { name: "field", value: EMPTY_EIGHT_ROWS },
        { name: "next", value: "I" },
      ];
    case "score-fixed-next":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "I" },
      ];
    case "score-fixed-next-v2":
    case "pc-score-finder-v2":
      return [
        { name: "field", value: EMPTY_FOUR_ROWS },
        { name: "next", value: "I" },
      ];
    case "spin-structure":
      return [
        { name: "pieces", value: "IOTS" },
        { name: "field", value: EMPTY_EIGHT_ROWS },
      ];
    case "spin-structure-v2":
    case "spin-structure-cover-v1":
    case "spin-structure-guaranteed-v1":
      return [
        { name: "pieces", value: "IOTS" },
        { name: "field", value: EMPTY_EIGHT_ROWS },
      ];
    case "remaining":
      return [{ name: "remaining", value: "IOTS" }];
    case "setup-v2":
      return [{ name: "remaining", value: "IOTS" }];
    case "setup-score-v1":
      return [
        { name: "document-format", value: "fumen" },
        { name: "document", value: "v115@vhAAgH" },
        { name: "setup-queue", value: "IOTS" },
        { name: "solution-queue", value: "ZJLT" },
      ];
    case "finesse-search":
      return [
        { name: "target", value: `${emptyGrid(7)}\n....####..` },
        { name: "next", value: "I" },
        { name: "base", value: EMPTY_EIGHT_ROWS },
      ];
    case "finesse-score":
      return [
        { name: "document", value: "ctk3_example" },
        { name: "next", value: "I" },
      ];
    case "finesse-score-v2":
      return [
        { name: "document", value: "ctk3_example" },
        { name: "next", value: "I" },
      ];
    case "operation-document-v1":
      return [{ name: "document", value: "ctk3_example" }];
    case "field-document-v1":
      return [{ name: "document", value: "v115@vhAAgH" }];
    case "fumen-transform-v1":
      return [
        { name: "transform", value: "roundtrip" },
        { name: "document", value: "v115@vhAAgH" },
      ];
    case "render-document-v1":
      return [
        { name: "document", value: "v115@vhAAgH" },
        { name: "artifact-format", value: "png" },
      ];
    default:
      throw new Error(`unknown test input contract: ${input}`);
  }
}

function componentNames(response) {
  return response.data.components.map(({ component: input }) => input.custom_id);
}

function component(response, name) {
  const value = response.data.components
    .map(({ component: input }) => input)
    .find(({ custom_id: customId }) => customId === name);
  assert.ok(value, `missing ${name} component`);
  return value;
}

function assertStringSelect(input, expectedValues, defaultValue) {
  assert.equal(input.type, 3);
  assert.deepEqual(input.options.map(({ value }) => value), expectedValues);
  assert.deepEqual(
    input.options.filter(({ default: selected }) => selected).map(({ value }) => value),
    [defaultValue],
  );
}

function modalInteraction(customId, components) {
  return {
    id: "modal-id",
    application_id: "application-id",
    token: "modal-token",
    type: 5,
    data: { custom_id: customId, components },
  };
}

function textLabel(name, value) {
  return {
    type: 18,
    component: { type: 4, custom_id: name, value },
  };
}

function selectLabel(name, values) {
  return {
    type: 18,
    component: { type: 3, custom_id: name, values },
  };
}

function optionsByName(options) {
  return Object.fromEntries(options.map(({ name, value }) => [name, value]));
}

function emptyGrid(rows) {
  return Array(rows).fill("__________").join("\n");
}

function label(modal, name) {
  return modal.data.components.find(
    ({ component: candidate }) => candidate.custom_id === name,
  );
}
