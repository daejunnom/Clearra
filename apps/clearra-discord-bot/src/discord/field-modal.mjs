import {
  BUILTIN_KICKTABLES,
  NATIVE_BUILTIN_KICKTABLES,
  findSlashCommand,
  localizedSlashCommandName,
  resolveSlashCommandInvocation,
} from "./slash-command-catalog.mjs";
import {
  DiscordInputError,
  SUPPORTED_DISCORD_LOCALES,
  normalizeDiscordLocale,
  t,
} from "./i18n.mjs";
import {
  DISCORD_WIDE_FIELD_MAX_ROWS,
  requiresDiscordFieldModal,
} from "./slash-command-input.mjs";
import { translateJapaneseModalNode } from "./japanese-discord-localization.mjs";
import { checkedLineRequirement, discordPcMaxRows } from "./field-limits.mjs";

const APPLICATION_COMMAND_INTERACTION = 2;
const MODAL_SUBMIT_INTERACTION = 5;
const CHAT_INPUT_COMMAND = 1;
const MODAL_RESPONSE = 9;
const ACTION_ROW_COMPONENT = 1;
const STRING_SELECT_COMPONENT = 3;
const TEXT_INPUT_COMPONENT = 4;
const LABEL_COMPONENT = 18;
const SHORT_TEXT_INPUT = 1;
const PARAGRAPH_TEXT_INPUT = 2;
const MODAL_TEXT_LIMIT = 4000;
const MODAL_COMPONENT_LIMIT = 5;
const MODAL_ID_PREFIX = "clearra:search:v4:";
const INPUT_SCHEMAS = Object.freeze({
  "pc-v2": schema(["field", "next", "lines", "hold", "kicktable"], ["field", "next"], ["field"]),
  "pc-path-v2": schema(["field", "next", "lines", "hold", "kicktable"], ["field", "next"], ["field"]),
  "pc-score-v2": schema(["field", "next", "lines", "score-profile", "kicktable"], ["field", "next"], ["field"]),
  "pc-tiling-v2": schema(["field", "next", "lines", "hold"], ["field", "next"], ["field"]),
  "pc-failed-v2": schema(["field", "next", "lines", "hold", "kicktable"], ["field", "next"], ["field"]),
  "build-cover": schema(["base", "target", "next", "kicktable", "hold"], ["base", "target", "next"], ["base", "target"]),
  "pc-score-finder-v2": schema(["field", "next", "lines", "hold", "kicktable"], ["field", "next"], ["field"]),
  "setup-v2": schema(
    ["remaining", "mode", "qb", "queue-knowledge", "kicktable"],
    ["remaining"],
    [],
  ),
  "setup-score-v1": schema(
    ["document-format", "document", "setup-queue", "solution-queue", "score-profile"],
    ["document-format", "document", "setup-queue", "solution-queue"],
    [],
  ),
  "forward-spin-v2": schema(
    ["field", "next", "height", "spin-profile", "lines"],
    ["field", "next"],
    ["field"],
  ),
  "forward-damage-v2": schema(
    ["field", "next", "height", "spin-profile", "hold"],
    ["field", "next"],
    ["field"],
  ),
  "forward-build-100-v1": schema(
    ["field", "next", "lines", "preserve-b2b", "hold", "spin-profile", "kicktable"],
    ["field", "next"],
    ["field"],
  ),
  "forward-ren-v1": schema(
    ["field", "next", "height", "hold", "kicktable"],
    ["field", "next"],
    ["field"],
  ),
  "spin-structure-v2": schema(
    ["pieces", "field", "lines", "spin-profile", "kicktable"],
    ["pieces", "field"],
    ["field"],
  ),
  "spin-structure-cover-v1": schema(
    ["pieces", "field", "lines", "spin-profile", "kicktable"],
    ["pieces", "field"],
    ["field"],
  ),
  "spin-structure-guaranteed-v1": schema(
    ["pieces", "field", "lines", "spin-profile", "kicktable"],
    ["pieces", "field"],
    ["field"],
  ),
  "operation-document-v1": schema(
    ["document", "rule-profile", "kick-profile", "timeout-seconds"],
    ["document"],
    [],
    true,
  ),
  "field-document-v1": schema(["document"], ["document"], [], true),
  "fumen-transform-v1": schema(
    ["transform", "document", "page", "offset", "comments"],
    ["transform"],
    [],
    true,
  ),
  "render-document-v1": schema(
    ["document", "artifact-format", "page"],
    ["document", "artifact-format"],
    [],
    true,
  ),
});
export function buildCommandModalResponse(interaction, locale = "en") {
  if (
    interaction?.type !== APPLICATION_COMMAND_INTERACTION ||
    interaction.data?.type !== CHAT_INPUT_COMMAND
  ) return null;
  const language = normalizeDiscordLocale(locale);
  if (language === "ja") {
    const response = buildCommandModalResponse(interaction, "en");
    return response === null ? null : translateJapaneseModalNode(response);
  }
  const rootCommand = findSlashCommand(interaction.data?.name);
  const invocation = rootCommand
    ? resolveSlashCommandInvocation(rootCommand, interaction.data?.options ?? [])
    : null;
  const command = invocation?.command ?? null;
  const inputSchema = inputSchemaFor(command);
  if (!command || !inputSchema) return null;
  const supplied = readSlashValues(invocation.rawOptions, command);
  const typedDocumentAttachment =
    [
      "operation-document-v1",
      "field-document-v1",
      "fumen-transform-v1",
      "render-document-v1",
    ].includes(command.input) && supplied.has("attachment");
  const missingRequired = command.input === "setup-score-v1"
    ? !supplied.has("document-format") ||
      !supplied.has("document") ||
      !["setup-queue", "setup-patterns"].some((name) => supplied.has(name)) ||
      !["solution-queue", "solution-patterns"].some((name) => supplied.has(name))
    : inputSchema.required.some((name) =>
      !supplied.has(name) && !(name === "document" && typedDocumentAttachment)
    );
  const richTextBoard = inputSchema.boards.some((name) =>
    supplied.has(name) && requiresDiscordFieldModal(supplied.get(name))
  );
  const order = modalOrder(inputSchema, supplied);
  const unrepresented = [...supplied.keys()].filter((name) =>
    !order.includes(name) &&
    !(
      [
        "operation-document-v1",
        "field-document-v1",
        "fumen-transform-v1",
        "render-document-v1",
      ].includes(command.input) && name === "attachment"
    )
  );
  if ((missingRequired || richTextBoard) && unrepresented.length > 0) {
    throw new DiscordInputError("options.modal_unrepresented", {
      options: unrepresented.join(", "),
    });
  }
  if (
    ["remaining", "setup-v2"].includes(command.input) &&
    missingRequired &&
    ["next-cycle-remaining", "setup-length"].some((name) => supplied.has(name))
  ) {
    throw new Error(
      "When next-cycle-remaining or setup-length is set, remaining must also be supplied directly.",
    );
  }
  if (
    !missingRequired &&
    !richTextBoard &&
    !(inputSchema.openWhenEmpty && supplied.size === 0)
  ) return null;

  const optionsByName = new Map(
    command.registration.options.map((option) => [option.name, option]),
  );
  const components = order.map((name) => {
    const option = optionsByName.get(name);
    if (!option) {
      throw new Error(`Clearra Modal schema references unknown option '${name}'.`);
    }
    return modalLabel(command, option, supplied, inputSchema, language);
  });
  if (inputSchema.localeSelector) {
    components.push(localeModalLabel(language));
  }
  const response = Object.freeze({
    type: MODAL_RESPONSE,
    data: Object.freeze({
      custom_id: `${MODAL_ID_PREFIX}${modalCommandKey(command)}`,
      title: (language === "ko"
        ? `${localizedSlashCommandName(command.rootName ?? command.name, language)}${command.subcommand ? ` ${localizedSubcommand(command.subcommand, language)}` : " 탐색"} 입력`
        : `${command.rootName ?? command.name}${command.subcommand ? ` ${command.subcommand}` : " search"} form`
      ).slice(0, 45),
      components: Object.freeze(components),
    }),
  });
  validateModalResponse(response);
  return response;
}

export function findCommandModalCommand(interaction) {
  const route = commandModalRoute(interaction);
  return route?.command ?? null;
}

export function readCommandModalOptions(interaction, command) {
  const route = commandModalRoute(interaction);
  if (modalCommandKey(route?.command) !== modalCommandKey(command)) {
    throw new Error("Discord supplied an unknown or outdated Clearra command Modal.");
  }
  const inputSchema = inputSchemaFor(command);
  const expected = new Map(
    command.registration.options.map((option) => [option.name, option]),
  );
  const submitted = new Map();
  for (const component of flattenModalComponents(interaction.data?.components)) {
    const name = typeof component?.custom_id === "string" ? component.custom_id : "";
    if (name === "locale" && inputSchema.localeSelector) {
      readSubmittedLocale(component);
      continue;
    }
    const option = expected.get(name);
    if (!option) {
      throw new Error(`Discord supplied unsupported Modal input '${name || "unknown"}'.`);
    }
    if (submitted.has(name)) {
      throw new Error(`Discord supplied Modal input '${name}' more than once.`);
    }
    submitted.set(name, readSubmittedComponent(command, option, component));
  }

  for (const name of modalOrder(inputSchema, submitted)) {
    if (!submitted.has(name)) {
      throw new Error(`Discord command Modal omitted expected input '${name}'.`);
    }
  }

  const options = [];
  for (const [name, option] of expected) {
    const raw = submitted.get(name);
    if (raw === undefined || raw === null || String(raw).trim() === "") {
      if (inputSchema.required.includes(name)) {
        throw new Error(`${name} is required in the Clearra command Modal.`);
      }
      continue;
    }
    if (isOmittedSelectValue(name, raw)) continue;
    if (option.type === 4) {
      if (!/^\d+$/.test(String(raw).trim())) {
        throw new Error(`${name} must be an integer.`);
      }
      options.push({ name, value: Number(String(raw).trim()) });
    } else {
      options.push({ name, value: String(raw) });
    }
  }
  return options;
}

export function readCommandModalLocale(interaction) {
  const route = commandModalRoute(interaction);
  if (!route) return null;
  const inputSchema = inputSchemaFor(route.command);
  if (!inputSchema.localeSelector) return null;
  const locales = flattenModalComponents(interaction.data?.components)
    .filter((component) => component?.custom_id === "locale");
  if (locales.length !== 1) {
    throw new Error("Discord command input form must contain one language selector.");
  }
  return readSubmittedLocale(locales[0]);
}

function schema(order, required, boards, openWhenEmpty = false) {
  return Object.freeze({
    order: Object.freeze(order),
    required: Object.freeze(required),
    boards: Object.freeze(boards),
    openWhenEmpty,
    localeSelector: order.length < MODAL_COMPONENT_LIMIT,
  });
}

// Keep required inputs and every explicit option in the five slots. A
// request that cannot fit is rejected by the existing unrepresented check.
function modalOrder({ order, required }, supplied) {
  if (order.length <= MODAL_COMPONENT_LIMIT) return order;
  const selected = new Set(required);
  for (const name of order) {
    if (supplied.has(name) && selected.size < MODAL_COMPONENT_LIMIT) selected.add(name);
  }
  for (const name of order) {
    if (selected.size === MODAL_COMPONENT_LIMIT) break;
    selected.add(name);
  }
  return order.filter((name) => selected.has(name));
}

function modalCommandKey(command) {
  if (!command) return "";
  const root = command.rootName ?? command.name;
  return command.subcommand ? `${root}~${command.subcommand}` : root;
}

function localizedSubcommand(subcommand, locale) {
  if (normalizeDiscordLocale(locale) !== "ko") return subcommand;
  return ({
    search: "탐색",
    score: "계산",
    path: "경로",
    minimals: "최소집합",
    joint: "종합",
    build: "구축",
    pc: "PC",
    spin: "스핀",
    damage: "대미지",
    "build-100": "구축 100%",
  })[subcommand] ?? subcommand;
}

function commandModalRoute(interaction) {
  if (interaction?.type !== MODAL_SUBMIT_INTERACTION) return null;
  const customId = interaction.data?.custom_id;
  if (typeof customId !== "string") return null;
  if (!customId.startsWith(MODAL_ID_PREFIX)) return null;
  const name = customId.slice(MODAL_ID_PREFIX.length);
  if (!name || name.includes(":")) return null;
  const [rootName, subcommand, extra] = name.split("~");
  if (extra !== undefined) return null;
  const root = findSlashCommand(rootName);
  const command = subcommand
    ? root?.subcommands?.[subcommand] ?? null
    : root?.subcommands
      ? null
      : root;
  return inputSchemaFor(command) ? Object.freeze({ command }) : null;
}

function modalLabel(command, option, supplied, inputSchema, locale) {
  let select = modalSelectSpec(command, option.name, locale);
  if (command.input === "forward-build-100-v1" && option.name === "lines" && supplied.has("lines")) {
    // A select cannot hold every cumulative count. Preserve larger slash
    // values in an editable field instead of resetting the user's filter.
    if (!select.options.some((choice) => choice.value === supplied.get("lines"))) select = null;
  }
  const component = select
    ? selectComponent(command, option, supplied, select)
    : textComponent(command, option, supplied, inputSchema);
  return Object.freeze({
    type: LABEL_COMPONENT,
    label: modalLabelText(command.input, option.name, locale),
    description: modalDescription(command.input, option.name, locale),
    component: Object.freeze(component),
  });
}

function localeModalLabel(locale) {
  return Object.freeze({
    type: LABEL_COMPONENT,
    label: t(locale, "language.form.label"),
    description: t(locale, "language.form.description"),
    component: Object.freeze({
      type: STRING_SELECT_COMPONENT,
      custom_id: "locale",
      placeholder: t(locale, "language.form.placeholder"),
      required: true,
      min_values: 1,
      max_values: 1,
      options: Object.freeze(SUPPORTED_DISCORD_LOCALES.map((value) => Object.freeze({
        label: t(locale, `language.name.${value}`),
        value,
        ...(locale === value ? { default: true } : {}),
      }))),
    }),
  });
}

function textComponent(command, option, supplied, inputSchema) {
  const board = inputSchema.boards.includes(option.name);
  const required = inputSchema.required.includes(option.name);
  const value = supplied.has(option.name)
    ? modalValue(supplied.get(option.name), option.name)
    : board
      ? emptyGrid(defaultBoardRows(command.input))
      : undefined;
  return {
    type: TEXT_INPUT_COMPONENT,
    custom_id: option.name,
    style: board ? PARAGRAPH_TEXT_INPUT : SHORT_TEXT_INPUT,
    required,
    max_length: modalMaximum(option),
    placeholder: modalPlaceholder(command.input, option.name),
    ...(required ? { min_length: 1 } : {}),
    ...(value === undefined ? {} : { value }),
  };
}

function selectComponent(command, option, supplied, spec) {
  const selected = supplied.has(option.name)
    ? normalizeSelectValue(option.name, supplied.get(option.name))
    : spec.defaultValue;
  if (!spec.options.some(({ value }) => value === selected)) {
    throw new Error(`${option.name} has a value that cannot be represented in the Clearra Modal.`);
  }
  return {
    type: STRING_SELECT_COMPONENT,
    custom_id: option.name,
    placeholder: spec.placeholder,
    required: true,
    min_values: 1,
    max_values: 1,
    options: Object.freeze(
      spec.options.map((choice) => Object.freeze({
        ...choice,
        ...(choice.value === selected ? { default: true } : {}),
      })),
    ),
  };
}

function readSlashValues(rawOptions, command) {
  if (!Array.isArray(rawOptions)) {
    throw new Error("Discord supplied invalid slash-command options.");
  }
  const allowed = new Map(
    command.registration.options.map((option) => [option.name, option]),
  );
  const values = new Map();
  for (const option of rawOptions) {
    const name = typeof option?.name === "string" ? option.name : "";
    if (!allowed.has(name)) {
      throw new Error(`Discord supplied unsupported option '${name || "unknown"}'.`);
    }
    if (values.has(name)) {
      throw new Error(`Discord supplied option '${name}' more than once.`);
    }
    const value = name === "lines" && command.input === "forward-build-100-v1"
      ? checkedLineRequirement(String(option.value).trim().toLowerCase(), 255)
      : option.value;
    values.set(name, value);
  }
  return values;
}

function readSubmittedComponent(command, option, component) {
  if (component?.type === TEXT_INPUT_COMPONENT) {
    if (typeof component.value !== "string") {
      throw new Error(`Discord Modal input '${option.name}' must be text.`);
    }
    if (component.value.length > MODAL_TEXT_LIMIT) {
      throw new Error(`Discord Modal input '${option.name}' exceeds 4,000 characters.`);
    }
    return component.value;
  }
  if (component?.type === STRING_SELECT_COMPONENT) {
    if (!Array.isArray(component.values) || component.values.length !== 1) {
      throw new Error(`Discord Modal select '${option.name}' must contain exactly one value.`);
    }
    const value = component.values[0];
    if (typeof value !== "string" || value.length > 100) {
      throw new Error(`Discord Modal select '${option.name}' contains an invalid value.`);
    }
    const spec = modalSelectSpec(command, option.name);
    if (!spec || !spec.options.some((choice) => choice.value === value)) {
      throw new Error(`Discord Modal select '${option.name}' contains unsupported value '${value}'.`);
    }
    return value;
  }
  throw new Error("Discord supplied an unsupported command Modal component.");
}

function readSubmittedLocale(component) {
  if (
    component?.type !== STRING_SELECT_COMPONENT ||
    !Array.isArray(component.values) ||
    component.values.length !== 1 ||
    !["en", "ko"].includes(component.values[0])
  ) {
    throw new Error("Discord supplied an invalid language selection.");
  }
  return component.values[0];
}

function modalSelectSpec(command, name, locale = "en") {
  const input = command?.input ?? "";
  const korean = normalizeDiscordLocale(locale) === "ko";
  if (input === "fumen-transform-v1" && name === "transform") {
    return selectSpec(
      "roundtrip",
      korean ? "Fumen 변환 선택" : "Choose Fumen transform",
      [
        ["Roundtrip", "roundtrip"],
        ["Combine", "combine"],
        ["Split", "split"],
        ["Get page", "get-page"],
        ["Page shift", "page-shift"],
        ["Clean comments", "clean-comments"],
        ["Preserve comments", "preserve-comments"],
        ["To gray", "to-gray"],
        ["Mirror", "mirror"],
        ["Text to Fumen", "text-to-fumen"],
      ].map(([label, value]) => ({ label, value })),
    );
  }
  if (input === "render-document-v1" && name === "artifact-format") {
    return selectSpec(
      "png",
      korean ? "렌더 형식 선택" : "Choose render format",
      [
        { label: korean ? "PNG 페이지 (기본값)" : "PNG page (default)", value: "png" },
        { label: korean ? "GIF 타임라인" : "GIF timeline", value: "gif" },
      ],
    );
  }
  if ([
    "build-cover",
    "pc-v2",
    "pc-path-v2",
    "pc-tiling-v2",
    "pc-failed-v2",
    "pc-score-finder-v2",
  ].includes(input) && name === "hold") {
    return selectSpec("empty", korean ? "초기 홀드 선택" : "Choose initial hold", [
      { label: korean ? "빈 홀드 (기본값)" : "Empty hold (default)", value: "empty" },
      { label: korean ? "홀드 비활성" : "Hold disabled", value: "disabled" },
    ]);
  }
  if (["pc-score-v2", "setup-score-v1"].includes(input) && name === "score-profile") {
    return selectSpec("tetrio", korean ? "점수 프로필 선택" : "Choose scoring profile", [
      { label: "TETR.IO (default)", value: "tetrio" },
      { label: korean ? "가이드라인" : "Guideline", value: "guideline" },
      { label: "Jstris Ultra", value: "jstris-ultra" },
    ]);
  }
  if (input === "setup-score-v1" && name === "document-format") {
    return selectSpec("ctk3", korean ? "문서 형식 선택" : "Choose document format", [
      { label: "CTK3 (default)", value: "ctk3" },
      { label: "Fumen v115", value: "fumen" },
    ]);
  }
  if (
    input === "operation-document-v1" &&
    (name === "rule-profile" || name === "kick-profile")
  ) {
    return selectSpec(
      "srs-plus",
      korean
        ? `${name === "rule-profile" ? "규칙" : "킥"} 프로필 선택`
        : `Choose ${name === "rule-profile" ? "rule" : "kick"} profile`,
      NATIVE_BUILTIN_KICKTABLES.map(({ name: label, value }) => ({
        label: korean && value === "srs-plus" ? "SRS+ (기본값)" : label,
        value,
      })),
    );
  }
  if (input === "setup-v2" && name === "mode") {
    return selectSpec("oracle", korean ? "셋업 공급 모드 선택" : "Choose setup supply mode", [
      { label: korean ? "Oracle (기본값)" : "Oracle (default)", value: "oracle" },
      { label: korean ? "QB 접두사 / 패턴" : "QB prefix / pattern", value: "qb" },
    ]);
  }
  if (
    [
      "forward-spin-v2",
      "forward-damage-v2",
      "forward-build-100-v1",
    ].includes(input) &&
    name === "spin-profile"
  ) {
    const choices = [
      { label: "T-Spins", value: "t-spins" },
      { label: "T-Spins+", value: "t-spins-plus" },
      { label: "All-Spin", value: "all-spin" },
      { label: "All-Spin+", value: "all-spin-plus" },
      { label: "All-Mini", value: "all-mini" },
      { label: "All-Mini+", value: "all-mini-plus" },
    ];
    const defaultValue = input !== "forward-spin-v2"
      ? "all-mini-plus"
      : "t-spins";
    return selectSpec(
      defaultValue,
      korean ? "스핀 판정 프로필 선택" : "Choose a spin-recognition profile",
      choices,
    );
  }
  if (["forward-damage-v2", "forward-ren-v1", "forward-build-100-v1"].includes(input) && name === "hold") {
    return selectSpec("on", korean ? "홀드 사용 여부 선택" : "Choose hold policy", [
      { label: korean ? "사용 (기본값)" : "On (default)", value: "on" },
      { label: korean ? "사용 안 함" : "Off", value: "off" },
    ]);
  }
  if (input === "forward-build-100-v1" && name === "preserve-b2b") {
    return selectSpec("off", korean ? "B2B 보존 여부 선택" : "Choose B2B preservation", [
      { label: korean ? "사용 안 함 (기본값)" : "Off (default)", value: "off" },
      { label: korean ? "사용" : "On", value: "on" },
    ]);
  }
  if (name === "lines" &&
      (input === "forward-spin-v2" || input === "forward-build-100-v1" || input.startsWith("spin-structure-"))) {
    const total = input === "forward-build-100-v1";
    return selectSpec(
      input.startsWith("spin-structure-") ? "1+" : "any",
      total
        ? (korean ? "전체 삭제 줄 수 선택" : "Choose total lines cleared")
        : (korean ? "마지막 스핀의 줄 수 선택" : "Choose terminal-spin line count"),
      [
        { label: korean ? "모든 줄 수" : "Any line count", value: "any" },
        ...Array.from({ length: 5 }, (_, value) => ({
          label: korean ? `정확히 ${value}줄` : `Exactly ${value} line${value === 1 ? "" : "s"}`,
          value: String(value),
        })),
        ...Array.from({ length: 4 }, (_, index) => ({
          label: korean ? `최소 ${index + 1}줄` : `At least ${index + 1} line${index ? "s" : ""}`,
          value: `${index + 1}+`,
        })),
      ],
    );
  }
  if ([
    "spin-structure-v2",
    "spin-structure-cover-v1",
    "spin-structure-guaranteed-v1",
  ].includes(input) && name === "spin-profile") {
    return selectSpec(
      "t-spins",
      korean ? "스핀 판정 프로필 선택" : "Choose a spin-recognition profile",
      [
        { label: korean ? "T 스핀" : "T-Spins", value: "t-spins" },
        { label: korean ? "T 스핀+" : "T-Spins+", value: "t-spins-plus" },
        { label: korean ? "전체 Mini" : "All-Mini", value: "all-mini" },
        { label: korean ? "전체 Mini+" : "All-Mini+", value: "all-mini-plus" },
        { label: korean ? "전체 스핀" : "All-Spin", value: "all-spin" },
        { label: korean ? "전체 스핀+" : "All-Spin+", value: "all-spin-plus" },
      ],
    );
  }
  if (name === "lines") {
    const maxRows = discordPcMaxRows(input);
    const infer = !["pc-tiling-v2", "pc-failed-v2"].includes(input);
    const targetRows = Array.from({ length: maxRows }, (_, index) => index + 1);
    return selectSpec(
      infer ? "auto" : "4",
      korean ? "PC 목표 줄 선택" : "Choose PC target rows",
      [
        ...(infer ? [{
          label: korean
            ? `자동 — 1–${maxRows}줄 중 최대 높이`
            : `Auto — largest feasible target from 1–${maxRows}`,
          value: "auto",
        }] : []),
        ...targetRows.map((value) => ({
          label: korean ? `${value}줄` : `${value} row${value === 1 ? "" : "s"}`,
          value: String(value),
        })),
      ],
    );
  }
  if (name === "kicktable") {
    const kicktables = nativeKicktableInput(input)
      ? NATIVE_BUILTIN_KICKTABLES
      : BUILTIN_KICKTABLES;
    return selectSpec(
      "srs-plus",
      korean ? "내장 킥테이블 선택" : "Choose a built-in kick table",
      kicktables.map(({ name: label, value }) => ({
        label: korean && value === "srs-plus" ? "SRS+ (기본값)" : label,
        value,
      })),
    );
  }
  if (input === "setup-v2" && name === "queue-knowledge") {
    return selectSpec(
      "full-queue",
      korean ? "큐 공개 범위 선택" : "Choose queue knowledge",
      [
        {
          label: korean ? "전체 미래 큐 (기본값)" : "Full future queue (default)",
          value: "full-queue",
        },
        {
          label: korean ? "공개 7개" : "Visible 7 pieces",
          value: "visible-7",
        },
      ],
    );
  }
  return null;
}

function selectSpec(defaultValue, placeholder, options) {
  return Object.freeze({
    defaultValue,
    placeholder,
    options: Object.freeze(options.map((option) => Object.freeze(option))),
  });
}

function nativeKicktableInput(input) {
  return input === "setup-v2" || input.startsWith("spin-structure-");
}

function normalizeSelectValue(name, raw) {
  return ["kicktable", "rule-profile", "kick-profile", "spin-profile"].includes(name)
    ? String(raw).trim().toLowerCase()
    : String(raw);
}

function isOmittedSelectValue(name, value) {
  return name === "lines" && value === "auto";
}

function modalValue(value, name) {
  if (typeof value !== "string" && typeof value !== "number") {
    throw new Error(`${name} cannot be copied into the Clearra command Modal.`);
  }
  const text = String(value);
  if (text.length > MODAL_TEXT_LIMIT) {
    throw new Error(
      `${name} exceeds Discord's 4,000-character Modal limit; provide every required input directly or use a shorter payload URL.`,
    );
  }
  return text;
}

function modalMaximum(option) {
  if (option.type === 4) {
    return String(option.max_value ?? Number.MAX_SAFE_INTEGER).length;
  }
  return Math.min(option.max_length ?? MODAL_TEXT_LIMIT, MODAL_TEXT_LIMIT);
}

function modalLabelText(input, name, locale = "en") {
  const maximum = maximumBoardRows(input);
  if (input === "forward-build-100-v1" && name === "lines") {
    return normalizeDiscordLocale(locale) === "ko" ? "전체 삭제 줄 수" : "Total lines cleared";
  }
  if (normalizeDiscordLocale(locale) === "ko") {
    return ({
      field: `필드 — 10열, 1–${maximum}줄`,
      base: `기존 필드 — 10열, 1–${maximum}줄`,
      target: `목표 차이 — 10열, 1–${maximum}줄`,
      document: "배치 문서 — CTK3 / v115 Fumen",
      "document-format": "셋업 문서 형식",
      "setup-queue": "정확한 셋업 큐",
      "solution-queue": "정확한 후속 큐",
      next: isFixedQueueInput(input) ? "정확한 넥스트 큐" : "넥스트 큐 / 패턴",
      lines: input.startsWith("spin-structure-") || input === "forward-spin-v2" ? "마지막 스핀 줄 수" : "PC 목표 줄",
      kicktable: "킥테이블",
      remaining: "남은 미노",
      "max-setup-pieces": "최대 구축 미노",
      "queue-knowledge": "큐 공개 범위",
      pieces: "순서 없는 미노 목록",
      "spin-profile": "스핀 판정 프로필",
      "score-profile": "점수 프로필 (기초 근삿)",
      "rule-profile": "이동 규칙 프로필",
      "kick-profile": "회전 킥 프로필",
      "timeout-seconds": "제한시간 (초)",
      hold: "초기 홀드",
      "preserve-b2b": "B2B 보존",
    })[name] ?? name;
  }
  return ({
    field: `Field — 10 columns, 1–${maximum} rows`,
    base: `Base — 10 columns, 1–${maximum} rows`,
    target: `Target delta — 10 columns, 1–${maximum} rows`,
    document: "Placement document — CTK3 / v115 Fumen",
    "document-format": "Setup document format",
    "setup-queue": "Exact setup queue",
    "solution-queue": "Exact continuation queue",
    next: isFixedQueueInput(input) ? "Exact next queue" : "Next queue / pattern",
    lines: input.startsWith("spin-structure-") || input === "forward-spin-v2" ? "Terminal-spin line count" : "PC target rows",
    kicktable: "Kick table",
    remaining: "Remaining-piece inventory",
    "max-setup-pieces": "Maximum setup pieces",
    "queue-knowledge": "Queue knowledge",
    pieces: "Unordered piece inventory",
    "spin-profile": "Spin-recognition profile",
    "score-profile": "Score profile (basic approximation)",
    "rule-profile": "Movement rule profile",
    "kick-profile": "Rotation kick profile",
    "timeout-seconds": "Timeout (seconds)",
    hold: "Initial hold",
    "preserve-b2b": "Preserve B2B",
  })[name] ?? name;
}

function modalDescription(input, name, locale = "en") {
  if (normalizeDiscordLocale(locale) === "ko") {
    if (["field", "base", "target"].includes(name)) {
      return "위쪽 줄부터 입력. 권장: #은 채움, _는 빈칸. CTK3, v115 Fumen, URL도 지원.";
    }
    if (name === "document") return "모든 페이지에 배치 operation이 하나씩 있어야 하며 색상은 미리보기에 보존됩니다.";
    if (name === "next") return isFixedQueueInput(input)
      ? "정확한 IOTSZJL 큐만 입력하며 영문 대소문자를 구분하지 않습니다."
      : "고정 큐 또는 지원되는 그룹·가방 패턴이며 영문 대소문자를 구분하지 않습니다.";
    if (name === "pieces") return "IOTSZJL 미노 목록이며 반복 문자는 수량을 뜻합니다. 큐나 홀드로 해석하지 않습니다.";
    if (name === "spin-profile") return "모든 프로필에서 Regular와 Mini를 분리하며 +는 immobile T 판정을 추가합니다.";
    if (name === "score-profile") {
      return input === "setup-score-v1"
        ? "이 요청의 후보 점수화에 사용할 내장 점수 프로필입니다."
        : "내장 프로필은 모두 basic-approximation이며 profile-specific exact는 false입니다.";
    }
    if (name === "document-format") return "문서와 정확히 일치하는 CTK3 또는 v115 Fumen 형식을 선택합니다.";
    if (name === "setup-queue") return "패턴 대신 사용할 정확한 IOTSZJL 셋업 큐입니다.";
    if (name === "solution-queue") return "패턴 대신 사용할 정확한 IOTSZJL 후속 큐입니다.";
    if (name === "rule-profile") return "배치 도달성의 내장 이동 규칙이며 기본값은 SRS+입니다.";
    if (name === "kick-profile") return "회전 도달성의 내장 킥 프로필이며 기본값은 SRS+입니다.";
    if (name === "timeout-seconds") return "정확 분석 제한시간은 1–900초이며 기본값은 900초입니다.";
    if (name === "lines") {
      if (input === "forward-build-100-v1") return "큐 전체에서 지운 줄 수입니다. 5줄 이상도 슬래시 명령의 lines에 직접 입력할 수 있습니다.";
      if (input === "forward-spin-v2") return "마지막 스핀이 지우는 줄 수입니다. 기본은 제한 없음입니다.";
      if (input.startsWith("spin-structure-")) return "마지막 스핀이 지우는 줄 수이며 기본값은 최소 1줄입니다.";
      if (["pc-tiling-v2", "pc-failed-v2"].includes(input)) return "PC 목표 높이는 기본 4줄입니다.";
      return `자동은 1–${discordPcMaxRows(input)}줄 중 필드와 넥스트로 가능한 최대 높이를 탐색합니다.`;
    }
    if (name === "kicktable") return "내장 프로필만 지원하며 사용자 킥 JSON은 지원하지 않습니다.";
    if (name === "remaining") return "IOTSZJL 미노 1–7개를 입력하며 한 종류만 두 번 사용할 수 있습니다.";
    if (name === "max-setup-pieces") return "1–10개이며 기본값은 9개입니다. 10개는 완성된 PC도 포함합니다.";
    if (name === "queue-knowledge") return "전체 미래 큐 또는 실제로 공개되는 7개만 사용합니다.";
    if (name === "preserve-b2b") return "B2B를 보존하는 경로만 허용합니다.";
    if (name === "hold") return "홀드 사용 여부를 선택합니다.";
    return "이 명령의 입력 값을 제공합니다.";
  }
  if (["field", "base", "target"].includes(name)) {
    return "Top first. Prefer # for filled and _ for empty. CTK3, Fumen, and URLs also work.";
  }
  if (name === "document") return "Every page needs one placement operation; colors are preserved for the preview.";
  if (name === "next") return isFixedQueueInput(input)
    ? "Exact IOTSZJL queue only; piece letters are case-insensitive."
    : "Fixed queue or supported group/bag pattern; letters are case-insensitive.";
  if (name === "pieces") return "IOTSZJL inventory; repeats are multiplicities, not queue order or hold.";
  if (name === "spin-profile") return "Every profile keeps Regular and Mini separate; + adds the immobile-T fallback.";
  if (name === "score-profile") {
    return input === "setup-score-v1"
      ? "Built-in score profile used to rank this request's candidates."
      : "All built-in profiles are basic-approximation; profile-specific exactness is false.";
  }
  if (name === "document-format") return "Select CTK3 or v115 Fumen to match the supplied document exactly.";
  if (name === "setup-queue") return "Exact IOTSZJL setup queue; use direct slash input for patterns.";
  if (name === "solution-queue") return "Exact IOTSZJL continuation queue; use direct slash input for patterns.";
  if (name === "rule-profile") return "Built-in movement rules for placement reachability; defaults to SRS+.";
  if (name === "kick-profile") return "Built-in rotation kicks for reachability; defaults to SRS+.";
  if (name === "timeout-seconds") return "Exact-analysis timeout from 1 through 900 seconds; defaults to 900.";
  if (name === "lines") {
    if (input === "forward-build-100-v1") return "Total across all locks. Enter counts above four in the slash command.";
    if (input === "forward-spin-v2") return "Lines cleared by the terminal spin. The default is any.";
    if (input.startsWith("spin-structure-")) return "Lines cleared by the terminal spin; the default is at least one.";
    if (["pc-tiling-v2", "pc-failed-v2"].includes(input)) return "PC target height defaults to 4 rows.";
    return `Auto chooses the largest feasible target from rows 1–${discordPcMaxRows(input)}.`;
  }
  if (name === "kicktable") return "Built-in profiles only; custom kick JSON remains intentionally unavailable.";
  if (name === "preserve-b2b") return "Require the selected result to preserve back-to-back";
  if (name === "hold") return "Choose whether to use hold.";
  if (name === "remaining") return "Use 1–7 IOTSZJL pieces; at most one piece kind may occur twice.";
  if (name === "max-setup-pieces") return "Choose 1–10; the default is 9, while 10 includes complete PCs.";
  if (name === "queue-knowledge") return "Use the full future queue or only the 7 pieces visible during play.";
  return "Provide the value required by this command.";
}

function modalPlaceholder(input, name) {
  if (["field", "base", "target"].includes(name)) return emptyGrid(defaultBoardRows(input));
  if (name === "next" && input === "forward-build-100-v1") return "P7 or [IOSZ]!";
  if (name === "next") return isFixedQueueInput(input) ? "IOTSZJL" : "*! or [IOSZ]p2";
  if (name === "document") return "ctk3_… or v115@…";
  if (["setup-queue", "solution-queue"].includes(name)) return "IOTSZJL";
  if (name === "timeout-seconds") return "900";
  if (name === "pieces") return "IOTSZJL";
  if (name === "remaining") return "IOTSZJL";
  return "";
}

function defaultBoardRows(input) {
  return input.startsWith("pc-") ? 4 : 8;
}

function maximumBoardRows(input) {
  return input.startsWith("pc-") ? discordPcMaxRows(input) : DISCORD_WIDE_FIELD_MAX_ROWS;
}

function isFixedQueueInput(input) {
  return input === "pc-score-finder-v2";
}

function emptyGrid(rows) {
  return Array.from({ length: rows }, () => "__________").join("\n");
}

function inputSchemaFor(command) {
  return command?.kind === "search"
    ? INPUT_SCHEMAS[command.input] ?? null
    : null;
}

function validateModalResponse(response) {
  const { custom_id: customId, title, components } = response.data;
  if (customId.length < 1 || customId.length > 100) throw new Error("Clearra Modal custom ID is out of bounds.");
  if (title.length < 1 || title.length > 45) throw new Error("Clearra Modal title is out of bounds.");
  if (components.length < 1 || components.length > MODAL_COMPONENT_LIMIT) {
    throw new Error("Clearra command Modal must contain from one through five inputs.");
  }
  const ids = new Set();
  for (const label of components) {
    if (label.label.length < 1 || label.label.length > 45) throw new Error("Clearra Modal label is out of bounds.");
    if (label.description?.length > 100) throw new Error("Clearra Modal description is out of bounds.");
    const component = label.component;
    if (ids.has(component.custom_id)) throw new Error("Clearra Modal component IDs must be unique.");
    ids.add(component.custom_id);
    if (component.placeholder?.length > (component.type === TEXT_INPUT_COMPONENT ? 100 : 150)) {
      throw new Error("Clearra Modal placeholder is out of bounds.");
    }
  }
}

function flattenModalComponents(components) {
  if (!Array.isArray(components)) {
    throw new Error("Discord supplied invalid command Modal components.");
  }
  const output = [];
  for (const outer of components) {
    if (outer?.type === LABEL_COMPONENT && outer.component) {
      output.push(outer.component);
    } else if (
      outer?.type === ACTION_ROW_COMPONENT &&
      Array.isArray(outer.components) &&
      outer.components.length === 1
    ) {
      output.push(outer.components[0]);
    } else {
      throw new Error("Discord supplied an invalid command Modal layout.");
    }
  }
  return output;
}
