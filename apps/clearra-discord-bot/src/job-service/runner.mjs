import {
  execFile as nodeExecFile,
  spawn as nodeSpawn,
} from "node:child_process";
import { createHash } from "node:crypto";
import {
  lstat,
  mkdtemp,
  readFile,
  realpath,
  rmdir,
  unlink,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";

import {
  assertDiscordCanonicalOnlyResult,
  prepareClearraArguments,
  projectDiscordCanonicalResultPayload,
  searchTimeoutMsForArguments,
} from "../clearra/command.mjs";
import { productBuildIdentityMatchesRuntime } from "./runtime-identity.mjs";
import {
  cleanupSolutionArtifactPlan, createSolutionArtifactPlan,
  readSolutionArtifact, usesNativeSolutionArtifact,
} from "../clearra/solution-artifact.mjs";

export class ClearraCommandRunner {
  constructor(config, options = {}) {
    this.config = config;
    this.spawn = options.spawn ?? nodeSpawn;
    this.execFile = options.execFile ?? nodeExecFile;
    this.now = options.now ?? Date.now;
    this.setTimeout = options.setTimeout ?? setTimeout;
    this.clearTimeout = options.clearTimeout ?? clearTimeout;
    this.readOomKillCount = options.readOomKillCount ?? readCgroupOomKillCount;
  }

  async verifyCapabilities() {
    for (const probe of FINESSE_CAPABILITY_PROBES) {
      const output = await executeCapabilityProbe(
        this.execFile,
        this.config,
        probe.arguments,
      );
      let payload;
      try {
        payload = JSON.parse(output);
      } catch {
        throw capabilityError();
      }
      if (
        payload?.finesse_report?.mode !== probe.mode ||
        payload?.finesse_report?.metric !== "inputs"
      ) {
        throw capabilityError();
      }
      if (
        this.config.runtimeIdentity &&
        !productBuildIdentityMatchesRuntime(
          payload?.runtime_identity,
          this.config.runtimeIdentity,
        )
      ) {
        throw executableIdentityError();
      }
    }
  }

  async execute(job, options = {}) {
    const startedAt = this.now();
    const deadlineRemainingMs = job.deadlineUnixMs - startedAt;
    if (deadlineRemainingMs <= 0) {
      return Promise.reject(deadlineError());
    }
    const timeoutMs = Math.min(
      searchTimeoutMsForArguments(
        job.arguments,
        this.config,
        job.timeoutClass,
      ),
      deadlineRemainingMs,
    );
    const deadlineUnixMs = startedAt + timeoutMs;
    const stageDurationsMs = {};
    let stage = "prepare";
    let stageStartedAt = startedAt;
    const nextStage = (next) => {
      const at = this.now();
      stageDurationsMs[stage] = (stageDurationsMs[stage] ?? 0) + Math.max(0, at - stageStartedAt);
      stage = next;
      stageStartedAt = at;
    };
    const assertWithinDeadline = () => {
      if (options.signal?.aborted) throw abortError("Clearra job was cancelled.");
      if (this.now() >= deadlineUnixMs) throw deadlineError();
    };
    const maxOutputBytes = Math.min(
      this.config.maxOutputBytes,
      job.maxOutputBytes,
    );
    const maxArtifactBytes = Math.min(
      this.config.maxArtifactBytes ?? this.config.maxOutputBytes,
      job.maxArtifactBytes ?? job.maxOutputBytes,
    );
    const nativeSolutionArtifact = this.config.maxArtifactBytes !== undefined &&
      job.maxArtifactBytes !== undefined && usesNativeSolutionArtifact(job.arguments);
    const preparedArguments = prepareClearraArguments(job.arguments, {
      workers: this.config.searchWorkersPerSession,
      useAllLogicalProcessors: this.config.useAllLogicalProcessors,
      // The job configuration already partitions the declared platform CPU
      // capacity. A lower startup probe must not become a second authority and
      // reject that allocation before the native affinity check can run.
      logicalProcessors: this.config.expectedVcpus ?? this.config.processLogicalProcessors,
      outputFormat: "json",
      includeSolutionData: !nativeSolutionArtifact,
    });
    const artifactPlan = await createRenderArtifactPlan(
      preparedArguments,
      maxArtifactBytes,
    );
    const solutionPlan = nativeSolutionArtifact
      ? await createSolutionArtifactPlan(preparedArguments, maxArtifactBytes) : null;
    const arguments_ = artifactPlan
      ? [...preparedArguments, "--output", artifactPlan.outputPath]
      : solutionPlan ? [...preparedArguments, "--solution-output", solutionPlan.outputPath,
        "--solution-artifact-format", "ctk3"] : preparedArguments;
    const readOomEvidence = async () => {
      try {
        return await this.readOomKillCount();
      } catch {
        return null;
      }
    };
    const oomKillCountBefore = await readOomEvidence();

    try {
      assertWithinDeadline();
      return await new Promise((resolveJob, rejectJob) => {
      let child;
      try {
        const childEnvironment = expectedVcpuEnvironment(this.config.expectedVcpus)
          ?? { ...process.env };
        childEnvironment.CLEARRA_SKIP_CANDIDATE_DIGEST = "1";
        child = this.spawn(this.config.executable, arguments_, {
          shell: false,
          windowsHide: true,
          stdio: ["ignore", "pipe", "pipe"],
          env: childEnvironment,
        });
        nextStage("execute");
      } catch (error) {
        rejectJob(clearraStartError(error));
        return;
      }
      const stdout = [];
      const stderr = [];
      let outputBytes = 0;
      let settled = false;
      let pendingFailure = null;
      let forceKillTimer = null;
      let timeout = null;

      const terminate = () => {
        if (child.exitCode !== null || child.signalCode !== null) return;
        try {
          child.kill("SIGTERM");
        } catch {
          // A concurrent process exit is confirmed by the close event below.
        }
        forceKillTimer = this.setTimeout(() => {
          if (child.exitCode === null && child.signalCode === null) {
            try {
              child.kill("SIGKILL");
            } catch {
              // Keep the slot owned until close confirms process termination.
            }
          }
        }, this.config.terminationGraceMs);
        forceKillTimer.unref?.();
      };
      const finish = (callback) => {
        if (settled) return;
        settled = true;
        if (timeout) this.clearTimeout(timeout);
        if (forceKillTimer) this.clearTimeout(forceKillTimer);
        options.signal?.removeEventListener("abort", abort);
        // The process can close before async diagnostics or artifact checks
        // finish. A cancellation or deadline accepted in that window still
        // owns the terminal outcome and must not publish the late result.
        if (pendingFailure) rejectJob(pendingFailure);
        else {
          try { assertWithinDeadline(); callback(); }
          catch (error) { rejectJob(error); }
        }
      };
      const fail = (error) => {
        if (settled || pendingFailure) return;
        pendingFailure = error;
        if (timeout) this.clearTimeout(timeout);
        options.signal?.removeEventListener("abort", abort);
        terminate();
      };
      const append = (chunks, chunk) => {
        if (settled || pendingFailure) return;
        const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        if (outputBytes + bytes.length > maxOutputBytes) {
          const error = new Error("Clearra produced more output than the job allows.");
          error.failureCode = "output-limit";
          fail(error);
          return;
        }
        outputBytes += bytes.length;
        chunks.push(bytes);
      };
      const abort = () => fail(abortError("Clearra job was cancelled."));
      timeout = this.setTimeout(() => fail(deadlineError()), Math.max(1, deadlineUnixMs - this.now()));
      timeout.unref?.();

      options.signal?.addEventListener("abort", abort, { once: true });
      child.stdout?.on("data", (chunk) => {
        append(stdout, chunk);
      });
      child.stderr?.on("data", (chunk) => {
        append(stderr, chunk);
      });
      child.on("error", (error) => {
        fail(clearraStartError(error));
      });
      child.on("close", (code, signal) => {
        if (pendingFailure) {
          finish(() => rejectJob(pendingFailure));
          return;
        }
        const stdoutText = takeOutputText(stdout);
        const stderrText = takeOutputText(stderr);
        nextStage("artifact");
        void (async () => {
          const oomKillCountAfter = signal === "SIGKILL"
            ? await readOomEvidence()
            : oomKillCountBefore;
          assertWithinDeadline();
          const confirmedOom = signal === "SIGKILL" &&
            Number.isSafeInteger(oomKillCountBefore) &&
            Number.isSafeInteger(oomKillCountAfter) &&
            oomKillCountAfter > oomKillCountBefore;
          const renderDocument = code === 0 && !signal && artifactPlan
            ? parseRenderStdout(stdoutText)
            : null;
          const artifact = renderDocument
            ? await readRenderArtifact(artifactPlan, renderDocument.payload)
            : null;
          const solutionDocument = code === 0 && !signal && solutionPlan
            ? JSON.parse(stdoutText) : null;
          const solutionArtifact = solutionDocument
            ? await readSolutionArtifact(solutionPlan, solutionDocument) : null;
          assertWithinDeadline();
          if (solutionDocument) delete solutionDocument.solution_artifact;
          const result = {
            exitCode: code ?? -1,
            signal: signal ?? null,
            terminationReason: confirmedOom
              ? "oom"
              : signal ? "forced-signal" : "exit",
            failureCode: confirmedOom ? "engine-oom"
              : signal ? "engine-signal" : code !== 0 ? "engine-exit" : null,
            ...(signal || code !== 0 ? { failureStage: "execute" } : {}),
            oomKillCountBefore,
            oomKillCountAfter,
            stdout: renderDocument ? encodeRenderStdout(renderDocument)
              : solutionDocument ? JSON.stringify(solutionDocument) : stdoutText,
            stderr: stderrText,
            ...(artifact || solutionArtifact ? { artifact: artifact ?? solutionArtifact } : {}),
          };
          nextStage("projection");
          // Render stdout is already parsed, sanitized and checked. Other
          // commands keep their existing string-in/string-out policy path.
          const projected = code === 0 && !signal && !renderDocument
            ? assertDiscordCanonicalOnlyResult(result) : result;
          assertWithinDeadline();
          nextStage(stage);
          finish(() => resolveJob({ ...projected, stageDurationsMs: { ...stageDurationsMs } }));
        })().catch((error) => {
          finish(() => rejectJob(error));
        });
      });
      if (options.signal?.aborted) abort();
      });
    } catch (error) {
      const failureStage = stage;
      nextStage("failed");
      if (error && typeof error === "object") {
        error.stageDurationsMs = { ...stageDurationsMs };
        error.failureStage = failureStage;
      }
      throw error;
    } finally {
      await cleanupRenderArtifactPlan(artifactPlan);
      await cleanupSolutionArtifactPlan(solutionPlan);
    }
  }
}

function takeOutputText(chunks) {
  if (chunks.length === 0) return "";
  const bytes = chunks.length === 1 ? chunks[0] : Buffer.concat(chunks);
  chunks.length = 0;
  return bytes.toString("utf8").trim();
}

async function readCgroupOomKillCount() {
  if (process.platform !== "linux") return null;
  try {
    const membership = await readFile("/proc/self/cgroup", "utf8");
    const unified = membership.split(/\r?\n/u).find((line) => line.startsWith("0::"));
    if (!unified) return null;
    const relative = unified.slice(3).replace(/^\/+|\/+$/gu, "");
    const eventsPath = join("/sys/fs/cgroup", relative, "memory.events");
    const events = await readFile(eventsPath, "utf8");
    const value = /^oom_kill\s+(\d+)$/mu.exec(events)?.[1];
    const parsed = value === undefined ? null : Number.parseInt(value, 10);
    return Number.isSafeInteger(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

const RENDER_ARTIFACT_CONTRACT = "clearra.discord-render-artifact.v1";
const RENDER_TEMP_PREFIX = "clearra-discord-render-";
const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

async function createRenderArtifactPlan(arguments_, maximumBytes) {
  if (arguments_?.[0] !== "utility" || arguments_?.[1] !== "render") return null;
  if (!Number.isSafeInteger(maximumBytes) || maximumBytes < 1) {
    throw new Error("The Discord render artifact limit is invalid.");
  }
  const format = uniqueArgumentValue(arguments_, "--artifact-format");
  if (!new Set(["png", "gif"]).has(format)) return null;
  const directory = await mkdtemp(join(tmpdir(), RENDER_TEMP_PREFIX));
  const canonicalDirectory = await realpath(directory);
  if (resolve(directory) !== resolve(canonicalDirectory)) {
    await rmdir(directory).catch(() => {});
    throw new Error("The Discord render temporary directory is not canonical.");
  }
  return Object.freeze({
    directory,
    canonicalDirectory,
    outputPath: join(directory, `artifact.${format}`),
    format,
    mediaType: format === "png" ? "image/png" : "image/gif",
    maximumBytes,
  });
}

async function readRenderArtifact(plan, payload) {
  const metadata = await lstat(plan.outputPath).catch(() => null);
  if (
    !metadata ||
    !metadata.isFile() ||
    metadata.isSymbolicLink() ||
    !Number.isSafeInteger(metadata.size) ||
    metadata.size < 1 ||
    metadata.size > plan.maximumBytes
  ) {
    throw new Error("Clearra did not produce one bounded regular render artifact.");
  }
  const bytes = await readFile(plan.outputPath);
  if (bytes.byteLength !== metadata.size || !validRenderSignature(bytes, plan.format)) {
    throw new Error("Clearra produced a render artifact with an invalid binary signature.");
  }
  const digest = createHash("sha256").update(bytes).digest("hex");
  if (
    payload.artifact_format !== plan.format ||
    payload.media_type !== plan.mediaType ||
    payload.byte_length !== bytes.byteLength ||
    payload.sha256 !== digest ||
    payload.render_exact !== true ||
    !Number.isSafeInteger(payload.product_max_bytes) ||
    !Number.isSafeInteger(payload.transport_max_bytes) ||
    bytes.byteLength > payload.product_max_bytes ||
    bytes.byteLength > payload.transport_max_bytes ||
    !safeRenderFilename(payload.filename, plan.format)
  ) {
    throw new Error("Clearra render metadata does not identify the produced artifact.");
  }
  return Object.freeze({
    contract: RENDER_ARTIFACT_CONTRACT,
    artifactFormat: plan.format,
    mediaType: plan.mediaType,
    filename: payload.filename,
    byteLength: bytes.byteLength,
    sha256: digest,
    bytesBase64: bytes.toString("base64"),
    renderExact: true,
  });
}

function parseRenderStdout(stdout) {
  let document;
  try {
    document = JSON.parse(stdout);
  } catch {
    throw new Error("Clearra render stdout omitted its typed JSON metadata.");
  }
  if (
    !document ||
    typeof document !== "object" ||
    Array.isArray(document) ||
    document.kind !== "render-artifact.v1" ||
    document.contract_id !== "render-artifact.v1" ||
    document.result_kind !== "render" ||
    document.payload_kind !== "render-artifact" ||
    !document.payload ||
    typeof document.payload !== "object" ||
    Array.isArray(document.payload) ||
    !Array.isArray(document.generated_files) ||
    document.generated_files.length !== 1 ||
    document.generated_files[0]?.target_owned !== true
  ) {
    throw new Error("Clearra render stdout has an invalid typed artifact contract.");
  }
  return document;
}

function encodeRenderStdout(document) {
  const { generated_files: _ownedFiles, ...sanitized } = document;
  const projection = projectDiscordCanonicalResultPayload(sanitized);
  return JSON.stringify(projection ?? sanitized);
}

function validRenderSignature(bytes, format) {
  if (format === "png") {
    return bytes.byteLength >= PNG_SIGNATURE.byteLength &&
      bytes.subarray(0, PNG_SIGNATURE.byteLength).equals(PNG_SIGNATURE);
  }
  return bytes.byteLength >= 6 &&
    ["GIF87a", "GIF89a"].includes(bytes.subarray(0, 6).toString("ascii"));
}

function safeRenderFilename(value, format) {
  return typeof value === "string" &&
    value.length <= 128 &&
    /^[a-z0-9][a-z0-9._-]*$/i.test(value) &&
    value.toLowerCase().endsWith(`.${format}`) &&
    basename(value) === value;
}

function uniqueArgumentValue(arguments_, option) {
  let found = null;
  for (let index = 0; index < arguments_.length; index += 1) {
    if (arguments_[index] !== option) continue;
    if (found !== null) return null;
    found = arguments_[index + 1] ?? null;
    index += 1;
  }
  return found;
}

async function cleanupRenderArtifactPlan(plan) {
  if (!plan) return;
  try {
    const directoryMetadata = await lstat(plan.directory);
    if (!directoryMetadata.isDirectory() || directoryMetadata.isSymbolicLink()) return;
    const canonical = await realpath(plan.directory);
    if (
      resolve(canonical) !== resolve(plan.canonicalDirectory) ||
      dirname(plan.outputPath) !== plan.directory ||
      !basename(plan.directory).startsWith(RENDER_TEMP_PREFIX)
    ) return;
    await unlink(plan.outputPath).catch((error) => {
      if (error?.code !== "ENOENT") throw error;
    });
    await rmdir(plan.directory);
  } catch (error) {
    if (error?.code !== "ENOENT") {
      throw new Error("The Discord render temporary artifact could not be cleaned up.");
    }
  }
}

const FINESSE_CAPABILITY_PROBES = Object.freeze([
  Object.freeze({
    mode: "search",
    arguments: Object.freeze([
      "finesse", "search",
      "--base-mask", "0",
      "--target-mask", "0xf",
      "--height", "1",
      "--queue", "I",
      "--no-hold",
      "--pattern-knowledge", "oracle",
      "--rule", "srs-plus",
      "--workers", "1",
      "--format", "json",
    ]),
  }),
  Object.freeze({
    mode: "score",
    arguments: Object.freeze([
      "finesse", "score",
      "--initial-mask", "0",
      "--height", "4",
      "--placements", "O:spawn:4:0",
      "--queue", "O",
      "--no-hold",
      "--pattern-knowledge", "both",
      "--rule", "srs-plus",
      "--workers", "1",
      "--format", "json",
    ]),
  }),
]);

function executeCapabilityProbe(execFile, config, arguments_) {
  const timeout = Math.max(
    1,
    Math.min(Number(config.searchTimeoutMs) || 30_000, 30_000),
  );
  const childEnvironment = expectedVcpuEnvironment(config.expectedVcpus);
  return new Promise((resolve, reject) => {
    execFile(
      config.executable,
      arguments_,
      {
        shell: false,
        windowsHide: true,
        timeout,
        maxBuffer: 256 * 1024,
        encoding: "utf8",
        ...(childEnvironment ? { env: childEnvironment } : {}),
      },
      (error, stdout) => {
        if (error || typeof stdout !== "string") {
          reject(capabilityError());
          return;
        }
        resolve(stdout.trim());
      },
    );
  });
}

function capabilityError() {
  return new Error("Clearra engine capability check failed.");
}

function executableIdentityError() {
  return new Error(
    "Clearra executable identity does not match the configured job runtime identity.",
  );
}

function expectedVcpuEnvironment(value) {
  const expected = Number(value);
  if (!Number.isSafeInteger(expected) || expected < 1) return null;
  return {
    ...process.env,
    CLEARRA_EXPECTED_VCPUS: String(expected),
  };
}

function clearraStartError(error) {
  const detail = error instanceof Error ? error.message : String(error);
  return new Error(`Clearra could not start: ${detail}`);
}

function abortError(message) {
  const error = new Error(message);
  error.name = "AbortError";
  return error;
}

function deadlineError() {
  const error = new Error("Clearra job exceeded its execution deadline.");
  error.name = "DeadlineExceededError";
  return error;
}
