import assert from "node:assert/strict";
import { CURRENT_PRODUCT_TAG } from "./current-product-release.mjs";
import test from "node:test";
import { existsSync, readFileSync } from "node:fs";
import { resolveApprovedReleaseSource } from "./approved-release-source.mjs";

const repository = "daejunnom/Clearra";
const source = "a".repeat(40), controller = "b".repeat(40), tagObject = "c".repeat(40);
function fixture({ attempt = 1, historical = false, release = null, tagCommit = null, mutateRun } = {}) {
  const calls = [];
  const context = { repository, ref: "refs/heads/main", controllerSource: historical ? controller : source,
    eventName: "workflow_dispatch", event: { repository: { full_name: repository },
      inputs: { accepted_run_id: "10", accepted_run_attempt: String(attempt) } } };
  const run = { id: 10, run_attempt: attempt, path: ".github/workflows/release-cli.yml",
    event: "workflow_dispatch", head_branch: "main", head_sha: source,
    status: "completed", conclusion: "success", repository: { full_name: repository },
    head_repository: { full_name: repository } };
  const dependencies = {
    verifyCanonical: async input => { calls.push({ verify: input }); return { id: "10", attempt: String(attempt) }; },
    apiGet: async path => {
      calls.push({ path });
      if (path === "/actions/runs/10/attempts/" + attempt) return mutateRun ? mutateRun({ ...run }) : run;
      if (path === "/git/ref/heads/main") return { object: { type: "commit", sha: context.controllerSource } };
      if (path === `/releases/tags/${CURRENT_PRODUCT_TAG}`) return release;
      if (path === `/git/ref/tags/${CURRENT_PRODUCT_TAG}`) return tagCommit === null ? null : {
        ref: `refs/tags/${CURRENT_PRODUCT_TAG}`, object: { type: "tag", sha: tagObject } };
      if (path === `/git/tags/${tagObject}`) return { sha: tagObject, tag: CURRENT_PRODUCT_TAG,
        object: { type: "commit", sha: tagCommit } };
      if (path === "/actions/runs/10/artifacts?per_page=100") return { total_count: 1, artifacts: [{
        id: 30, expired: false, digest: `sha256:${"d".repeat(64)}`,
        name: "canonical-acceptance-evidence-" + source + "-run-10-attempt-" + attempt }] };
      throw new Error(`unexpected read: ${path}`);
    },
  };
  return { context, dependencies, calls, run };
}

test("publication resolves exact completed acceptance and approved artifacts without dispatches", async () => {
  const f = fixture();
  const result = await resolveApprovedReleaseSource(f.context, f.dependencies);
  assert.equal(result.publish, "true");
  assert.equal(result.source_commit, source);
  assert.equal(result.accepted_run_id, "10");
  assert.equal(result.accepted_run_attempt, "1");
  assert.equal(result.tag_exists, "false");
  assert.deepEqual(f.calls.filter(call => call.verify).map(call => call.verify), [
    { repository, sourceCommit: source, expectedCount: 1, expectedRunId: "10", expectedRunAttempt: "1" },
  ]);
});

test("automatic routing is bound to the exact successful acceptance completion", async () => {
  const f = fixture();
  f.context.eventName = "workflow_run";
  f.context.event.action = "completed";
  f.context.event.workflow_run = f.run;
  assert.equal((await resolveApprovedReleaseSource(f.context, f.dependencies)).source_commit, source);
  for (const mutation of [{ conclusion: "failure" }, { head_sha: controller },
    { path: ".github/workflows/discord-deploy.yml" }, { head_repository: { full_name: "fork/Clearra" } }]) {
    await assert.rejects(resolveApprovedReleaseSource({ ...f.context, event: { ...f.context.event,
      workflow_run: { ...f.run, ...mutation } } }, f.dependencies), /requires successful|run identity/u);
  }
});

test("failed, pending, foreign and non-main acceptance runs cannot qualify publication", async () => {
  for (const mutation of [{ status: "in_progress", conclusion: null }, { conclusion: "failure" },
    { run_attempt: 2 }, { head_branch: "other" }, { event: "pull_request" },
    { repository: { full_name: "fork/Clearra" } }, { head_sha: "HEAD" }]) {
    const f = fixture({ mutateRun: run => ({ ...run, ...mutation }) });
    await assert.rejects(resolveApprovedReleaseSource(f.context, f.dependencies), /run identity/u);
    assert.equal(f.calls.filter(call => call.verify).length, 0);
  }
});

test("historical source is permitted only for read-only matching immutable evidence repair", async () => {
  const f = fixture({ historical: true, tagCommit: source, release: { immutable: true } });
  const result = await resolveApprovedReleaseSource(f.context, f.dependencies);
  assert.equal(result.status, "immutable-evidence-repair");
  assert.equal(result.source_commit, source);
  assert.equal(result.controller_source_commit, controller);
  for (const setup of [{ historical: true }, { historical: true, tagCommit: source,
    release: { immutable: false, draft: true } }]) {
    const g = fixture(setup);
    await assert.rejects(resolveApprovedReleaseSource(g.context, g.dependencies), /read-only immutable/u);
  }
});

test("another source's published immutable version is preserved with no false publication receipt", async () => {
  const f = fixture({ tagCommit: controller, release: { immutable: true, tag_name: CURRENT_PRODUCT_TAG,
    target_commitish: controller, draft: false, prerelease: false } });
  const result = await resolveApprovedReleaseSource(f.context, f.dependencies);
  assert.equal(result.publish, "false");
  assert.equal(result.published_source_commit, controller);
  assert.equal(result.source_commit, source);
  assert.equal(result.status, "immutable-version-already-published");
  assert.equal(f.calls.filter(call => call.verify).length, 0);
});

test("missing or ambiguous acceptance artifacts cannot qualify publication", async () => {
  for (const catalog of [{ total_count: 0, artifacts: [] }, { total_count: 101, artifacts: [] },
    { total_count: 1, artifacts: [{ id: 30, expired: true }] }]) {
    const f = fixture(), api = f.dependencies.apiGet;
    f.dependencies.apiGet = path => path.endsWith("/artifacts?per_page=100") ? catalog : api(path);
    await assert.rejects(resolveApprovedReleaseSource(f.context, f.dependencies), /artifact catalog|acceptance evidence artifact/u);
  }
});

test("a successful rerun must bind its own exact attempt and evidence", async () => {
  const f = fixture({ attempt: 2 });
  const result = await resolveApprovedReleaseSource(f.context, f.dependencies);
  assert.equal(result.accepted_run_attempt, "2");
  assert.deepEqual(f.calls.filter(call => call.verify).map(call => call.verify.expectedRunAttempt), ["2"]);
});

test("rejects a different successful acceptance attempt", async () => {
  const f = fixture();
  f.dependencies.verifyCanonical = async () => ({ id: "10", attempt: "2" });
  await assert.rejects(resolveApprovedReleaseSource(f.context, f.dependencies), /selected run and attempt/u);
});

test("the canonical product gate owns publication and archived service workflows stay inactive", () => {
  const workflow = filename => new URL("../../.github/workflows/" + filename + ".yml", import.meta.url);
  const publication = readFileSync(workflow("publish-approved-release"), "utf8");
  for (const name of ["discord-deploy", "discord-deploy-recovery", "discord-recovery-pr-checks",
    "cloud-cli-diagnostic"]) assert.equal(existsSync(workflow(name)), false);
  for (const name of ["release-cli", "queue-pages-publication", "publish-approved-release",
    "candidate-preflight", "fast-fix-qualification"]) {
    assert.doesNotMatch(readFileSync(workflow(name), "utf8"), /discord|oracle[-_ ](deploy|runtime|ssh)/iu);
  }
  assert.match(publication, /workflows: \["Publish Product Release"\]/u);
  assert.ok(publication.includes("!startsWith(github.event.workflow_run.head_commit.message, '[full preflight] [pages only]')"));
  assert.match(publication, /canonical-acceptance-evidence\.mjs verify[\s\S]+git tag --annotate[\s\S]+verify-remote-annotated-tag\.mjs[\s\S]+git cat-file tag[\s\S]+gh release create[\s\S]+release-publication-evidence\.mjs capture/u);
  assert.doesNotMatch(publication, /git push .*--force|git tag .*--force|gh workflow run/u);
});
