// Exercise the actual executable on both operating systems. For Discord,
// also run the installed CTK3 renderer on the Linux CLI's JSON.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const [executable, commit, target, ...extra] = process.argv.slice(2);
assert.ok(executable && ["cli", "discord"].includes(target) && extra.length === 0);
assert.match(commit, /^[0-9a-f]{40}$/u);
const validator = fileURLToPath(new URL("./validate-release-cli-smokes.mjs", import.meta.url));
const identity = {
  source_commit: commit,
  engine_build_id: commit,
  contract_schema_version: "clearra.search.contract.v2",
  supply_semantics_id: "clearra.supply.projected-terminal-lookahead.v1",
  artifact_schema_version: "clearra.solution-data.v1",
};
const cases = [
  ["solver", "pc --lines 2 --queue IJLOO --no-hold",
    {
      "summary": {}
    }],
  ["pc-tiling", "pc tiling --lines 2 --queue IIOOO --no-hold --backend cpu --workers 1",
    {
      "kind": "pc-tiling-family.v1",
      "command_kind": "pc-tiling-family.v1",
      "tiling_family_complete": true,
      "tiling_family_incomplete_reason": "none",
      "summary": {
        "coverage_probability": "not-calculated",
        "probability_calculated": false,
        "probability_complete": false,
        "supply_probability_complete": false,
        "resource_probability_complete": false
      },
      "resource_report": {
        "truncated": false,
        "truncation_reason": null,
        "probability_complete": false
      }
    }],
  ["failed-queue", "pc failed-queue --lines 2 --patterns P5 --backend cpu --count all",
    {
      "summary": {}
    }],
  ["build-probability", "build-probability --base-mask 0x0 --target-mask 0xf --height 4 --queue I --no-hold --backend cpu --workers 1",
    {
      "summary": {
        "actual_backend": "wasm-cpu-build-probability",
        "probability_calculated": true,
        "solution_found": true
      }
    }],
  ["pc-srs-x", "pc --lines 2 --queue IIOOO --no-hold --rule srs-x --backend cpu --workers 1",
    {
      "summary": {
        "rule_profile": "srs-x",
        "effective_kick_model": "srs-x",
        "solution_found": true
      }
    }],
  ["pc-path", "pc path --board-mask 0x3f0 --height 1 --pieces 1 --lines 1 --queue I",
    {
      "kind": "pc-path-family.v2",
      "command_kind": "pc-path-family.v2",
      "summary": {
        "capability_id": "pc.path",
        "canonical_selection": "smallest-canonical-candidate-id",
        "complete": true
      }
    }],
  ["pc-minimals", "pc minimals --board-mask 0x3f0 --height 1 --pieces 1 --lines 1 --queue I",
    {
      "kind": "pc-minimum-cover.v2",
      "command_kind": "pc-minimum-cover.v2",
      "summary": {
        "capability_id": "pc.minimals",
        "canonical_selection": "smallest-canonical-candidate-id",
        "alternative_index": "1",
        "member_page_number": "1"
      }
    }],
  ["pc-score", "pc score --board-mask 0x3f0 --height 1 --pieces 1 --lines 1 --queue I",
    {
      "kind": "pc-score-summary.v2",
      "command_kind": "pc-score-summary.v2",
      "summary": {
        "capability_id": "pc.score",
        "payload_kind": "pc-score-field-summary",
        "score_solution_field_contract": "pc-score-solution-field-average.v1",
        "score_solution_field_average_basis": "whole-materialized-pattern-universe-failed-pc-zero",
        "score_overall_basis": "all-materialized-patterns-failed-pc-zero",
        "score_summary_complete": true
      }
    }],
  ["pc-score-finder", "pc score-finder --board-mask 0x3f0 --height 1 --pieces 1 --lines 1 --queue I",
    {
      "kind": "pc-fixed-score-witness.v2",
      "command_kind": "pc-fixed-score-witness.v2",
      "summary": {
        "capability_id": "pc.score-finder",
        "score_pattern_canonical_selection": "smallest-canonical-candidate-id",
        "score_pattern_winner_complete": true
      }
    }],
  ["forward-ren", "--include-solution-data ren --board-mask 0x3f --height 4 --queue I --no-hold --workers 1",
    {
      "kind": "ren",
      "command_kind": "ren",
      "summary": {
        "complete": true,
        "maximum_ren": 0
      }
    }],
  ["pc-score-minimals", "pc score-minimals --board-mask 0x3f0 --height 1 --pieces 1 --lines 1 --queue I",
    {
      "kind": "pc-score-portfolio.v2",
      "summary": {
        "capability_id": "pc.score-minimals",
        "result_contract": "pc-score-portfolio.v2",
        "payload_kind": "coverage-portfolio",
        "alternative_index": "1",
        "member_page_number": "1",
        "page_handle_available": true,
        "score_minimals_score_equality": "score-only",
        "score_minimals_attack_role": "informational-only",
        "score_minimals_canonical_selection": "smallest-canonical-candidate-id"
      },
      "resource_report": {
        "probability_complete": true,
        "count_complete": true,
        "truncated": false,
        "truncation_reason": null,
        "count_truncated_reason": null,
        "renormalized": false
      }
    }],
  ["terminal-supply-p0", "--include-solution-data pc --board-mask 0x1c0701c07 --height 4 --lines 4 --queue STOILJZ --pieces 7 --count unique --backend cpu --workers 1",
    {
      "summary": {
        "actual_backend": "wasm-cpu",
        "unique_solution_count": 18,
        "normalized_unique_solution_count": 18,
        "solution_count_calculated": true,
        "solution_set_materialized": true,
        "solution_keys_materialized_count": 18,
        "solution_keys_complete": true,
        "count_complete": true,
        "supply_window_resolution": "projected-terminal-lookahead",
        "projects_unplaced_lookahead": true,
        "projects_standard_bag_lookahead": false,
        "source_sequence_length": 7,
        "total_possible_pattern_count": "1",
        "normalized_solution_set_hash": "cts1:8a7fc484d9b49994",
        "actual_normalized_solution_set_hash": "cts1:8a7fc484d9b49994"
      }
    }],
  ["forward-build-100", "--include-solution-data build-100 --board-mask 0 --queue O --hold --preserve-b2b --workers 1",
    {
      "kind": "damage",
      "summary": {
        "complete": true
      }
    }],
];

function invoke(command) {
  const result = spawnSync(executable, ["--format", "json", ...command.split(" ")], {
    encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: 120_000,
  });
  if (result.error) throw result.error;
  assert.equal(result.signal, null, command);
  return result;
}

function validate(input, ...options) {
  const check = spawnSync(process.execPath, [validator, ...options], { input, encoding: "utf8" });
  if (check.error) throw check.error;
  assert.equal(check.status, 0, check.stderr);
}

for (const [name, command, expected] of cases) {
  const result = invoke(command);
  assert.equal(result.status, 0, name + " " + result.stderr);
  const response = JSON.parse(result.stdout);
  assert.deepEqual(response.runtime_identity, identity, name);
  if (expected.kind) assert.equal(response.kind, expected.kind, name);
  if (expected.command_kind) assert.equal(response.contract.command.kind, expected.command_kind, name);
  if ("tiling_family_complete" in expected) {
    const family = response.contract.pc.tiling;
    assert.equal(family.family_complete, expected.tiling_family_complete, name);
    assert.equal(family.family_incomplete_reason, expected.tiling_family_incomplete_reason, name);
  }
  for (const group of ["summary", "resource_report"]) {
    for (const [key, value] of Object.entries(expected[group] ?? {})) {
      assert.deepEqual(response[group]?.[key], value, name + " " + group + "." + key);
    }
  }
  if (name === "terminal-supply-p0") {
    validate(result.stdout, "--validate-terminal-supply-json", "--expected-source-commit", commit);
  }
  if (name === "forward-build-100") {
    const guarantee = response.summary.guarantee;
    assert.equal(guarantee.kind, "build");
    assert.equal(guarantee.depth, "within");
    assert.equal(guarantee.total_patterns, 1);
    assert.ok(guarantee.covered_fields > 0);
    if (target === "discord") {
      const { buildCtk3Result } = await import("../../apps/clearra-discord-bot/src/clearra/ctk3-result.mjs");
      assert.equal(buildCtk3Result(response)?.pageCount, guarantee.covered_fields);
    }
  }
  if (target === "discord") {
    if (name === "pc-score-minimals") validate(result.stdout, "--validate-discord-score-minimals-json");
    if (["pc-path", "pc-minimals", "pc-score", "pc-score-finder", "forward-ren"].includes(name)) {
      validate(result.stdout, "--validate-discord-canonical-result-json", name);
    }
  }
  console.log("passed", name);
}

for (const retired of [
  "sfinder verify", "rules list", "pc-scenario --field 0 --visible-height 2 --queue IIOOO",
  "finesse score --initial-mask 0 --height 4 --placements O:spawn:4:0 --queue O --no-hold",
  "pc chance --lines 2 --queue IIOOO", "pc --score --lines 2 --queue IIOOO",
  "pc score-minimals --lines 2 --queue IIOOO --ties",
  "damage --board-mask 0 --queue O --guarantee build",
  "build-100 --board-mask 0 --patterns P6", "build-100 --board-mask 0 --height 4 --queue O",
]) {
  const result = invoke(retired);
  assert.ok(result.status > 0 && result.status < 100, retired);
  assert.match(result.stderr, /E_CLI_/u, retired);
}
