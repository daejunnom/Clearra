import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildProbabilityCommandArguments, buildProbabilityRequestForDesktop,
  buildProbabilityValidationCodes, createDefaultBuildProbabilityRequest
} from '../src/lib/workspace/buildProbabilityModel.ts';
import { buildMandatorySource } from '../src/lib/workspace/mandatorySolutionSelection.ts';

const request = {
  ...createDefaultBuildProbabilityRequest(), height: 4, existingMask: 0n,
  targetMask: 0xfn, queue: 'I', holdEnabled: false, workers: 1
};

test('Build sends the field and queues for automatic reflection in the engine', () => {
  for (const [existingMask, targetMask, queue] of [[0n, 0xfn, 'I'], [0n, 0x78n, 'J'], [0x10n, 0xfn, 'P7']]) {
    const draft = { ...request, existingMask, targetMask, queue };
    assert.deepEqual(buildProbabilityValidationCodes(draft), []);
    const args = buildProbabilityCommandArguments(draft);
    assert.ok(!args.includes('--include-mirror'));
    assert.ok(!args.includes('--no-mirror'));
    assert.equal(args[args.indexOf(queue === 'P7' ? '--patterns' : '--queue') + 1], queue);
    assert.equal(args[args.indexOf('--target-mask') + 1], `0x${targetMask.toString(16).padStart(16, '0')}`);
    assert.ok(args.includes('--no-hold'));
    assert.deepEqual(buildProbabilityRequestForDesktop(draft, 'en').arguments, args);
  }
});

test('Build minimum retains the complete source identity and the selected mirrored drawing', () => {
  const selected = {
    ...request, resultMode: 'minimum-solutions',
    pinnedSolutionKeys: ['ctk1|initial=0000000000000000|placements=I:00000000000003c0'],
    pinnedSolutionDocument: 'ctk3_selected_drawing', pinnedSourceSetHash: 'cts1:0123456789abcdef'
  };
  assert.deepEqual(buildProbabilityValidationCodes(selected), []);
  assert.equal(buildMandatorySource(request), buildMandatorySource(selected));
  assert.notEqual(buildMandatorySource(selected), buildMandatorySource({ ...selected, targetMask: 0x78n }));
  const args = buildProbabilityCommandArguments(selected);
  assert.deepEqual(args.slice(0, 3), ['clearra', 'build', 'pinned-minimals']);
  assert.equal(args[args.indexOf('--required-document') + 1], selected.pinnedSolutionDocument);
  assert.equal(args[args.indexOf('--expected-source-set-hash') + 1], selected.pinnedSourceSetHash);
});

test('Build mandatory replay uses the same occupied height and source hash as all-solutions', () => {
  for (const [targetMask, height, prefix] of [[15n, 1, 'cts1'], [15n << 70n, 8, 'ctks1']]) {
    const selected = {
      ...request, height: 24, targetMask, resultMode: 'minimum-solutions',
      pinnedSolutionKeys: ['solution'], pinnedSolutionDocument: 'ctk3_selected_drawing',
      pinnedSourceSetHash: prefix + ':0123456789abcdef'
    };
    assert.deepEqual(buildProbabilityValidationCodes(selected), []);
    const args = buildProbabilityCommandArguments(selected);
    assert.equal(args[args.indexOf('--height') + 1], String(height));
    assert.equal(args[args.indexOf('--expected-source-set-hash') + 1], selected.pinnedSourceSetHash);
    assert.equal(BigInt(args[args.indexOf('--target-mask') + 1]), targetMask);
    assert.deepEqual(buildProbabilityRequestForDesktop(selected, 'en').arguments, args);
    assert.ok(buildProbabilityValidationCodes({ ...selected, pinnedSourceSetHash: 'ctks1:bad' })
      .includes('pinned_solution_document_invalid'));
  }
});
