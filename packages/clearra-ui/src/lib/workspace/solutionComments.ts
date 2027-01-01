import type {
  ClearraPcScoreFieldPayload,
  ClearraSolutionAverageScore,
  ClearraSolutionProbability,
  ClearraWasmSearchReport
} from '../wasm/wasmCommandClient';
import { formatFinesseInputCount, type BuildProbabilityFinesseView } from './buildProbabilityFinesse';
import { workspaceMessage, workspaceNumberFormats, workspaceProbability, type WorkspaceLanguage } from './workspaceI18n';

// Score fields and ordinary solutions have different public key names.
// Index them once, in the same pass that records the field order.
export function projectSolutionFields(
  report: Pick<ClearraWasmSearchReport, 'solution_probabilities' | 'solution_average_scores' | 'normalized_solution_keys'> | null,
  fields?: readonly ClearraPcScoreFieldPayload[],
  orderByProbability = false
) {
  const solutionProbabilityByKey: Record<string, ClearraSolutionProbability> = Object.create(null);
  const solutionAverageScoreByKey: Record<string, ClearraSolutionAverageScore | ClearraPcScoreFieldPayload> = Object.create(null);
  const probabilities = report?.solution_probabilities ?? [];
  for (const row of probabilities) solutionProbabilityByKey[row.solution_key] = row;
  const canonicalSolutionKeys: string[] = fields ? [] : report?.normalized_solution_keys ?? [];
  if (fields) {
    for (const field of fields) {
      canonicalSolutionKeys.push(field.normalized_field_key);
      solutionAverageScoreByKey[field.normalized_field_key] = field;
    }
  } else {
    for (const row of report?.solution_average_scores ?? []) solutionAverageScoreByKey[row.solution_key] = row;
  }
  // With no probability metadata every key ties. Preserve the original
  // array for identity, display and export, even for very large results.
  const solutionKeys = orderByProbability && probabilities.length > 0
    ? canonicalSolutionKeys.map((key) => {
        const value = Number(solutionProbabilityByKey[key]?.probability);
        return { key, probability: Number.isFinite(value) ? value : -Infinity };
      }).sort((left, right) => right.probability - left.probability).map(row => row.key)
    : canonicalSolutionKeys;
  return {
    canonicalSolutionKeys, solutionKeys, solutionProbabilityByKey, solutionAverageScoreByKey,
    hasMetadata: probabilities.length > 0 || (fields ?? report?.solution_average_scores ?? []).length > 0
  };
}

/** Format just the gallery's visible keys and the exporter's current page. */
export function solutionCommentReader(
  language: WorkspaceLanguage,
  projection: ReturnType<typeof projectSolutionFields>,
  finesse?: BuildProbabilityFinesseView | null
): ((key: string) => string | undefined) | undefined {
  const { solutionProbabilityByKey: probabilities, solutionAverageScoreByKey: scores } = projection;
  if (!projection.hasMetadata && !finesse) return undefined;
  const label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
  const scoreFormat = workspaceNumberFormats(language).decimal;
  return (key) => {
    const parts: string[] = [];
    const probability = probabilities[key];
    if (probability) {
      parts.push(`${label('solutionProbability')}: ${workspaceProbability(language, probability.probability)}`);
    }
    const score = scores[key];
    if (score) {
      const value = Number(score.average_score);
      const text = Number.isFinite(value) ? scoreFormat.format(value) : score.average_score;
      parts.push(`${label('solutionAverageScore')}: ${text}`);
    }
    for (const entry of finesse?.solutionByKey[key] ?? []) {
      const policy = label(entry.policy === 'oracle' ? 'finesseOraclePolicy' : 'finesseVisibleSevenPolicy');
      const materialized = entry.complete ? '' : ` (${label('finesseMaterialized')})`;
      parts.push(`${label('finesseSolutionAverageInputs')} (${policy}): ${formatFinesseInputCount(entry.average_inputs, language)}${materialized}`);
    }
    return parts.length ? parts.join(' | ') : undefined;
  };
}
