import { createHash, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";

import {
  assertDiscordNoTieArguments,
  requireDiscordCapability,
  canonicalClearraOperationalCommand,
  searchTimeoutClass,
  searchTimeoutMsForArguments,
} from "../clearra/command.mjs";
import { writeOperationalLog } from "../operational-log.mjs";
import {
  normalizeRuntimeIdentity,
  runtimeIdentityMatches,
} from "./runtime-identity.mjs";

const JOB_PROTOCOL = "clearra.job.v1";
const JOB_ID_PATTERN = /^[A-Za-z0-9._:-]{1,128}$/;
const JOB_RESPONSE_HEARTBEAT_MS = 15_000;

export class ClearraJobService {
  constructor(config, runner, options = {}) {
    this.config = config;
    this.runner = runner;
    this.now = options.now ?? Date.now;
    this.setInterval = options.setInterval ?? setInterval;
    this.clearInterval = options.clearInterval ?? clearInterval;
    this.logger = options.logger ?? console;
    this.operationalScope = options.operationalScope ?? null;
    this.runtimeIdentity = config.runtimeIdentity
      ? normalizeRuntimeIdentity(config.runtimeIdentity)
      : null;
    this.jobs = new Map();
    this.activeJobs = 0;
    this.server = createServer((request, response) => {
      void this.handle(request, response).catch((error) => {
        if (!response.headersSent) {
          const status = error instanceof RequestError ? error.status : 500;
          sendJson(response, status, {
            protocol: JOB_PROTOCOL,
            state: "failed",
            error: safeErrorMessage(error),
          });
        } else if (!response.writableEnded) {
          response.destroy(error instanceof Error ? error : undefined);
        }
      });
    });
  }

  listen() {
    return new Promise((resolve, reject) => {
      const onError = (error) => reject(error);
      this.server.once("error", onError);
      this.server.listen(this.config.port, this.config.host, () => {
        this.server.removeListener("error", onError);
        resolve(this.server.address());
      });
    });
  }

  async close() {
    for (const entry of this.jobs.values()) {
      if (entry.state === "running") entry.controller.abort();
    }
    await new Promise((resolve, reject) => {
      this.server.close((error) => (error ? reject(error) : resolve()));
    });
  }

  async handle(request, response) {
    this.pruneCompletedJobs();
    const url = new URL(request.url || "/", "http://localhost");
    if (
      request.method === "GET" &&
      (url.pathname === "/health" || url.pathname === "/healthz")
    ) {
      sendJson(response, 200, {
        status: "ok",
        activeJobs: this.activeJobs,
        workerLimit: this.config.searchWorkersPerSession,
        runtime: this.runtimeIdentity,
      });
      return;
    }
    if (!this.authorized(request)) {
      sendJson(response, 401, {
        protocol: JOB_PROTOCOL,
        state: "failed",
        error: "unauthorized",
      });
      return;
    }
    if (request.method === "POST" && url.pathname === "/jobs") {
      await this.handleCreate(request, response);
      return;
    }
    const jobId = jobIdFromPath(url.pathname);
    if (jobId && request.method === "GET") {
      this.handleRead(jobId, response);
      return;
    }
    if (jobId && request.method === "DELETE") {
      this.handleCancel(jobId, response);
      return;
    }
    sendJson(response, 404, {
      protocol: JOB_PROTOCOL,
      state: "failed",
      error: "not_found",
    });
  }

  async handleCreate(request, response) {
    const body = await readJsonBody(request, this.config.maxRequestBodyBytes);
    const job = validateJobRequest(body, this.config, this.now());
    const idempotencyKey = request.headers["idempotency-key"];
    if (idempotencyKey !== job.id) {
      sendJson(response, 400, this.jobEnvelope(job.id, "failed", {
        error: "idempotency-key must match the job ID",
      }));
      return;
    }
    const digest = jobDigest(job);
    const existing = this.jobs.get(job.id);
    if (existing) {
      if (existing.digest !== digest) {
        sendJson(response, 409, this.jobEnvelope(job.id, "failed", {
          error: "job ID already refers to a different request",
        }));
        return;
      }
      await this.sendTerminalJob(request, response, existing, false);
      return;
    }
    if (this.activeJobs >= this.config.maxConcurrentJobs) {
      sendJson(response, 429, this.jobEnvelope(job.id, "failed", {
        error: "job service is at its configured concurrency limit",
      }));
      return;
    }

    const controller = new AbortController();
    const entry = {
      digest,
      state: "running",
      createdAt: this.now(),
      completedAt: null,
      controller,
      promise: null,
      terminal: null,
    };
    this.jobs.set(job.id, entry);
    this.activeJobs += 1;
    entry.promise = this.runJob(job, entry);

    await this.sendTerminalJob(request, response, entry, true);
  }

  async sendTerminalJob(request, response, entry, ownsExecution) {
    if (entry.terminal) {
      sendJson(response, 200, entry.terminal);
      return;
    }
    let heartbeat = null;
    const clearHeartbeat = () => {
      if (heartbeat !== null) this.clearInterval(heartbeat);
      heartbeat = null;
    };
    const onDisconnect = () => {
      clearHeartbeat();
      if (ownsExecution && !response.writableEnded && entry.state === "running") {
        entry.controller.abort();
      }
    };
    request.once("aborted", onDisconnect);
    response.once("close", onDisconnect);
    try {
      // Keep one request attached to its execution owner. Waiting silently for
      // the final JSON trips Node fetch's independent 300 s headers/body idle
      // timeouts even when the job's absolute deadline still has time left.
      // JSON whitespace keeps the response alive without publishing a partial
      // result, moving the job between instances, or extending its deadline.
      response.writeHead(200, {
        "content-type": "application/json; charset=utf-8",
        "cache-control": "no-store, no-transform",
      });
      response.write("\n");
      heartbeat = this.setInterval(() => {
        if (response.writableEnded || response.destroyed) clearHeartbeat();
        else response.write("\n");
      }, JOB_RESPONSE_HEARTBEAT_MS);
      heartbeat.unref?.();
      const terminal = await entry.promise;
      if (!response.writableEnded && !response.destroyed) {
        response.end(JSON.stringify(terminal));
      }
    } finally {
      clearHeartbeat();
      request.removeListener("aborted", onDisconnect);
      response.removeListener("close", onDisconnect);
    }
  }

  async runJob(job, entry) {
    try {
      const result = await this.runner.execute(job, {
        signal: entry.controller.signal,
      });
      entry.state = result.exitCode === 0 && !result.signal ? "completed" : "failed";
      entry.failureCode = result.failureCode ?? (entry.state === "failed" ? "engine-exit" : null);
      entry.failureStage = result.failureStage;
      entry.exitCode = result.exitCode;
      entry.signal = result.signal;
      entry.stageDurationsMs = result.stageDurationsMs;
      entry.terminal = this.jobEnvelope(job.id, entry.state, {
        result,
        ...(entry.state === "failed" ? {
          error: "Clearra process did not complete successfully.",
          failureCode: entry.failureCode,
          failureStage: entry.failureStage,
        } : {}),
      });
    } catch (error) {
      entry.failureCode = error?.name === "DeadlineExceededError" ? "deadline"
        : error?.name === "AbortError" ? "cancelled"
        : error?.failureCode === "output-limit" ? "output-limit" : "result-validation";
      entry.stageDurationsMs = error?.stageDurationsMs;
      entry.failureStage = error?.failureStage;
      if (error?.name === "AbortError") {
        entry.state = "cancelled";
        entry.terminal = this.jobEnvelope(job.id, "cancelled", {
          failureCode: entry.failureCode, failureStage: entry.failureStage,
          stageDurationsMs: entry.stageDurationsMs,
        });
      } else {
        entry.state = "failed";
        entry.terminal = this.jobEnvelope(job.id, "failed", {
          error: safeErrorMessage(error),
          failureCode: entry.failureCode, failureStage: entry.failureStage,
          stageDurationsMs: entry.stageDurationsMs,
        });
      }
    } finally {
      entry.completedAt = this.now();
      this.activeJobs = Math.max(0, this.activeJobs - 1);
      if (this.operationalScope) {
        writeOperationalLog(this.logger, {
          scope: this.operationalScope,
          kind: "search",
          command: canonicalClearraOperationalCommand(job.arguments),
          timeoutClass: job.timeoutClass,
          timeoutMs: job.timeoutLimitMs,
          status:
            entry.state === "completed"
              ? "succeeded"
              : entry.state === "cancelled"
                ? "cancelled"
                : "failed",
          durationMs: entry.completedAt - entry.createdAt,
          failureCode: entry.failureCode,
          failureStage: entry.failureStage,
          exitCode: entry.exitCode,
          signal: entry.signal,
          stageDurationsMs: entry.stageDurationsMs,
        });
      }
    }
    return entry.terminal;
  }

  handleRead(jobId, response) {
    const entry = this.jobs.get(jobId);
    if (!entry) {
      sendJson(response, 404, this.jobEnvelope(jobId, "failed", {
        error: "job not found on this service instance",
      }));
      return;
    }
    if (entry.terminal) {
      sendJson(response, 200, entry.terminal);
      return;
    }
    sendJson(response, 200, this.jobEnvelope(jobId, entry.state));
  }

  handleCancel(jobId, response) {
    const entry = this.jobs.get(jobId);
    if (!entry) {
      response.writeHead(404).end();
      return;
    }
    if (entry.state !== "running") {
      response.writeHead(409).end();
      return;
    }
    entry.controller.abort();
    response.writeHead(204).end();
  }

  authorized(request) {
    if (this.config.allowUnauthenticated) return true;
    const authorization = request.headers.authorization || "";
    if (!authorization.startsWith("Bearer ")) return false;
    const provided = Buffer.from(authorization.slice(7));
    const expected = Buffer.from(this.config.authorizationToken || "");
    return provided.length === expected.length && timingSafeEqual(provided, expected);
  }

  pruneCompletedJobs() {
    const cutoff = this.now() - this.config.completedJobTtlMs;
    for (const [jobId, entry] of this.jobs) {
      if (entry.completedAt !== null && entry.completedAt < cutoff) {
        this.jobs.delete(jobId);
      }
    }
    if (this.jobs.size <= this.config.maxRetainedJobs) return;
    const completed = [...this.jobs.entries()]
      .filter(([, entry]) => entry.completedAt !== null)
      .sort((left, right) => left[1].completedAt - right[1].completedAt);
    while (this.jobs.size > this.config.maxRetainedJobs && completed.length > 0) {
      const [jobId] = completed.shift();
      this.jobs.delete(jobId);
    }
  }

  jobEnvelope(id, state, additional = {}) {
    return {
      protocol: JOB_PROTOCOL,
      id,
      state,
      runtime: this.runtimeIdentity,
      ...additional,
    };
  }
}

function validateJobRequest(value, config, now) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new RequestError(400, "job request must be a JSON object");
  }
  if (value.protocol !== JOB_PROTOCOL) {
    throw new RequestError(400, "unsupported job protocol");
  }
  if (value.kind !== "clearra.command") {
    throw new RequestError(400, "unsupported job kind");
  }
  if (
    config.runtimeIdentity &&
    !runtimeIdentityMatches(value.expectedRuntime, config.runtimeIdentity)
  ) {
    throw new RequestError(409, "job runtime identity does not match");
  }
  if (typeof value.id !== "string" || !JOB_ID_PATTERN.test(value.id)) {
    throw new RequestError(400, "invalid job ID");
  }
  if (!Array.isArray(value.arguments) || value.arguments.length === 0 || value.arguments.length > 256) {
    throw new RequestError(400, "invalid Clearra argument array");
  }
  let argumentBytes = 0;
  for (const argument of value.arguments) {
    if (typeof argument !== "string" || argument.includes("\0")) {
      throw new RequestError(400, "invalid Clearra argument");
    }
    argumentBytes += Buffer.byteLength(argument);
  }
  try {
    assertDiscordNoTieArguments(value.arguments);
  } catch {
    throw new RequestError(400, "alternative-result paging is unavailable");
  }
  try {
    requireDiscordCapability(value.arguments);
  } catch {
    throw new RequestError(400, "unregistered Discord command");
  }
  if (argumentBytes > 8192) {
    throw new RequestError(400, "Clearra arguments are too large");
  }
  let timeoutClass;
  try {
    timeoutClass = searchTimeoutClass(value.arguments, value.timeoutClass);
  } catch {
    throw new RequestError(400, "job timeout class does not match its Clearra arguments");
  }
  if (!Number.isSafeInteger(value.deadlineUnixMs) || value.deadlineUnixMs <= now) {
    throw new RequestError(400, "job deadline has expired or is invalid");
  }
  if (!Number.isSafeInteger(value.maxOutputBytes) || value.maxOutputBytes < 1) {
    throw new RequestError(400, "invalid job output limit");
  }
  if (!Number.isSafeInteger(value.maxArtifactBytes) || value.maxArtifactBytes < 1) {
    throw new RequestError(400, "invalid job artifact limit");
  }
  const timeoutLimitMs = Math.min(
    searchTimeoutMsForArguments(value.arguments, config, timeoutClass),
    value.deadlineUnixMs - now,
  );
  return {
    protocol: JOB_PROTOCOL,
    id: value.id,
    kind: value.kind,
    arguments: [...value.arguments],
    timeoutClass,
    timeoutLimitMs,
    deadlineUnixMs: value.deadlineUnixMs,
    maxOutputBytes: Math.min(value.maxOutputBytes, config.maxOutputBytes),
    maxArtifactBytes: Math.min(
      value.maxArtifactBytes,
      config.maxArtifactBytes ?? config.maxOutputBytes,
    ),
  };
}

async function readJsonBody(request, maxBytes) {
  const declaredLength = Number(request.headers["content-length"]);
  if (Number.isFinite(declaredLength) && declaredLength > maxBytes) {
    throw new RequestError(413, "request body is too large");
  }
  let received = 0;
  const chunks = [];
  for await (const chunk of request) {
    received += chunk.length;
    if (received > maxBytes) {
      throw new RequestError(413, "request body is too large");
    }
    chunks.push(chunk);
  }
  try {
    return JSON.parse(Buffer.concat(chunks).toString("utf8"));
  } catch {
    throw new RequestError(400, "request body is not valid JSON");
  }
}

function jobIdFromPath(pathname) {
  const match = /^\/jobs\/([^/]+)$/.exec(pathname);
  if (!match) return null;
  try {
    const jobId = decodeURIComponent(match[1]);
    return JOB_ID_PATTERN.test(jobId) ? jobId : null;
  } catch {
    return null;
  }
}

function jobDigest(job) {
  // A retry may have less time remaining, but it must still join the original
  // semantic command. The first accepted request continues to own its deadline.
  const {
    deadlineUnixMs: _deadlineUnixMs,
    timeoutLimitMs: _timeoutLimitMs,
    ...identity
  } = job;
  return createHash("sha256")
    .update(JSON.stringify(identity))
    .digest("hex");
}

function sendJson(response, status, value) {
  const body = Buffer.from(JSON.stringify(value));
  response.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "content-length": body.length,
    "cache-control": "no-store",
  });
  response.end(body);
}

function safeErrorMessage(error) {
  if (error instanceof RequestError) return error.message;
  if (error instanceof Error && error.message) return error.message.slice(0, 512);
  return "Clearra job service failed unexpectedly.";
}

class RequestError extends Error {
  constructor(status, message) {
    super(message);
    this.name = "RequestError";
    this.status = status;
  }
}
