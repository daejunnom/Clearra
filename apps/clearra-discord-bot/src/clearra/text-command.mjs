import {
  hostControlledOptionWidth,
  prepareClearraArguments,
  tokenizeCommand,
} from "./command.mjs";
import {
  findTextCommand,
} from "../discord/slash-command-catalog.mjs";
import {
  buildSlashCommandArgumentPlan,
} from "../discord/slash-command-input.mjs";

const OPTION_ALIASES = new Map([
  ["--fumen", "field"],
  ["--tetfu", "field"],
  ["-t", "field"],
  ["--patterns", "next"],
  ["--pattern", "next"],
  ["--queue", "next"],
  ["-p", "next"],
  ["--clear", "lines"],
  ["--clear-height", "clear"],
  ["-c", "lines"],
  ["--rule", "kicktable"],
  ["--inventory", "pieces"],
  ["--aggregate", "aggregation"],
]);

const BOOLEAN_FLAGS = new Map([
  ["--allow-post-cycle-borrow", ["post-cycle-borrow", "on"]],
  ["--no-post-cycle-borrow", ["post-cycle-borrow", "off"]],
  ["--representative-per-queue", ["representative-per-queue", "on"]],
  ["--no-representative-per-queue", ["representative-per-queue", "off"]],
  ["--preserve-b2b", ["preserve-b2b", "on"]],
  ["--no-preserve-b2b", ["preserve-b2b", "off"]],
  ["--solution-probabilities", ["solution-probabilities", "on"]],
  ["--no-solution-probabilities", ["solution-probabilities", "off"]],
  ["--dependency-report", ["dependency-report", "on"]],
  ["--no-dependency-report", ["dependency-report", "off"]],
]);

export function parseClearraTextMessage(
  content,
  prefix = "!",
  execution = {},
) {
  return parseClearraTextRequest(content, prefix, execution)?.arguments_ ?? null;
}

export function parseClearraTextRequest(
  content,
  prefix = "!",
  execution = {},
) {
  const resolution = resolveTextCommand(content, prefix);
  if (!resolution) return null;
  const { tokens, command, argumentStart } = resolution;
  if (command?.kind === "help") {
    return helpRequest(command, tokens.slice(1));
  }
  if (command?.kind === "render-file") {
    return nonSearchRequest(command, tokens.slice(1));
  }
  if (!command || command.kind !== "search") return null;
  const rawOptions = readCatalogTextOptions(
    command,
    tokens.slice(argumentStart),
  );
  const argumentPlan = buildSlashCommandArgumentPlan(command, rawOptions);
  const argumentSets = freezeArgumentSets(
    argumentPlan.argumentSets
      .map((arguments_) => prepareClearraArguments(arguments_, execution)),
  );
  return Object.freeze({
    argumentSets,
    arguments_: argumentSets.length === 1 ? argumentSets[0] : null,
    automaticPcTargets: argumentPlan.automaticPcTargets,
    command,
    helpTarget: null,
    rawOptions: Object.freeze(
      rawOptions.map((option) => Object.freeze({ ...option })),
    ),
  });
}

/**
 * Returns only the allow-listed command identity selected by the text parser.
 * Arguments are never retained. This deliberately shares command resolution
 * with parseClearraTextRequest, including malformed input in telemetry.
 */
export function classifyClearraTextCommand(content, prefix = "!") {
  let resolution;
  try {
    resolution = resolveTextCommand(content, prefix);
  } catch {
    // Command identity is independent from argument validity. In particular,
    // an unterminated quote or code block in a field must still be recorded as
    // the same allow-listed command that will return the validation error.
    resolution = resolveTextCommandHead(content, prefix);
  }
  if (!resolution) return null;
  return commandIdentityFromResolution(resolution);
}

function commandIdentityFromResolution(resolution) {
  const { command } = resolution;
  if (command?.capabilityId?.startsWith("build.evaluate.")) {
    return command.capabilityId;
  }
  return command?.subcommand
    ? `${command.rootName ?? command.name}.${command.subcommand}`
    : command?.name ?? null;
}

function resolveTextCommandHead(content, prefix) {
  return resolveTextCommand(content, prefix, false);
}

function resolveTextCommand(content, prefix, strict = true) {
  if (typeof prefix !== "string" || !prefix) return null;
  const trimmed = String(content ?? "").trim();
  if (!trimmed.startsWith(prefix)) return null;
  const body = trimmed.slice(prefix.length).trim();
  if (!body) return null;
  // Reject retired namespaces before parsing any free-form arguments.
  const [first] = body.split(/\s+/u, 1);
  const root = findTextCommand(normalizeCatalogName(first));
  if (!root) return null;
  const tokens = strict ? tokenizeTextCommand(body) : body.split(/\s+/u, 3);
  const variant = resolveCanonicalTextVariant(root, tokens, 1, strict);
  const argumentStart = 1 + variant.width;
  return { command: variant.command, tokens, argumentStart };
}

function resolveGroupedTextVariant(command, tokens, subcommandIndex, strict) {
  if (!command?.subcommands) return command;
  const name = normalizeCatalogName(tokens[subcommandIndex]);
  const variant = command.subcommands?.[name] ?? null;
  if (variant) return variant;
  if (strict) {
    throw new Error(
      `Text command /${command.name} requires one of: ${Object.keys(command.subcommands).join(", ")}.`,
    );
  }
  return null;
}

function resolveCanonicalTextVariant(command, tokens, subcommandIndex, strict) {
  if (
    command?.name === "build" &&
    normalizeCatalogName(tokens[subcommandIndex]) === "evaluate"
  ) {
    const evaluation = normalizeCatalogName(tokens[subcommandIndex + 1]);
    const variant = command.subcommands?.[`evaluate-${evaluation}`] ?? null;
    if (variant) return { command: variant, width: 2 };
    if (strict) {
      throw new Error(
        "Text command /build evaluate requires cover, minimals, score, b2b-cover, or cover-percent.",
      );
    }
    return { command: null, width: 0 };
  }
  const variant = resolveGroupedTextVariant(command, tokens, subcommandIndex, strict);
  return {
    command: variant,
    width: variant?.subcommand ? 1 : 0,
  };
}

function nonSearchRequest(command, tokens) {
  const rawOptions = readCatalogTextOptions(command, tokens);
  return Object.freeze({
    argumentSets: Object.freeze([]),
    arguments_: null,
    automaticPcTargets: false,
    command,
    helpTarget: null,
    rawOptions: Object.freeze(
      rawOptions.map((option) => Object.freeze({ ...option })),
    ),
  });
}

function helpRequest(command, tokens) {
  return Object.freeze({
    argumentSets: Object.freeze([]),
    arguments_: null,
    automaticPcTargets: false,
    command,
    helpTarget: readTextHelpTarget(tokens),
    rawOptions: Object.freeze([]),
  });
}

function readTextHelpTarget(tokens) {
  if (tokens.length === 0) return null;

  let target;
  if (tokens[0].toLowerCase() === "--arguments") {
    if (tokens.length !== 2) {
      throw new Error("--arguments requires exactly one command name.");
    }
    target = tokens[1];
  } else if (tokens.length === 1) {
    const parsed = optionToken(tokens[0]);
    if (parsed) {
      if (parsed.name !== "--arguments") {
        throw new Error(`Text command /help does not expose option '${parsed.name}'.`);
      }
      if (parsed.value === null) {
        throw new Error("--arguments requires exactly one command name.");
      }
      target = parsed.value;
    } else if (tokens[0].toLowerCase().startsWith("arguments:")) {
      target = tokens[0].slice("arguments:".length);
    } else {
      target = tokens[0];
    }
  } else {
    const root = findTextCommand(normalizeCatalogName(tokens[0]));
    const variant = resolveCanonicalTextVariant(root, tokens, 1, false);
    if (!variant.command?.subcommand || tokens.length !== variant.width + 1) {
      throw new Error("Text command /help accepts at most one command name.");
    }
    target = `${root.name} ${variant.command.subcommand}`;
  }

  const normalized = String(target ?? "").trim();
  if (!normalized) throw new Error("help arguments cannot be empty.");
  if (normalized.length > 64) {
    throw new Error("help arguments exceeds the 64-character limit.");
  }
  return normalized;
}

function freezeArgumentSets(argumentSets) {
  return Object.freeze(
    argumentSets.map((arguments_) => Object.freeze([...arguments_])),
  );
}

function readCatalogTextOptions(command, tokens) {
  if (tokens.length > 256) throw new Error("The command has too many arguments.");
  const options = [];
  const positional = [];
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    const parsed = optionToken(token);
    if (!parsed) {
      positional.push(token);
      continue;
    }

    const controlledWidth = hostControlledOptionWidth(parsed.name);
    if (controlledWidth !== undefined) {
      if (["pc.score", "pc.score-minimals"].includes(command.capabilityId)) {
        throw new Error(
          `Text command /${command.name} does not expose execution option '${parsed.name}'.`,
        );
      }
      if (controlledWidth === 1 && parsed.value === null) index += 1;
      continue;
    }
    if (parsed.name === "--no-hold" && supportsNamedOption(command, "hold")) {
      const value = command.input.startsWith("forward-") || command.input === "setup-score-v1"
        ? "off" : "disabled";
      options.push({ name: "hold", value });
      continue;
    }
    const boolean = BOOLEAN_FLAGS.get(parsed.name);
    if (boolean && supportsNamedOption(command, boolean[0])) {
      const [name, implicit] = boolean;
      // A named switch accepts both the bare CLI flag and its slash value.
      // Negative flags already encode the value, so reject ambiguous overrides.
      let value = implicit;
      if (parsed.name === "--" + name) {
        if (parsed.value !== null) value = parsed.value;
        else if (/^(?:on|off)$/iu.test(tokens[index + 1] ?? "")) value = tokens[++index];
      } else if (parsed.value !== null) {
        throw new Error(parsed.name + " does not accept a value.");
      }
      options.push({ name, value });
      continue;
    }
    if (parsed.name === "--hold" || parsed.name === "-h") {
      if (
        command.input === "setup-score-v1" &&
        parsed.value === null &&
        (tokens[index + 1] === undefined || tokens[index + 1].startsWith("-"))
      ) {
        options.push({ name: "hold", value: "on" });
        continue;
      }
      if (!supportsNamedOption(command, "hold")) {
        throw new Error("This command does not expose hold.");
      }
      const value = optionValue(tokens, index, parsed, "--hold");
      if (parsed.value === null) index += 1;
      options.push({ name: "hold", value });
      continue;
    }
    if (
      command.input?.startsWith("build-v2-") &&
      ["--queue", "--patterns", "--pattern"].includes(parsed.name)
    ) {
      const optionName = parsed.name === "--queue" ? "queue" : "patterns";
      if (!supportsNamedOption(command, optionName)) {
        throw new Error(`Text command /${command.name} does not expose option '${parsed.name}'.`);
      }
      const value = optionValue(tokens, index, parsed, parsed.name);
      if (parsed.value === null) index += 1;
      options.push({ name: optionName, value });
      continue;
    }
    if (parsed.name === "--knowledge" || parsed.name === "--queue-knowledge" || parsed.name === "--pattern-knowledge") {
      const value = optionValue(tokens, index, parsed, parsed.name);
      if (parsed.value === null) index += 1;
      if (supportsNamedOption(command, "queue-knowledge")) {
        options.push({ name: "queue-knowledge", value });
      } else if (supportsNamedOption(command, "finesse-knowledge")) {
        options.push({ name: "finesse-knowledge", value });
      } else if (supportsNamedOption(command, "knowledge")) {
        options.push({ name: "knowledge", value });
      } else {
        throw new Error("This command does not expose queue knowledge.");
      }
      continue;
    }
    // Slash registration is the allow-list, including document utilities.
    let optionName = OPTION_ALIASES.get(parsed.name) ??
      (parsed.name.startsWith("--") ? parsed.name.slice(2) : null);
    if (optionName === "lines" && command.input === "setup-score-v1") {
      optionName = "clear";
    }
    if (optionName === "profile" && supportsNamedOption(command, "spin-profile")) {
      optionName = "spin-profile";
    } else if (optionName === "spin-profile" && supportsNamedOption(command, "profile")) {
      optionName = "profile";
    }
    if (
      !optionName ||
      !supportsNamedOption(command, optionName)
    ) {
      throw new Error(
        `Text command /${command.name} does not expose option '${parsed.name}'.`,
      );
    }
    const value = optionValue(tokens, index, parsed, parsed.name);
    if (parsed.value === null) index += 1;
    options.push({ name: optionName, value });
  }

  appendPositionals(command, options, positional);
  return options;
}

function supportsNamedOption(command, name) {
  return command?.registration?.options?.some((option) => option.name === name) === true;
}

function appendPositionals(command, options, positional) {
  const order = positionalOptionOrder(command.input);
  const supplied = new Set(options.map(({ name }) => name));
  let cursor = 0;
  for (const value of positional) {
    while (cursor < order.length && supplied.has(order[cursor])) cursor += 1;
    if (cursor >= order.length) {
      throw new Error(`Text command /${command.name} received extra arguments.`);
    }
    const name = order[cursor];
    options.push({
      name,
      value,
    });
    supplied.add(name);
    cursor += 1;
  }
}

function positionalOptionOrder(input) {
  switch (input) {
    case "render-file":
      return ["image"];
    case "pc-v2":
    case "pc-path-v2":
    case "pc-failed-v2":
    case "pc-score-finder-v2":
      return ["field", "next", "lines", "hold", "kicktable"];
    case "pc-score-v2":
      return ["field", "next", "lines", "score-profile", "kicktable"];
    case "pc-tiling-v2":
      return ["field", "next", "lines", "hold"];
    case "build-cover":
      return ["base", "target", "next", "kicktable"];
    case "build-v2-cover":
    case "build-v2-target":
    case "build-v2-supplied":
      return [];
    case "spin-structure-v2":
    case "spin-structure-cover-v1":
    case "spin-structure-guaranteed-v1":
      return ["field", "pieces", "lines", "spin-profile", "kicktable"];
    case "setup-v2":
      return ["remaining"];
    case "setup-score-v1":
      return [];
    case "forward-spin-v2":
    case "forward-damage-v2":
    case "forward-ren-v1":
      return ["field", "next"];
    case "operation-document-v1":
    case "field-document-v1":
      return ["document"];
    case "fumen-transform-v1":
      return ["transform", "document", "page", "offset", "comments"];
    case "render-document-v1":
      return ["document", "artifact-format", "page"];
    default:
      throw new Error(`Unknown text-command input contract: ${input}`);
  }
}

function optionToken(token) {
  if (typeof token !== "string" || !token.startsWith("-")) return null;
  const equals = token.indexOf("=");
  return {
    name: (equals < 0 ? token : token.slice(0, equals)).toLowerCase(),
    value: equals < 0 ? null : token.slice(equals + 1),
  };
}

function optionValue(tokens, index, parsed, name) {
  const value = parsed.value ?? tokens[index + 1];
  if (!value || (parsed.value === null && value.startsWith("-"))) {
    throw new Error(`${name} requires a value.`);
  }
  return value;
}

function normalizeCatalogName(value) {
  if (typeof value !== "string") return "";
  const normalized = value.trim().toLowerCase().replaceAll("_", "-");
  return normalized;
}

function tokenizeTextCommand(source) {
  if (!source.includes("```")) return tokenizeCommand(source);
  if (source.length > 8192) throw new Error("The command is too long.");

  const fencedArguments = [];
  let rewritten = "";
  let cursor = 0;
  while (cursor < source.length) {
    const opening = source.indexOf("```", cursor);
    if (opening < 0) {
      rewritten += source.slice(cursor);
      break;
    }
    rewritten += source.slice(cursor, opening);
    const closing = source.indexOf("```", opening + 3);
    if (closing < 0) {
      throw new Error("The command contains an unterminated code block.");
    }

    const value = fencedArgument(source.slice(opening + 3, closing));
    let placeholder = `CLEARRA_FENCED_ARGUMENT_${fencedArguments.length}`;
    while (source.includes(placeholder)) placeholder += "_";
    fencedArguments.push({ placeholder, value });
    rewritten += placeholder;
    cursor = closing + 3;
  }

  return tokenizeCommand(rewritten).map((token) => {
    let restored = token;
    for (const { placeholder, value } of fencedArguments) {
      restored = restored.replaceAll(placeholder, value);
    }
    return restored;
  });
}

function fencedArgument(source) {
  let value = source.replaceAll("\r\n", "\n");
  if (value.startsWith("\n")) value = value.slice(1);
  if (value.endsWith("\n")) value = value.slice(0, -1);

  const firstLineEnd = value.indexOf("\n");
  const language = firstLineEnd < 0 ? value : value.slice(0, firstLineEnd);
  if (/^(?:text|txt|field)$/i.test(language.trim())) {
    value = firstLineEnd < 0 ? "" : value.slice(firstLineEnd + 1);
  }
  if (!value.trim()) throw new Error("A command code block cannot be empty.");
  return value;
}
