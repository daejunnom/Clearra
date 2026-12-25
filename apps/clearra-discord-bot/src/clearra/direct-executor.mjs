import { ClearraCommandRunner } from "../job-service/runner.mjs";
import {
  assertDiscordCanonicalOnlyResult,
  assertDiscordNoTieArguments,
  requireDiscordCapability,
  searchTimeoutClass,
  searchTimeoutMsForArguments,
} from "./command.mjs";

export class ClearraDirectExecutor {
  #executeJob;

  constructor(config, options = {}) {
    this.now = options.now ?? Date.now;
    this.timeoutPolicy = {
      searchTimeoutMs: positiveInteger(
        config.searchTimeoutMs,
        "search timeout",
      ),
      ...(config.reverseSearchTimeoutMs === undefined
        ? {}
        : {
            reverseSearchTimeoutMs: positiveInteger(
              config.reverseSearchTimeoutMs,
              "reverse-search timeout",
            ),
          }),
      ...(config.pcSearchTimeoutMs === undefined
        ? {}
        : {
            pcSearchTimeoutMs: positiveInteger(
              config.pcSearchTimeoutMs,
              "PC-search timeout",
            ),
          }),
      ...(config.buildSearchTimeoutMs === undefined
        ? {}
        : {
            buildSearchTimeoutMs: positiveInteger(
              config.buildSearchTimeoutMs,
              "build-search timeout",
            ),
          }),
      ...(config.setupSearchTimeoutMs === undefined
        ? {}
        : {
            setupSearchTimeoutMs: positiveInteger(
              config.setupSearchTimeoutMs,
              "setup-search timeout",
            ),
          }),
      ...(config.forwardSearchTimeoutMs === undefined
        ? {}
        : {
            forwardSearchTimeoutMs: positiveInteger(
              config.forwardSearchTimeoutMs,
              "forward-search timeout",
            ),
          }),
      ...(config.structureSearchTimeoutMs === undefined
        ? {}
        : {
            structureSearchTimeoutMs: positiveInteger(
              config.structureSearchTimeoutMs,
              "structure-search timeout",
            ),
          }),
      ...(config.utilitySearchTimeoutMs === undefined
        ? {}
        : {
            utilitySearchTimeoutMs: positiveInteger(
              config.utilitySearchTimeoutMs,
              "utility-search timeout",
            ),
          }),
      ...(config.diagnosticTimeoutMs === undefined
        ? {}
        : {
            diagnosticTimeoutMs: positiveInteger(
              config.diagnosticTimeoutMs,
              "diagnostic timeout",
            ),
          }),
    };
    const maximumSearchTimeoutMs = Math.max(
      searchTimeoutMsForArguments(["pc"], this.timeoutPolicy),
      searchTimeoutMsForArguments(["build-probability"], this.timeoutPolicy),
      searchTimeoutMsForArguments(["setup", "joint"], this.timeoutPolicy),
      searchTimeoutMsForArguments(["damage"], this.timeoutPolicy),
      searchTimeoutMsForArguments(["spin-structure", "search"], this.timeoutPolicy),
      searchTimeoutMsForArguments(
        ["utility", "sequence"],
        this.timeoutPolicy,
      ),
    );
    this.totalTimeoutMs = positiveInteger(
      config.interactionDeadlineMs ?? maximumSearchTimeoutMs,
      "interaction deadline",
    );
    this.maxOutputBytes = positiveInteger(
      config.maxOutputBytes,
      "output limit",
    );
    this.maxArtifactBytes = positiveInteger(
      Math.max(
        config.maxGifBytes ?? config.maxArtifactBytes ?? config.maxOutputBytes,
        config.maxCtk3FileBytes ?? config.maxArtifactBytes ?? config.maxOutputBytes,
      ),
      "artifact limit",
    );
    const externalRunner = options.runner;
    const runner = externalRunner ?? new ClearraCommandRunner({
      executable: config.executable,
      processLogicalProcessors: config.processLogicalProcessors,
      expectedVcpus: config.expectedVcpus,
      searchWorkersPerSession: config.searchWorkersPerSession,
      useAllLogicalProcessors: config.useAllLogicalProcessors,
      ...this.timeoutPolicy,
      maxOutputBytes: config.maxOutputBytes,
      maxArtifactBytes: this.maxArtifactBytes,
      terminationGraceMs: config.terminationGraceMs,
    }, options.runnerOptions);
    // The runner constructed here owns and enforces the canonical result
    // boundary. A supplied runner has not crossed that boundary yet.
    this.#executeJob = externalRunner == null
      ? (job, executionOptions) => runner.execute(job, executionOptions)
      : (job, executionOptions) => runner.execute(job, executionOptions).then(assertDiscordCanonicalOnlyResult);
  }

  execute(arguments_, options = {}) {
    validateArguments(arguments_);
    assertDiscordNoTieArguments(arguments_);
    requireDiscordCapability(arguments_);
    const now = this.now();
    const timeoutClass = searchTimeoutClass(arguments_, options.timeoutClass);
    const commandTimeoutMs = searchTimeoutMsForArguments(
      arguments_,
      this.timeoutPolicy,
      timeoutClass,
    );
    const latestDeadlineUnixMs = now + Math.min(
      this.totalTimeoutMs,
      commandTimeoutMs,
    );
    const callerDeadlineUnixMs = options.deadlineUnixMs === undefined
      ? latestDeadlineUnixMs
      : absoluteDeadline(options.deadlineUnixMs);

    return this.#executeJob(
      {
        arguments: [...arguments_],
        timeoutClass,
        deadlineUnixMs: Math.min(callerDeadlineUnixMs, latestDeadlineUnixMs),
        maxOutputBytes: this.maxOutputBytes,
        maxArtifactBytes: this.maxArtifactBytes,
      },
      { signal: options.signal },
    );
  }
}

function validateArguments(arguments_) {
  if (!Array.isArray(arguments_) || arguments_.length === 0) {
    throw new Error("Clearrabot cannot execute an empty direct Clearra command.");
  }
  for (const argument of arguments_) {
    if (typeof argument !== "string" || argument.includes("\0")) {
      throw new Error("Clearrabot received an invalid direct Clearra argument.");
    }
  }
}

function positiveInteger(value, label) {
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < 1) {
    throw new Error(`Clearrabot received an invalid direct ${label}.`);
  }
  return parsed;
}

function absoluteDeadline(value) {
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < 1) {
    throw new Error("Clearrabot received an invalid interaction deadline.");
  }
  return parsed;
}
