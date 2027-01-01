import assert from "node:assert/strict";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { decodeCtk3 } from "ctk3";

import { buildCtk3Result } from "../src/clearra/ctk3-result.mjs";

import {
  keyFromDecodedPage, normalizedSetHash, runTerminalSupplyCli,
  TERMINAL_SUPPLY_P0_EXPECTED_NORMALIZED_SET_HASH,
  TERMINAL_SUPPLY_P0_EXPECTED_UNIQUE_COUNT,
} from "../../../scripts/tools/terminal-supply-cli.mjs";

export * from "../../../scripts/tools/terminal-supply-cli.mjs";

function main() {
  const { values } = parseArgs({
    options: {
      clearra: { type: "string" },
    },
    strict: true,
  });
  assert.ok(values.clearra, "--clearra must name the built release-facing CLI");

  const response = runTerminalSupplyCli(values.clearra);
  const solutionKeys = response.contract.artifacts.solution_keys;

  const result = buildCtk3Result(response);
  assert.ok(result, "Discord CTK3 adapter must materialize the complete result");
  assert.equal(result.complete, true);
  assert.equal(result.pageCount, TERMINAL_SUPPLY_P0_EXPECTED_UNIQUE_COUNT);

  const decoded = decodeCtk3(result.source);
  const renderedKeys = decoded.pages.map(keyFromDecodedPage).sort();
  assert.deepEqual(renderedKeys, solutionKeys);
  assert.equal(
    normalizedSetHash(renderedKeys),
    TERMINAL_SUPPLY_P0_EXPECTED_NORMALIZED_SET_HASH,
  );

  console.log(
    "[discord-terminal-supply-product] passed" +
      ` | solutions=${renderedKeys.length}` +
      ` | hash=${TERMINAL_SUPPLY_P0_EXPECTED_NORMALIZED_SET_HASH}` +
      " | projection=projected-terminal-lookahead",
  );
}

if (resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  main();
}
