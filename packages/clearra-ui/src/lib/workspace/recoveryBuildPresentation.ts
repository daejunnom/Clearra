import type { RecoveryBuildPayload, RecoveryBuildExamplePayload } from './recoveryBuildPayloadTypes';
import type { PathReplayGeometryWitness } from './pcPathReplayPresentation';
import { buildPcPathReplayFrames, pcPathWitnessExportPage } from './pcPathReplayPresentation';
import { compactRecoveryBoard, countRecoveryCells } from './recoveryBuildModel';
import type { SolutionExportPage, SolutionPiece } from './solutionExport';

const decimal = (x: unknown): x is string => typeof x === 'string' && /^(0|[1-9][0-9]*)$/u.test(x);
const hex = (x: unknown): x is string => typeof x === 'string' && /^0x[0-9a-f]{1,64}$/u.test(x);
const piece = (x: unknown): x is string => typeof x === 'string' && /^[IJLOSTZ]$/u.test(x);
const number = (x: unknown): x is number => typeof x === 'number' && Number.isSafeInteger(x);
const flag = (x: unknown): x is boolean => typeof x === 'boolean';
const probability = (x: unknown): x is string => typeof x === 'string' && /^(?:0(?:\.[0-9]+)?|1(?:\.0+)?|[0-9]+(?:\.[0-9]+)?e-[0-9]+)$/u.test(x) && Number(x) >= 0 && Number(x) <= 1;
function mirror(mask: bigint, height: number): bigint {
  let result = 0n;
  for (let y = 0; y < height; y++) for (let x = 0; x < 10; x++) {
    if (mask & (1n << BigInt(y*10+x))) result |= 1n << BigInt(y*10+9-x);
  }
  return result;
}
function liftResult(target: bigint, prefix: bigint, height: number): bigint {
  let output=0n, physical=0;
  for(let logical=0;physical<height;logical++) {
    if (((prefix>>BigInt(logical*10))&1023n)===1023n) continue;
    output |= ((target>>BigInt(physical++*10))&1023n)<<BigInt(logical*10);
  }
  return output;
}
/** The core checks the complete supply. A single witness need not itself be
 * symmetric. Older payloads without that decision authorize only the original. */
function validOrientation(original: bigint[], candidate: bigint[], start: bigint, height: number, mirrorEligible: boolean): boolean {
  if(original.length!==candidate.length) return false;
  if(!mirrorEligible) return original.every((target,i)=>target===candidate[i]);
  let possible=new Set([false]), prefix=start;
  const logicalHeight=Math.max(height,...original.map(mask=>Math.ceil(mask.toString(2).length/10)));
  for(let stage=0;stage<original.length;stage++) {
    const board=compactRecoveryBoard(prefix,logicalHeight);
    if(board===mirror(board,logicalHeight)) possible=new Set([...possible,...[...possible].map(flip=>!flip)]);
    possible=new Set([...possible].filter(flip=>candidate[stage]===(flip ? mirror(original[stage],logicalHeight) : original[stage])));
    if(possible.size===0) return false;
    prefix|=candidate[stage];
  }
  return true;
}
function require(ok: unknown): asserts ok { if (!ok) throw new Error('invalid recovery-build evidence'); }

export const recoveryBuildTerminalMask = (example: RecoveryBuildExamplePayload): string => `0x${BigInt(example.terminal_board_mask).toString(16).padStart(64,'0')}`;
const replayMask = (mask: string): string => `0x${BigInt(mask).toString(16).padStart(64,'0')}`;

export function recoveryBuildWitness(report: RecoveryBuildPayload, example: RecoveryBuildExamplePayload): PathReplayGeometryWitness {
  return { maskHexDigits: 64, candidate_id: `${report.input_identity}:${example.status}`, pattern_id: `${example.first_pattern}:${example.second_pattern}`,
    normalized_trace_key: JSON.stringify(example.steps), steps: example.steps.map((step, index) => ({
      step_index: String(index), active_piece: step.piece, placement_mask: replayMask(step.placement_mask),
      board_before_mask: replayMask(step.board_before_mask),
      board_after_placement_mask: replayMask(`0x${(BigInt(step.board_before_mask) | BigInt(step.placement_mask)).toString(16)}`),
      board_after_line_clear_mask: replayMask(step.board_after_mask), cleared_row_mask: replayMask(`0x${step.cleared_rows.toString(16)}`),
      cleared_lines: String(step.cleared_lines) })) };
}

/** Independently checks transport, source use, actual clears and target ownership.
 * Reachability/kick evidence remains the producer's authority; it is not invented
 * from a picture or from this geometric replay projection. */
export function validateRecoveryBuildPayload(value: unknown): value is RecoveryBuildPayload {
  try {
    const p = value as RecoveryBuildPayload;
    require(p && /^[0-9a-f]{64}$/u.test(p.input_identity) && number(p.height) && p.height >= 1 && p.height <= 24);
    const bound = 1n << BigInt(p.height * 10);
    require([p.start_board_mask, p.middle_target_mask, p.result_target_mask].every(x => hex(x) && BigInt(x) < bound));
    const start = BigInt(p.start_board_mask), middle = BigInt(p.middle_target_mask), result = BigInt(p.result_target_mask);
    require(p.mirror_eligible === undefined || flag(p.mirror_eligible));
    if (p.mirror_eligible) {
      const initial = compactRecoveryBoard(start,p.height);
      require(initial === mirror(initial,p.height));
    }
    const n = countRecoveryCells(middle) / 4, m = countRecoveryCells(result) / 4;
    require(Number.isInteger(n) && n > 0 && Number.isInteger(m) && m > 0 && !(start & middle));
    const base = compactRecoveryBoard(start | middle, p.height);
    require(!(base & result));
    require(typeof p.first_supply === 'string' && p.first_supply.trim() && typeof p.second_supply === 'string' && p.second_supply.trim());
    require(p.early_limit === null || decimal(p.early_limit));
    require([p.allow_piece_exchange, p.hold_enabled, p.preserve_b2b, p.initial_b2b, p.complete, p.all_paths_enumerated].every(flag));
    require(p.complete && !p.all_paths_enumerated);
    require(['srs', 'srs-plus', 'srs-x', 'jstris-180'].includes(p.rule_profile));
    require(['disabled','t-spin-simple','t-spins','t-spins-plus','all-spin','all-spin-plus','all-mini','all-mini-plus'].includes(p.spin_profile));
    const counts = [p.pattern_count,p.evaluated_pattern_count,p.normal_count,p.recovery_count,p.no_path_count,p.state_count];
    require(counts.every(decimal));
    require(BigInt(p.pattern_count) > 0n && p.pattern_count === p.evaluated_pattern_count);
    require(BigInt(p.normal_count) + BigInt(p.recovery_count) + BigInt(p.no_path_count) === BigInt(p.pattern_count));
    require([p.normal_probability,p.recovery_probability,p.no_path_probability].every(probability));
    require(Math.abs(Number(p.normal_probability)+Number(p.recovery_probability)+Number(p.no_path_probability)-1) < 1e-9);
    require(Array.isArray(p.examples) && p.examples.length <= 2 && new Set(p.examples.map(e => e.status)).size === p.examples.length);
    require(p.examples.some(e => e.status === 'normal') === (BigInt(p.normal_count)>0n));
    require(p.examples.some(e => e.status === 'recovery') === (BigInt(p.recovery_count)>0n));
    const solutions = p.solutions ?? [];
    require(Array.isArray(solutions));
    require(p.solutions_complete === undefined || flag(p.solutions_complete));
    require(p.minimum_proven === undefined || flag(p.minimum_proven));
    const keys = new Set<string>();
    for (const row of solutions) {
      require(typeof row.key === 'string' && row.key.length > 0 && !keys.has(row.key));
      keys.add(row.key);
      require(decimal(row.covered_count) && BigInt(row.covered_count)>0n && BigInt(row.covered_count)<=BigInt(p.pattern_count));
      require(probability(row.probability));
    }
    const selected = p.selected_solution_keys ?? [], pinned = p.required_solution_keys ?? [];
    for (const list of [selected,pinned]) require(Array.isArray(list) && new Set(list).size === list.length && list.every(key=>keys.has(key)));
    require(!p.minimum_proven || (p.solutions_complete && pinned.every(key=>selected.includes(key)) && (solutions.length===0 || selected.length>0)));
    require(p.minimum_proven || (selected.length===0 && pinned.length===0));
    require(!p.solutions_complete || ((solutions.length>0)===(BigInt(p.normal_count)+BigInt(p.recovery_count)>0n)));
    const chainMasks=p.stage_target_masks ?? [], chainSupplies=p.stage_supplies ?? [];
    require(Array.isArray(chainMasks) && Array.isArray(chainSupplies));
    require(chainMasks.length===chainSupplies.length && (chainMasks.length===0 || (chainMasks.length>=3 && chainMasks.length<=60)));
    require(chainMasks.every(mask=>hex(mask) && BigInt(mask)>0n && BigInt(mask)<bound && countRecoveryCells(BigInt(mask))%4===0));
    require(chainSupplies.every(supply=>typeof supply==='string' && supply.trim()));
    const isChain=chainMasks.length>0;
    const original=isChain ? chainMasks.map(BigInt) : [middle,liftResult(result,start|middle,p.height)];
    if(isChain) {
      let occupied=start;
      for(const target of original) { require(!(target&occupied)); occupied|=target; }
      require(original.slice(0,-1).reduce((a,b)=>a|b,0n)===middle && original.at(-1)===liftResult(result,start|middle,p.height));
      require(chainSupplies[0]===p.first_supply && chainSupplies.at(-1)===p.second_supply);
    }
    for (const e of [...p.examples, ...solutions.map(s=>s.example)]) {
      const resultHex = e.result_target_mask ?? p.result_target_mask;
      require(hex(resultHex) && BigInt(resultHex) < bound);
      const targetResult = BigInt(resultHex);
      const middleHex=e.middle_target_mask || p.middle_target_mask;
      require(hex(middleHex) && BigInt(middleHex)<bound);
      const targetMiddle=BigInt(middleHex), targetBase=compactRecoveryBoard(start|targetMiddle,p.height);
      const targets=isChain ? (e.stage_target_masks ?? []).map(mask=>{require(hex(mask));return BigInt(mask);}) : [targetMiddle,liftResult(targetResult,start|targetMiddle,p.height)];
      require(validOrientation(original,targets,start,p.height,p.mirror_eligible === true));
      require(targets.slice(0,-1).reduce((a,b)=>a|b,0n)===targetMiddle && targets.at(-1)===liftResult(targetResult,start|targetMiddle,p.height));
      require(!(start&targetMiddle) && !(targetBase&targetResult));
      const lengths=isChain ? (e.stage_source_lengths ?? []).map(value=>{require(decimal(value));return Number(value);}) : [e.first_queue.length,e.second_queue.length];
      require(lengths.length===targets.length && lengths.every(n=>Number.isSafeInteger(n) && n>0 && n<=65535));
      require(lengths.slice(0,-1).reduce((a,b)=>a+b,0)===e.first_queue.length && lengths.at(-1)===e.second_queue.length);
      if(!isChain) require((e.stage_target_masks?.length ?? 0)===0 && (e.stage_source_lengths?.length ?? 0)===0 && (e.stage_early_counts?.length ?? 0)===0);
      const sourceEnds=lengths.map((_,i)=>lengths.slice(0,i+1).reduce((a,b)=>a+b,0));
      const stageUsed=targets.map(()=>0), stageBalance=targets.map(()=>Array<number>(7).fill(0)), stageEarly=targets.slice(0,-1).map(()=>0);
      let targetUsed=0n;
      require(['normal','recovery'].includes(e.status) && decimal(e.first_pattern) && decimal(e.second_pattern));
      require(/^[IJLOSTZ]+$/u.test(e.first_queue) && /^[IJLOSTZ]+$/u.test(e.second_queue));
      require(decimal(e.effective_max_early) && decimal(e.actual_early));
      const effective = Math.min(isChain ? targets.slice(1).reduce((n,mask)=>n+countRecoveryCells(mask)/4,0) : m,p.early_limit === null ? Infinity : Number(p.early_limit));
      require(e.effective_max_early === String(effective) && BigInt(e.actual_early) <= BigInt(e.effective_max_early));
      require(hex(e.terminal_board_mask) && BigInt(e.terminal_board_mask) === compactRecoveryBoard(targetBase|targetResult,p.height));
      require(Array.isArray(e.exchange_balance) && e.exchange_balance.length === 7 && e.exchange_balance.every(number));
      require(Array.isArray(e.steps) && e.steps.length === n+m);
      const combined = e.first_queue+e.second_queue;
      let active: number | null = 0, held: number | null = null, cursor = 1;
      let board = compactRecoveryBoard(start,p.height), usedMiddle = 0n, usedResult = 0n, early = 0, firstUsed = 0, b2b = p.initial_b2b;
      const balance = Array<number>(7).fill(0), deleted = new Set<number>();
      for(let y=0;y<p.height;y++) if(((start>>BigInt(y*10))&1023n)===1023n) deleted.add(y);
      const completeRows = new Set<number>();
      for(let y=0;y<p.height;y++) if((((start|targetMiddle)>>BigInt(y*10))&1023n)===1023n) completeRows.add(y);
      let liftedResult=0n, physical=0;
      for(let logical=0;physical<p.height;logical++) if(!completeRows.has(logical)) {
        liftedResult |= ((targetResult>>BigInt(physical*10))&1023n)<<BigInt(logical*10);physical++;
      }
      const usedSources = new Set<number>();
      for(const step of e.steps) {
        require(decimal(step.source_index) && piece(step.piece) && [step.result_target,step.recognized_spin,step.b2b_active,step.middle_complete].every(flag));
        require(number(step.rotation) && step.rotation>=0 && step.rotation<4 && number(step.x) && number(step.y));
        require([step.board_before_mask,step.placement_mask,step.board_after_mask].every(x=>hex(x) && BigInt(x)<bound));
        const source=Number(step.source_index);require(Number.isSafeInteger(source) && !usedSources.has(source) && combined[source]===step.piece);
        usedSources.add(source);
        if(step.hold_decision==='none') require(active===source);
        else if(step.hold_decision==='swap') { require(p.hold_enabled && active!==null && held===source);held=active; }
        else if(step.hold_decision==='store') { require(p.hold_enabled && active!==null && held===null && cursor===source);held=active;cursor++; }
        else if(step.hold_decision==='release-held-at-terminal') { require(p.hold_enabled && active===null && held===source);held=null; }
        else require(false);
        active=cursor<combined.length?cursor++:null;
        const lock=BigInt(step.placement_mask);require(countRecoveryCells(lock)===4 && !(lock&board) && BigInt(step.board_before_mask)===board);
        const map:number[]=[];for(let y=0;map.length<p.height;y++) if(!deleted.has(y))map.push(y);
        let logical=0n;for(let y=0;y<p.height;y++)logical|=((lock>>BigInt(y*10))&1023n)<<BigInt(map[y]*10);
        const target=step.result_target?liftedResult:targetMiddle, used=step.result_target?usedResult:usedMiddle;
        require((logical&target)===logical && !(logical&used));
        if(step.result_target && usedMiddle!==targetMiddle)early++;
        if(e.status==='normal' && step.result_target)require(usedMiddle===targetMiddle);
        const owner=targets.findIndex(target=>(target&logical)===logical);
        const sourceStage=sourceEnds.findIndex(end=>source<end);
        require(owner>=0 && sourceStage>=0 && step.result_target===(owner===targets.length-1));
        stageUsed[sourceStage]++;
        stageBalance[sourceStage]['IJLOSTZ'.indexOf(step.piece)]++;
        stageBalance[owner]['IJLOSTZ'.indexOf(step.piece)]--;
        let prefix=0n;
        for(let boundary=0;boundary<owner;boundary++) {
          prefix|=targets[boundary];
          if((prefix&targetUsed)!==prefix) { stageEarly[boundary]++;require(e.status!=='normal'); }
        }
        targetUsed|=logical;
        if(step.result_target)usedResult|=logical;else usedMiddle|=logical;
        if(source<e.first_queue.length)firstUsed++;
        balance['IJLOSTZ'.indexOf(step.piece)]+=Number(source<e.first_queue.length)-Number(!step.result_target);
        let full=0;for(let y=0;y<p.height;y++) if((((board|lock)>>BigInt(y*10))&1023n)===1023n)full+=2**y;
        require(number(step.cleared_rows) && step.cleared_rows===full && step.cleared_lines===countRecoveryCells(BigInt(full)));
        board=compactRecoveryBoard(board|lock,p.height);require(board===BigInt(step.board_after_mask));
        for(let y=0;y<p.height;y++) if(full&(2**y))deleted.add(map[y]);
        if(step.cleared_lines>0)b2b=step.cleared_lines===4 || board===0n || step.recognized_spin;
        require(b2b===step.b2b_active && (!p.preserve_b2b || step.cleared_lines===0 || b2b));
        require(step.middle_complete===(usedMiddle===targetMiddle));
      }
      if(isChain) {
        early=Math.max(0,...stageEarly);
        require(JSON.stringify(e.stage_early_counts)===JSON.stringify(stageEarly.map(String)));
        require(stageUsed.slice(0,-1).every((used,i)=>used===countRecoveryCells(targets[i])/4));
        require(p.allow_piece_exchange || stageBalance.every(balance=>balance.every(n=>n===0)));
      }
      require(firstUsed===n && usedMiddle===targetMiddle && usedResult===liftedResult && e.actual_early===String(early));
      require(e.status==='normal'?early===0:early>0);
      require(balance.every((v,i)=>v===e.exchange_balance[i]) && balance.reduce((a,b)=>a+b,0)===0);
      require(p.allow_piece_exchange || balance.every(v=>v===0));
      buildPcPathReplayFrames(recoveryBuildWitness(p,e),p.height,recoveryBuildTerminalMask(e));
    }
    return true;
  } catch { return false; }
}

/** Cumulative logical ownership snapshots. The first page contains placements
 * originating in the first supply, even when held tokens cross the boundary.
 * The final page contains every placement. Decode row history once, before
 * selecting source owners; removing steps first would corrupt clear offsets. */
export function recoveryBuildExamplePages(
  report: RecoveryBuildPayload, example: RecoveryBuildExamplePayload, resultOnly = false
): SolutionExportPage[] {
  const witness = recoveryBuildWitness(report, example);
  const final = pcPathWitnessExportPage(witness, report.height, recoveryBuildTerminalMask(example));
  if (!final || final.placements.length !== example.steps.length) throw new Error('recovery history exceeds export geometry');
  if (resultOnly) return [final];
  const lengths=example.stage_source_lengths?.length ? example.stage_source_lengths.map(Number) : [example.first_queue.length,example.second_queue.length];
  const targets=example.stage_target_masks?.length ? example.stage_target_masks.map(BigInt) : [BigInt(example.middle_target_mask || report.middle_target_mask),0n];
  let end=0, expected=0;
  const pages: SolutionExportPage[]=[];
  for(let stage=0;stage<lengths.length-1;stage++) {
    end+=lengths[stage];expected+=countRecoveryCells(targets[stage])/4;
    const placements=final.placements.filter((_, index)=>Number(example.steps[index].source_index)<end);
    if(placements.length!==expected) throw new Error('missing recovery source checkpoint');
    pages.push({...final,placements});
  }
  return [...pages,final];
}
export function recoveryBuildExportPages(report: RecoveryBuildPayload, resultOnly = false): SolutionExportPage[] {
  if (!validateRecoveryBuildPayload(report)) throw new Error('invalid recovery-build output');
  const selected = report.minimum_proven ? new Set(report.selected_solution_keys) : null;
  const examples = report.solutions_complete
    ? (report.solutions ?? []).filter(s=>!selected || selected.has(s.key)).map(s=>s.example)
    : report.examples;
  return examples.flatMap(example => recoveryBuildExamplePages(report, example, resultOnly));
}
