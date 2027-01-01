// Same-host A/B evidence only. Run after receiving the terminal message.
// Never send a large list of paths or fields through the 16 MiB collector.
function requireValid(condition, message) {
  if (!condition) throw new Error('benchmark evidence: ' + message);
}

function complete(value) {
  return value === true || value === 'true';
}

function required(value) {
  requireValid(value != null && value !== '', 'missing result field');
  return value;
}

function population(size, rows) {
  requireValid(Array.isArray(rows) && Number(required(size)) === rows.length, 'row count');
  return rows;
}

export function evidence(kind, output, web) {
  if (web) {
    requireValid(output.event === 'final_response' && output.response?.status === 'success',
      'unsuccessful worker');
  }
  const r = (web ? output.search_report : output.summary) ?? {};
  const p = web ? output.response.product_result_payload?.content?.payload : r;
  requireValid(!complete(r.resource_truncated) && !complete(r.result_truncated) &&
    !complete(r.supply_expansion_truncated), 'truncated');
  switch (kind) {
    case 'forward': {
      const rows = web ? r.forward_outcomes : output.contract?.artifacts?.forward?.outcomes;
      requireValid(Array.isArray(rows) && (web || complete(r.complete)), 'forward outcomes');
      return [[kind, r.maximum_damage, r.maximum_ren, rows.length], rows];
    }
    case 'coverage': {
      requireValid(complete(r.count_complete) && complete(r.probability_complete), 'coverage');
      const extra = web ? Object.fromEntries(r.summary_fields ?? []) : r;
      for (const field of ['b2b_preservation_count_complete', 'b2b_preservation_probability_complete']) {
        if (extra[field] != null) requireValid(complete(extra[field]), field);
      }
      requireValid(Array.isArray(r.solution_probabilities ?? []), 'probabilities');
      return [[kind, required(r.normalized_unique_solution_count ?? r.unique_solution_count), required(r.normalized_solution_set_hash),
        required(r.covered_pattern_count), required(r.coverage_probability),
        r.total_possible_pattern_count, r.packing_candidate_set_digest,
        extra.b2b_preservation_pattern_universe_count, extra.b2b_preservation_probability,
        extra.b2b_preservation_witness_candidate_key, extra.b2b_preservation_witness_pattern_index], r.solution_probabilities ?? []];
    }
    case 'score': {
      requireValid(complete(web ? p?.complete : p?.score_summary_complete), 'score');
      return [[kind, required(p.materialized_pattern_count),
        required(web ? p.overall_score : p.score_overall_score),
        required(web ? p.scored_pattern_count : p.score_success_pattern_count)],
        population(web ? p.solution_field_count : p.score_solution_field_count,
          web ? p.fields : p.score_solution_fields)];
    }
    case 'minimum':
      requireValid(Array.isArray(p?.members), 'missing portfolio');
      return [[kind, required(p.optimal_cardinality), required(p.alternative_index),
        required(p.member_page_number), required(p.total_member_pages)], p.members];
    case 'setup':
      if (web && r.setup_report?.hold_conditions) {
        const conditions = r.setup_report.hold_conditions;
        requireValid(complete(r.setup_report.complete) && Array.isArray(conditions), 'setup conditions');
        for (const c of conditions) {
          requireValid(!c.result_truncated && c.complete, 'partial setup');
          population(c.candidate_count, c.candidates);
        }
        return [[kind, conditions.length], conditions];
      }
      return [[kind, required(p?.ordering), p.resolved_length_preference],
        population(p.candidate_count, p.candidates)];
    case 'structure': {
      const data = web ? r.spin_structure_report ?? p : p;
      const rows = data?.candidates ?? (Array.isArray(data?.regular) && Array.isArray(data?.mini)
        ? [...data.regular, ...data.mini] : null);
      requireValid(complete(data?.complete), 'partial spin structure');
      const regular = Number(required(data.regular_count ?? data.regular?.length));
      const mini = Number(required(data.mini_count ?? data.mini?.length));
      requireValid(regular + mini === rows?.length, 'structure count');
      return [[kind, regular, mini], rows];
    }
    case 'recovery': {
      requireValid(complete(p?.complete), 'recovery');
      const counts = [p.normal_count, p.recovery_count, p.no_path_count].map(x => Number(required(x)));
      requireValid(counts.every(x => Number.isSafeInteger(x) && x >= 0) &&
        counts.reduce((a, b) => a + b) === Number(required(p.pattern_count)), 'recovery partition');
      return [[kind, ...counts], []];
    }
    default: throw new Error('unrecognized product');
  }
}

async function sha256(text) {
  const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes), x => x.toString(16).padStart(2, '0')).join('');
}

export async function productIdentity(kind, output, web) {
  const [header, rows] = evidence(kind, output, web);
  const hashes = [];
  for (let start = 0; start < rows.length; start += 256) {
    hashes.push(await sha256(JSON.stringify(rows.slice(start, start + 256))));
  }
  return sha256(JSON.stringify([header, rows.length, hashes]));
}
