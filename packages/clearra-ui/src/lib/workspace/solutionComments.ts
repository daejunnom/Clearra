import { formatFinesseInputCount, type BuildProbabilityFinesseView } from './buildProbabilityFinesse';
import { workspaceMessage, workspaceProbability, type WorkspaceLanguage } from './workspaceI18n';

/** Use the same localized field metadata in the gallery and exported documents. */
export function buildSolutionComments(
  keys: readonly string[],
  language: WorkspaceLanguage,
  probabilities: Readonly<Record<string, { probability: string }>>,
  scores: Readonly<Record<string, { average_score: string }>>,
  finesse?: BuildProbabilityFinesseView | null
): Record<string, string> {
  const label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
  const scoreFormat = new Intl.NumberFormat(language, { maximumFractionDigits: 4 });
  const comments: Record<string, string> = {};
  for (const key of keys) {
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
    if (parts.length) comments[key] = parts.join(' | ');
  }
  return comments;
}
