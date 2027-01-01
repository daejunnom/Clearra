// Local calibration only. Each entry is a single solver request. Keep option
// families separate even when they share geometry and supply.
const series = {};
function add(id, kind, workers, template, inputs) {
  series[id] = inputs.map((input, index) => {
    const command = template.replace('INPUT', input) + ' --workers ' + workers +
      (workers === 9 ? ' --use-all-cpu-threads' : '');
    return Object.freeze({ id, level: index + 1, kind, workers, command });
  });
}

const pc = 'pc --lines 4 --patterns INPUT --count unique --rule srs-plus ' +
  '--queue-knowledge oracle --backend cpu --no-backend-fallback';
add('pc', 'coverage', 9, pc, ['P7P4']);
// Never escalate to empty P7P4 with preservation. The previous run did
// not finish within the observed memory envelope.
add('pc-b2b', 'coverage', 6,
  'pc --lines 4 --height 4 --board-mask 0xf --pieces 9 --patterns INPUT ' +
  '--count unique --rule srs-plus --preserve-b2b', ['P7IJ', 'P7[IJL]2', 'P7P2']);
add('pc-score', 'score', 6,
  'pc score --lines 4 --patterns INPUT --score-profile tetrio ' +
  '--spin-profile t-spins --initial-b2b 0 --rule srs-plus',
  ['[IOTJSZL]!IOT', '[IOTJSZL]!IO[TJ]', '[IOTJSZL]!IO[TJLZ]']);
add('pc-score-minimals', 'minimum', 6,
  'pc score-minimals --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 ' +
  '--patterns INPUT --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus',
  ['P7', 'P6[IOJL]', 'P6[IOJLTS]']);

const build = 'build-probability --base-mask 0 --target-mask 0x318e3fdffffff ' +
  '--height 5 --hold empty --patterns INPUT --aggregate buildability --rule srs-plus';
add('build', 'coverage', 6, build, ['P7[^T]4', 'P7P4']);
add('build-b2b', 'coverage', 6, build + ' --preserve-b2b --spin-profile all-mini-plus',
  ['P7[IJOT]4', 'P7[IJOTS]4', 'P7[^T]4']);
add('build-score', 'score', 6, build +
  ' --result-mode field-average-score --score-profile guideline --initial-b2b 0',
  ['P7IOTJ', 'P7[IJOT]4', 'P7[IJOTS]4']);

const construction = 'build-100 --board-mask INPUT --patterns P7 --hold ' +
  '--rule srs-plus --spin-profile all-mini-plus';
for (const preserve of [false, true]) {
  const suffix = preserve ? '-b2b' : '';
  const b2b = preserve ? ' --preserve-b2b' : '';
  add('build-100-any' + suffix, 'forward', 6,
    'build-100 --board-mask 0x3c0ff --patterns INPUT --hold --rule srs-plus ' +
    '--spin-profile all-mini-plus' + b2b, ['[IOTJ]!']);
  for (const [name, lines] of [['build-100', '2+'], ['build-100-exact', '2']]) {
    add(name + suffix, 'forward', 9, construction + b2b + ' --lines ' + lines,
      ['0x260bb7fa', '0x260bb7fb', '0x260bb7fe']);
  }
  add('spin-fixed' + suffix, 'forward', 6,
    'spin-finder --board-mask 0x280f8ffff8f --height 8 --queue INPUT --hold ' +
    '--rule srs-plus --spin-profile t-spins-plus --lines 1' + b2b,
    ['IOTSZ', 'IOTSZL']);
  add('spin' + suffix, 'forward', 6,
    'spin-finder --board-mask 0x280f8ffff8f --height 8 --patterns INPUT --hold ' +
    '--rule srs-plus --spin-profile t-spins-plus --lines 1' + b2b,
    ['[IO]!T[SZ]!', '[IOL]2T[SZ]!', '[IOLJ]2T[SZ]!']);
  add('damage' + suffix, 'forward', 6,
    'damage --board-mask 0x300c0f03e1f8f --height 8 --patterns INPUT --no-hold ' +
    '--rule srs-plus --spin-profile t-spins' + (preserve ? ' --initial-b2b 1' + b2b : ''),
    ['[OLJTS]!', '[OLJTS]4[SZ]', '[OLJTSZ]5', '[OLJTSZ]4[IOS]']);
  add('recovery' + suffix, 'recovery', 6,
    'recovery build --start-mask 0 --middle-mask 0x41ddff --result-mask 0x8020080200 ' +
    '--height 8 --first-supply INPUT --second-supply P4 --allow-piece-exchange' + b2b,
    ['P4', 'P4[IO]', 'P5', 'P4[IJLOS]']);
}
add('ren', 'forward', 6,
  'ren --board-mask 0xff3fcff3fcff3fc --height 8 --patterns INPUT --hold --rule srs-plus',
  ['P7', 'P7I', 'P7[IO]', 'P7[IOJL]']);
for (const visible of [false, true]) {
  add(visible ? 'see-7' : 'setup', 'setup', 6,
    'setup joint --remaining IOT --qb INPUT --max-setup-pieces 2' +
    (visible ? ' --queue-knowledge visible-7' : ''),
    ['SZ', 'S[ZJ]', '[SZ][JL]', '[SZ][JLOI]']);
}
add('spin-structure', 'structure', 6,
  'spin-structure search --pieces INPUT --height 6 --rule srs-plus', ['IOT', 'IOTJ']);

export const productCases = Object.freeze(Object.fromEntries(
  Object.entries(series).map(([name, entries]) => [name, Object.freeze(entries)])
));
